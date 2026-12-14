//! Conservative unsigned APK/split-container resource repacking.
//! No installation, signing, Steam mesh conversion, or mutation of the source package.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, HashSet}, fs, io::{Cursor, Read, Seek, Write}, path::Path};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const MAX_ENTRY: u64 = 512 << 20;
const MAX_TOTAL: u64 = 4 << 30;
const MAX_ENTRIES: usize = 50_000;
// Verified source manifests; patches must also retain the selected source TGCL schema.
const LATEST_MANIFEST: &str = "03b2bbd3c6f9c08a370d20bee13ae90eff177899655ec8d7de9d3aec85168b47";
const LEGACY_MANIFEST: &str = "a8122af85c4080921f594cb9896c33716b6978888ecacbbd0f77a779a62f7f1a";
const SCHEMAS: &[&str] = &[
    "e72408850c7b425a8c15f2f3d996ed81dc8ead36f9e54537b6522a78e617ced4", // CandleSpace
    "128ce6ecc129ffc636f5ac0fc75418b4d500d56d8fc4e9bb14c3f1a0fad026fd", // Dawn
];

#[derive(Debug, Clone)]
pub struct LevelInfo {
    /// Native path, e.g. Data/Levels/CandleSpace (no assets/ prefix).
    pub path: String,
    /// None for a monolithic APK, otherwise the enclosing split filename.
    pub split: Option<String>,
    pub schema_sha256: String,
    pub baked_version: u32,
    pub supported: bool,
}

#[derive(Debug)]
pub struct ApkLayout {
    pub split_set: bool,
    pub verified_manifest: bool,
    pub apks: Vec<String>,
    pub levels: Vec<LevelInfo>,
}

/// A prevalidated native change; original_sha256 binds it to the user's source APK.
/// None permits only a new content-addressed dependency, never an original level file.
pub struct AssetPatch {
    pub path: String,
    pub original_sha256: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct ExportReport {
    pub split_set: bool,
    pub changed_resources: usize,
    pub unsigned_apks: Vec<String>,
    pub source_sha256: String,
}

fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(offset..offset + 4).context("截断的原生资源头")?.try_into()?))
}
fn safe_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('/') && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name.trim_end_matches('/').split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
fn signature(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let Some(file) = upper.strip_prefix("META-INF/") else { return false; };
    !file.contains('/') && (file == "MANIFEST.MF" || file.starts_with("SIG-")
        || [".SF", ".RSA", ".DSA", ".EC"].iter().any(|ext| file.ends_with(ext)))
}
fn inventory<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<()> {
    ensure!(zip.len() <= MAX_ENTRIES, "APK条目过多");
    let mut names = HashSet::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        ensure!(safe_name(entry.name()) && names.insert(entry.name().trim_end_matches('/').to_lowercase()), "不安全或重复的APK路径：{}", entry.name());
        ensure!(!entry.encrypted(), "不支持加密APK条目");
        ensure!(entry.unix_mode().is_none_or(|mode| mode & 0o170000 == 0 || mode & 0o170000 == 0o100000 || mode & 0o170000 == 0o040000), "拒绝APK链接或特殊文件");
        total = total.checked_add(entry.size()).context("APK大小溢出")?;
        ensure!(entry.size() <= MAX_ENTRY && total <= MAX_TOTAL, "APK超出导出大小限制");
    }
    Ok(())
}
fn read_entry<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Vec<u8>> {
    let mut entry = zip.by_name(name)?;
    ensure!(entry.size() <= MAX_ENTRY, "APK资源过大：{name}");
    let mut bytes = Vec::new();
    (&mut entry).take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_ENTRY, "APK资源超出声明大小：{name}");
    Ok(bytes)
}
fn schema(bytes: &[u8]) -> Result<String> {
    ensure!(bytes.get(..4) == Some(b"TGCL") && word(bytes, 4)? == 1, "不支持的TGCL版本");
    ensure!(word(bytes, 40)? as usize == bytes.len(), "TGCL文件长度不符");
    let (types, fields, strings, data) = (word(bytes, 24)? as usize, word(bytes, 28)? as usize, word(bytes, 32)? as usize, word(bytes, 36)? as usize);
    ensure!(types == 44 && types <= fields && fields <= strings && strings <= data && data <= bytes.len(), "未知TGCL表布局");
    ensure!(word(bytes, 8)? as usize <= (fields - types) / 12 && word(bytes, 12)? as usize <= (strings - fields) / 16
        && word(bytes, 16)? as usize <= (bytes.len() - data) / 5, "TGCL计数越界");
    sky_formats::tgcl::Tgcl::parse(bytes).map_err(|err| anyhow::anyhow!("TGCL解析失败：{err}"))?;
    Ok(sha(&bytes[44..data]))
}
fn apk_levels<R: Read + Seek>(zip: &mut ZipArchive<R>, split: Option<&str>) -> Result<Vec<LevelInfo>> {
    inventory(zip)?;
    ensure!(zip.index_for_name("AndroidManifest.xml").is_some(), "APK缺少AndroidManifest.xml");
    let manifest = sha(&read_entry(zip, "AndroidManifest.xml")?);
    let legacy = manifest == LEGACY_MANIFEST;
    let latest = split.is_none() && manifest == LATEST_MANIFEST;
    let names: Vec<_> = zip.file_names().filter(|name| name.starts_with("assets/Data/Levels/") && name.ends_with("/Objects.level.bin")).map(str::to_owned).collect();
    let mut levels = Vec::new();
    for name in names {
        let path = name.trim_start_matches("assets/").trim_end_matches("/Objects.level.bin");
        if path.split('/').count() != 3 { continue; }
        let objects = read_entry(zip, &name)?;
        let baked = read_entry(zip, &format!("assets/{path}/BstBaked.meshes"))?;
        let baked_version = word(&baked, 4)?;
        let schema_sha256 = schema(&objects).unwrap_or_default();
        let supported = baked.get(..4) == Some(b"LVL0") && !schema_sha256.is_empty()
            && ((legacy && baked_version == 54 && SCHEMAS.contains(&schema_sha256.as_str()))
                || (latest && [51, 60, 61].contains(&baked_version)));
        levels.push(LevelInfo { path: path.into(), split: split.map(str::to_owned), schema_sha256, baked_version, supported });
    }
    Ok(levels)
}
fn layout<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<ApkLayout> {
    inventory(zip)?;
    if zip.index_for_name("AndroidManifest.xml").is_some() {
        ensure!(!zip.file_names().any(|name| name.to_ascii_lowercase().ends_with(".apk")), "不支持混合APK容器");
        let verified_manifest = sha(&read_entry(zip, "AndroidManifest.xml")?) == LATEST_MANIFEST;
        return Ok(ApkLayout { split_set: false, verified_manifest, apks: vec![], levels: apk_levels(zip, None)? });
    }
    ensure!(zip.index_for_name("base.apk").is_some(), "不是受支持的APK或split容器（缺少base.apk）");
    ensure!(!zip.file_names().any(|name| ["toc.pb", "manifest.json", "info.json"].contains(&name)), "不支持带安装索引的APKS/XAPK；无法安全更新索引与签名信息");
    let apks: Vec<_> = zip.file_names().filter(|name| name.to_ascii_lowercase().ends_with(".apk")).map(str::to_owned).collect();
    ensure!(apks.len() >= 2 && apks.len() <= 150 && apks.iter().all(|name| !name.contains('/') && (name == "base.apk" || name.starts_with("split_"))), "未知split容器布局");
    let base = read_entry(zip, "base.apk")?;
    let mut base = ZipArchive::new(Cursor::new(base))?;
    let verified_manifest = sha(&read_entry(&mut base, "AndroidManifest.xml")?) == "162ae132fb8ed1aa17b8c6d5ce70ee38d1c60d94d8ebfa5fa07f447a0d7b8aad";
    let mut levels = Vec::new();
    for name in &apks {
        let bytes = read_entry(zip, name)?;
        levels.extend(apk_levels(&mut ZipArchive::new(Cursor::new(bytes))?, Some(name))?);
    }
    let mut seen = HashSet::new();
    ensure!(levels.iter().all(|level| seen.insert(level.path.to_lowercase())), "多个split包含相同地图，拒绝歧义导出");
    Ok(ApkLayout { split_set: true, verified_manifest, apks, levels })
}

pub fn inspect(source: &Path) -> Result<ApkLayout> {
    layout(&mut ZipArchive::new(fs::File::open(source)?)?)
}

/// Only content-addressed mesh/KTX dependencies and the selected native level files.
fn dependency(path: &str, level: &str, bytes: &[u8]) -> bool {
    let stem = path.strip_prefix("Data/Meshes/Bin/").and_then(|name| name.strip_suffix(".mesh"))
        .or_else(|| ["Data/Images/Bin/BC/", "Data/Images/Bin/ETC2/"].iter().find_map(|prefix| path.strip_prefix(prefix).and_then(|name| name.strip_suffix(".ktx"))));
    let level_hash = sha(format!("initial/{}", level.to_ascii_lowercase()).as_bytes());
    stem.is_some_and(|stem| stem == format!("SkyRust_{}_{}", &level_hash[..16], sha(bytes)))
}
fn generated_android_mesh(bytes: &[u8]) -> Result<()> {
    ensure!(word(bytes, 0)? == 32 && word(bytes, 68)? == 1, "需要单LOD Android v32 mesh");
    ensure!(bytes.get(72..78) == Some(&[0; 6]) && word(bytes, 78)? == 1, "不支持mesh皮肤或未知平台flags");
    let packed = word(bytes, 82)? as usize;
    let raw_len = word(bytes, 86)? as usize;
    ensure!(bytes.len() == 90 + packed && (0xB3..=MAX_ENTRY as usize).contains(&raw_len), "mesh payload长度不符");
    let raw = sky_formats::lz4::decompress_block(&bytes[90..], raw_len).map_err(|err| anyhow::anyhow!("mesh解压失败：{err}"))?;
    let vc = word(&raw, 0x74)? as usize;
    let ic = word(&raw, 0x78)? as usize;
    let idx32 = word(&raw, 0x7c)?;
    ensure!(vc > 0 && vc <= 4_000_000 && ic > 0 && ic <= 30_000_000 && ic % 3 == 0 && idx32 == u32::from(vc > 65535), "mesh顶点/索引计数无效");
    ensure!(raw.get(0x80..0x94) == Some(&[0; 20]) && raw.get(0x94..0x97) == Some(&[1, 0, 1]) && raw.get(0x97..0xB3) == Some(&[0; 28]), "mesh包含未知辅助流");
    ensure!(raw.len() == 0xB3 + vc * 36 + ic * (if idx32 == 1 { 4 } else { 2 }) + ic / 3 * 4, "mesh原生流长度不符");
    let mesh = sky_formats::Mesh::parse(bytes).map_err(|err| anyhow::anyhow!("mesh解析失败：{err}"))?;
    let lod = mesh.lod0();
    ensure!(!mesh.skinned && mesh.lods.len() == 1 && !lod.normals_stripped && lod.skin.is_empty()
        && lod.vertex_count as usize == vc && lod.indices.len() == ic && lod.indices.iter().all(|&index| (index as usize) < vc), "mesh流不完整");
    ensure!(lod.bounds_min.iter().chain(&lod.bounds_max).all(|v| v.is_finite())
        && (0..3).all(|axis| lod.bounds_min[axis] <= lod.bounds_max[axis]), "mesh包围盒无效");
    for vertex in lod.positions.chunks_exact(16) {
        for axis in 0..3 {
            let position = f32::from_le_bytes(vertex[axis * 4..axis * 4 + 4].try_into()?);
            ensure!(position.is_finite() && position >= lod.bounds_min[axis] && position <= lod.bounds_max[axis], "mesh顶点越过包围盒");
        }
    }
    ensure!(lod.normals.chunks_exact(4).all(|normal| normal[..3] != [0; 3])
        && lod.uvs.chunks_exact(2).all(|half| u16::from_le_bytes([half[0], half[1]]) & 0x7c00 != 0x7c00), "mesh法线或UV无效");
    let area_start = raw.len() - ic / 3 * 4;
    ensure!(raw[area_start..].chunks_exact(4).all(|chunk| { let area = f32::from_le_bytes(chunk.try_into().unwrap()); area.is_finite() && area >= 0.0 }), "mesh三角面积无效");
    Ok(())
}
fn generated_android_texture(bytes: &[u8]) -> Result<()> {
    ensure!(word(bytes, 36)? > 0 && word(bytes, 36)? <= 16384 && word(bytes, 40)? > 0 && word(bytes, 40)? <= 16384
        && word(bytes, 44)? == 0 && word(bytes, 48)? == 0 && word(bytes, 52)? == 1 && word(bytes, 56)? == 1,
        "不支持KTX维度、数组或多mip布局");
    let texture = sky_formats::ktx::Ktx::parse(bytes).map_err(|err| anyhow::anyhow!("KTX解析失败：{err}"))?;
    let h = &texture.header;
    ensure!(h.width > 0 && h.height > 0 && h.width <= 16384 && h.height <= 16384 && h.depth == 1 && h.array_elements == 0 && h.faces == 1 && h.mip_levels == 1 && texture.levels.len() == 1, "仅支持单层RGBA8 2D纹理");
    let mip = &texture.levels[0];
    let srgb = h.gl_internal_format == sky_formats::ktx::GL_SRGB8_ALPHA8;
    let canonical = sky_formats::ktx::write_rgba8(h.width, h.height, &bytes[mip.offset..mip.offset + mip.len], srgb).map_err(|err| anyhow::anyhow!("KTX尺寸无效：{err}"))?;
    ensure!(canonical == bytes, "KTX不符合已验证Android RGBA8布局");
    Ok(())
}
fn native_terrain_sections(bytes: &[u8]) -> Result<(usize, usize)> {
    ensure!(bytes.len() >= 136 && bytes.get(..4) == Some(b"LVL0") && word(bytes, 4)? == 61 && word(bytes, 8)? == 3
        && bytes.get(12..16) == Some(b"GEO0") && bytes.get(24..28) == Some(b"LOD0") && bytes.get(36..40) == Some(b"METR") && word(bytes, 16)? == 136,
        "未验证的Android地形section布局");
    let lod = word(bytes, 28)? as usize;
    let metr = word(bytes, 40)? as usize;
    ensure!(lod == 136 + word(bytes, 20)? as usize && metr == lod + word(bytes, 32)? as usize
        && bytes.len() == metr + word(bytes, 44)? as usize && lod >= 160 && metr <= bytes.len(), "Android地形section边界不符");
    let geo = &bytes[136..lod];
    let indices = word(geo, 0)? as usize;
    let vertices = word(geo, 4)? as usize;
    let patches = word(geo, 8)? as usize + word(geo, 12)? as usize;
    let areas = word(geo, 16)? as usize;
    let encoded = word(geo, 20)? as usize;
    let tail = 24 + encoded + indices + patches * 56 + areas * 8;
    ensure!(vertices > 0 && vertices <= 4_000_000 && indices <= 30_000_000 && indices % 3 == 0
        && encoded > 36 && vertices.div_ceil(64) * 36 <= encoded && vertices <= patches * 255 && tail <= geo.len(), "Android GEO0计数不符");
    let trailer = &geo[tail..];
    ensure!((trailer.len() < 8 && trailer.iter().all(|&v| v == 0))
        || (trailer.len() >= 8 && word(trailer, 0)? == 1 && word(trailer, 4)? as usize * 20 + 8 == trailer.len()), "未知Android GEO0尾表");
    let parsed = sky_formats::baked::Baked::parse(bytes).map_err(|err| anyhow::anyhow!("Android地形解析失败：{err}"))?.terrain;
    ensure!(parsed.chunks.len() == patches && parsed.vertex_count as usize == vertices && parsed.indices.len() == indices
        && parsed.chunks.last().map(|chunk| (chunk.vertex_start + chunk.vertex_count) as usize) == Some(vertices), "Android地形分区不完整");
    ensure!(parsed.vertices.chunks_exact(36).all(|vertex| vertex[..12].chunks_exact(4).all(|axis| f32::from_le_bytes(axis.try_into().unwrap()).is_finite())), "Android地形顶点非有限数值");
    Ok((lod, metr))
}
fn generated_android_terrain(original: &[u8], bytes: &[u8]) -> Result<()> {
    let (old_lod, _) = native_terrain_sections(original)?;
    let (new_lod, _) = native_terrain_sections(bytes)?;
    ensure!(original[old_lod..] == bytes[new_lod..], "Android地形LOD0/METR必须保持源字节");
    let mut header = bytes[..136].to_vec();
    for (start, end) in [(20,24), (28,32), (40,44), (112,136)] { header[start..end].copy_from_slice(&original[start..end]); }
    ensure!(header == original[..136], "Android地形头包含未验证改动");
    ensure!(bytes[112..136].chunks_exact(4).all(|axis| f32::from_le_bytes(axis.try_into().unwrap()).is_finite()), "Android地形包围盒无效");
    Ok(())
}
fn validate_patch<R: Read + Seek>(zip: &mut ZipArchive<R>, level: &LevelInfo, patch: &AssetPatch) -> Result<()> {
    ensure!(safe_name(&patch.path) && patch.bytes.len() as u64 <= MAX_ENTRY, "不安全或过大的APK补丁路径");
    let is_level = ["Objects.level.bin", "Resources.lua", "BstBaked.meshes"].iter().any(|name| patch.path == format!("{}/{name}", level.path));
    let is_dependency = dependency(&patch.path, &level.path, &patch.bytes);
    ensure!(is_level || is_dependency, "不允许修改该APK路径：{}", patch.path);
    let name = format!("assets/{}", patch.path);
    let original = if zip.index_for_name(&name).is_some() { Some(read_entry(zip, &name)?) } else { None };
    ensure!(original.as_deref().map(sha) == patch.original_sha256, "源APK资源哈希不匹配：{}", patch.path);
    ensure!(!is_level || original.is_some(), "不能新增原生地图文件");
    ensure!(!is_dependency || original.as_deref().is_none_or(|bytes| bytes == patch.bytes), "不能覆盖源APK中内容不同的依赖");
    if patch.path.ends_with("/Objects.level.bin") {
        ensure!(schema(&patch.bytes)? == level.schema_sha256, "拒绝修改原生TGCL schema或写入未知schema");
    } else if patch.path.ends_with("/BstBaked.meshes") {
        if original.as_deref() != Some(patch.bytes.as_slice()) {
            ensure!(sha(&read_entry(zip, "AndroidManifest.xml")?) == LATEST_MANIFEST, "该Android版本原生地形写入尚未验证");
            generated_android_terrain(original.as_deref().context("缺少源Android地形")?, &patch.bytes)?;
        }
    } else if patch.path.ends_with(".mesh") {
        let native_version = if sha(&read_entry(zip, "AndroidManifest.xml")?) == LATEST_MANIFEST { 32 } else { 28 };
        ensure!(word(&patch.bytes, 0)? == native_version, "APK需要原生Android v{native_version} mesh，拒绝其他平台数据");
        if native_version == 32 && generated_android_mesh(&patch.bytes).is_ok() { return Ok(()); }
        let known = zip.file_names().filter(|name| name.starts_with("assets/Data/Meshes/Bin/") && name.ends_with(".mesh")).map(str::to_owned).collect::<Vec<_>>();
        let mut verified = false;
        for name in known { if read_entry(zip, &name)? == patch.bytes { verified = true; break; } }
        ensure!(verified, "Android v{native_version} mesh既不符合已验证写入布局，也不是源APK原生资源");
    } else if patch.path.ends_with(".ktx") {
        ensure!(patch.bytes.starts_with(b"\xabKTX 11\xbb\r\n\x1a\n"), "不是KTX1原生纹理");
        let latest = sha(&read_entry(zip, "AndroidManifest.xml")?) == LATEST_MANIFEST;
        if latest && patch.path.starts_with("Data/Images/Bin/ETC2/") && generated_android_texture(&patch.bytes).is_ok() { return Ok(()); }
        let known = zip.file_names().filter(|name| name.starts_with("assets/Data/Images/") && name.ends_with(".ktx")).map(str::to_owned).collect::<Vec<_>>();
        let mut verified = false;
        for name in known { if read_entry(zip, &name)? == patch.bytes { verified = true; break; } }
        ensure!(verified, "APK纹理编码尚未验证；只能复用源APK中的原生KTX");
    } else if patch.path.ends_with("/Resources.lua") {
        ensure!(std::str::from_utf8(&patch.bytes).is_ok() && !patch.bytes.contains(&0), "无效的Resources.lua文本");
    }
    Ok(())
}

fn options<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> SimpleFileOptions {
    let mut options = SimpleFileOptions::default().compression_method(entry.compression()).unix_permissions(entry.unix_mode().unwrap_or(0o644));
    if let Some(time) = entry.last_modified() { options = options.last_modified_time(time); }
    options
}
fn repack<R: Read + Seek, W: Write + Seek>(zip: &mut ZipArchive<R>, output: W, changes: &BTreeMap<String, &[u8]>, strip_signatures: bool) -> Result<W> {
    inventory(zip)?;
    let mut writer = ZipWriter::new(output);
    writer.set_raw_comment(zip.comment().into());
    let mut remaining = changes.clone();
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let name = entry.name().to_owned();
        if strip_signatures && signature(&name) { continue; }
        if let Some(bytes) = remaining.remove(&name) {
            writer.start_file(name, options(&entry))?;
            writer.write_all(bytes)?;
        } else {
            writer.raw_copy_file(entry)?;
        }
    }
    for (name, bytes) in remaining {
        writer.start_file(name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644))?;
        writer.write_all(bytes)?;
    }
    Ok(writer.finish()?)
}
fn file_sha(file: &mut fs::File) -> Result<String> {
    use std::io::SeekFrom;
    file.seek(SeekFrom::Start(0))?;
    let mut digest = Sha256::new();
    let mut buf = [0; 128 * 1024];
    loop { let count = file.read(&mut buf)?; if count == 0 { break; } digest.update(&buf[..count]); }
    file.seek(SeekFrom::Start(0))?;
    Ok(format!("{:x}", digest.finalize()))
}

/// Output is deliberately unsigned and unaligned. Split sets require every inner APK
/// to be zipaligned/signed together with one key by the user before any installation.
pub fn export(source: &Path, output: &Path, level: &str, patches: &[AssetPatch]) -> Result<ExportReport> {
    ensure!(!patches.is_empty() && patches.len() <= 4096, "没有APK资源改动或补丁文件过多");
    ensure!(!output.exists(), "输出已存在；不会覆盖源APK或其他文件");
    let parent = output.parent().context("缺少输出目录")?.canonicalize()?;
    let filename = output.file_name().context("缺少输出文件名")?;
    let output = parent.join(filename);
    let source = source.canonicalize()?;
    ensure!(source != output, "不能覆盖源APK");
    let mut file = fs::File::open(&source)?;
    let source_sha256 = file_sha(&mut file)?;
    let mut zip = ZipArchive::new(file)?;
    let layout = layout(&mut zip)?;
    ensure!(layout.verified_manifest, "未验证的Android包版本或manifest；拒绝将其他版本冒充已支持的APK");
    let selected = layout.levels.iter().find(|item| item.path == level).context("源APK不包含选中的地图")?;
    ensure!(selected.supported, "未知或未验证的Android TGCL schema / 原生资源版本；拒绝导出");
    let mut paths = HashSet::new();
    ensure!(patches.iter().all(|patch| paths.insert(patch.path.to_lowercase())), "重复APK补丁路径");
    let resource_changes: BTreeMap<_, _> = patches.iter().map(|patch| (format!("assets/{}", patch.path), patch.bytes.as_slice())).collect();
    let mut inners = BTreeMap::new();
    if let Some(split) = &selected.split {
        for name in &layout.apks {
            let mut inner = ZipArchive::new(Cursor::new(read_entry(&mut zip, name)?))?;
            let empty = BTreeMap::new();
            let changes = if name == split { for patch in patches { validate_patch(&mut inner, selected, patch)?; } &resource_changes } else { &empty };
            inners.insert(name.clone(), repack(&mut inner, Cursor::new(Vec::new()), changes, true)?.into_inner());
        }
    } else {
        for patch in patches { validate_patch(&mut zip, selected, patch)?; }
    }
    let temp = parent.join(format!(".sky-unsigned-{}-{}.tmp", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
    let result = (|| -> Result<()> {
        let target = fs::OpenOptions::new().write(true).read(true).create_new(true).open(&temp)?;
        let target = if layout.split_set {
            let changes = inners.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())).collect();
            repack(&mut zip, target, &changes, false)?
        } else { repack(&mut zip, target, &resource_changes, true)? };
        target.sync_all()?;
        drop(target);
        // Re-read the held source before publishing, detecting edits during export.
        let mut source_file = zip.into_inner();
        ensure!(file_sha(&mut source_file)? == source_sha256, "源APK在导出期间发生变化");
        fs::hard_link(&temp, &output).context("发布新unsigned APK失败（目标已存在或文件系统不支持安全发布）")?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    result?;
    Ok(ExportReport { split_set: layout.split_set, changed_resources: patches.len(), unsigned_apks: if layout.split_set { layout.apks } else { vec![filename.to_string_lossy().into_owned()] }, source_sha256 })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn archive(entries: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.set_raw_comment(Box::from(&b"preserved comment"[..]));
        for (name, bytes) in entries {
            writer.start_file(*name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644))?;
            writer.write_all(bytes)?;
        }
        Ok(writer.finish()?.into_inner())
    }
    #[test]
    fn repack_preserves_ordinary_entries_and_strips_only_apk_signatures() -> Result<()> {
        let source = archive(&[("AndroidManifest.xml", b"binary manifest"), ("classes.dex", b"dex"), ("META-INF/MANIFEST.MF", b"stale hashes"), ("META-INF/CERT.SF", b"signature"), ("META-INF/CERT.RSA", b"signature"), ("META-INF/services/provider", b"service"), ("assets/Data/Levels/CandleSpace/Resources.lua", b"old")])?;
        let mut zip = ZipArchive::new(Cursor::new(source))?;
        let changes = BTreeMap::from([("assets/Data/Levels/CandleSpace/Resources.lua".to_owned(), &b"new"[..]), ("assets/Data/Meshes/Bin/new.mesh".to_owned(), &b"native"[..])]);
        let result = repack(&mut zip, Cursor::new(Vec::new()), &changes, true)?.into_inner();
        let mut output = ZipArchive::new(Cursor::new(result))?;
        assert_eq!(output.comment(), b"preserved comment");
        assert_eq!(read_entry(&mut output, "AndroidManifest.xml")?, b"binary manifest");
        assert_eq!(read_entry(&mut output, "classes.dex")?, b"dex");
        assert_eq!(read_entry(&mut output, "META-INF/services/provider")?, b"service");
        assert!(!output.file_names().any(signature));
        assert_eq!(read_entry(&mut output, "assets/Data/Levels/CandleSpace/Resources.lua")?, b"new");
        assert_eq!(read_entry(&mut output, "assets/Data/Meshes/Bin/new.mesh")?, b"native");
        Ok(())
    }
    #[test]
    fn split_repack_preserves_outer_and_inner_manifests() -> Result<()> {
        let base = archive(&[("AndroidManifest.xml", b"base manifest"), ("META-INF/CERT.SF", b"stale"), ("classes.dex", b"dex")])?;
        let split = archive(&[("AndroidManifest.xml", b"split manifest"), ("META-INF/CERT.RSA", b"stale"), ("assets/Data/Levels/CandleSpace/Resources.lua", b"old")])?;
        let outer = archive(&[("base.apk", &base), ("split_initial.apk", &split), ("readme.txt", b"ordinary outer file")])?;
        let mut outer = ZipArchive::new(Cursor::new(outer))?;
        let mut changed = BTreeMap::new();
        for name in ["base.apk", "split_initial.apk"] {
            let mut inner = ZipArchive::new(Cursor::new(read_entry(&mut outer, name)?))?;
            let edits = if name == "split_initial.apk" { BTreeMap::from([("assets/Data/Levels/CandleSpace/Resources.lua".into(), &b"new"[..])]) } else { BTreeMap::new() };
            changed.insert(name.to_owned(), repack(&mut inner, Cursor::new(Vec::new()), &edits, true)?.into_inner());
        }
        let changes = changed.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())).collect();
        let result = repack(&mut outer, Cursor::new(Vec::new()), &changes, false)?.into_inner();
        let mut result = ZipArchive::new(Cursor::new(result))?;
        assert_eq!(read_entry(&mut result, "readme.txt")?, b"ordinary outer file");
        for (name, manifest) in [("base.apk", &b"base manifest"[..]), ("split_initial.apk", &b"split manifest"[..])] {
            let mut inner = ZipArchive::new(Cursor::new(read_entry(&mut result, name)?))?;
            assert_eq!(read_entry(&mut inner, "AndroidManifest.xml")?, manifest);
            assert!(!inner.file_names().any(signature));
            if name == "split_initial.apk" { assert_eq!(read_entry(&mut inner, "assets/Data/Levels/CandleSpace/Resources.lua")?, b"new"); }
        }
        Ok(())
    }
    #[test]
    fn rejects_unsafe_archives_unknown_schema_and_native_mesh_versions() -> Result<()> {
        for name in ["../bad", "assets/../../bad", "C:/bad", "assets\\bad", "/bad"] {
            assert!(inventory(&mut ZipArchive::new(Cursor::new(archive(&[(name, b"x")])?))?).is_err());
        }
        let duplicate = archive(&[("ASSETS/x", b"a"), ("assets/X", b"b")])?;
        assert!(inventory(&mut ZipArchive::new(Cursor::new(duplicate))?).is_err());
        assert!(!signature("META-INF/LICENSE"));
        assert!(schema(b"TGCL\x20\0\0\0").is_err());
        let source = archive(&[("AndroidManifest.xml", b"unknown"), ("assets/Data/Levels/CandleSpace/Resources.lua", b"old")])?;
        let mut zip = ZipArchive::new(Cursor::new(source))?;
        let level = LevelInfo { path: "Data/Levels/CandleSpace".into(), split: None, schema_sha256: String::new(), baked_version: 54, supported: true };
        let wrong_hash = AssetPatch { path: format!("{}/Resources.lua", level.path), original_sha256: Some("bad".into()), bytes: b"new".to_vec() };
        assert!(validate_patch(&mut zip, &level, &wrong_hash).is_err());
        let bytes = 32u32.to_le_bytes().to_vec();
        let path = format!("Data/Meshes/Bin/SkyRust_{}_{}.mesh", &sha(b"initial/data/levels/candlespace")[..16], sha(&bytes));
        let steam = AssetPatch { path, original_sha256: None, bytes };
        assert!(validate_patch(&mut zip, &level, &steam).unwrap_err().to_string().contains("v28"));
        assert!(!dependency(&steam.path, "Data/Levels/Dawn", &steam.bytes));
        Ok(())
    }
    #[test]
    fn generated_android_resources_require_exact_native_streams() -> Result<()> {
        use sky_formats::mesh_write::{write_static_mesh, StaticMeshInput, StaticMeshTarget};
        let input = StaticMeshInput { name: "Triangle", positions: &[[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]], normals: &[[0.,0.,1.]; 3], uvs: &[[0.,0.],[1.,0.],[0.,1.]], indices: &[0,1,2] };
        let mesh = write_static_mesh(&input, StaticMeshTarget::AndroidV32)?;
        generated_android_mesh(&mesh)?;
        let mut invalid = mesh.clone(); invalid.push(0); assert!(generated_android_mesh(&invalid).is_err());
        let mut invalid = mesh.clone(); invalid[72] = 1; assert!(generated_android_mesh(&invalid).is_err());
        let mut invalid = mesh.clone(); invalid[86..90].copy_from_slice(&u32::MAX.to_le_bytes()); assert!(generated_android_mesh(&invalid).is_err());
        for srgb in [true, false] {
            let texture = sky_formats::ktx::write_rgba8(1, 1, &[255, 0, 0, 255], srgb)?;
            generated_android_texture(&texture)?;
            let path = format!("Data/Images/Bin/ETC2/SkyRust_{}_{}.ktx", &sha(b"initial/data/levels/candlespace")[..16], sha(&texture));
            assert!(dependency(&path, "Data/Levels/CandleSpace", &texture));
            assert!(!dependency(&path, "Data/Levels/Dawn", &texture));
            let mut invalid = texture; invalid.push(0); assert!(generated_android_texture(&invalid).is_err());
        }
        Ok(())
    }
    #[test]
    fn export_rejects_existing_output_without_modifying_source() -> Result<()> {
        let root = std::env::temp_dir().join(format!("sky-apk-no-overwrite-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = (|| -> Result<()> {
            let source = root.join("source.apk");
            let bytes = archive(&[("AndroidManifest.xml", b"unknown")])?;
            fs::write(&source, &bytes)?;
            let patch = AssetPatch { path: "Data/Levels/CandleSpace/Resources.lua".into(), original_sha256: None, bytes: b"changed".to_vec() };
            assert!(export(&source, &source, "Data/Levels/CandleSpace", &[patch]).is_err());
            assert_eq!(fs::read(&source)?, bytes);
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
    #[test]
    #[ignore = "requires SKY_TEST_LATEST_APK verified 0.35.2 source; writes only a temporary unsigned copy"]
    fn verified_latest_monolithic_export_preserves_native_resources() -> Result<()> {
        let source = std::env::var_os("SKY_TEST_LATEST_APK").context("set SKY_TEST_LATEST_APK")?;
        let source = Path::new(&source);
        let layout = inspect(source)?;
        assert!(!layout.split_set && layout.verified_manifest);
        assert_eq!(layout.levels.len(), 116);
        let level = layout.levels.iter().find(|level| level.path == "Data/Levels/CandleSpace").context("missing CandleSpace")?;
        assert!(level.supported);
        assert_eq!(level.baked_version, 61);
        assert_eq!(level.schema_sha256, "3e2d211338892af0ee8f007ec05ad6ed5fbfdea4bdf13669de3a517f6c0eec28");
        let mut zip = ZipArchive::new(fs::File::open(source)?)?;
        let original = read_entry(&mut zip, "assets/Data/Levels/CandleSpace/Resources.lua")?;
        let objects = read_entry(&mut zip, "assets/Data/Levels/CandleSpace/Objects.level.bin")?;
        let baked = read_entry(&mut zip, "assets/Data/Levels/CandleSpace/BstBaked.meshes")?;
        let manifest = read_entry(&mut zip, "AndroidManifest.xml")?;
        let mut updated = original.clone(); updated.extend_from_slice(b"\n-- Sky Rust Editor latest native unsigned export test\n");
        let generated_mesh = sky_formats::mesh_write::write_static_mesh(&sky_formats::mesh_write::StaticMeshInput {
            name: "ApkFixtureTriangle", positions: &[[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]], normals: &[[0.,0.,1.];3], uvs: &[[0.,0.],[1.,0.],[0.,1.]], indices: &[0,1,2],
        }, sky_formats::mesh_write::StaticMeshTarget::AndroidV32)?;
        let generated_texture = sky_formats::ktx::write_rgba8(1, 1, &[255, 0, 0, 255], true)?;
        let mesh_dependency = format!("Data/Meshes/Bin/SkyRust_{}_{}.mesh", &sha(b"initial/data/levels/candlespace")[..16], sha(&generated_mesh));
        let texture_dependency = format!("Data/Images/Bin/ETC2/SkyRust_{}_{}.ktx", &sha(b"initial/data/levels/candlespace")[..16], sha(&generated_texture));
        let patches = [
            AssetPatch { path: format!("{}/Resources.lua", level.path), original_sha256: Some(sha(&original)), bytes: updated.clone() },
            AssetPatch { path: format!("{}/Objects.level.bin", level.path), original_sha256: Some(sha(&objects)), bytes: objects.clone() },
            AssetPatch { path: mesh_dependency.clone(), original_sha256: None, bytes: generated_mesh.clone() },
            AssetPatch { path: texture_dependency.clone(), original_sha256: None, bytes: generated_texture.clone() },
        ];
        let mut wrong_schema = objects.clone(); wrong_schema[44] ^= 1;
        assert!(validate_patch(&mut zip, level, &AssetPatch { path: format!("{}/Objects.level.bin", level.path), original_sha256: Some(sha(&objects)), bytes: wrong_schema }).is_err());
        generated_android_terrain(&baked, &baked)?;
        let mut wrong_tail = baked.clone(); *wrong_tail.last_mut().context("empty Baked")? ^= 1;
        assert!(generated_android_terrain(&baked, &wrong_tail).is_err());
        let mut wrong_baked = baked.clone(); wrong_baked[4] = 54;
        assert!(validate_patch(&mut zip, level, &AssetPatch { path: format!("{}/BstBaked.meshes", level.path), original_sha256: Some(sha(&baked)), bytes: wrong_baked }).is_err());
        let native_mesh = zip.file_names().find(|name| name.starts_with("assets/Data/Meshes/Bin/") && name.ends_with(".mesh")).context("missing native mesh")?.to_owned();
        let mesh = read_entry(&mut zip, &native_mesh)?;
        assert_eq!(word(&mesh, 0)?, 32);
        let mesh_path = format!("Data/Meshes/Bin/SkyRust_{}_{}.mesh", &sha(b"initial/data/levels/candlespace")[..16], sha(&mesh));
        validate_patch(&mut zip, level, &AssetPatch { path: mesh_path, original_sha256: None, bytes: mesh })?;
        let output = std::env::temp_dir().join(format!("sky-apk-latest-unsigned-test-{}.apk", std::process::id()));
        let result = (|| -> Result<()> {
            let report = export(source, &output, &level.path, &patches)?;
            assert!(!report.split_set); assert_eq!(report.unsigned_apks.len(), 1);
            assert_eq!(report.source_sha256, "66712115a933bbad087f61135113d3517bc092860dcb633deb4285f294e1788e");
            let mut output = ZipArchive::new(fs::File::open(&output)?)?;
            assert!(!output.file_names().any(signature));
            assert_eq!(read_entry(&mut output, "AndroidManifest.xml")?, manifest);
            assert_eq!(read_entry(&mut output, "assets/Data/Levels/CandleSpace/Resources.lua")?, updated);
            assert_eq!(read_entry(&mut output, "assets/Data/Levels/CandleSpace/Objects.level.bin")?, objects);
            assert_eq!(read_entry(&mut output, "assets/Data/Levels/CandleSpace/BstBaked.meshes")?, baked);
            assert_eq!(read_entry(&mut output, &native_mesh)?, read_entry(&mut zip, &native_mesh)?);
            assert_eq!(read_entry(&mut output, &format!("assets/{mesh_dependency}"))?, generated_mesh);
            assert_eq!(read_entry(&mut output, &format!("assets/{texture_dependency}"))?, generated_texture);
            Ok(())
        })();
        if output.exists() { fs::remove_file(output)?; }
        result
    }
    #[test]
    #[ignore = "requires explicit SKY_TEST_APK native Android fixture; writes only a temporary unsigned copy"]
    fn verified_native_split_export_and_versions() -> Result<()> {
        let source = std::env::var_os("SKY_TEST_APK").context("set SKY_TEST_APK to the original package")?;
        let source = Path::new(&source);
        let layout = inspect(source)?;
        assert!(layout.split_set && layout.verified_manifest);
        let level = layout.levels.iter().find(|level| level.path == "Data/Levels/CandleSpace").context("missing CandleSpace")?;
        assert!(level.supported);
        assert_eq!(level.baked_version, 54);
        assert!(layout.levels.iter().filter(|level| level.path.ends_with("WorldEmpty")).all(|level| !level.supported));
        let mut outer = ZipArchive::new(fs::File::open(source)?)?;
        let split = read_entry(&mut outer, level.split.as_deref().unwrap())?;
        let mut inner = ZipArchive::new(Cursor::new(split))?;
        let original = read_entry(&mut inner, "assets/Data/Levels/CandleSpace/Resources.lua")?;
        let manifest = read_entry(&mut inner, "AndroidManifest.xml")?;
        let mut updated = original.clone(); updated.extend_from_slice(b"\n-- Sky Rust Editor unsigned resource export test\n");
        let patch = AssetPatch { path: "Data/Levels/CandleSpace/Resources.lua".into(), original_sha256: Some(sha(&original)), bytes: updated.clone() };
        let output = std::env::temp_dir().join(format!("sky-apk-unsigned-test-{}.apk", std::process::id()));
        let result = (|| -> Result<()> {
            let report = export(source, &output, &level.path, &[patch])?;
            assert!(report.split_set); assert_eq!(report.unsigned_apks.len(), 14);
            let mut result = ZipArchive::new(fs::File::open(&output)?)?;
            for name in report.unsigned_apks {
                let mut apk = ZipArchive::new(Cursor::new(read_entry(&mut result, &name)?))?;
                assert!(!apk.file_names().any(signature));
                if name == "split_initial.apk" {
                    assert_eq!(read_entry(&mut apk, "AndroidManifest.xml")?, manifest);
                    assert_eq!(read_entry(&mut apk, "assets/Data/Levels/CandleSpace/Resources.lua")?, updated);
                }
            }
            Ok(())
        })();
        if output.exists() { fs::remove_file(output)?; }
        result
    }
}

