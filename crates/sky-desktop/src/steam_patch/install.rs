use super::{build_with_stock, report, save, sha, summary, valid_level, Outcome, Progress};
use anyhow::{ensure, Context, Result};
use std::{collections::HashSet, fs, io::{Read, Write}, path::{Path, PathBuf}};

#[allow(dead_code)]
pub fn apply(assets: &Path, data: &Path, dir: &str, scene: &str, listing: &[u8], confirm: impl FnOnce(&serde_json::Value) -> bool) -> Result<String> {
    apply_with_progress(assets, data, dir, scene, listing, confirm, &|_| {}).map(Outcome::into_message)
}

pub fn apply_with_progress(assets: &Path, data: &Path, dir: &str, scene: &str, listing: &[u8], confirm: impl FnOnce(&serde_json::Value) -> bool, progress: Progress<'_>) -> Result<Outcome> {
    progress("正在检查 Steam 安装和游戏状态…");
    let (assets, data, _lock) = prepare(assets, data)?;
    progress("正在校验当前地图和编辑存档…");
    super::validate_request(&assets, listing, dir, scene)?;
    progress("正在查找当前地图的原版备份…");
    let backup = active_backup(&data, dir)?.unwrap_or_else(|| map_backup(&data, dir));
    let stock = if backup.try_exists()? {
        stock_backup(&assets, &backup).context("原版备份或当前 Steam 文件校验失败，未覆盖")?
    } else { Vec::new() };
    let mut patch = build_with_stock(&assets, dir, scene, &stock, progress)?;
    // Keep removed files in the transaction so an absent original is deleted.
    for (rel, original) in stock {
        if !patch.files.iter().any(|(file, _, _)| file.eq_ignore_ascii_case(&rel)) {
            patch.files.push((rel, original.clone(), original));
        }
    }
    refresh_manifest(&mut patch);
    let summary = summary(&patch);
    progress("正在等待确认应用或更新 Steam 补丁…");
    let details = report(&patch, dir, None);
    if !confirm(&details) { return Ok(Outcome::Info("已取消应用".into())); }
    progress("正在重新检查游戏是否已关闭…");
    game_closed()?;
    write_patch_with_progress(&assets, &backup, dir, &patch, progress)?;
    Ok(Outcome::Report(format!("已应用到 Steam 的 {dir}。{summary} 请从 Steam 启动游戏。退出游戏后可在编辑器还原。"), details))
}

#[cfg(test)]
pub(super) fn write_patch(assets: &Path, backup: &Path, dir: &str, patch: &super::Patch) -> Result<()> {
    write_patch_with_progress(assets, backup, dir, patch, &|_| {})
}

fn refresh_manifest(patch: &mut super::Patch) {
    patch.manifest["files"] = serde_json::json!(patch.files.iter().map(|(rel, original, patched)| {
        serde_json::json!({"path":rel,"originalSha256":original.as_deref().map(sha),"patchedSha256":patched.as_deref().map(sha)})
    }).collect::<Vec<_>>());
}

fn write_patch_with_progress(assets: &Path, backup: &Path, dir: &str, patch: &super::Patch, progress: Progress<'_>) -> Result<()> {
    progress("正在校验备份和当前 Steam 文件…");
    let stock = if backup.try_exists()? {
        stock_backup(assets, backup).context("原版备份或当前 Steam 文件校验失败，未覆盖")?
    } else { Vec::new() };
    let mut transaction = super::Patch { files: patch.files.clone(), manifest: patch.manifest.clone() };
    let mut previous = Vec::new();
    let mut seen = HashSet::new();
    for (rel, original, patched) in &mut transaction.files {
        ensure!(seen.insert(rel.to_ascii_lowercase()), "重复的补丁路径：{rel}");
        let path = resource(assets, dir, rel)?;
        let current = read_optional(&path)?;
        if valid_dependency(rel) {
            if let Some(bytes) = patched {
                ensure!(valid_dependency_bytes(rel, bytes), "额外资源内容哈希与文件名不匹配：{rel}");
            }
        }
        if let Some((_, bytes)) = stock.iter().find(|(file, _)| file.eq_ignore_ascii_case(rel)) {
            ensure!(bytes == original, "更新补丁的原版数据与首次备份不同：{rel}");
        } else if original.is_none() {
            ensure!(valid_dependency(rel) && patched.is_some(), "不支持的新增资源：{rel}");
            ensure!(current.is_none() || current == *patched, "额外资源已存在且内容不同：{rel}");
            // Reused files existed before this patch and must survive restoration.
            *original = current.clone();
        } else {
            ensure!(current == *original, "文件在生成补丁后已变化：{}", path.display());
        }
        if valid_dependency(rel) && original.is_some() {
            ensure!(*original == *patched, "不可覆盖已有额外资源：{rel}");
        }
        previous.push(current.as_deref().map(sha));
    }
    ensure!(stock.iter().all(|(rel, _)| transaction.files.iter().any(|(file, _, _)| rel.eq_ignore_ascii_case(file))), "更新缺少旧补丁文件");
    refresh_manifest(&mut transaction);
    for (index, hash) in previous.into_iter().enumerate() {
        transaction.manifest["files"][index]["previousSha256"] = serde_json::json!(hash);
    }
    if let Some(data) = backup.parent() {
        for entry in fs::read_dir(data)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.path() == backup || (name != LEGACY_BACKUP && !(name.starts_with(MAP_BACKUP_PREFIX) && name.ends_with(".zip"))) { continue; }
            let mut zip = zip::ZipArchive::new(fs::File::open(entry.path())?)?;
            let manifest = read_manifest(&mut zip)?;
            for file in manifest["files"].as_array().context("活动备份缺少文件清单")? {
                if file["originalSha256"].is_null() {
                    let rel = file["path"].as_str().context("活动备份缺少资源路径")?;
                    ensure!(!transaction.files.iter().any(|(path, _, _)| path.eq_ignore_ascii_case(rel)), "额外资源正由另一地图补丁使用，请先还原该地图：{rel}");
                }
            }
        }
    }
    progress("正在保存原版备份和补丁记录…");
    let pending = backup.with_extension("pending.zip");
    save(&transaction, dir, &pending)?;
    if let Err(err) = fs::rename(&pending, backup) {
        let _ = fs::remove_file(&pending);
        return Err(anyhow::Error::from(err).context("无法提交新备份，Steam 文件未修改"));
    }
    progress("正在写入并核验 Steam 地图文件…");
    for (index, (rel, _, patched)) in transaction.files.iter().enumerate() {
        let write = (|| -> Result<()> {
            let path = resource(assets, dir, rel)?;
            let current = read_optional(&path)?;
            ensure!(transaction.manifest["files"][index]["previousSha256"] == serde_json::json!(current.as_deref().map(sha)), "文件在写入前已变化：{rel}");
            if current != *patched {
                if valid_dependency(rel) {
                    match patched { Some(bytes) => create_file(&path, bytes)?, None => set_file(&path, None)? }
                } else { set_file(&path, patched.as_deref())?; }
            }
            Ok(())
        })();
        if let Err(err) = write {
            progress("应用失败，正在尝试自动还原原版文件…");
            return match restore_backup_with_progress(assets, backup, progress) {
                Ok(()) => Err(err.context("应用失败，已自动还原")),
                Err(restore) => Err(err.context(format!("自动还原失败：{restore:#}。备份：{}", backup.display()))),
            };
        }
    }
    Ok(())
}

const LEGACY_BACKUP: &str = "steam-patch-active.zip";
const MAP_BACKUP_PREFIX: &str = "steam-patch-map-";

fn map_backup(data: &Path, dir: &str) -> PathBuf {
    data.join(format!("{MAP_BACKUP_PREFIX}{}.zip", sha(dir.to_ascii_lowercase().as_bytes())))
}

fn read_manifest(zip: &mut zip::ZipArchive<fs::File>) -> Result<serde_json::Value> {
    let file = zip.by_name("manifest.json")?;
    ensure!(file.size() <= 4 * 1024 * 1024, "备份清单过大");
    let manifest: serde_json::Value = serde_json::from_reader(file.take(4 * 1024 * 1024))?;
    ensure!(manifest["version"] == 1, "不支持的备份格式");
    Ok(manifest)
}

fn active_backup(data: &Path, dir: &str) -> Result<Option<PathBuf>> {
    ensure!(valid_level(dir), "无效的 Steam 地图路径");
    let current = map_backup(data, dir);
    let legacy = data.join(LEGACY_BACKUP);
    let legacy_matches = match fs::File::open(&legacy) {
        Ok(file) => {
            let manifest = read_manifest(&mut zip::ZipArchive::new(file)?)?;
            let level = manifest["level"].as_str().filter(|level| valid_level(level)).context("旧备份缺少有效关卡路径")?;
            level.eq_ignore_ascii_case(dir)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };
    if current.try_exists()? {
        ensure!(!legacy_matches, "当前地图存在两份活动备份，请保留备份并检查");
        let manifest = read_manifest(&mut zip::ZipArchive::new(fs::File::open(&current)?)?)?;
        ensure!(manifest["level"].as_str().is_some_and(|level| level.eq_ignore_ascii_case(dir)), "活动备份与当前地图不匹配");
        Ok(Some(current))
    } else {
        Ok(legacy_matches.then_some(legacy))
    }
}

pub(crate) fn export_stock(assets: &Path, data: &Path, dir: &str) -> Result<crate::StockFiles> {
    let Some(backup) = active_backup(data, dir)? else { return Ok(Vec::new()); };
    let assets = assets.canonicalize()?;
    stock_backup(&assets, &backup).context("当前 Steam 文件与原版备份不匹配，无法导出")
}

#[cfg(test)]
pub fn has_patch(data: &Path, dir: &str) -> Result<bool> {
    Ok(active_backup(data, dir)?.is_some())
}

#[allow(dead_code)]
pub fn restore(data: &Path, dir: &str) -> Result<String> {
    restore_with_progress(data, dir, &|_| {}).map(Outcome::into_message)
}

pub fn restore_with_progress(data: &Path, dir: &str, progress: Progress<'_>) -> Result<Outcome> {
    progress("正在检查 Steam 安装和游戏状态…");
    let installed = crate::locate_assets().context("未找到 Steam 安装")?;
    let (assets, data, _lock) = prepare(&installed, data)?;
    progress("正在查找当前地图的原版备份…");
    let Some(backup) = active_backup(&data, dir)? else { return Ok(Outcome::Info("当前地图没有待还原的 Steam 补丁".into())); };
    restore_backup_with_progress(&assets, &backup, progress).with_context(|| format!("备份：{}", backup.display()))?;
    Ok(Outcome::Success(format!("已还原 Steam 地图 {dir}，并核对备份哈希")))
}

fn prepare(source: &Path, data: &Path) -> Result<(PathBuf, PathBuf, fs::File)> {
    let installed = crate::locate_assets().context("未找到 Steam 安装")?.canonicalize()?;
    ensure!(source.canonicalize()? == installed, "当前项目未使用已安装的 Steam 资源");
    game_closed()?;
    fs::create_dir_all(data)?;
    let data = data.canonicalize()?;
    ensure!(!data.starts_with(&installed), "备份目录不可位于 Steam 资源目录");
    let lock = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(data.join("steam-patch.lock"))?;
    lock.try_lock().context("另一个编辑器正在操作 Steam 补丁")?;
    Ok((installed, data, lock))
}

fn game_closed() -> Result<()> {
    use std::os::windows::process::CommandExt;
    let tasklist = std::env::var_os("SystemRoot").context("找不到 Windows 系统目录")?;
    let output = std::process::Command::new(Path::new(&tasklist).join("System32/tasklist.exe"))
        .args(["/FI", "IMAGENAME eq Sky.exe", "/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000)
        .output()?;
    ensure!(output.status.success(), "无法确认 Steam 游戏已关闭");
    ensure!(!String::from_utf8_lossy(&output.stdout).lines().any(|line| line.trim_start().to_ascii_lowercase().starts_with("\"sky.exe\",")), "请先退出 Steam 中的光遇");
    Ok(())
}

pub(super) fn valid_dependency(rel: &str) -> bool {
    let parts: Vec<_> = rel.split('/').collect();
    let stem = match parts.as_slice() {
        [bundle, "Data", "Meshes", "Bin", name] if !bundle.is_empty()
            && !bundle.eq_ignore_ascii_case("zlegacy")
            && bundle.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => name.strip_suffix(".mesh"),
        ["initial", "Data", "Images", "Bin", "BC" | "ETC2", name] => name.strip_suffix(".ktx"),
        _ => None,
    };
    stem.and_then(|name| name.strip_prefix("SkyRust_")).and_then(|name| name.split_once('_'))
        .is_some_and(|(level, hash)| level.len() == 16 && hash.len() == 64
            && level.bytes().chain(hash.bytes()).all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn valid_dependency_bytes(rel: &str, bytes: &[u8]) -> bool {
    valid_dependency(rel) && rel.rsplit_once('.').is_some_and(|(stem, _)| stem.ends_with(&format!("_{}", sha(bytes))))
}

pub(super) fn resource(assets: &Path, dir: &str, rel: &str) -> Result<PathBuf> {
    ensure!(valid_level(dir), "无效的地图路径");
    let level_file = rel.rsplit_once('/').is_some_and(|(parent, name)| parent == dir && super::PATCH_FILES.contains(&name));
    ensure!(level_file || valid_dependency(rel), "不支持的补丁路径：{rel}");
    if !level_file {
        let name = rel.rsplit('/').next().unwrap();
        ensure!(name.starts_with(&format!("SkyRust_{}_", &sha(dir.to_ascii_lowercase().as_bytes())[..16])), "额外资源不属于当前地图：{rel}");
    }
    let root = assets.canonicalize()?;
    let mut path = root.clone();
    let parts: Vec<_> = rel.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                use std::os::windows::fs::MetadataExt;
                ensure!(!metadata.file_type().is_symlink() && metadata.file_attributes() & 0x400 == 0, "补丁路径包含符号链接：{rel}");
                ensure!(if index + 1 == parts.len() { metadata.is_file() } else { metadata.is_dir() }, "无效的补丁路径：{rel}");
                ensure!(path.canonicalize()?.starts_with(&root), "补丁路径越界：{rel}");
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && index + 1 == parts.len() && valid_dependency(rel) => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(path)
}

pub(super) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn set_file(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    match bytes {
        Some(bytes) => replace(path, bytes),
        None => {
            match fs::remove_file(path) {
                Ok(()) => {},
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
                Err(err) => return Err(err.into()),
            }
            ensure!(!path.try_exists()?, "删除核验失败：{}", path.display());
            Ok(())
        }
    }
}

fn create_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("skyeditor-tmp");
    let mut out = fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let write = out.write_all(bytes).and_then(|_| out.sync_all());
    drop(out);
    // Linking a complete temporary file publishes atomically without replacing a raced-in file.
    let result = write.and_then(|_| fs::hard_link(&tmp, path));
    let _ = fs::remove_file(&tmp);
    result.with_context(|| format!("无法新增 {}", path.display()))?;
    ensure!(sha(&fs::read(path)?) == sha(bytes), "写入核验失败：{}", path.display());
    Ok(())
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("skyeditor-tmp");
    let mut out = fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let write = out.write_all(bytes).and_then(|_| out.sync_all());
    drop(out);
    let result = write.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result.with_context(|| format!("无法替换 {}", path.display()))?;
    ensure!(sha(&fs::read(path)?) == sha(bytes), "写入核验失败：{}", path.display());
    Ok(())
}

// Keep the editor's base scene and library fingerprint stable while Steam uses the patch.
pub fn stock(data: &Path, assets: &Path) -> Option<crate::StockFiles> {
    let assets = assets.canonicalize().ok()?;
    if crate::locate_assets()?.canonicalize().ok()? != assets { return None; }
    Some(stock_backups(data, &assets))
}

fn stock_backups(data: &Path, assets: &Path) -> crate::StockFiles {
    let Ok(entries) = fs::read_dir(data) else { return Vec::new() };
    entries.flatten().filter_map(|entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        if name != LEGACY_BACKUP && !(name.starts_with(MAP_BACKUP_PREFIX) && name.ends_with(".zip")) { return None; }
        stock_backup(assets, &entry.path())
    }).flatten().collect()
}

fn archive_original(zip: &mut zip::ZipArchive<fs::File>, entry: &serde_json::Value, rel: &str) -> Result<Option<Vec<u8>>> {
    ensure!(entry.get("originalSha256").is_some() && entry.get("patchedSha256").is_some(), "备份缺少文件哈希：{rel}");
    if entry["originalSha256"].is_null() {
        ensure!(valid_dependency(rel) && zip.by_name(&format!("backup/{rel}")).is_err(), "无效的资源缺失备份：{rel}");
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let file = zip.by_name(&format!("backup/{rel}"))?;
    ensure!(file.size() <= 256 * 1024 * 1024, "备份文件过大");
    file.take(256 * 1024 * 1024).read_to_end(&mut bytes)?;
    ensure!(entry["originalSha256"] == sha(&bytes), "备份校验失败：{rel}");
    Ok(Some(bytes))
}

fn check_current(entry: &serde_json::Value, current: Option<&[u8]>, rel: &str) -> Result<()> {
    let hash = serde_json::json!(current.map(sha));
    ensure!(entry["originalSha256"] == hash || entry["patchedSha256"] == hash
        || entry.get("previousSha256").is_some_and(|previous| *previous == hash), "Steam 文件已由其他程序修改，未覆盖：{rel}");
    Ok(())
}

fn stock_backup(assets: &Path, backup: &Path) -> Option<crate::StockFiles> {
    (|| -> Result<crate::StockFiles> {
        let mut zip = zip::ZipArchive::new(fs::File::open(backup)?)?;
        let manifest = read_manifest(&mut zip)?;
        let dir = manifest["level"].as_str().context("备份缺少地图路径")?;
        ensure!(backup.file_name().and_then(|name| name.to_str()) == Some(LEGACY_BACKUP)
            || backup == map_backup(backup.parent().context("无效的备份目录")?, dir), "无效的备份文件名");
        let entries = manifest["files"].as_array().context("备份缺少文件清单")?;
        ensure!(!entries.is_empty() && entries.len() <= 4096, "不支持的备份文件数");
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for entry in entries {
            let rel = entry["path"].as_str().context("缺少文件名")?;
            ensure!(seen.insert(rel.to_ascii_lowercase()), "重复的备份路径");
            let path = resource(assets, dir, rel)?;
            check_current(entry, read_optional(&path)?.as_deref(), rel)?;
            files.push((rel.into(), archive_original(&mut zip, entry, rel)?));
        }
        Ok(files)
    })().ok()
}

#[cfg(test)]
pub(super) fn restore_backup(assets: &Path, path: &Path) -> Result<()> {
    restore_backup_with_progress(assets, path, &|_| {})
}

fn restore_backup_with_progress(assets: &Path, path: &Path, progress: Progress<'_>) -> Result<()> {
    progress("正在核对原版备份和 Steam 文件哈希…");
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?)?;
    let manifest = read_manifest(&mut zip)?;
    let dir = manifest["level"].as_str().context("备份缺少关卡路径")?;
    let files = manifest["files"].as_array().context("备份缺少文件清单")?;
    ensure!(manifest["version"] == 1 && !files.is_empty() && files.len() <= 4096, "不支持的备份格式");
    let mut restore = Vec::new();
    let mut seen = HashSet::new();
    for entry in files {
        let rel = entry["path"].as_str().context("缺少文件名")?;
        ensure!(seen.insert(rel.to_ascii_lowercase()), "备份路径错误或重复");
        let target = resource(assets, dir, rel)?;
        let original = archive_original(&mut zip, entry, rel)?;
        let current = read_optional(&target)?;
        check_current(entry, current.as_deref(), rel)?;
        if current != original { restore.push((rel.to_owned(), original)); }
    }
    if !restore.is_empty() {
        progress("正在还原并核验 Steam 地图文件…");
        for (rel, original) in restore { set_file(&resource(assets, dir, &rel)?, original.as_deref())?; }
    }
    progress("正在清理已用备份…");
    drop(zip);
    fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dependency_patch(dir: &str, rel: &str, original: Option<&[u8]>, patched: Option<&[u8]>) -> super::super::Patch {
        let mut patch = super::super::Patch {
            files: vec![(rel.to_owned(), original.map(<[u8]>::to_vec), patched.map(<[u8]>::to_vec))],
            manifest: serde_json::json!({"version":1,"level":dir}),
        };
        refresh_manifest(&mut patch);
        patch
    }

    #[test]
    fn dependencies_pack_restore_reuse_remove_and_rollback() -> Result<()> {
        for (folder, extension) in [("initial/Data/Meshes/Bin", "mesh"), ("initial/Data/Images/Bin/BC", "ktx")] {
            dependency_lifecycle(folder, extension)?;
        }
        Ok(())
    }

    fn dependency_lifecycle(folder: &str, extension: &str) -> Result<()> {
        let root = std::env::temp_dir().join(format!("sky-patch-dependencies-{extension}-{}", std::process::id()));
        let dir = "initial/Data/Levels/CandleSpace";
        let rel = format!("{folder}/SkyRust_{}_{}.{extension}", &sha(b"initial/data/levels/candlespace")[..16], sha(b"mesh"));
        fs::create_dir_all(root.join(folder))?;
        fs::create_dir_all(root.join(dir))?;
        let result = (|| -> Result<()> {
            let root = root.canonicalize()?;
            let backup = root.join(LEGACY_BACKUP);
            let target = root.join(&rel);
            let patch = dependency_patch(dir, &rel, None, Some(b"mesh"));
            assert!(write_patch(&root, &backup, dir, &dependency_patch(dir, &rel, None, Some(b"wrong hash"))).is_err());
            assert!(!target.exists() && !backup.exists());
            let other_level = rel.replace(&sha(b"initial/data/levels/candlespace")[..16], &sha(b"initial/data/levels/other")[..16]);
            assert!(write_patch(&root, &backup, dir, &dependency_patch(dir, &other_level, None, Some(b"mesh"))).is_err());
            assert!(!root.join(other_level).exists() && !backup.exists());
            write_patch(&root, &backup, dir, &patch)?;
            let mut zip = zip::ZipArchive::new(fs::File::open(&backup)?)?;
            assert!(zip.by_name(&format!("patch/{rel}")).is_ok());
            assert!(zip.by_name(&format!("backup/{rel}")).is_err());
            drop(zip);
            let stock = stock_backup(&root, &backup).unwrap();
            assert_eq!(stock, vec![(rel.clone(), None)]);
            let listing: Vec<(String, u64)> = serde_json::from_slice(&crate::listing_with_stock(&root, &stock))?;
            assert!(!listing.iter().any(|(path, _)| path == &rel));
            assert_eq!(crate::serve(&root, &std::sync::OnceLock::new(), &stock, &format!("/__assets/{rel}")).status(), wry::http::StatusCode::NOT_FOUND);
            fs::write(&target, b"external")?;
            assert!(restore_backup(&root, &backup).is_err());
            assert!(backup.exists());
            assert_eq!(fs::read(&target)?, b"external");
            fs::write(&target, b"mesh")?;
            // Updating the same dependency preserves its original absence.
            write_patch(&root, &backup, dir, &patch)?;
            write_patch(&root, &backup, dir, &dependency_patch(dir, &rel, None, None))?;
            assert!(!target.exists());
            restore_backup(&root, &backup)?;
            assert!(!target.exists());
            // A pre-existing identical file survives restoration; different bytes are rejected.
            fs::write(&target, b"mesh")?;
            write_patch(&root, &backup, dir, &patch)?;
            restore_backup(&root, &backup)?;
            assert_eq!(fs::read(&target)?, b"mesh");
            fs::write(&target, b"external")?;
            assert!(write_patch(&root, &backup, dir, &patch).is_err());
            assert!(!backup.exists());
            assert_eq!(fs::read(&target)?, b"external");
            fs::remove_file(&target)?;
            // A later write failure rolls back both the newly created mesh and level bytes.
            let objects = format!("{dir}/Objects.level.bin");
            fs::write(root.join(&objects), b"stock")?;
            let blocker = root.join(&objects).with_extension("skyeditor-tmp");
            fs::write(&blocker, b"block")?;
            let mut fail = patch;
            fail.files.push((objects.clone(), Some(b"stock".to_vec()), Some(b"changed".to_vec())));
            assert!(write_patch(&root, &backup, dir, &fail).is_err());
            assert!(!target.exists());
            assert_eq!(fs::read(root.join(&objects))?, b"stock");
            assert!(!backup.exists());
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn dependency_paths_are_strict_and_reject_reparse_points() -> Result<()> {
        let rel = format!("initial/Data/Meshes/Bin/SkyRust_{}_{}.mesh", &sha(b"initial/data/levels/candlespace")[..16], sha(b"mesh"));
        assert!(valid_dependency(&rel));
        let texture = rel.replace("Meshes/Bin", "Images/Bin/BC").replace(".mesh", ".ktx");
        assert!(valid_dependency(&texture));
        assert!(valid_dependency(&texture.replace("/BC/", "/ETC2/")));
        assert!(valid_dependency_bytes(&texture, b"mesh"));
        assert!(!valid_dependency_bytes(&texture, b"wrong hash"));
        for invalid in [texture.replace("Images/Bin/BC", "Images/Bin"), texture.replace("BC/", "ASTC/"), texture.replace(".ktx", ".mesh"), texture.replace("initial/", "dawn/"), texture.replace("SkyRust_", "Other_")] {
            assert!(!valid_dependency(&invalid), "{invalid}");
        }
        for path in ["../Data/Meshes/Bin/SkyRust_x.mesh", "initial/Data/Meshes/Bin/existing.mesh", "initial/Data/Meshes/Bin/SkyRust_../file.mesh", "C:/Data/Meshes/Bin/SkyRust_x.mesh"] {
            assert!(!valid_dependency(path));
        }
        let root = std::env::temp_dir().join(format!("sky-patch-link-{}", std::process::id()));
        fs::create_dir_all(root.join("initial/Data/Meshes/Bin"))?;
        fs::create_dir_all(root.join("initial/Data/Images/Bin/BC"))?;
        let result = (|| -> Result<()> {
            let root = root.canonicalize()?;
            let outside = root.join("outside.mesh");
            fs::write(&outside, b"outside")?;
            // Windows may deny symlink creation unless developer mode is enabled.
            for rel in [&rel, &texture] {
                if std::os::windows::fs::symlink_file(&outside, root.join(rel)).is_ok() {
                    assert!(resource(&root, "initial/Data/Levels/CandleSpace", rel).is_err());
                }
            }
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn map_backups_coexist_with_legacy_backup_and_restore_independently() -> Result<()> {
        let root = std::env::temp_dir().join(format!("sky-patch-maps-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = (|| -> Result<()> {
            let root = root.canonicalize()?;
            let data = root.join("backups");
            let assets = root.join("assets");
            fs::create_dir(&data)?;
            let home = "initial/Data/Levels/CandleSpace";
            let aviary = "dawn/Data/Levels/MainStreet";
            let name = "Objects.level.bin";
            for (dir, backup, orig, edited) in [
                (aviary, data.join(LEGACY_BACKUP), b"aviary stock".as_slice(), b"aviary patched".as_slice()),
                (home, map_backup(&data, home), b"home stock".as_slice(), b"home patched".as_slice()),
            ] {
                assert!(!has_patch(&data, dir)?);
                fs::create_dir_all(assets.join(dir))?;
                fs::write(assets.join(dir).join(name), orig)?;
                let patch = super::super::Patch {
                    files: vec![(format!("{dir}/{name}"), Some(orig.to_vec()), Some(edited.to_vec()))],
                    manifest: serde_json::json!({"version":1,"level":dir,"files":[
                        {"path":format!("{dir}/{name}"),"originalSha256":sha(orig),"patchedSha256":sha(edited)}
                    ]}),
                };
                write_patch(&assets, &backup, dir, &patch)?;
                assert_eq!(active_backup(&data, &dir.to_ascii_lowercase())?, Some(backup));
            }
            assert_eq!(fs::read(assets.join(aviary).join(name))?, b"aviary patched");
            assert_eq!(fs::read(assets.join(home).join(name))?, b"home patched");
            let mut stock = stock_backups(&data, &assets);
            stock.sort();
            assert_eq!(stock, vec![(format!("{aviary}/{name}"), Some(b"aviary stock".to_vec())),
                                   (format!("{home}/{name}"), Some(b"home stock".to_vec()))]);
            let lower_stock: crate::StockFiles = stock.iter().map(|(path, bytes)| (path.to_ascii_lowercase(), bytes.clone())).collect();
            let listing: Vec<(String, u64)> = serde_json::from_slice(&crate::listing_with_stock(&assets, &lower_stock))?;
            for (path, bytes) in &stock {
                assert_eq!(listing.iter().find(|(name, _)| name.eq_ignore_ascii_case(path)).map(|(_, size)| *size), Some(bytes.as_ref().unwrap().len() as u64));
            }
            restore_backup(&assets, &active_backup(&data, home)?.unwrap())?;
            assert!(!has_patch(&data, home)?);
            assert!(has_patch(&data, aviary)?);
            assert_eq!(fs::read(assets.join(home).join(name))?, b"home stock");
            assert_eq!(fs::read(assets.join(aviary).join(name))?, b"aviary patched");
            restore_backup(&assets, &active_backup(&data, aviary)?.unwrap())?;
            assert_eq!(fs::read(assets.join(aviary).join(name))?, b"aviary stock");
            assert!(stock_backups(&data, &assets).is_empty());
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn updates_keep_first_original_and_clear_removed_edits() -> Result<()> {
        let root = std::env::temp_dir().join(format!("sky-patch-update-{}", std::process::id()));
        let dir = "initial/Data/Levels/CandleSpace";
        fs::create_dir_all(root.join(dir))?;
        let result = (|| -> Result<()> {
            let root = root.canonicalize()?;
            let backup = root.join(LEGACY_BACKUP);
            let make = |objects: &[u8], terrain: &[u8], resources: &[u8]| {
                let files = vec![(format!("{dir}/Objects.level.bin"), Some(b"stock objects".to_vec()), Some(objects.to_vec())),
                                 (format!("{dir}/BstBaked.meshes"), Some(b"stock terrain".to_vec()), Some(terrain.to_vec())),
                                 (format!("{dir}/Resources.lua"), Some(b"stock resources".to_vec()), Some(resources.to_vec()))];
                let manifest = serde_json::json!({"version":1,"level":dir,"files":files.iter().map(|(name, original, patched)|
                    serde_json::json!({"path":name,"originalSha256":original.as_deref().map(sha),"patchedSha256":patched.as_deref().map(sha)})).collect::<Vec<_>>()});
                super::super::Patch { files, manifest }
            };
            fs::write(root.join(dir).join("Objects.level.bin"), b"stock objects")?;
            fs::write(root.join(dir).join("BstBaked.meshes"), b"stock terrain")?;
            fs::write(root.join(dir).join("Resources.lua"), b"stock resources")?;
            let stages = std::cell::RefCell::new(Vec::new());
            let progress = |stage| {
                if stage == "正在写入并核验 Steam 地图文件…" {
                    assert!(backup.is_file());
                }
                stages.borrow_mut().push(stage);
            };
            write_patch_with_progress(&root, &backup, dir, &make(b"objects v1", b"terrain v1", b"resources v1"), &progress)?;
            write_patch_with_progress(&root, &backup, dir, &make(b"objects v2", b"terrain v2", b"resources v2"), &progress)?;
            assert_eq!(*stages.borrow(), [
                "正在校验备份和当前 Steam 文件…",
                "正在保存原版备份和补丁记录…",
                "正在写入并核验 Steam 地图文件…",
            ].repeat(2));
            write_patch(&root, &backup, dir, &make(b"objects v3", b"stock terrain", b"stock resources"))?;
            assert_eq!(fs::read(root.join(dir).join("Objects.level.bin"))?, b"objects v3");
            assert_eq!(fs::read(root.join(dir).join("BstBaked.meshes"))?, b"stock terrain");
            assert_eq!(fs::read(root.join(dir).join("Resources.lua"))?, b"stock resources");
            let exported = export_stock(&root, &root, dir)?;
            assert_eq!(exported, vec![
                (format!("{dir}/Objects.level.bin"), Some(b"stock objects".to_vec())),
                (format!("{dir}/BstBaked.meshes"), Some(b"stock terrain".to_vec())),
                (format!("{dir}/Resources.lua"), Some(b"stock resources".to_vec())),
            ]);
            let before = fs::read(&backup)?;
            fs::write(root.join(dir).join("Resources.lua"), b"external")?;
            assert!(export_stock(&root, &root, dir).is_err());
            assert!(write_patch(&root, &backup, dir, &make(b"objects v4", b"terrain v4", b"resources v4")).is_err());
            assert_eq!(fs::read(&backup)?, before);
            assert_eq!(fs::read(root.join(dir).join("Objects.level.bin"))?, b"objects v3");
            fs::write(root.join(dir).join("Resources.lua"), b"stock resources")?;
            // Simulate interruption between committing the archive and replacing files.
            let mut pending = make(b"objects v4", b"terrain v4", b"resources v4");
            pending.manifest["files"][0]["previousSha256"] = serde_json::json!(sha(b"objects v3"));
            pending.manifest["files"][1]["previousSha256"] = serde_json::json!(sha(b"stock terrain"));
            pending.manifest["files"][2]["previousSha256"] = serde_json::json!(sha(b"stock resources"));
            let stage = root.join("interrupted.zip");
            save(&pending, dir, &stage)?;
            fs::rename(stage, &backup)?;
            fs::write(root.join(dir).join("BstBaked.meshes"), b"terrain v4")?;
            fs::write(root.join(dir).join("Resources.lua"), b"resources v4")?;
            restore_backup(&root, &backup)?;
            assert_eq!(fs::read(root.join(dir).join("Resources.lua"))?, b"stock resources");
            assert_eq!(fs::read(root.join(dir).join("Objects.level.bin"))?, b"stock objects");
            assert_eq!(fs::read(root.join(dir).join("BstBaked.meshes"))?, b"stock terrain");
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn restore_checks_hashes_before_replacing_any_file() -> Result<()> {
        let root = std::env::temp_dir().join(format!("sky-patch-test-{}", std::process::id()));
        let dir = "initial/Data/Levels/CandleSpace";
        let level = root.join(dir);
        fs::create_dir_all(&level)?;
        let result = (|| {
            let root = root.canonicalize()?;
            let backup = root.join("test.zip");
            let patch = super::super::Patch {
                files: vec![(format!("{dir}/Objects.level.bin"), Some(b"original".to_vec()), Some(b"patched".to_vec())), (format!("{dir}/BstBaked.meshes"), Some(b"stock".to_vec()), Some(b"clay".to_vec()))],
                manifest: serde_json::json!({"version":1,"level":dir,"files":[
                    {"path":format!("{dir}/Objects.level.bin"),"originalSha256":sha(b"original"),"patchedSha256":sha(b"patched")},
                    {"path":format!("{dir}/BstBaked.meshes"),"originalSha256":sha(b"stock"),"patchedSha256":sha(b"clay")}
                ]}),
            };
            save(&patch, dir, &backup)?;
            fs::write(level.join("Objects.level.bin"), b"patched")?;
            fs::write(level.join("BstBaked.meshes"), b"external")?;
            let stages = std::cell::RefCell::new(Vec::new());
            let progress = |stage| stages.borrow_mut().push(stage);
            assert!(restore_backup_with_progress(&root, &backup, &progress).is_err());
            assert_eq!(*stages.borrow(), ["正在核对原版备份和 Steam 文件哈希…"]);
            assert_eq!(fs::read(level.join("Objects.level.bin"))?, b"patched");
            fs::write(level.join("BstBaked.meshes"), b"clay")?;
            stages.borrow_mut().clear();
            restore_backup_with_progress(&root, &backup, &progress)?;
            assert_eq!(*stages.borrow(), [
                "正在核对原版备份和 Steam 文件哈希…",
                "正在还原并核验 Steam 地图文件…",
                "正在清理已用备份…",
            ]);
            assert_eq!(fs::read(level.join("Objects.level.bin"))?, b"original");
            assert_eq!(fs::read(level.join("BstBaked.meshes"))?, b"stock");
            assert!(!backup.exists());
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
}
