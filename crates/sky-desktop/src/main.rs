//! Sky Editor desktop shell: a native window hosting the editor.
//!
//! The web app is embedded in the executable and served from a custom
//! protocol. Game files are read directly from disk (read-only) and exposed
//! to the editor at `/__assets/`. The game directory is located automatically
//! from the Steam registry key and every Steam library listed in
//! `steamapps/libraryfolders.vdf`; if that fails, a folder dialog asks for it.

#![windows_subsystem = "windows"]

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::windows::IconExtWindows;
use tao::window::WindowBuilder;
use wry::http::{header, Request, Response, StatusCode};
use wry::WebViewBuilder;

mod web {
    include!(concat!(env!("OUT_DIR"), "/web_files.rs"));
}

const GAME_DIR: &str = "Sky Children of the Light";
const SKIP_DIRS: &[&str] = &["audioextra", "audio", "fonts", "videos"];

/// Every Steam library root on this machine.
fn steam_libraries() -> Vec<PathBuf> {
    let mut libs = Vec::new();
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::RegKey;
        let mut roots = Vec::new();
        if let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam") {
            if let Ok(p) = k.get_value::<String, _>("SteamPath") {
                roots.push(PathBuf::from(p));
            }
        }
        for sub in ["SOFTWARE\\WOW6432Node\\Valve\\Steam", "SOFTWARE\\Valve\\Steam"] {
            if let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(sub) {
                if let Ok(p) = k.get_value::<String, _>("InstallPath") {
                    roots.push(PathBuf::from(p));
                }
            }
        }
        for root in roots {
            libs.push(root.clone());
            if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
                for line in vdf.lines() {
                    if let Some(rest) = line.trim().strip_prefix("\"path\"") {
                        let v = rest.trim().trim_matches('"').replace("\\\\", "\\");
                        libs.push(PathBuf::from(v));
                    }
                }
            }
        }
    }
    libs.dedup();
    libs
}

/// Accepts the game root, `data`, or `data/assets`; returns the assets dir.
fn assets_in(dir: &Path) -> Option<PathBuf> {
    for cand in [dir.to_path_buf(), dir.join("assets"), dir.join("data").join("assets")] {
        if cand.join("initial").join("Data").join("Shaders").join("Bin").is_dir() {
            return Some(cand);
        }
    }
    None
}

fn locate_assets() -> Option<PathBuf> {
    steam_libraries().into_iter().find_map(|lib| assets_in(&lib.join("steamapps").join("common").join(GAME_DIR)))
}

fn ask_for_assets() -> Option<PathBuf> {
    loop {
        let picked = rfd::FileDialog::new()
            .set_title("选择光遇的 assets 目录（Steam 库 → 右键光遇 → 管理 → 浏览本地文件 → data\\assets）")
            .pick_folder()?;
        if let Some(a) = assets_in(&picked) {
            return Some(a);
        }
        rfd::MessageDialog::new()
            .set_title("这个目录不对")
            .set_description(format!(
                "{} 里没有找到 initial\\Data\\Shaders\\Bin。请选择游戏目录里的 data\\assets（或游戏根目录 / data 目录）。",
                picked.display()
            ))
            .set_level(rfd::MessageLevel::Warning)
            .show();
    }
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        _ => "application/octet-stream",
    }
}

fn respond(status: StatusCode, ctype: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, ctype)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Owned(body))
        .unwrap()
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// `[[path, size], …]` relative to the assets root, as the editor's HTTP source expects.
fn listing(root: &Path) -> Vec<u8> {
    let mut out: Vec<(String, u64)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if !SKIP_DIRS.contains(&n.as_str()) {
                    stack.push(p);
                }
            } else if let Ok(m) = e.metadata() {
                out.push((p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), m.len()));
            }
        }
    }
    let items: Vec<String> = out.iter().map(|(p, n)| format!("[{},{n}]", json_str(p))).collect();
    format!("[{}]", items.join(",")).into_bytes()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn serve(assets: &Path, list: &OnceLock<Vec<u8>>, req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = percent_decode(req.uri().path());
    if let Some(rel) = path.strip_prefix("/__assets/") {
        // Read-only alias for the localized string table next to assets
        // (`data/Strings`), used for the Chinese map names.
        if let Some(srel) = rel.strip_prefix("__strings/") {
            if srel.split('/').any(|p| p == ".." || p.contains(':')) || !srel.ends_with(".strings") {
                return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
            }
            let dir = assets.parent().map(|p| p.join("Strings")).unwrap_or_default();
            return match std::fs::read(dir.join(srel)) {
                Ok(b) => respond(StatusCode::OK, "text/plain; charset=utf-8", b),
                Err(_) => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
            };
        }
        if rel == "__list.json" {
            return respond(StatusCode::OK, "application/json", list.get_or_init(|| listing(assets)).clone());
        }
        // Read-only, and never outside the assets directory.
        if rel.split('/').any(|p| p == ".." || p.contains(':')) {
            return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
        }
        return match std::fs::read(assets.join(rel)) {
            Ok(b) => respond(StatusCode::OK, "application/octet-stream", b),
            Err(_) => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
        };
    }
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    match web::FILES.iter().find(|(p, _)| *p == rel) {
        Some((p, b)) => respond(StatusCode::OK, mime(p), b.to_vec()),
        None => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
    }
}

fn main() {
    let Some(assets) = locate_assets().or_else(ask_for_assets) else { return };
    let assets = Arc::new(assets);
    let list: Arc<OnceLock<Vec<u8>>> = Arc::new(OnceLock::new());
    {
        // Build the file listing while the window opens.
        let (a, l) = (assets.clone(), list.clone());
        std::thread::spawn(move || {
            let _ = l.get_or_init(|| listing(&a));
        });
    }

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Sky Editor")
        .with_window_icon(tao::window::Icon::from_resource(1, None).ok())
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0))
        .build(&event_loop)
        .expect("window");

    // WebView2 keeps its browser profile (≈100 MB of cache) next to the exe by
    // default; put it under %LOCALAPPDATA%\SkyEditor so the exe folder stays clean.
    let data_dir = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("SkyEditor")).unwrap_or_else(std::env::temp_dir);
    let mut context = wry::WebContext::new(Some(data_dir));
    let (a, l) = (assets.clone(), list.clone());
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_asynchronous_custom_protocol("sky".into(), move |_id, req, responder| {
            let (a, l) = (a.clone(), l.clone());
            std::thread::spawn(move || responder.respond(serve(&a, &l, &req)));
        })
        .with_url("http://sky.localhost/index.html?dev=1")
        .with_devtools(true)
        .with_background_color((13, 15, 18, 255))
        .build(&window)
        .expect("webview");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _ = &webview;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *control_flow = ControlFlow::Exit;
        }
    });
}
