use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sky_core::{hash::Fnv64, path};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    /// Relative to the `assets` root, `/`-separated, original casing.
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShaderVariant {
    /// Variant key, e.g. `13f`.
    pub key: String,
    pub vs: Option<String>,
    pub fs: Option<String>,
    pub cs: Option<String>,
    pub reflection: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShaderEntry {
    /// Base name, e.g. `MeshSh`.
    pub name: String,
    pub variants: Vec<ShaderVariant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LevelEntry {
    /// Directory name, e.g. `Prairie_Village`.
    pub name: String,
    /// Region package, e.g. `prairie`.
    pub region: String,
    pub dir: String,
    pub objects: Option<String>,
    pub baked: Option<String>,
    pub resources: Option<String>,
    pub bytes: u64,
}

impl LevelEntry {
    pub fn is_legacy(&self) -> bool {
        self.region.eq_ignore_ascii_case("zlegacy")
    }
}

/// Everything the editor knows about an `assets` directory, built once and cached.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetIndex {
    pub file_count: usize,
    pub total_bytes: u64,
    /// Fingerprint of the file list (paths + sizes). Changes whenever the game updates.
    pub fingerprint: String,
    pub shaders: Vec<ShaderEntry>,
    #[serde(default)]
    pub legacy_shaders: Vec<ShaderEntry>,
    pub levels: Vec<LevelEntry>,
    /// Lower-cased file stem → path, for `.mesh`.
    pub meshes: BTreeMap<String, String>,
    /// Lower-cased file stem → path, for `.ktx`.
    pub textures: BTreeMap<String, String>,
    pub animpacks: BTreeMap<String, String>,
    pub volumes: BTreeMap<String, String>,
    pub manifest: Option<String>,
    /// Mesh stem with processing suffixes removed (`_CompOcc`, `_ZipPos`, …) → path.
    pub mesh_base: BTreeMap<String, String>,
    /// Official resource name → file stem, from `MeshDefs.lua` / `ImageDefs.lua`.
    pub mesh_alias: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_meshes: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_mesh_base: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_textures: BTreeMap<String, String>,
    pub image_alias: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_mesh_alias: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_image_alias: BTreeMap<String, String>,
    #[serde(default)]
    pub legacy_shader_group: BTreeMap<String, String>,
    #[serde(default)]
    pub scoped_meshes: BTreeMap<String, String>,
    #[serde(default)]
    pub scoped_textures: BTreeMap<String, String>,
    /// Shader name → render group, from `ShaderDefs.lua`.
    pub shader_group: BTreeMap<String, String>,
    /// Everything else, kept so diffs see all files.
    pub files: Vec<FileEntry>,
}

/// Processing suffixes the content pipeline appends to mesh file names.
pub const MESH_SUFFIXES: &[&str] = &["compocc", "stripnorm", "zippos", "zipuvs", "stripanim", "stripuv13", "compedges", "copyframedelay"];

/// `ap24bookset_03_compocc` → `ap24bookset_03`.
pub fn mesh_base_name(stem_lower: &str) -> String {
    let mut s = stem_lower;
    loop {
        let Some((head, tail)) = s.rsplit_once('_') else { break };
        if MESH_SUFFIXES.contains(&tail) {
            s = head;
        } else {
            break;
        }
    }
    s.to_string()
}

impl AssetIndex {
    /// Paths of the official resource registries, if present.
    pub fn defs_path(&self, file: &str) -> Option<String> {
        let want = format!("initial/data/resources/{}", file.to_ascii_lowercase());
        self.files.iter().find(|f| f.path.to_ascii_lowercase() == want).map(|f| f.path.clone())
    }

    /// Apply `MeshDefs.lua` / `ImageDefs.lua` / `ShaderDefs.lua` contents.
    pub fn apply_defs(&mut self, defs: &[sky_formats::luadefs::Def]) {
        self.apply_defs_for_level(defs, false);
    }

    pub fn apply_defs_for_level(&mut self, defs: &[sky_formats::luadefs::Def], legacy: bool) {
        let (mesh_alias, image_alias, shader_group) = if legacy {
            (&mut self.legacy_mesh_alias, &mut self.legacy_image_alias, &mut self.legacy_shader_group)
        } else {
            (&mut self.mesh_alias, &mut self.image_alias, &mut self.shader_group)
        };
        for d in defs {
            let name = d.name.to_ascii_lowercase();
            match d.kind.as_str() {
                "Mesh" => {
                    if let Some(stem) = d.source_stem() {
                        mesh_alias.insert(name, stem.to_ascii_lowercase());
                    }
                }
                "Image" => {
                    if let Some(stem) = d.source_stem() {
                        image_alias.insert(name, stem.to_ascii_lowercase());
                    }
                }
                "Shader" => {
                    if let Some(g) = d.get("group") {
                        shader_group.insert(d.name.clone(), g.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// Resolve a mesh resource name as the engine does.
    pub fn mesh_path(&self, name: &str) -> Option<&String> {
        let k = name.to_ascii_lowercase();
        let try_key = |k: &str| self.meshes.get(k).or_else(|| self.mesh_base.get(k));
        self.mesh_alias.get(&k).and_then(|a| try_key(a)).or_else(|| try_key(&k))
    }

    /// Prefer the originating archive for legacy resources, then try the installed Steam assets.
    pub fn mesh_path_for_level(&self, name: &str, legacy: bool) -> Option<&String> {
        let key = name.to_ascii_lowercase();
        if legacy {
            let find = |k: &str| self.legacy_meshes.get(k).or_else(|| self.legacy_mesh_base.get(k));
            if let Some(path) = self.legacy_mesh_alias.get(&key).and_then(|alias| find(alias))
                .or_else(|| self.mesh_alias.get(&key).and_then(|alias| find(alias)))
                .or_else(|| find(&key)) {
                return Some(path);
            }
        }
        self.mesh_path(name)
    }

    pub fn texture_path_for_level(&self, name: &str, legacy: bool) -> Option<&String> {
        let key = name.to_ascii_lowercase();
        if legacy {
            if let Some(path) = self.legacy_image_alias.get(&key).and_then(|alias| self.legacy_textures.get(alias))
                .or_else(|| self.image_alias.get(&key).and_then(|alias| self.legacy_textures.get(alias)))
                .or_else(|| self.legacy_textures.get(&key)) {
                return Some(path);
            }
        }
        self.texture_path(name)
    }

    /// Resolve duplicate names within their source bundle before shared initial resources.
    pub fn mesh_path_in_context(&self, name: &str, source_path: &str) -> Option<&String> {
        self.resource_in_context(name, source_path, true)
    }

    pub fn texture_path_in_context(&self, name: &str, source_path: &str) -> Option<&String> {
        self.resource_in_context(name, source_path, false)
    }

    fn resource_in_context(&self, name: &str, source_path: &str, mesh: bool) -> Option<&String> {
        let key = name.to_ascii_lowercase();
        let bundle = source_path.split('/').next().unwrap_or("initial").to_ascii_lowercase();
        if bundle == "zlegacy" {
            return if mesh { self.mesh_path_for_level(name, true) } else { self.texture_path_for_level(name, true) };
        }
        let aliases = if mesh { &self.mesh_alias } else { &self.image_alias };
        let scoped = if mesh { &self.scoped_meshes } else { &self.scoped_textures };
        let find = |bundle: &str| {
            aliases.get(&key).and_then(|alias| scoped.get(&format!("{bundle}/{alias}")))
                .or_else(|| scoped.get(&format!("{bundle}/{key}")))
        };
        find(&bundle).or_else(|| find("initial")).or_else(|| {
            if mesh { self.mesh_path(name) }
            else { self.texture_path(name) }
        })
    }

    /// Full directory paths select an exact entry. Bare names prefer the originating source.
    pub fn level(&self, name: &str, prefer_legacy: bool) -> Option<&LevelEntry> {
        if name.contains('/') {
            return self.levels.iter().find(|level| level.dir.eq_ignore_ascii_case(name));
        }
        self.levels.iter().filter(|level| level.name.eq_ignore_ascii_case(name)).min_by_key(|level| level.is_legacy() != prefer_legacy)
    }

    /// Resolve an image resource name as the engine does.
    pub fn texture_path(&self, name: &str) -> Option<&String> {
        let k = name.to_ascii_lowercase();
        self.image_alias.get(&k).and_then(|a| self.textures.get(a)).or_else(|| self.textures.get(&k))
    }

    pub fn build(mut files: Vec<FileEntry>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut idx = AssetIndex { file_count: files.len(), ..Default::default() };
        let mut fp = Fnv64::new();
        let mut shaders: BTreeMap<String, BTreeMap<String, ShaderVariant>> = BTreeMap::new();
        let mut legacy_shaders = BTreeMap::new();
        let mut levels: BTreeMap<String, LevelEntry> = BTreeMap::new();

        for f in &files {
            idx.total_bytes += f.size;
            fp.write_str(&f.path).write_u64(f.size);
            let p = f.path.as_str();
            let lower = p.to_ascii_lowercase();
            let name = path::file_name(p);
            let ext = path::extension(p).to_ascii_lowercase();

            if lower.contains("/shaders/bin/") {
                let shaders = if lower.starts_with("zlegacy/data/") { &mut legacy_shaders } else { &mut shaders };
                // <Base>-<variant>.<platform>.<stage>.spv / <Base>-<variant>.<platform>.ref
                let stem = path::stem_all(p);
                if let Some((base, variant)) = stem.rsplit_once('-') {
                    let v = shaders.entry(base.to_string()).or_default().entry(variant.to_string()).or_insert_with(|| ShaderVariant {
                        key: variant.to_string(),
                        ..Default::default()
                    });
                    let ln = name.to_ascii_lowercase();
                    if ln.ends_with(".vs.spv") {
                        v.vs = Some(p.to_string());
                    } else if ln.ends_with(".fs.spv") {
                        v.fs = Some(p.to_string());
                    } else if ln.ends_with(".cs.spv") {
                        v.cs = Some(p.to_string());
                    } else if ln.ends_with(".ref") {
                        v.reflection = Some(p.to_string());
                    }
                }
                idx.files.push(f.clone());
                continue;
            }

            if let Some(pos) = lower.find("/data/levels/") {
                let region = p.split('/').next().unwrap_or("").to_string();
                let rest = &p[pos + "/data/levels/".len()..];
                if let Some((level, file)) = rest.split_once('/') {
                    let dir = p[..pos + "/data/levels/".len() + level.len()].to_string();
                    let e = levels.entry(dir.to_ascii_lowercase()).or_insert_with(|| LevelEntry {
                        name: level.to_string(),
                        region,
                        dir: dir.clone(),
                        objects: None,
                        baked: None,
                        resources: None,
                        bytes: 0,
                    });
                    e.bytes += f.size;
                    match file.to_ascii_lowercase().as_str() {
                        "objects.level.bin" => e.objects = Some(p.to_string()),
                        "bstbaked.meshes" => e.baked = Some(p.to_string()),
                        "resources.lua" => e.resources = Some(p.to_string()),
                        _ => {}
                    }
                }
                idx.files.push(f.clone());
                continue;
            }

            let key = path::stem_all(p).to_ascii_lowercase();
            let bundle = lower.split('/').next().unwrap_or_default();
            if ext == "mesh" {
                let scoped_key = format!("{bundle}/{key}");
                if lower.contains("/meshes/bin/") || !idx.scoped_meshes.contains_key(&scoped_key) {
                    idx.scoped_meshes.insert(scoped_key, p.to_string());
                }
                let base = mesh_base_name(&key);
                if base != key {
                    idx.scoped_meshes.entry(format!("{bundle}/{base}")).or_insert_with(|| p.to_string());
                }
            } else if ext == "ktx" || (ext == "pvr" && bundle == "zlegacy") {
                let scoped_key = format!("{bundle}/{key}");
                if ext == "ktx" || !idx.scoped_textures.contains_key(&scoped_key) {
                    idx.scoped_textures.insert(scoped_key, p.to_string());
                }
            }
            if lower.starts_with("zlegacy/data/") {
                if ext == "mesh" {
                    let base = mesh_base_name(&key);
                    if base != key {
                        idx.legacy_mesh_base.entry(base).or_insert_with(|| p.to_string());
                    }
                    // Bin is the canonical asset when there is also an authoring copy.
                    if lower.contains("/meshes/bin/") || !idx.legacy_meshes.contains_key(&key) {
                        idx.legacy_meshes.insert(key, p.to_string());
                    }
                } else if ext == "ktx" {
                    idx.legacy_textures.insert(key, p.to_string());
                } else if ext == "pvr" {
                    // Android uses .etc.pvr; stem_all strips both extensions.
                    idx.legacy_textures.entry(key).or_insert_with(|| p.to_string());
                }
                idx.files.push(f.clone());
                continue;
            }
            match ext.as_str() {
                "mesh" => {
                    let base = mesh_base_name(&key);
                    if base != key {
                        idx.mesh_base.entry(base).or_insert_with(|| p.to_string());
                    }
                    idx.meshes.insert(key, p.to_string());
                }
                "ktx" => {
                    idx.textures.insert(key, p.to_string());
                }
                "animpack" => {
                    idx.animpacks.insert(key, p.to_string());
                }
                "vol" => {
                    idx.volumes.insert(key, p.to_string());
                }
                "manifest" if lower.ends_with("manifests/win/resource.manifest") => idx.manifest = Some(p.to_string()),
                _ => {}
            }
            idx.files.push(f.clone());
        }

        idx.shaders = shaders
            .into_iter()
            .map(|(name, vars)| ShaderEntry { name, variants: vars.into_values().collect() })
            .collect();
        idx.legacy_shaders = legacy_shaders.into_iter().map(|(name, vars)| ShaderEntry { name, variants: vars.into_values().collect() }).collect();
        // Only directories that actually contain a level are levels.
        idx.levels = levels.into_values().filter(|l| l.objects.is_some()).collect();
        idx.levels.sort_by(|a, b| (a.region.as_str(), a.name.as_str()).cmp(&(b.region.as_str(), b.name.as_str())));
        idx.files.sort_by(|a, b| a.path.cmp(&b.path));
        idx.fingerprint = fp.hex();
        idx
    }

    /// Every resource registry worth reading (`*Defs.lua`, content packages).
    pub fn defs_files(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|f| {
                let l = f.path.to_ascii_lowercase();
                (l.starts_with("initial/data/resources/") || l.starts_with("zlegacy/data/resources/")) && l.ends_with(".lua") && (l.ends_with("defs.lua") || l.contains("/contentpackages/"))
            })
            .map(|f| f.path.clone())
            .collect()
    }

    pub fn shader(&self, name: &str) -> Option<&ShaderEntry> {
        self.shaders.iter().find(|s| s.name == name)
    }

    pub fn shader_for_level(&self, name: &str, variant: &str, legacy: bool) -> Option<&ShaderVariant> {
        fn find<'a>(shaders: &'a [ShaderEntry], name: &str, variant: &str) -> Option<&'a ShaderVariant> {
            shaders.iter().find(|s| s.name == name)?.variants.iter()
                .find(|v| v.key == variant && v.vs.is_some() && v.fs.is_some())
        }
        if legacy {
            if let Some(found) = find(&self.legacy_shaders, name, variant) { return Some(found); }
        }
        find(&self.shaders, name, variant)
    }

    pub fn shader_groups_for_level(&self, legacy: bool) -> BTreeMap<String, String> {
        let mut groups = self.shader_group.clone();
        if legacy { groups.extend(self.legacy_shader_group.clone()); }
        groups
    }

    pub fn shader_stage_count(&self) -> (usize, usize, usize) {
        let mut c = (0, 0, 0);
        for s in &self.shaders {
            for v in &s.variants {
                c.0 += v.vs.is_some() as usize;
                c.1 += v.fs.is_some() as usize;
                c.2 += v.cs.is_some() as usize;
            }
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::{AssetIndex, FileEntry};

    #[test]
    fn context_resources_keep_duplicate_bundle_identity() {
        let mut index = AssetIndex::build([
            "dawn/Data/Meshes/Bin/Prop.mesh", "initial/Data/Meshes/Bin/Prop.mesh",
            "prairie/Data/Meshes/Bin/Prop.mesh", "initial/Data/Images/Bin/Shared.ktx",
            "dawn/Data/Images/Bin/Color.ktx", "prairie/Data/Images/Bin/Color.ktx",
            "zlegacy/Data/Images/Bin/Color.etc.pvr",
        ].into_iter().map(|path| FileEntry { path: path.into(), size: 1 }).collect());
        index.image_alias.insert("alias".into(), "color".into());
        assert_eq!(index.mesh_path_in_context("Prop", "dawn/Data/Levels/Dawn" ).unwrap(), "dawn/Data/Meshes/Bin/Prop.mesh");
        assert_eq!(index.mesh_path_in_context("Prop", "rain/Data/Levels/Rain" ).unwrap(), "initial/Data/Meshes/Bin/Prop.mesh");
        assert_eq!(index.texture_path_in_context("alias", "dawn/Data/Levels/Dawn").unwrap(), "dawn/Data/Images/Bin/Color.ktx");
        assert_eq!(index.texture_path_in_context("Color", "prairie/Data/Levels/Village").unwrap(), "prairie/Data/Images/Bin/Color.ktx");
        assert_eq!(index.texture_path_in_context("Shared", "dawn/Data/Levels/Dawn").unwrap(), "initial/Data/Images/Bin/Shared.ktx");
        assert_eq!(index.texture_path_in_context("Color", "zlegacy/Data/Levels/Home").unwrap(), "zlegacy/Data/Images/Bin/Color.etc.pvr");
    }

    #[test]
    fn explicit_resource_alias_wins_over_a_different_physical_stem() {
        let mut index = AssetIndex::build([
            "initial/Data/Meshes/Bin/Camera_CompOcc.mesh",
            "initial/Data/Meshes/Bin/AP19Camera_CompOcc.mesh",
            "zlegacy/Data/Meshes/Bin/Camera.mesh",
            "zlegacy/Data/Meshes/Bin/AP19Camera.mesh",
            "initial/Data/Images/Bin/Color.ktx", "initial/Data/Images/Bin/Other.ktx",
            "zlegacy/Data/Images/Bin/Color.pvr", "zlegacy/Data/Images/Bin/Other.pvr",
        ].into_iter().map(|path| FileEntry { path: path.into(), size: 1 }).collect());
        index.mesh_alias.insert("ap19camera".into(), "camera".into());
        index.mesh_alias.insert("ap19ultimatecamera".into(), "ap19camera".into());
        index.image_alias.insert("color".into(), "other".into());
        assert_eq!(index.mesh_path("AP19Camera").unwrap(), "initial/Data/Meshes/Bin/Camera_CompOcc.mesh");
        assert_eq!(index.mesh_path_in_context("AP19Camera", "initial/Data/Resources/OutfitDefs.lua"), index.mesh_path("AP19Camera"));
        assert_eq!(index.mesh_path("AP19UltimateCamera").unwrap(), "initial/Data/Meshes/Bin/AP19Camera_CompOcc.mesh");
        assert_eq!(index.mesh_path_for_level("AP19Camera", true).unwrap(), "zlegacy/Data/Meshes/Bin/Camera.mesh");
        assert_eq!(index.texture_path("Color").unwrap(), "initial/Data/Images/Bin/Other.ktx");
        assert_eq!(index.texture_path_in_context("Color", "initial/Data/Resources/OutfitDefs.lua"), index.texture_path("Color"));
        assert_eq!(index.texture_path_for_level("Color", true).unwrap(), "zlegacy/Data/Images/Bin/Other.pvr");
    }

    #[test]
    fn mobile_pvr_resolves_only_with_legacy_scope() {
        let mut index = AssetIndex::build([
            "initial/Data/Images/Bin/MyImage.ktx",
            "initial/Data/Images/Bin/Shared.ktx",
            "zlegacy/Data/Images/Bin/MyImage.etc.pvr",
            "zlegacy/Data/Images/Bin/OldOnly.pvr",
        ].into_iter().map(|path| FileEntry { path: path.to_string(), size: 1 }).collect());
        index.image_alias.insert("alias".into(), "myimage".into());
        assert_eq!(index.texture_path_for_level("MyImage", true).unwrap(), "zlegacy/Data/Images/Bin/MyImage.etc.pvr");
        assert_eq!(index.texture_path_for_level("MyImage", false).unwrap(), "initial/Data/Images/Bin/MyImage.ktx");
        assert_eq!(index.texture_path_for_level("alias", true), index.texture_path_for_level("MyImage", true));
        assert_eq!(index.texture_path_for_level("shared", true).unwrap(), "initial/Data/Images/Bin/Shared.ktx");
        assert!(index.texture_path_for_level("oldonly", false).is_none());
        assert!(index.texture_path_for_level("oldonly", true).is_some());
    }

    #[test]
    fn apk_registries_and_shader_pairs_are_source_local() {
        let mut index = AssetIndex::build([
            "initial/Data/Images/Bin/SteamAtlas.ktx",
            "initial/Data/Shaders/Bin/Mesh-13f.win.vs.spv",
            "initial/Data/Shaders/Bin/Mesh-13f.win.fs.spv",
            "zlegacy/Data/Resources/ImageDefs.lua",
            "zlegacy/Data/Images/Bin/LandColTex.ktx",
            "zlegacy/Data/Shaders/Bin/Mesh-13f.android.vs.spv",
            "zlegacy/Data/Shaders/Bin/Mesh-13f.android.fs.spv",
            "zlegacy/Data/Shaders/Bin/Mesh-13f.android.ref",
        ].into_iter().map(|path| FileEntry { path: path.into(), size: 1 }).collect());
        let parse = sky_formats::luadefs::parse;
        index.apply_defs(&parse(r#"resourcedef "Image" "BasicGeoAtlas1" { source = "SteamAtlas.png" }"#));
        index.apply_defs_for_level(&parse(r#"resourcedef "Image" "BasicGeoAtlas1" { source = "LandColTex.png" }"#), true);
        assert_eq!(index.defs_files(), ["zlegacy/Data/Resources/ImageDefs.lua"]);
        assert_eq!(index.texture_path_for_level("BasicGeoAtlas1", true).unwrap(), "zlegacy/Data/Images/Bin/LandColTex.ktx");
        assert_eq!(index.texture_path_for_level("BasicGeoAtlas1", false).unwrap(), "initial/Data/Images/Bin/SteamAtlas.ktx");
        assert_eq!(index.shader_for_level("Mesh", "13f", true).unwrap().reflection.as_deref(), Some("zlegacy/Data/Shaders/Bin/Mesh-13f.android.ref"));
        assert_eq!(index.shader_for_level("Mesh", "13f", false).unwrap().fs.as_deref(), Some("initial/Data/Shaders/Bin/Mesh-13f.win.fs.spv"));
    }

    #[test]
    fn duplicate_level_and_mesh_names_keep_source_identity() {
        let index = AssetIndex::build([
            "initial/Data/Levels/Home/Objects.level.bin",
            "zlegacy/Data/Levels/Home/Objects.level.bin",
            "initial/Data/Meshes/Bin/Prop.mesh",
            "zlegacy/Data/Meshes/Prop.mesh",
            "zlegacy/Data/Meshes/Bin/Prop.mesh",
            "initial/Data/Meshes/Bin/Shared.mesh",
        ].into_iter().map(|path| FileEntry { path: path.to_string(), size: 1 }).collect());
        assert_eq!(index.levels.len(), 2);
        let legacy = index.level("home", true).unwrap();
        assert!(legacy.is_legacy());
        assert!(!index.level("home", false).unwrap().is_legacy());
        assert!(index.level(&legacy.dir, false).unwrap().is_legacy());
        assert_eq!(index.mesh_path_for_level("prop", true).unwrap(), "zlegacy/Data/Meshes/Bin/Prop.mesh");
        assert_eq!(index.mesh_path_for_level("prop", false).unwrap(), "initial/Data/Meshes/Bin/Prop.mesh");
        assert_eq!(index.mesh_path_for_level("shared", true).unwrap(), "initial/Data/Meshes/Bin/Shared.mesh");
    }
}
