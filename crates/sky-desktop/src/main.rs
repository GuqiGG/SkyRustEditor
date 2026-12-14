//! Sky Editor desktop shell: a native window hosting the editor.
//! 禁止未经授权绕过软件保护或分发破解版本，适用法律另有规定的除外。
//!
//! The embedded web app is served through WebView2’s custom protocol and at
//! http://localhost:8137/?dev=1 while the app runs. Game files are exposed read-only
//! to the editor at `/__assets/`. The game directory is located automatically
//! from the Steam registry key and every Steam library listed in
//! `steamapps/libraryfolders.vdf`; if that fails, a folder dialog asks for it.

#![windows_subsystem = "windows"]

use std::borrow::Cow;
use std::io::Read;
use std::net::Ipv4Addr;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

// Requests take a snapshot so a folder change also replaces its cached index.
type StockFiles = Vec<(String, Option<Vec<u8>>)>;
type AssetSource = Arc<(PathBuf, OnceLock<Vec<u8>>, StockFiles)>;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::ControlFlow;
use tao::platform::windows::IconExtWindows;
use tao::window::WindowBuilder;
use wry::http::{header, Response, StatusCode, Uri};
use wry::{WebViewBuilder, WebViewBuilderExtWindows};

mod legacy;
mod music;
mod steam_patch;
mod apk_export;
mod apk_scene;
mod apk_download;
mod apk_sign;

mod web {
    include!(concat!(env!("OUT_DIR"), "/web_files.rs"));
}

const BROWSER_PORT: u16 = 8137;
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

fn remembered_assets(settings: &Path) -> Option<PathBuf> {
    let path = PathBuf::from(std::fs::read_to_string(settings).ok()?);
    path.is_absolute().then(|| assets_in(&path)).flatten()
}

fn remember_assets(settings: &Path, path: &Path) {
    let result = path.to_str().ok_or_else(|| std::io::Error::new(
        std::io::ErrorKind::InvalidData, "路径无法编码为 UTF-8",
    )).and_then(|path| {
        std::fs::create_dir_all(settings.parent().unwrap())?;
        std::fs::write(settings, path)
    });
    if let Err(err) = result {
        rfd::MessageDialog::new()
            .set_title("无法记住 assets 目录")
            .set_description(format!("本次仍可使用所选目录，下次启动可能需要重新选择：{err}"))
            .set_level(rfd::MessageLevel::Warning)
            .show();
    }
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
        "js" | "mjs" => "text/javascript; charset=utf-8",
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
            c if (c as u32) < 0x20 || matches!(c, '\u{2028}' | '\u{2029}') => {
                o.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn project_archive_script(result: Option<Result<String, String>>) -> String {
    let (id, error) = match result {
        Some(Ok(id)) => (json_str(&id), "null".into()),
        Some(Err(error)) => ("null".into(), json_str(&error)),
        None => ("null".into(), "null".into()),
    };
    format!("window.skyProjectArchive?.({id}, {error})")
}

fn steam_feedback_script(message: &str, kind: &str) -> String {
    let message = json_str(message);
    let busy = kind == "progress";
    let progress = if kind == "success" { "100" } else { "null" };
    format!(
        "for(const id of ['edit-steam-export','edit-steam-apply','edit-steam-restore']) {{ const button = document.getElementById(id); if(button) button.disabled = {busy}; }} \
         {{ const status = document.getElementById('edit-status'); if(status) status.textContent = {message}; }} \
         window.skyEditFeedback?.({{message:{message},kind:'{kind}',progress:{progress},busy:{busy}}})"
    )
}

/// `[[path, size], …]` relative to the assets root, as the editor's HTTP source expects.
fn listing(root: &Path) -> Vec<u8> {
    listing_with_stock(root, &[])
}

fn listing_with_stock(root: &Path, stock: &[(String, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut out: Vec<(String, u64)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            // Skip Windows reparse points, including junctions that can loop or leave the root.
            if m.file_attributes() & 0x400 != 0 {
                continue;
            }
            if m.is_dir() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if !SKIP_DIRS.contains(&n.as_str()) {
                    stack.push(p);
                }
            } else if m.is_file() {
                let path = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                let size = match stock.iter().find(|(name, _)| name.eq_ignore_ascii_case(&path)) {
                    Some((_, Some(bytes))) => bytes.len() as u64,
                    Some((_, None)) => continue,
                    None => m.len(),
                };
                out.push((path, size));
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
            if let (Some(high), Some(low)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            ) {
                let v = ((high << 4) | low) as u8;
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

fn read_asset(root: &Path, rel: &str, ctype: &str) -> Response<Cow<'static, [u8]>> {
    if rel.contains(['\\', ':', '\0'])
        || rel.split('/').any(|p| p.is_empty() || p.ends_with(['.', ' ']))
    {
        return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
    }
    let Ok(root) = root.canonicalize() else {
        return respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec());
    };
    let Ok(file) = root.join(rel).canonicalize() else {
        return respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec());
    };
    if !file.starts_with(&root) {
        return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
    }
    match file.is_file().then(|| std::fs::read(file)).transpose() {
        Ok(Some(bytes)) => respond(StatusCode::OK, ctype, bytes),
        _ => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
    }
}

fn serve(assets: &Path, list: &OnceLock<Vec<u8>>, stock: &[(String, Option<Vec<u8>>)], path: &str) -> Response<Cow<'static, [u8]>> {
    let path = percent_decode(path);
    if path == "/__project-sources.json" {
        let steam = !assets.as_os_str().is_empty();
        return respond(StatusCode::OK, "application/json", format!(r#"{{"steam":{steam}}}"#).into_bytes());
    }
    if path == "/__imports.json" {
        return respond(StatusCode::OK, "application/json", legacy::catalog());
    }
    if let Some((id, rel)) = path.strip_prefix("/__legacy/").and_then(|path| path.split_once('/')) {
        let Some(root) = legacy::import_root(id) else {
            return respond(StatusCode::NOT_FOUND, "text/plain", b"import not found".to_vec());
        };
        if rel == "__list.json" {
            let base = list.get_or_init(|| listing_with_stock(assets, stock));
            let old = listing(&root);
            let mut merged = base[..base.len() - 1].to_vec();
            if old.len() > 2 {
                if merged.len() > 1 { merged.push(b','); }
                merged.extend_from_slice(&old[1..]);
            } else {
                merged.push(b']');
            }
            return respond(StatusCode::OK, "application/json", merged);
        }
        if rel.starts_with("zlegacy/") {
            return read_asset(&root, rel, "application/octet-stream");
        }
        return serve(assets, list, stock, &format!("/__assets/{}", rel.replace('%', "%25")));
    }
    if let Some(rel) = path.strip_prefix("/__assets/") {
        if assets.as_os_str().is_empty() && rel != "__list.json" {
            return respond(StatusCode::NOT_FOUND, "text/plain", b"assets folder not selected".to_vec());
        }
        // Read-only alias for the localized string table next to assets
        // (`data/Strings`), used for the Chinese map names.
        if let Some(srel) = rel.strip_prefix("__strings/") {
            if !srel.ends_with(".strings") {
                return respond(StatusCode::FORBIDDEN, "text/plain", b"forbidden".to_vec());
            }
            let Some(parent) = assets.parent() else {
                return respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec());
            };
            return read_asset(&parent.join("Strings"), srel, "text/plain; charset=utf-8");
        }
        if rel == "__list.json" {
            return respond(StatusCode::OK, "application/json", list.get_or_init(|| listing_with_stock(assets, stock)).clone());
        }
        if let Some((_, bytes)) = stock.iter().find(|(name, _)| name.eq_ignore_ascii_case(rel)) {
            return match bytes {
                Some(bytes) => respond(StatusCode::OK, "application/octet-stream", bytes.clone()),
                None => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
            };
        }
        return read_asset(assets, rel, "application/octet-stream");
    }
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    match web::FILES.iter().find(|(p, _)| *p == rel) {
        Some((p, b)) => respond(StatusCode::OK, mime(p), b.to_vec()),
        None => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
    }
}

fn browser_request(req: tiny_http::Request, assets: &Path, list: &OnceLock<Vec<u8>>, stock: &[(String, Option<Vec<u8>>)], port: u16) {
    // Only accept loopback hosts so a rebound public hostname cannot read local assets.
    let mut hosts = req.headers().iter().filter(|h| h.field.equiv("Host"));
    let host_ok = hosts.next().is_some_and(|h| {
        let host = h.value.as_str();
        host.eq_ignore_ascii_case(&format!("localhost:{port}"))
            || host == format!("127.0.0.1:{port}")
    }) && hosts.next().is_none();
    if !host_ok {
        let _ = req.respond(tiny_http::Response::empty(403));
        return;
    }
    if !matches!(req.method(), tiny_http::Method::Get | tiny_http::Method::Head) {
        let _ = req.respond(tiny_http::Response::empty(405).with_header(
            tiny_http::Header::from_bytes("Allow", "GET, HEAD").unwrap(),
        ));
        return;
    }
    let Ok(uri) = req.url().parse::<Uri>() else {
        let _ = req.respond(tiny_http::Response::empty(400));
        return;
    };
    if uri.authority().is_some() || !uri.path().starts_with('/') {
        let _ = req.respond(tiny_http::Response::empty(400));
        return;
    }
    let (parts, body) = serve(assets, list, stock, uri.path()).into_parts();
    let mut response = tiny_http::Response::from_data(body.into_owned())
        .with_status_code(parts.status.as_u16());
    // Keep browser access same-origin, unlike the WebView2 custom protocol.
    for name in [header::CONTENT_TYPE, header::CACHE_CONTROL] {
        if let Some(value) = parts.headers.get(&name) {
            response.add_header(tiny_http::Header::from_bytes(name.as_str(), value.as_bytes()).unwrap());
        }
    }
    for (name, value) in [
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Embedder-Policy", "require-corp"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        response.add_header(tiny_http::Header::from_bytes(name, value).unwrap());
    }
    let _ = req.respond(response);
}

fn start_browser_server(source: Arc<RwLock<AssetSource>>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let server = tiny_http::Server::http((Ipv4Addr::LOCALHOST, BROWSER_PORT))?;
    // The server runs in this process and exits with the desktop window.
    std::thread::Builder::new().name("sky-browser".into()).spawn(move || {
        for req in server.incoming_requests() {
            let source = source.read().unwrap().clone();
            browser_request(req, &source.0, &source.1, &source.2, BROWSER_PORT);
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[test]
fn project_archive_callback_serializes_each_outcome() {
    assert_eq!(project_archive_script(Some(Ok("123".into()))), r#"window.skyProjectArchive?.("123", null)"#);
    assert_eq!(project_archive_script(None), "window.skyProjectArchive?.(null, null)");
    assert_eq!(
        project_archive_script(Some(Err("\"\\\n\0\u{2028}".into()))),
        r#"window.skyProjectArchive?.(null, "\"\\\u000a\u0000\u2028")"#,
    );
}

#[test]
fn steam_feedback_reports_full_progress_only_on_success() {
    for (kind, progress, busy) in [
        ("progress", "null", true), ("success", "100", false),
        ("info", "null", false), ("error", "null", false),
    ] {
        assert!(steam_feedback_script("a\"\n", kind).ends_with(&format!(
            r#"window.skyEditFeedback?.({{message:"a\"\u000a",kind:'{kind}',progress:{progress},busy:{busy}}})"#
        )));
    }
}

fn asset_source(assets: Option<PathBuf>, data: &Path) -> AssetSource {
    let list = OnceLock::new();
    if assets.is_none() {
        let _ = list.set(b"[]".to_vec());
    }
    let assets = assets.unwrap_or_default();
    let stock = steam_patch::install::stock(data, &assets).unwrap_or_default();
    Arc::new((assets, list, stock))
}

fn main() {
    let player = web::FILES.iter().any(|(path, _)| *path == "player-scene.json");
    // Keep both the WebView2 profile and the remembered folder local to this edition.
    let data_dir = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir).join(if player { "SkyHomePlayer" } else { "SkyEditor" });
    let assets_settings = data_dir.join("steam-assets.txt");
    let assets = remembered_assets(&assets_settings).or_else(locate_assets).or_else(|| {
        let path = player.then(ask_for_assets).flatten()?;
        remember_assets(&assets_settings, &path);
        Some(path)
    });
    if player && assets.is_none() { return; }
    let source = Arc::new(RwLock::new(asset_source(assets, &data_dir)));
    if !player {
        if let Err(err) = start_browser_server(source.clone()) {
        rfd::MessageDialog::new()
            .set_title("无法启动浏览器访问")
            .set_description(format!(
                "无法监听 127.0.0.1:{BROWSER_PORT}：{err}\n桌面窗口仍可使用。若端口被占用，请释放端口后重启 Sky Editor。"
            ))
            .set_level(rfd::MessageLevel::Warning)
            .show();
        }
    }

    #[derive(Clone, Copy)]
    enum Caller { Legacy, Project }

    use steam_patch::Outcome;

    enum SteamAction { Export, Apply, Restore }

    enum DesktopEvent {
        Import(Caller),
        Imported(Caller, Option<Result<String, String>>),
        PickAssets(Caller),
        PickedAssets(Caller, Option<PathBuf>),
        SteamPatch(SteamAction, String, String),
        InvalidSteamPatch,
        ApkScene(String, String, String),
        ApkSceneFinished(anyhow::Result<Outcome>),
        ApkDownload(apk_download::Request),
        ApkDownloadStatus(serde_json::Value),
        Music(music::Request),
        MusicStatus(u32, anyhow::Result<Option<String>>),
        SteamPatchProgress(&'static str),
        SteamPatchFinished(anyhow::Result<Outcome>),
        SteamConfirm(serde_json::Value, std::sync::mpsc::Sender<bool>),
        SteamConfirmed(bool),
    }
    let event_loop = tao::event_loop::EventLoopBuilder::<DesktopEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let import_proxy = proxy.clone();
    let mut importing = false;
    let mut exporting = false;
    let mut pending_confirm: Option<std::sync::mpsc::Sender<bool>> = None;
    let mut music_worker = None;
    let apk_download_worker = apk_download::Worker::new(data_dir.join("apk-cache"));
    let window = WindowBuilder::new()
        .with_title(if player { "遇境 · 单机试玩" } else { "Sky Editor" })
        .with_window_icon(tao::window::Icon::from_resource(1, None).ok())
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0))
        .build(&event_loop)
        .expect("window");

    let mut context = wry::WebContext::new(Some(data_dir.clone()));
    let web_source = source.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_asynchronous_custom_protocol("sky".into(), move |_id, req, responder| {
            let source = web_source.read().unwrap().clone();
            std::thread::spawn(move || responder.respond(serve(&source.0, &source.1, &source.2, req.uri().path())));
        })
        .with_ipc_handler(move |request| {
            if !player && request.uri().host() == Some("sky.localhost") {
                let event = match request.body().as_str() {
                    "import-mobile" => DesktopEvent::Import(Caller::Legacy),
                    "import-assets" => DesktopEvent::PickAssets(Caller::Legacy),
                    "project-import-mobile" => DesktopEvent::Import(Caller::Project),
                    "project-pick-assets" => DesktopEvent::PickAssets(Caller::Project),
                    body => {
                        let (action, payload) = body.split_once('\n').unwrap_or((body, ""));
                        if action == "export-apk-scene" {
                            if let Some((source, rest)) = payload.split_once('\n') {
                                if let Some((dir, scene)) = rest.split_once('\n') {
                                    if legacy::valid_id(source) && !dir.is_empty() && dir.len() <= 256 && scene.len() <= steam_patch::MAX_SCENE {
                                        let _ = proxy.send_event(DesktopEvent::ApkScene(source.into(), dir.into(), scene.into()));
                                    }
                                }
                            }
                            return;
                        }
                        if action == "apk-download" {
                            if let Some(request) = apk_download::Request::parse(payload) {
                                let _ = proxy.send_event(DesktopEvent::ApkDownload(request));
                            }
                            return;
                        }
                        if action == "steam-confirm" {
                            let _ = proxy.send_event(DesktopEvent::SteamConfirmed(payload == "1"));
                            return;
                        }
                        if action == "music" {
                            if let Some(request) = music::Request::parse(payload) {
                                let _ = proxy.send_event(DesktopEvent::Music(request));
                            }
                            return;
                        }
                        let action = match action {
                            "export-steam-patch" => SteamAction::Export,
                            "apply-steam-patch" => SteamAction::Apply,
                            "restore-steam-patch" => SteamAction::Restore,
                            _ => return,
                        };
                        let parts = if matches!(action, SteamAction::Restore) {
                            (!payload.contains('\n')).then_some((payload, ""))
                        } else {
                            payload.split_once('\n')
                        };
                        match parts {
                            Some((dir, scene)) if !dir.is_empty() && dir.len() <= 256 && scene.len() <= steam_patch::MAX_SCENE => {
                                DesktopEvent::SteamPatch(action, dir.into(), scene.into())
                            }
                            _ => DesktopEvent::InvalidSteamPatch,
                        }
                    }
                };
                let _ = proxy.send_event(event);
            }
        })
        .with_url(if player { "http://sky.localhost/index.html?dev=1&level=initial/data/levels/candlespace&play=1" } else { "http://sky.localhost/index.html" })
        .with_devtools(!player)
        // Uncapped frame rate: no GPU vsync / Chromium frame limiter (keeps wry's default feature flags).
        .with_additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu-vsync --disable-frame-rate-limit")
        .with_background_color((13, 15, 18, 255))
        .build(&window)
        .expect("webview");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(DesktopEvent::ApkScene(source_id, dir, scene)) if !exporting => {
                exporting = true;
                let proxy = import_proxy.clone();
                let signing_keys = data_dir.join("apk-signing");
                std::thread::spawn(move || {
                    let result = (|| -> anyhow::Result<Outcome> {
                        let root = legacy::import_root(&source_id).ok_or_else(|| anyhow::anyhow!("项目的 APK 资源库不存在，请重新导入原包"))?;
                        let report: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("import.json"))?)?;
                        let source = if let Some(path) = report["source"].as_str().map(PathBuf::from).filter(|path| path.is_file()) { path } else {
                            let Some(path) = rfd::FileDialog::new().set_title("定位此项目的原始 APK / APK 集合")
                                .add_filter("Android APK", &["apk", "apks", "zip"]).pick_file()
                                else { return Ok(Outcome::Info("已取消 APK 导出".into())); };
                            path
                        };
                        let expected = report["source_sha256"].as_str().filter(|hash| hash.len() == 64)
                            .ok_or_else(|| anyhow::anyhow!("该资源库未记录原包哈希，请使用新版重新导入再导出"))?;
                        let mut file = std::fs::File::open(&source)?;
                        let mut digest = <sha2::Sha256 as sha2::Digest>::new();
                        let mut block = [0u8; 128 * 1024];
                        loop { let count = file.read(&mut block)?; if count == 0 { break; } sha2::Digest::update(&mut digest, &block[..count]); }
                        anyhow::ensure!(format!("{:x}", sha2::Digest::finalize(digest)) == expected, "选中的 APK 与项目原包哈希不一致，请选择导入此项目时使用的包体");
                        let layout = apk_export::inspect(&source)?;
                        let Some(output) = rfd::FileDialog::new().set_title(if layout.split_set { "保存未签名 APK 集合" } else { "保存编辑后的 APK（自动本地对齐签名）" })
                            .set_file_name(if layout.split_set { "sky-edited-unsigned.apks" } else { "sky-edited.apk" }).save_file()
                            else { return Ok(Outcome::Info("已取消 APK 导出".into())); };
                        let confirm_skipped = |summary: &str| {
                            rfd::MessageDialog::new().set_title("导出可写回的改动")
                                .set_description(format!("有些改动无法写回。是否仅导出其余改动？\n{summary}"))
                                .set_buttons(rfd::MessageButtons::OkCancel).show() == rfd::MessageDialogResult::Ok
                        };
                        if layout.split_set {
                            let Some(report) = apk_scene::export(&source, &output, &dir, &scene, confirm_skipped)? else {
                                return Ok(Outcome::Info("已取消 APK 导出".into()));
                            };
                            return Ok(Outcome::Success(format!("已写回 {} 项资源：{}。旧版 APK 集合仍为未签名输出，需对齐并用相同证书签署全部 split，尚未验证安装运行。", report.changed_resources, output.display())));
                        }
                        anyhow::ensure!(!output.exists(), "输出文件已存在，请选择新文件名");
                        let unsigned = output.with_file_name(format!(".sky-unsigned-{}-{}.apk", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
                        let Some(report) = apk_scene::export(&source, &unsigned, &dir, &scene, confirm_skipped)? else {
                            return Ok(Outcome::Info("已取消 APK 导出".into()));
                        };
                        match apk_sign::sign(&unsigned, &output, &signing_keys) {
                            Ok(notice) => {
                                let _ = std::fs::remove_file(&unsigned);
                                Ok(Outcome::Success(format!("已写回 {} 项资源：{}。\n{}", report.changed_resources, output.display(), notice)))
                            }
                            Err(error) => Ok(Outcome::Info(format!("资源写回完成，但自动签名失败：{error:#}\n未签名包保留于 {}，可配置 Android SDK / JDK 后重试。", unsigned.display()))),
                        }
                    })();
                    let _ = proxy.send_event(DesktopEvent::ApkSceneFinished(result));
                });
            }
            Event::UserEvent(DesktopEvent::ApkDownload(request)) => {
                let status_proxy = import_proxy.clone();
                apk_download_worker.request(request, move |value| {
                    let _ = status_proxy.send_event(DesktopEvent::ApkDownloadStatus(value));
                });
            }
            Event::UserEvent(DesktopEvent::ApkDownloadStatus(value)) => {
                let _ = webview.evaluate_script(&format!("window.skyApkDownloadStatus?.({value})"));
            }
            Event::UserEvent(DesktopEvent::Music(request)) => {
                let id = request.id;
                let result = (|| {
                    if music_worker.is_none() {
                        let proxy = import_proxy.clone();
                        music_worker = Some(music::Worker::start(move |id, result| {
                            let _ = proxy.send_event(DesktopEvent::MusicStatus(id, result));
                        })?);
                    }
                    music_worker.as_ref().unwrap().send(source.read().unwrap().0.clone(), request)
                })();
                if let Err(error) = result {
                    let _ = import_proxy.send_event(DesktopEvent::MusicStatus(id, Err(error)));
                }
            }
            Event::UserEvent(DesktopEvent::MusicStatus(id, result)) => {
                let (cue, error) = match result {
                    Ok(cue) => (cue, None),
                    Err(error) => (None, Some(format!("{error:#}"))),
                };
                let args = serde_json::to_string(&(id, cue, error)).unwrap();
                let _ = webview.evaluate_script(&format!("window.skyMusicStatus?.(...{args})"));
            }
            Event::UserEvent(DesktopEvent::SteamPatch(action, dir, scene)) if !exporting => {
                exporting = true;
                let snapshot = source.read().unwrap().clone();
                let backup_dir = data_dir.clone();
                let active_source = source.clone();
                let proxy = import_proxy.clone();
                std::thread::spawn(move || {
                    let progress = |message| {
                        let _ = proxy.send_event(DesktopEvent::SteamPatchProgress(message));
                    };
                    let result = (|| -> anyhow::Result<Outcome> {
                        if matches!(action, SteamAction::Restore) {
                            return steam_patch::install::restore_with_progress(&backup_dir, &dir, &progress);
                        }
                        progress("正在读取 Steam 资源索引…");
                        let index = snapshot.1.get_or_init(|| listing_with_stock(&snapshot.0, &snapshot.2));
                        if matches!(action, SteamAction::Apply) {
                            return steam_patch::install::apply_with_progress(&snapshot.0, &backup_dir, &dir, &scene, index, |details| {
                                let (answer, reply) = std::sync::mpsc::channel();
                                proxy.send_event(DesktopEvent::SteamConfirm(details.clone(), answer)).is_ok() && reply.recv().unwrap_or(false)
                            }, &progress);
                        }
                        progress("正在校验当前地图和编辑存档…");
                        let stock = steam_patch::install::export_stock(&snapshot.0, &backup_dir, &dir)?;
                        steam_patch::validate_request(&snapshot.0, index, &dir, &scene)?;
                        progress("请选择 Steam 补丁 ZIP 的保存位置…");
                        let name = dir.rsplit('/').next().unwrap_or("sky");
                        let Some(path) = rfd::FileDialog::new().set_title("导出 Steam 地图补丁")
                            .set_file_name(format!("{name}-steam-patch.zip")).add_filter("ZIP", &["zip"]).save_file()
                            else { return Ok(Outcome::Info("已取消导出".into())) };
                        steam_patch::export_with_progress(&snapshot.0, &dir, &scene, &path, &stock, &progress)
                    })();
                    if !matches!(action, SteamAction::Export) {
                        progress("正在刷新编辑器的 Steam 资源来源…");
                        let path = active_source.read().unwrap().0.clone();
                        let refreshed = asset_source((!path.as_os_str().is_empty()).then(|| path.clone()), &backup_dir);
                        let mut source = active_source.write().unwrap();
                        if source.0 == path { *source = refreshed; }
                    }
                    let _ = proxy.send_event(DesktopEvent::SteamPatchFinished(result));
                });
            }
            Event::UserEvent(DesktopEvent::SteamConfirm(details, answer)) => {
                pending_confirm = Some(answer);
                let _ = webview.evaluate_script(&format!(
                    "window.skyExportSheet ? window.skyExportSheet.confirm({details}) : window.ipc.postMessage('steam-confirm'+String.fromCharCode(10)+'0')"));
            }
            Event::UserEvent(DesktopEvent::SteamConfirmed(ok)) => {
                if let Some(answer) = pending_confirm.take() { let _ = answer.send(ok); }
            }
            Event::UserEvent(DesktopEvent::InvalidSteamPatch) if !exporting => {
                let _ = webview.evaluate_script(&steam_feedback_script("无效的 Steam 地图或存档过大", "error"));
            }
            Event::UserEvent(DesktopEvent::SteamPatchProgress(message)) => {
                let _ = webview.evaluate_script(&steam_feedback_script(message, "progress"));
            }
            Event::UserEvent(event @ (DesktopEvent::ApkSceneFinished(_) | DesktopEvent::SteamPatchFinished(_))) => {
                exporting = false;
                let (result, operation) = match event {
                    DesktopEvent::ApkSceneFinished(result) => (result, "APK 导出"),
                    DesktopEvent::SteamPatchFinished(result) => (result, "Steam 补丁操作"),
                    _ => unreachable!(),
                };
                let mut sheet = None;
                let (message, kind) = match result {
                    Ok(Outcome::Report(message, report)) => { sheet = Some(report); (message, "success") }
                    Ok(Outcome::Success(message)) => (message, "success"),
                    Ok(Outcome::Info(message)) => (message, "info"),
                    Err(err) => (format!("{operation}失败：{err:#}"), "error"),
                };
                let _ = webview.evaluate_script(&steam_feedback_script(&message, kind));
                if let Some(report) = sheet {
                    let _ = webview.evaluate_script(&format!("window.skyExportSheet?.done({report}, {})", json_str(&message)));
                }
            }
            Event::UserEvent(DesktopEvent::PickAssets(caller)) if !importing => {
                importing = true;
                let proxy = import_proxy.clone();
                std::thread::spawn(move || {
                    let _ = proxy.send_event(DesktopEvent::PickedAssets(caller, ask_for_assets()));
                });
            }
            Event::UserEvent(DesktopEvent::PickedAssets(caller, picked)) => {
                importing = false;
                let selected = picked.is_some();
                if let Some(path) = picked {
                    remember_assets(&assets_settings, &path);
                    *source.write().unwrap() = asset_source(Some(path), &data_dir);
                }
                match caller {
                    Caller::Project => {
                        let _ = webview.evaluate_script(&format!("window.skyProjectAssets?.({selected})"));
                    }
                    Caller::Legacy if selected => {
                        let _ = webview.evaluate_script("location.href='/?dev=1&legacy='");
                    }
                    Caller::Legacy => {}
                }
            }
            Event::UserEvent(DesktopEvent::Import(caller)) if !importing => {
                importing = true;
                let proxy = import_proxy.clone();
                std::thread::spawn(move || {
                    let title = match caller {
                        Caller::Legacy => "导入旧版光遇安装包",
                        Caller::Project => "导入光遇安装包",
                    };
                    let result = rfd::FileDialog::new().set_title(title)
                        .add_filter("APK / IPA / ZIP", &["apk", "ipa", "zip"])
                        .pick_file().map(|file| legacy::import(&file));
                    let _ = proxy.send_event(DesktopEvent::Imported(caller, result));
                });
                if matches!(caller, Caller::Legacy) {
                    let _ = webview.evaluate_script("window.skyImportBusy?.(true)");
                }
            }
            Event::UserEvent(DesktopEvent::Imported(caller, result)) => {
                importing = false;
                if matches!(caller, Caller::Project) {
                    let _ = webview.evaluate_script(&project_archive_script(result));
                } else {
                    let _ = webview.evaluate_script("window.skyImportBusy?.(false)");
                    match result {
                        Some(Ok(id)) => { let _ = webview.evaluate_script(&format!("location.href='/?dev=1&legacy={id}'")); }
                        Some(Err(err)) if !err.is_empty() => {
                            rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error)
                                .set_title("导入失败").set_description(err).show();
                        }
                        _ => {}
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                drop(music_worker.take());
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
