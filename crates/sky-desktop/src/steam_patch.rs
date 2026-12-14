use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use sky_core::scene_edits::{OriginalTarget, PropKind, SceneEdits};
use std::{fs, io::{Cursor, Write}, path::Path};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

mod cloud;
mod objects;
mod native_resources;
mod material;
mod imported_export;
mod animations;
mod terrain;
pub mod install;

pub const MAX_SCENE: usize = 2 * 1024 * 1024;
const PATCH_FILES: [&str; 3] = ["Objects.level.bin", "Resources.lua", "BstBaked.meshes"];

pub type Progress<'a> = &'a dyn Fn(&'static str);

pub enum Outcome {
    Success(String),
    Info(String),
    /// Finished with a structured report the editor shows as a sheet.
    Report(String, serde_json::Value),
}

impl Outcome {
    fn into_message(self) -> String {
        match self { Self::Success(message) | Self::Info(message) | Self::Report(message, _) => message }
    }
}

fn valid_level(dir: &str) -> bool {
    let parts: Vec<_> = dir.split('/').collect();
    parts.len() == 4
        && parts[1].eq_ignore_ascii_case("data")
        && parts[2].eq_ignore_ascii_case("levels")
        && [parts[0], parts[3]].into_iter().all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        && !parts[0].eq_ignore_ascii_case("zlegacy")
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn validate_request(assets: &Path, listing: &[u8], dir: &str, scene: &str) -> Result<()> {
    ensure!(!assets.as_os_str().is_empty(), "未找到 Steam 资源目录");
    ensure!(valid_level(dir) && scene.len() <= MAX_SCENE, "无效的 Steam 地图或存档过大");
    let entries = serde_json::from_slice::<Vec<(String, u64)>>(listing)?;
    let index = sky_assets::AssetIndex::build(entries.into_iter().map(|(path, size)| {
        sky_assets::FileEntry { path, size }
    }).collect());
    let edits: SceneEdits = serde_json::from_str(scene).context("场景存档无效")?;
    ensure!(index.levels.iter().any(|entry| entry.dir == dir && !entry.is_legacy())
        && edits.matches(&index.fingerprint, &dir.to_ascii_lowercase()), "存档与本机地图或资源版本不匹配");
    Ok(())
}

struct Patch {
    files: Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)>,
    manifest: serde_json::Value,
}

#[cfg(test)]
fn build(assets: &Path, dir: &str, scene: &str) -> Result<Patch> {
    build_with_stock(assets, dir, scene, &[], &|_| {})
}

fn build_with_stock(assets: &Path, dir: &str, scene: &str, stock: &[(String, Option<Vec<u8>>)], progress: Progress<'_>) -> Result<Patch> {
    build_with_platform(assets, dir, scene, stock, progress, objects::ExportPlatform::Steam)
}

pub(crate) fn build_apk_resources(assets: &Path, dir: &str, scene: &str, confirm_skipped: impl FnOnce(&str) -> bool) -> Result<Option<Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)>>> {
    let patch = build_with_platform(assets, dir, scene, &[], &|_| {}, objects::ExportPlatform::Android)?;
    if patch.manifest["omitted"].as_array().is_some_and(|items| !items.is_empty()) && !confirm_skipped(&summary(&patch)) {
        return Ok(None);
    }
    Ok(Some(patch.files))
}

fn build_with_platform(assets: &Path, dir: &str, scene: &str, stock: &[(String, Option<Vec<u8>>)], progress: Progress<'_>, platform: objects::ExportPlatform) -> Result<Patch> {
    progress("正在读取地图编辑并校验资源路径…");
    ensure!(scene.len() <= MAX_SCENE && valid_level(dir), "无效的 Steam 地图或存档过大");
    let edits: SceneEdits = serde_json::from_str(scene).context("场景存档无效")?;
    ensure!(edits.level.eq_ignore_ascii_case(dir), "存档与当前地图不匹配");
    ensure!(!stock.is_empty() || !edits.nodes().is_empty() || !edits.terrain_stamps().is_empty() || !edits.clay_stamps().is_empty() || !edits.original_edits().is_empty() || !edits.animations().is_empty(), "当前地图没有可导出的编辑");
    ensure!(!assets.as_os_str().is_empty(), "未找到 Steam 资源目录");
    let assets = assets.canonicalize()?;
    let level = assets.join(dir).canonicalize().context("找不到本机原版地图")?;
    ensure!(level.starts_with(&assets) && level.is_dir(), "地图路径不在资源目录内");
    let read = |name: &str| -> Result<Vec<u8>> {
        let rel = format!("{dir}/{name}");
        if let Some((_, bytes)) = stock.iter().find(|(path, _)| path.eq_ignore_ascii_case(&rel)) { return bytes.clone().context("原版资源不存在"); }
        let path = level.join(name).canonicalize().with_context(|| format!("找不到 {name}"))?;
        ensure!(path.starts_with(&level) && path.is_file(), "无效的地图资源路径");
        Ok(fs::read(path)?)
    };
    let mut files: Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)> = Vec::new();
    let mut skipped = Vec::new();
    let mut count = 0;
    let cloud_count = edits.nodes().iter().filter(|node| node.kind == sky_core::scene_edits::PropKind::Cloud).count();
    let mut clouds = 0;
    let original_objects = edits.original_edits().iter().filter(|edit| matches!(edit.target, OriginalTarget::Instance(_))).count();
    let original_terrain = edits.original_edits().len() - original_objects;
    let terrain_copies = edits.nodes().iter().filter(|node| node.kind == PropKind::Ground && node.terrain_chunk.is_some()).count();
    if edits.nodes().iter().any(|node| node.kind != PropKind::Cloud && !(node.kind == PropKind::Ground && node.terrain_chunk.is_some())) || original_objects > 0 || !edits.animations().is_empty() {
        progress("正在生成摆件与动画补丁…");
        let original = read("Objects.level.bin")?;
        let resources = read("Resources.lua")?;
        let (patched, updated_resources, added, omitted, dependencies) = objects::bake_for_platform(&assets, &level, &original, &resources, &serde_json::from_str(scene)?, platform)
            .map_err(|err| anyhow::anyhow!("摆件导出失败：{err}"))?;
        for (rel, bytes) in dependencies {
            ensure!(install::valid_dependency_bytes(&rel, &bytes), "不支持的额外资源路径或内容哈希：{rel}");
            install::resource(&assets, dir, &rel)?;
            ensure!(!files.iter().any(|(path, _, _)| path.eq_ignore_ascii_case(&rel)), "重复的额外资源路径：{rel}");
            let original = if let Some((_, original)) = stock.iter().find(|(path, _)| path.eq_ignore_ascii_case(&rel)) {
                original.clone()
            } else {
                let target = install::resource(&assets, dir, &rel)?;
                let original = install::read_optional(&target)?;
                ensure!(original.as_ref().is_none_or(|current| *current == bytes), "额外资源已存在且内容不同：{rel}");
                original
            };
            files.push((rel, original, Some(bytes)));
        }
        count = added;
        skipped = omitted.into_iter().filter(|entry| !entry.ends_with("Cloud: no native placement binding")).collect();
        if let Some(updated) = updated_resources.filter(|updated| *updated != resources) {
            files.push((format!("{dir}/Resources.lua"), Some(resources), Some(updated)));
        }
        if patched != original { files.push((format!("{dir}/Objects.level.bin"), Some(original), Some(patched))); }
    }
    let stamps = edits.terrain_stamps().len();
    let clay = edits.clay_stamps().len();
    if stamps > 0 || clay > 0 || cloud_count > 0 || original_terrain > 0 || terrain_copies > 0 {
        progress("正在生成地形补丁…");
        let original = read("BstBaked.meshes")?;
        let mut terrain_edits = edits.clone();
        if platform == objects::ExportPlatform::Steam {
            for edit in edits.original_edits().iter().filter(|edit| edit.deleted && matches!(edit.target, OriginalTarget::TerrainChunk(_))) {
                let OriginalTarget::TerrainChunk(index) = edit.target else { unreachable!() };
                // The Steam collision cooker rejects a chunk whose triangles were all collapsed.
                terrain_edits.remove_original(edit.target);
                skipped.push(format!("原版地形块 #{index} 未删除：Steam 不接受零有效三角形的地形块"));
            }
        }
        let terrain_scene = serde_json::to_string(&terrain_edits)?;
        let mut patched = terrain::bake(&original, &terrain_scene).map_err(|err| anyhow::anyhow!("地形导出失败：{err}"))?;
        if cloud_count > 0 {
            progress("正在生成云层补丁…");
            match cloud::bake(&patched, &edits) {
                Ok(with_clouds) => { patched = with_clouds; clouds = cloud_count; }
                Err(err) => skipped.push(format!("跳过 {cloud_count} 个云节点：{err:#}")),
            }
        }
        if patched != original { files.push((format!("{dir}/BstBaked.meshes"), Some(original), Some(patched))); }
    }
    if files.is_empty() && (stock.is_empty() || !skipped.is_empty()) {
        bail!("没有生成可用的补丁。{}", skipped.join("\n"));
    }

    progress("正在生成补丁清单并计算文件哈希…");
    let manifest = json!({
        "version": 1,
        "level": dir,
        "objects": count,
        "originalObjects": original_objects,
        "originalTerrain": original_terrain,
        "terrainCopies": terrain_copies,
        "terrainStamps": stamps,
        "clayStamps": clay,
        "clouds": clouds,
        "animations": edits.animations().len(),
        "keyframeAnimations": edits.animations().iter().filter(|track| !track.keyframes.is_empty()).count(),
        "omitted": skipped,
        "files": files.iter().map(|(name, original, patched)| {
            json!({"path": name, "originalSha256": original.as_deref().map(sha), "patchedSha256": patched.as_deref().map(sha)})
        }).collect::<Vec<_>>()
    });
    Ok(Patch { files, manifest })
}

#[allow(dead_code)]
pub fn export(assets: &Path, dir: &str, scene: &str, dest: &Path) -> Result<String> {
    export_with_progress(assets, dir, scene, dest, &[], &|_| {}).map(Outcome::into_message)
}

pub fn export_with_progress(assets: &Path, dir: &str, scene: &str, dest: &Path, stock: &[(String, Option<Vec<u8>>)], progress: Progress<'_>) -> Result<Outcome> {
    progress("正在校验导出路径…");
    let parent = dest.parent().context("无效的导出路径")?.canonicalize()?;
    ensure!(!parent.starts_with(assets.canonicalize()?), "请将补丁保存到 Steam 资源目录之外");
    let patch = build_with_stock(assets, dir, scene, stock, progress)?;
    ensure!(!patch.files.is_empty(), "当前编辑没有生成可导出的文件");
    progress("正在打包并保存补丁 ZIP…");
    save(&patch, dir, dest)?;
    let text = format!("已导出 {}\n{} 详情见补丁内的 manifest.json。", dest.display(), summary(&patch));
    Ok(Outcome::Report(text, report(&patch, dir, Some(&dest.display().to_string()))))
}

/// Structured counterpart of `summary` for the editor's export sheet.
fn report(patch: &Patch, dir: &str, path: Option<&str>) -> serde_json::Value {
    let m = &patch.manifest;
    let count = |key: &str| m[key].as_u64().unwrap_or(0);
    let stats: Vec<_> = [
        ("objects", "对象", true), ("terrainStamps", "地形笔触", true), ("clayStamps", "粘土笔触", true),
        ("clouds", "云", false), ("originalObjects", "原版对象", false), ("originalTerrain", "原版地形", false),
        ("terrainCopies", "地形复制", false), ("animations", "动画轨道", false),
    ].into_iter().filter(|(key, _, always)| *always || count(key) > 0)
        .map(|(key, label, _)| serde_json::json!({ "key": key, "label": label, "value": count(key) })).collect();
    let omitted: Vec<_> = m["omitted"].as_array().map(|items| items.iter().filter_map(|i| i.as_str()).collect()).unwrap_or_default();
    serde_json::json!({ "map": dir.rsplit('/').next().unwrap_or(dir), "path": path, "stats": stats, "omitted": omitted })
}

fn summary(patch: &Patch) -> String {
    let m = &patch.manifest;
    let mut report = format!("地形笔触 {}，粘土笔触 {}，云节点 {}，对象 {}。", m["terrainStamps"], m["clayStamps"], m["clouds"], m["objects"]);
    if ["originalObjects", "originalTerrain", "terrainCopies"].iter().any(|key| m[*key].as_u64().unwrap_or(0) > 0) {
        report.push_str(&format!(" 原版对象编辑请求 {}，原版地形编辑 {}，地形复制 {}。", m["originalObjects"], m["originalTerrain"], m["terrainCopies"]));
    }
    if m["animations"].as_u64().unwrap_or(0) > 0 {
        report.push_str(&format!(" 动画轨道 {}（变换关键帧 {}）。", m["animations"], m["keyframeAnimations"]));
    }
    if let Some(skipped) = m["omitted"].as_array().filter(|items| !items.is_empty()) {
        report.push_str(&format!("\n跳过 {} 项。", skipped.len()));
        for item in skipped.iter().take(8).filter_map(|item| item.as_str()) { report.push_str(&format!("\n{item}")); }
    }
    report
}

fn save(patch: &Patch, _dir: &str, dest: &Path) -> Result<()> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("manifest.json", options)?;
    zip.write_all(&serde_json::to_vec_pretty(&patch.manifest)?)?;
    for (name, original, patched) in &patch.files {
        if let Some(patched) = patched {
            zip.start_file(format!("patch/{name}"), options)?;
            zip.write_all(patched)?;
        }
        if let Some(original) = original {
            zip.start_file(format!("backup/{name}"), options)?;
            zip.write_all(original)?;
        }
    }
    let bytes = zip.finish()?.into_inner();
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(dest)
        .context("无法创建补丁，请选择一个尚不存在的文件名")?;
    if let Err(err) = output.write_all(&bytes).and_then(|_| output.sync_all()) {
        drop(output);
        let _ = fs::remove_file(dest);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a local Steam installation and edited scene"]
    fn exports_local_steam_fixture() -> Result<()> {
        use std::io::Read;

        let assets = std::env::var("SKY_PATCH_TEST_ASSETS")?;
        let assets = Path::new(&assets);
        let dir = "initial/Data/Levels/CandleSpace";
        let mut fixture: SceneEdits = serde_json::from_str(&fs::read_to_string(std::env::var("SKY_PATCH_TEST_SCENE")?)?)?;
        let output = std::env::var("SKY_PATCH_TEST_OUTPUT")?;
        let output = Path::new(&output);
        let listing = crate::listing(assets);
        // Reuse placement coordinates from an older test snapshot against the installed assets.
        let entries: Vec<(String, u64)> = serde_json::from_slice(&listing)?;
        fixture.library = sky_assets::AssetIndex::build(entries.into_iter().map(|(path, size)| sky_assets::FileEntry { path, size }).collect()).fingerprint;
        let scene = serde_json::to_string(&fixture)?;
        validate_request(assets, &listing, dir, &scene)?;
        println!("{}", export(assets, dir, &scene, output)?);
        let mut zip = zip::ZipArchive::new(fs::File::open(output)?)?;
        let manifest: serde_json::Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
        let edits: SceneEdits = serde_json::from_str(&scene)?;
        assert_eq!(manifest["terrainStamps"], edits.terrain_stamps().len());
        assert_eq!(manifest["clayStamps"], edits.clay_stamps().len());
        if !edits.clay_stamps().is_empty() {
            assert_eq!(manifest["clouds"], 51);
            assert!(manifest["objects"].as_u64().unwrap_or_default() >= 78);
        }
        assert!(manifest["objects"].as_u64().unwrap_or_default() > 0);
        let files = manifest["files"].as_array().unwrap();
        for name in ["Objects.level.bin", "BstBaked.meshes"] {
            assert!(files.iter().any(|file| file["path"] == format!("{dir}/{name}")), "补丁缺少 {name}");
        }
        for file in files {
            let path = file["path"].as_str().unwrap();
            let mut backup = Vec::new();
            let mut patched = Vec::new();
            zip.by_name(&format!("patch/{path}"))?.read_to_end(&mut patched)?;
            if file["originalSha256"].is_null() {
                assert!(zip.by_name(&format!("backup/{path}")).is_err());
                assert!(!assets.join(path).exists());
            } else {
                zip.by_name(&format!("backup/{path}"))?.read_to_end(&mut backup)?;
                assert_eq!(backup, fs::read(assets.join(path))?);
                assert_eq!(file["originalSha256"], sha(&backup));
            }
            assert_eq!(file["patchedSha256"], sha(&patched));
        }
        assert!(export(assets, dir, &scene, output).is_err());
        let patch = build(assets, dir, &scene)?;
        let fixture = std::env::temp_dir().join(format!("sky-apply-fixture-{}", std::process::id()));
        fs::create_dir(&fixture)?;
        let result = (|| -> Result<()> {
            let root = fixture.canonicalize()?;
            let assets = root.join("assets");
            let level = assets.join(dir);
            fs::create_dir_all(&level)?;
            for (name, original, _) in &patch.files { fs::create_dir_all(assets.join(name).parent().unwrap())?; if let Some(original) = original { fs::write(assets.join(name), original)?; } }
            let backup = root.join("active.zip");
            install::write_patch(&assets, &backup, dir, &patch)?;
            assert!(backup.is_file());
            for (name, _, patched) in &patch.files { assert_eq!(fs::read(assets.join(name)).ok(), *patched); }
            install::restore_backup(&assets, &backup)?;
            assert!(!backup.exists());
            for (name, original, _) in &patch.files { assert_eq!(fs::read(assets.join(name)).ok(), *original); }
            Ok(())
        })();
        fs::remove_dir_all(&fixture)?;
        result?;
        println!("Applied all patch files and restored original bytes on an isolated copy.");
        Ok(())
    }

    #[test]
    fn steam_terrain_deletion_does_not_emit_degenerate_geometry() -> Result<()> {
        use sky_core::scene_edits::OriginalEdit;
        let temp = std::env::temp_dir().join(format!("sky-empty-terrain-{}", std::process::id()));
        let dir = "initial/Data/Levels/CandleSpace";
        fs::create_dir_all(temp.join(dir))?;
        let result = (|| -> Result<()> {
            fs::write(temp.join(dir).join("BstBaked.meshes"), b"untouched stock")?;
            let mut edits = SceneEdits::new("fixture".into(), dir.to_ascii_lowercase());
            edits.upsert_original(OriginalEdit {
                target: OriginalTarget::TerrainChunk(8), position: [0.; 3], rotation: [0.; 3],
                scale: [1.; 3], deleted: true,
            }).unwrap();
            let error = build(&temp, dir, &serde_json::to_string(&edits)?).err().context("deletion-only patch must be refused")?;
            assert!(error.to_string().contains("原版地形块 #8 未删除"), "{error}");
            Ok(())
        })();
        fs::remove_dir_all(&temp)?;
        result
    }

    #[test]
    fn rejects_non_steam_and_traversal_paths() {
        assert!(valid_level("initial/Data/Levels/CandleSpace"));
        for dir in ["zlegacy/Data/Levels/CandleSpace", "initial/Data/Levels/..", "../Data/Levels/Map", "C:/Data/Levels/Map", "initial/Data/Levels/A/B"] {
            assert!(!valid_level(dir), "{dir}");
        }
    }
}
