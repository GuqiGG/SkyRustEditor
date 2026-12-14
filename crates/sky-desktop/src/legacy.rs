use std::{fs, io::Cursor, os::windows::process::CommandExt, path::{Path, PathBuf}, process::Command, time::{SystemTime, UNIX_EPOCH}};

include!(concat!(env!("OUT_DIR"), "/legacy_files.rs"));

pub fn library() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
        .join("SkyEditor").join("imports")
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn import_root(id: &str) -> Option<PathBuf> {
    let path = library().join(id);
    if !valid_id(id) || fs::symlink_metadata(&path).ok()?.file_type().is_symlink() || !path.join("import.json").is_file() {
        return None;
    }
    Some(path)
}

pub fn catalog() -> Vec<u8> {
    let mut entries = Vec::new();
    if let Ok(dir) = fs::read_dir(library()) {
        for entry in dir.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if let Some(root) = import_root(&id) {
                if let Ok(report) = fs::read_to_string(root.join("import.json")) {
                    entries.push((id, report));
                }
            }
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    let entries: Vec<_> = entries.into_iter().map(|(id, report)| format!(r#"["{id}",{report}]"#)).collect();
    format!("[{}]", entries.join(",")).into_bytes()
}

pub fn import(package: &Path) -> Result<String, String> {
    import_into(package, &library())
}

pub(super) fn import_into(package: &Path, root: &Path) -> Result<String, String> {
    let runtime = IMPORT_RUNTIME.ok_or("此开发版未打包导入运行时，请使用 Windows 发布版。")?;
    let package = fs::canonicalize(package).map_err(|e| e.to_string())?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let id = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos().to_string();
    let work = root.join(format!(".tool-{id}"));
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let result = (|| {
        for (name, bytes) in IMPORT_FILES {
            let path = work.join(name);
            fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::write(path, bytes).map_err(|e| e.to_string())?;
        }
        let runtime_dir = work.join("runtime");
        zip::ZipArchive::new(Cursor::new(runtime))
            .and_then(|mut zip| zip.extract(&runtime_dir))
            .map_err(|e| format!("解压内置导入运行时失败：{e}"))?;
        let output = Command::new(runtime_dir.join("python/python.exe"))
            .creation_flags(0x08000000)
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .arg("-I").arg(work.join("import_legacy.py"))
            .arg(package).arg(root.join(&id))
            .arg("--node").arg(runtime_dir.join("node/node.exe"))
            .current_dir(&work)
            .output().map_err(|e| format!("启动内置 Python 失败：{e}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        Ok(id)
    })();
    let _ = fs::remove_dir_all(work);
    result
}
