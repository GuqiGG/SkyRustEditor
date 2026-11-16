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

/// Everything the editor knows about an `assets` directory, built once and cached.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetIndex {
    pub file_count: usize,
    pub total_bytes: u64,
    /// Fingerprint of the file list (paths + sizes). Changes whenever the game updates.
    pub fingerprint: String,
    pub shaders: Vec<ShaderEntry>,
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
    pub image_alias: BTreeMap<String, String>,
    /// Shader name → render group, from `ShaderDefs.lua`.
    pub shader_group: BTreeMap<String, String>,
    /// Everything else, kept so diffs see all files.
    pub files: Vec<FileEntry>,
}

/// Processing suffixes the content pipeline appends to mesh file names.
pub const MESH_SUFFIXES: &[&str] = &["compocc", "stripnorm", "zippos", "zipuvs", "stripanim", "stripuv13"];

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
        for d in defs {
            let name = d.name.to_ascii_lowercase();
            match d.kind.as_str() {
                "Mesh" => {
                    if let Some(stem) = d.source_stem() {
                        self.mesh_alias.insert(name, stem.to_ascii_lowercase());
                    }
                }
                "Image" => {
                    if let Some(stem) = d.source_stem() {
                        self.image_alias.insert(name, stem.to_ascii_lowercase());
                    }
                }
                "Shader" => {
                    if let Some(g) = d.get("group") {
                        self.shader_group.insert(d.name.clone(), g.to_string());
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
        try_key(&k).or_else(|| self.mesh_alias.get(&k).and_then(|a| try_key(a)))
    }

    /// Resolve an image resource name as the engine does.
    pub fn texture_path(&self, name: &str) -> Option<&String> {
        let k = name.to_ascii_lowercase();
        self.textures.get(&k).or_else(|| self.image_alias.get(&k).and_then(|a| self.textures.get(a)))
    }

    pub fn build(mut files: Vec<FileEntry>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut idx = AssetIndex { file_count: files.len(), ..Default::default() };
        let mut fp = Fnv64::new();
        let mut shaders: BTreeMap<String, BTreeMap<String, ShaderVariant>> = BTreeMap::new();
        let mut levels: BTreeMap<String, LevelEntry> = BTreeMap::new();

        for f in &files {
            idx.total_bytes += f.size;
            fp.write_str(&f.path).write_u64(f.size);
            let p = f.path.as_str();
            let lower = p.to_ascii_lowercase();
            let name = path::file_name(p);
            let ext = path::extension(p).to_ascii_lowercase();

            if lower.contains("/shaders/bin/") {
                // <Base>-<variant>.win.<stage>.spv / <Base>-<variant>.win.ref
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
        // Only directories that actually contain a level are levels.
        idx.levels = levels.into_values().filter(|l| l.objects.is_some()).collect();
        idx.levels.sort_by(|a, b| (a.region.as_str(), a.name.as_str()).cmp(&(b.region.as_str(), b.name.as_str())));
        // Keep shader files in `files` too (diffs need them) but after classification.
        for f in &files {
            if f.path.to_ascii_lowercase().contains("/shaders/bin/") {
                idx.files.push(f.clone());
            }
        }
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
                l.starts_with("initial/data/resources/") && l.ends_with(".lua") && (l.ends_with("defs.lua") || l.contains("/contentpackages/"))
            })
            .map(|f| f.path.clone())
            .collect()
    }

    pub fn shader(&self, name: &str) -> Option<&ShaderEntry> {
        self.shaders.iter().find(|s| s.name == name)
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
