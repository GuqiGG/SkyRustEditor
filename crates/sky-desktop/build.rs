//! Embed everything under `web/` into the executable.
use std::{env, fs, path::Path};

fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, root, out);
        } else {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let abs = p.canonicalize().unwrap().to_string_lossy().replace('\\', "/");
            let abs = abs.trim_start_matches("//?/").to_string();
            out.push((rel, abs));
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=SKY_EDITOR_WEB_ROOT");
    let web = env::var_os("SKY_EDITOR_WEB_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web"));
    let mut files = Vec::new();
    walk(&web, &web, &mut files);
    files.sort();
    let mut src = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        src += &format!("    ({rel:?}, include_bytes!({abs:?})),\n");
    }
    src += "];\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("web_files.rs"), src).unwrap();
    println!("cargo:rerun-if-changed={}", web.display());
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
    let importer = scripts.join("import_legacy.py");
    let converter = scripts.join("legacy-converter");
    println!("cargo:rerun-if-changed={}", importer.display());
    println!("cargo:rerun-if-changed={}", converter.display());
    let mut files = vec![("import_legacy.py".to_string(), importer.canonicalize().unwrap().to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string())];
    let mut bundled = Vec::new();
    walk(&converter, &scripts, &mut bundled);
    files.extend(bundled.into_iter().filter(|(rel, _)| rel.ends_with(".js")));
    println!("cargo:rerun-if-env-changed=SKY_EDITOR_IMPORT_RUNTIME_ZIP");
    let mut src = String::new();
    if let Some(archive) = env::var_os("SKY_EDITOR_IMPORT_RUNTIME_ZIP") {
        let archive = Path::new(&archive).canonicalize().expect("missing import runtime ZIP");
        assert_eq!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64"), "import runtimes require x64");
        println!("cargo:rerun-if-changed={}", archive.display());
        src += &format!("static IMPORT_RUNTIME: Option<&[u8]> = Some(include_bytes!({:?}));\n", archive.to_str().unwrap());
    } else {
        src += "static IMPORT_RUNTIME: Option<&[u8]> = None;\n";
    }
    src += "static IMPORT_FILES: &[(&str, &[u8])] = &[\n";
    for (rel, abs) in files {
        src += &format!("    ({rel:?}, include_bytes!({abs:?})),\n");
    }
    src += "];\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("legacy_files.rs"), src).unwrap();
    embed_icon();
}

/// Exe icon (the editor's star mark): compile icon/sky.rc with the Windows
/// SDK's rc.exe and link the .res. Skipped when no SDK is installed.
fn embed_icon() {
    println!("cargo:rerun-if-changed=icon/sky.rc");
    println!("cargo:rerun-if-changed=icon/sky.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let kits = Path::new("C:/Program Files (x86)/Windows Kits/10/bin");
    let mut vers: Vec<_> = fs::read_dir(kits).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    vers.sort();
    let Some(rc) = vers.iter().rev().map(|v| v.join("x64").join("rc.exe")).find(|p| p.is_file()) else {
        println!("cargo:warning=rc.exe not found; exe built without icon");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("icon");
    let res = Path::new(&env::var("OUT_DIR").unwrap()).join("sky.res");
    let ok = std::process::Command::new(rc).current_dir(&dir).arg("/nologo").arg("/fo").arg(&res).arg("sky.rc").status().map(|s| s.success()).unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", res.display());
    } else {
        println!("cargo:warning=rc.exe failed; exe built without icon");
    }
}
