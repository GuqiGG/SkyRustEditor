//! Browse and draw meshes from the current user-supplied asset index.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use glam::{Mat4, Vec3};
use sky_assets::AssetIndex;
use sky_core::{path, scene_edits::PropNode};
use sky_render::{camera::Camera, gl, payload::LevelPayload};
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

use crate::edit_material::{self, GpuMaterial, MaterialBinding, MaterialUniforms};
use crate::pool::Pool;
use crate::protocol::{RequestBody, ResponseBody};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetCategory {
    Furniture,
    Props,
    Shrines,
    Portals,
    Vegetation,
    Scene,
    Other,
}

impl AssetCategory {
    pub const ALL: [Self; 7] = [
        Self::Furniture, Self::Props, Self::Shrines, Self::Portals, Self::Vegetation, Self::Scene, Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Furniture => "Furniture",
            Self::Props => "Props",
            Self::Shrines => "Shrines",
            Self::Portals => "Portals",
            Self::Vegetation => "Vegetation",
            Self::Scene => "Scene",
            Self::Other => "Other",
        }
    }

    fn infer(name: &str) -> Self {
        let has = |patterns: &[&str]| patterns.iter().any(|pattern| name.contains(pattern));
        if has(&["shrine", "altar", "meditat"]) {
            Self::Shrines
        } else if has(&["portal", "gateway", "warpgate"]) {
            Self::Portals
        } else if has(&["furniture", "chair", "bench", "stool", "table", "sofa", "shelf", "bedframe", "bookcase", "wardrobe"]) {
            Self::Furniture
        } else if has(&["building", "architecture", "terrain", "cliff", "mountain", "bridge", "stair", "pillar", "archway", "wall", "roof", "house", "platform", "ruin", "rock"]) {
            Self::Scene
        } else if has(&["vegetation", "foliage", "tree", "grass", "flower", "bush", "fern", "plant", "mushroom", "sapling", "vine", "lilypad", "cactus"]) {
            Self::Vegetation
        } else if has(&["prop", "candle", "lantern", "vase", "crate", "barrel", "basket", "pottery", "book", "rug", "banner", "statue", "pillow", "tent", "bottle"]) {
            Self::Props
        } else {
            Self::Other
        }
    }
}

#[derive(Debug)]
pub struct AssetEntry {
    /// Stable, case-insensitive source-relative mesh path. Unlike a bare stem,
    /// this distinguishes same-named meshes in different folders or archives.
    pub key: String,
    pub path: String,
    pub category: AssetCategory,
    pub binding: Option<MaterialBinding>,
    search_names: String,
}

pub fn display_name(key: &str) -> String {
    let file = path::file_name(key);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let name = stem.split('_').filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    if name.is_empty() { file.to_owned() } else { name }
}

#[derive(Default)]
pub struct AssetCatalog {
    entries: BTreeMap<String, AssetEntry>,
    names: HashMap<String, String>,
}

impl AssetCatalog {
    pub fn from_index(index: &AssetIndex) -> Self {
        let mut catalog = Self::default();
        let paths = index.files.iter().map(|f| &f.path)
            .chain(index.meshes.values()).chain(index.legacy_meshes.values());
        for mesh_path in paths.filter(|p| path::extension(p).eq_ignore_ascii_case("mesh")) {
            let key = path::key(mesh_path);
            catalog.entries.entry(key.clone()).or_insert_with(|| AssetEntry {
                category: AssetCategory::infer(path::file_name(&key)),
                binding: None,
                search_names: key.clone(),
                path: mesh_path.clone(),
                key,
            });
        }
        // Resource aliases and processing-suffix-free keys are searchable too.
        for name in index.meshes.keys().chain(index.mesh_base.keys())
            .chain(index.legacy_meshes.keys()).chain(index.legacy_mesh_base.keys())
            .chain(index.mesh_alias.keys())
        {
            if catalog.names.contains_key(name) {
                continue;
            }
            if let Some(mesh_path) = index.mesh_path(name)
                .or_else(|| index.mesh_path_for_level(name, true))
                .or_else(|| index.mesh_alias.get(name).and_then(|stem| index.mesh_path_for_level(stem, true)))
            {
                let key = path::key(mesh_path);
                if let Some(entry) = catalog.entries.get_mut(&key) {
                    entry.search_names.push(' ');
                    entry.search_names.push_str(name);
                    if entry.category == AssetCategory::Other {
                        entry.category = AssetCategory::infer(name);
                    }
                    catalog.names.insert(name.clone(), key);
                }
            }
        }
        catalog
    }

    /// Keep content-addressed imported models in the placement catalog without treating their names as file paths.
    pub fn sync_imported(&mut self, edits: &sky_core::scene_edits::SceneEdits) -> bool {
        let mut changed = false;
        self.entries.retain(|key, _| {
            let keep = !key.starts_with("imported/") || edits.imported_model(key).is_some();
            changed |= !keep;
            keep
        });
        for model in edits.imported_models() {
            let key = model.asset_key();
            let search_names = format!("{} {key}", model.name).to_ascii_lowercase();
            let entry = AssetEntry {
                key: key.clone(),
                path: model.name.clone(),
                category: AssetCategory::Props,
                binding: None,
                search_names,
            };
            if self.entries.get(&key).is_none_or(|old| old.path != entry.path || old.search_names != entry.search_names) {
                self.entries.insert(key, entry);
                changed = true;
            }
        }
        changed
    }

    pub fn bind_placeables(&mut self, bindings: Vec<(String, MaterialBinding)>) {
        for (path, binding) in bindings {
            if let Some(entry) = self.entries.get_mut(&path) {
                // A catalog tile represents a mesh, so use its first authored variant.
                entry.binding.get_or_insert(binding);
            }
        }
    }

    pub fn bind_scanned_materials(&mut self, bindings: Vec<(String, MaterialBinding)>) -> bool {
        let mut changed = false;
        for (path, binding) in bindings {
            if let Some(entry) = self.entries.get_mut(&path) {
                if entry.binding.as_ref().is_none_or(|old| old.should_replace(&binding)) {
                    entry.binding = Some(binding);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Use map instances when the resource library has no default for this mesh.
    pub fn bind_level(&mut self, index: &AssetIndex, level: &LevelPayload, legacy: bool) -> bool {
        // Source keys are scoped to the active payload; never retain another map's binding.
        let mut changed = self.entries.keys().any(|key| key.starts_with("source-instance:"));
        self.entries.retain(|key, _| !key.starts_with("source-instance:"));
        let source_path = index.levels.iter().filter(|entry| {
            entry.name.eq_ignore_ascii_case(&level.name) && entry.region.eq_ignore_ascii_case(&level.region)
        }).collect::<Vec<_>>();
        let source_path = (source_path.len() == 1).then(|| source_path[0].objects.as_deref()).flatten();
        for (instance_index, inst) in level.instances.iter().enumerate() {
            let mesh = source_path.and_then(|source| index.mesh_path_in_context(&inst.resource, source))
                .or_else(|| index.mesh_path_for_level(&inst.resource, legacy));
            let Some(mesh) = mesh else { continue };
            let Some(entry) = self.entries.get_mut(&path::key(mesh)) else { continue };
            if entry.binding.is_none() {
                entry.binding = source_path.map_or_else(
                    || edit_material::binding_from_instance(index, inst, &level.materials, legacy),
                    |source| edit_material::binding_from_instance_in_context(index, inst, &level.materials, legacy, source),
                );
                changed |= entry.binding.is_some();
            }
            let Some(binding) = source_path.map_or_else(
                || edit_material::binding_from_instance(index, inst, &level.materials, legacy),
                |source| edit_material::binding_from_instance_in_context(index, inst, &level.materials, legacy, source),
            ) else { continue };
            let key = source_key(instance_index as u32, &inst.name, &inst.resource, &path::key(mesh));
            self.entries.insert(key.clone(), AssetEntry {
                key, path: mesh.clone(), category: AssetCategory::Other,
                binding: Some(binding), search_names: String::new(),
            });
            changed = true;
        }
        changed
    }

    pub fn get(&self, key: &str) -> Option<&AssetEntry> {
        if let Some(entry) = self.entries.get(key) {
            return Some(entry);
        }
        let key = path::key(key);
        self.entries.get(&key).or_else(|| self.names.get(&key).and_then(|k| self.entries.get(k)))
    }

    pub fn search(&self, query: &str, category: Option<AssetCategory>) -> impl Iterator<Item = &AssetEntry> {
        let query = query.replace('\\', "/").to_ascii_lowercase();
        let words: Vec<_> = query.split_whitespace().map(str::to_owned).collect();
        self.entries.values().filter(move |entry| {
            !entry.key.starts_with("source-instance:") && category.is_none_or(|category| entry.category == category)
                && words.iter().all(|word| entry.search_names.contains(word.as_str()))
        })
    }
}

pub(crate) fn source_key(index: u32, name: &str, resource: &str, mesh: &str) -> String {
    format!("source-instance:{index}:{}:{name}:{}:{resource}:{mesh}", name.len(), resource.len())
}

#[derive(Debug, Clone)]
pub struct AssetInstance {
    pub key: String,
    pub transform: Mat4,
    pub material_override: Option<sky_core::scene_edits::MaterialOverride>,
}

impl AssetInstance {
    pub fn from_node(node: &PropNode) -> Option<Self> {
        let key = node.asset_key.as_deref().filter(|key| !key.is_empty())?;
        Some(Self {
            key: key.to_owned(),
            transform: crate::clipboard::transform(node),
            material_override: node.material_override,
        })
    }
}

// Packed mesh RGB can contain debug magenta. Material colors come from bindings.
const VS: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_pos;
layout(location=3) in vec2 a_uv;
layout(location=4) in vec2 a_uv2;
layout(location=2) in vec3 a_normal;
layout(location=8) in mat4 i_model;
uniform mat4 u_viewProj;
out vec4 v_uv;
out vec3 v_normal;
void main() {
    v_uv = vec4(a_uv, a_uv2);
    v_normal = transpose(inverse(mat3(i_model))) * a_normal;
    gl_Position = u_viewProj * i_model * vec4(a_pos, 1.0);
}
"#;

const FS: &str = r#"
in vec4 v_uv;
in vec3 v_normal;
uniform bool u_assetGhost;
uniform bool u_materialOverride;
uniform float u_roughness;
uniform vec3 u_emissive;
out vec4 o_color;
void main() {
    vec3 n = v_normal * inversesqrt(max(dot(v_normal, v_normal), 1e-8));
    float light = 0.6 + 0.4 * abs(dot(n, normalize(vec3(0.35, 0.85, 0.4))));
    vec3 color = asset_base(v_uv) * light;
    if (u_materialOverride) {
        float highlight = pow(max(dot(n, normalize(vec3(0.35, 0.85, 0.4))), 0.0), mix(128.0, 2.0, u_roughness));
        color += vec3(highlight * (1.0 - u_roughness) * 0.35);
    }
    color += u_emissive;
    o_color = u_assetGhost
        ? vec4(vec3(0.08, 0.55, 1.0) * light, 0.35)
        : vec4(color, 0.0);
}
"#;

struct DrawProgram {
    gl: GL,
    program: WebGlProgram,
    vp: Option<WebGlUniformLocation>,
    ghost: Option<WebGlUniformLocation>,
    material_override: Option<WebGlUniformLocation>,
    roughness: Option<WebGlUniformLocation>,
    emissive: Option<WebGlUniformLocation>,
    instances: WebGlBuffer,
    material: MaterialUniforms,
    caps: gl::Caps,
}

impl DrawProgram {
    fn new(gl: &GL) -> Result<Self, String> {
        let fs = format!("#version 300 es\nprecision highp float;\n{}{FS}", edit_material::SHADER);
        let program = gl::program(gl, VS, &fs)?;
        let Some(instances) = gl.create_buffer() else {
            gl.delete_program(Some(&program));
            return Err("cannot allocate asset instance buffer".into());
        };
        let vp = gl::uniform(gl, &program, "u_viewProj");
        let material = MaterialUniforms::new(gl, &program);
        let caps = gl::detect_caps(gl);
        let ghost = gl::uniform(gl, &program, "u_assetGhost");
        let material_override = gl::uniform(gl, &program, "u_materialOverride");
        let roughness = gl::uniform(gl, &program, "u_roughness");
        let emissive = gl::uniform(gl, &program, "u_emissive");
        Ok(Self { gl: gl.clone(), program, vp, ghost, material_override, roughness, emissive, instances, material, caps })
    }
}

impl Drop for DrawProgram {
    fn drop(&mut self) {
        self.material.free(&self.gl);
        self.gl.delete_buffer(Some(&self.instances));
        self.gl.delete_program(Some(&self.program));
    }
}

struct GpuMesh {
    gl: GL,
    vao: WebGlVertexArrayObject,
    buffers: [WebGlBuffer; 3],
    uv: Option<WebGlBuffer>,
    material: GpuMaterial,
    count: i32,
    bounds: (Vec3, Vec3),
}

impl GpuMesh {
    fn upload(gl: &GL, asset: &edit_material::EditMesh, program: &DrawProgram) -> Result<Self, String> {
        let mesh = &asset.mesh;
        let count = i32::try_from(mesh.indices.len()).map_err(|_| "too many mesh indices")?;
        let vertices = mesh.vertex_count as usize;
        if count == 0 || count % 3 != 0
            || vertices.checked_mul(16) != Some(mesh.positions.len())
            || vertices.checked_mul(4) != Some(mesh.normals.len())
            || mesh.indices.iter().any(|&i| i >= mesh.vertex_count)
        {
            return Err("mesh has no valid indexed triangles".into());
        }
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        let pos = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.positions);
        gl::attr(gl, 0, 3, GL::FLOAT, false, 16, 0);
        let normals = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.normals);
        gl::attr(gl, 2, 3, GL::BYTE, true, 4, 0);
        let uv = (vertices.checked_mul(16) == Some(mesh.uvs.len())).then(|| {
            let uv = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.uvs);
            gl::attr(gl, 3, 2, GL::HALF_FLOAT, false, 16, 0);
            gl::attr(gl, 4, 2, GL::HALF_FLOAT, false, 16, 12);
            uv
        });
        let indices = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &mesh.indices);
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&program.instances));
        gl::attr_mat4_instanced(gl, 8, 64, 0);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        let material = GpuMaterial::upload(gl, &program.caps, asset.binding.as_ref(), &asset.textures, uv.is_some());
        let bounds = (Vec3::from_array(mesh.bounds_min), Vec3::from_array(mesh.bounds_max));
        Ok(Self { gl: gl.clone(), vao, buffers: [pos, normals, indices], uv, material, count, bounds })
    }
}

impl Drop for GpuMesh {
    fn drop(&mut self) {
        self.material.free(&self.gl);
        self.gl.delete_vertex_array(Some(&self.vao));
        self.gl.delete_buffer(self.uv.as_ref());
        for buffer in &self.buffers {
            self.gl.delete_buffer(Some(buffer));
        }
    }
}

enum CachedMesh {
    Loading,
    Ready(GpuMesh),
    Failed,
}

type MeshReply = (String, ResponseBody);

#[derive(Default)]
pub struct EditAssets {
    program: Option<Result<DrawProgram, String>>,
    meshes: HashMap<String, CachedMesh>,
    pending: usize,
    replies: Rc<RefCell<Vec<MeshReply>>>,
}

impl EditAssets {
    pub(crate) fn mesh_bounds(&self, key: &str) -> Option<(Vec3, Vec3)> {
        let CachedMesh::Ready(mesh) = self.meshes.get(key)? else { return None };
        Some(mesh.bounds)
    }

    /// Drop source-local GPU data and detach old worker replies.
    pub fn reset(&mut self) {
        self.meshes.clear();
        self.pending = 0;
        self.replies = Rc::default();
    }

    /// Draw during the opaque-ready callback, using the callback's camera.
    /// Returns the number of draw calls and triangles added to the frame.
    pub fn draw(&mut self, gl: &GL, cam: &Camera, pool: &Rc<Pool>, catalog: &AssetCatalog, instances: &[AssetInstance]) -> (u32, u64) {
        self.draw_instances(gl, cam, pool, catalog, instances, false)
    }

    pub fn draw_ghost(&mut self, gl: &GL, cam: &Camera, pool: &Rc<Pool>, catalog: &AssetCatalog, instance: &AssetInstance) -> (u32, u64) {
        self.draw_instances(gl, cam, pool, catalog, std::slice::from_ref(instance), true)
    }

    fn draw_instances(&mut self, gl: &GL, cam: &Camera, pool: &Rc<Pool>, catalog: &AssetCatalog, instances: &[AssetInstance], ghost: bool) -> (u32, u64) {
        if (instances.is_empty() && self.pending == 0) || gl.is_context_lost() {
            return (0, 0);
        }
        let Ok(program) = self.program.get_or_insert_with(|| {
            DrawProgram::new(gl).inspect_err(|e| web_sys::console::warn_1(&format!("Placed assets: {e}").into()))
        }) else {
            return (0, 0);
        };

        for (key, reply) in self.replies.borrow_mut().drain(..) {
            self.pending -= 1;
            let result = match reply {
                ResponseBody::EditMesh(asset) if asset.mesh.key == key => GpuMesh::upload(gl, &asset, program),
                ResponseBody::Failed(e) => Err(e.message),
                _ => Err("unexpected mesh worker response".into()),
            };
            let mesh = match result {
                Ok(mesh) => CachedMesh::Ready(mesh),
                Err(e) => {
                    web_sys::console::warn_1(&format!("Placed asset {key}: {e}").into());
                    CachedMesh::Failed
                }
            };
            self.meshes.insert(key, mesh);
        }

        let mut batches: BTreeMap<(&str, Option<[u32; 5]>), Vec<[f32; 16]>> = BTreeMap::new();
        for instance in instances.iter().filter(|i| i.transform.is_finite()) {
            let Some(asset) = catalog.get(&instance.key) else { continue };
            match self.meshes.get(&asset.key) {
                Some(CachedMesh::Ready(_)) => batches.entry((&asset.key, instance.material_override.map(|m| {
                    let e = m.emissive.unwrap_or([0.0; 3]);
                    [m.roughness.map_or(u32::MAX, f32::to_bits), e[0].to_bits(), e[1].to_bits(), e[2].to_bits(), m.emissive_strength.to_bits()]
                }))).or_default().push(instance.transform.to_cols_array()),
                None if self.pending < pool.len() * 2 => {
                    self.pending += 1;
                    let key = asset.key.clone();
                    let path = asset.path.clone();
                    let binding = asset.binding.clone();
                    self.meshes.insert(key.clone(), CachedMesh::Loading);
                    let replies = Rc::downgrade(&self.replies);
                    let pool = pool.clone();
                    spawn_local(async move {
                        // Post once so changing sources cannot cause a stale retry.
                        if replies.strong_count() == 0 {
                            return;
                        }
                        let response = pool.request(RequestBody::LoadEditMesh { key: key.clone(), path, binding }).await;
                        if let Some(replies) = replies.upgrade() {
                            replies.borrow_mut().push((key, response));
                        }
                    });
                }
                _ => {}
            }
        }
        if batches.is_empty() {
            return (0, 0);
        }

        let vp = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * cam.view_proj_reverse_gl();
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(!ghost);
        if ghost {
            gl.enable(GL::BLEND);
            gl.blend_equation(GL::FUNC_ADD);
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        } else {
            gl.disable(GL::BLEND);
        }
        gl.disable(GL::CULL_FACE);
        gl.color_mask(true, true, true, false);
        sky_render::gl::use_program(&gl, Some(&program.program));
        gl.uniform1i(program.ghost.as_ref(), i32::from(ghost));
        gl.uniform_matrix4fv_with_f32_array(program.vp.as_ref(), false, &vp.to_cols_array());
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&program.instances));
        let mut stats = (0, 0);
        for ((key, material_override), transforms) in batches {
            let Some(CachedMesh::Ready(mesh)) = self.meshes.get(key) else { continue };
            program.material.bind(gl, &mesh.material);
            let values = material_override.unwrap_or([u32::MAX, 0, 0, 0, 0]);
            gl.uniform1i(program.material_override.as_ref(), i32::from(values[0] != u32::MAX));
            gl.uniform1f(program.roughness.as_ref(), if values[0] == u32::MAX { 1.0 } else { f32::from_bits(values[0]) });
            let strength = f32::from_bits(values[4]);
            gl.uniform3fv_with_f32_array(program.emissive.as_ref(), &[f32::from_bits(values[1]) * strength, f32::from_bits(values[2]) * strength, f32::from_bits(values[3]) * strength]);
            gl.bind_vertex_array(Some(&mesh.vao));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(&transforms), GL::STREAM_DRAW);
            gl.draw_elements_instanced_with_i32(GL::TRIANGLES, mesh.count, GL::UNSIGNED_INT, 0, transforms.len() as i32);
            stats.0 += 1;
            stats.1 += (mesh.count as u64 / 3) * transforms.len() as u64;
        }
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        if ghost {
            gl.disable(GL::BLEND);
            gl.depth_mask(true);
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_assets::FileEntry;

    #[test]
    fn keeps_duplicate_stems_and_searches_aliases_and_unclassified_meshes() {
        let files = ["Initial/Meshes/Seat_01.mesh", "Custom/Seat_01.mesh", "Custom/shape.mesh", "Custom/readme.txt"];
        let mut index = AssetIndex::build(files.into_iter().map(|p| FileEntry { path: p.into(), size: 1 }).collect());
        index.mesh_alias.insert("woodenchair".into(), "seat_01".into());
        let catalog = AssetCatalog::from_index(&index);
        assert_eq!(catalog.search("", None).count(), 3);
        assert_eq!(catalog.search("seat_01", None).count(), 2);
        assert_eq!(catalog.search("CUSTOM Shape", Some(AssetCategory::Other)).count(), 1);
        let entry = catalog.search("WOODENCHAIR", Some(AssetCategory::Furniture)).next().unwrap();
        assert_eq!(entry.path, "Initial/Meshes/Seat_01.mesh");
        assert_eq!(catalog.get("INITIAL\\Meshes/Seat_01.mesh").unwrap().key, entry.key);
        assert_eq!(catalog.get("woodenchair").unwrap().key, entry.key);
        assert!(catalog.get("Custom/readme.txt").is_none());
    }

    #[test]
    fn imported_models_sync_as_searchable_content_addressed_assets() {
        use sky_core::{imported_model::{ImportedModel, ImportedPrimitive}, scene_edits::SceneEdits};

        let mut edits = SceneEdits::new("library".into(), "level".into());
        let model = ImportedModel {
            version: 1,
            id: format!("model-{}", "a".repeat(64)),
            name: "custom/Lantern.obj".into(),
            primitives: vec![ImportedPrimitive {
                positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3], uvs: vec![[0.0, 0.0]; 3],
                indices: vec![0, 1, 2], material: None,
                transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            }], materials: vec![], images: vec![],
        };
        let key = edits.add_imported_model(model).unwrap();
        let mut catalog = AssetCatalog::default();
        assert!(catalog.sync_imported(&edits));
        assert!(!catalog.sync_imported(&edits));
        let entry = catalog.get(&key).unwrap();
        assert_eq!(entry.path, "custom/Lantern.obj");
        assert_eq!(entry.category, AssetCategory::Props);
        assert_eq!(catalog.search("lantern", Some(AssetCategory::Props)).next().unwrap().key, key);
        assert!(catalog.get("custom/Lantern.obj").is_none());

        let empty = SceneEdits::new("library".into(), "level".into());
        assert!(catalog.sync_imported(&empty));
        assert!(catalog.get(&key).is_none());
    }

    #[test]
    fn binds_placeable_textures_before_loading_any_map() {
        let files = ["initial/Data/Meshes/Bin/Seat_CompOcc_CopyFrameDelay.mesh", "initial/Data/Images/Bin/Wood.ktx", "initial/Data/Images/Bin/Ramp.ktx"];
        let index = AssetIndex::build(files.into_iter().map(|p| FileEntry { path: p.into(), size: 1 }).collect());
        let data = br#"[
            {"mesh":"Seat","diffuse1Tex":"missing"},
            {"mesh":"Seat","diffuse1Tex":"Wood","diffuse2Tex":"Ramp","diffuse1_scale":2.0},
            {"mesh":"Seat","diffuse1Tex":"Ramp"}
        ]"#;
        let mut catalog = AssetCatalog::from_index(&index);
        catalog.bind_placeables(edit_material::placeable_bindings(&index, data, false).unwrap());
        let binding = catalog.get("seat").unwrap().binding.as_ref().unwrap();
        assert_eq!(binding.textures.each_ref().map(|path| path.as_deref()), [Some(files[1]), Some(files[2])]);
        assert_eq!(binding.scale, 2.0);
        assert!(edit_material::placeable_bindings(&index, data, true).unwrap().is_empty());
    }

    #[test]
    fn scanned_textures_replace_plain_bindings_but_keep_authored_textures() {
        let index = AssetIndex::build(vec![FileEntry { path: "initial/Data/Meshes/Bin/JarCrate.mesh".into(), size: 1 }]);
        let mut catalog = AssetCatalog::from_index(&index);
        let key = catalog.get("jarcrate").unwrap().key.clone();
        let binding = |texture: Option<&str>| MaterialBinding {
            textures: [texture.map(str::to_owned), None], tint: Some([0.5; 3]),
            scale: 1.0, offset: [0.0; 2], cutout: -1.0, foliage: false,
        };
        assert!(catalog.bind_scanned_materials(vec![(key.clone(), binding(None))]));
        assert!(catalog.bind_scanned_materials(vec![(key.clone(), binding(Some("StoneBase.ktx")))]));
        assert!(!catalog.bind_scanned_materials(vec![(key, binding(Some("Other.ktx")))]));
        assert_eq!(catalog.get("jarcrate").unwrap().binding.as_ref(), Some(&binding(Some("StoneBase.ktx"))));
    }

    #[test]
    fn resolves_legacy_keys_and_projects_authored_nodes() {
        use sky_core::scene_edits::PropKind;

        let index = AssetIndex::build(vec![FileEntry {
            path: "zlegacy/data/meshes/bin/OldLantern_CompOcc.mesh".into(),
            size: 1,
        }]);
        let catalog = AssetCatalog::from_index(&index);
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        assert!(AssetInstance::from_node(&node).is_none());
        node.asset_key = Some("oldlantern".into());
        node.scale = [2.0, 1.0, 1.0];
        let instance = AssetInstance::from_node(&node).unwrap();
        assert_eq!(catalog.get(&instance.key).unwrap().category, AssetCategory::Props);
        assert_eq!(instance.transform.transform_point3(Vec3::X), Vec3::new(3.0, 2.0, 3.0));
    }
}
