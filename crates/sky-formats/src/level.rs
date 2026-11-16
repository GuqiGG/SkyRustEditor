//! High-level view of a level: renderable mesh instances and materials,
//! extracted from the TGCL objects. Raw objects stay available for the
//! outliner/inspector.

use serde::{Deserialize, Serialize};

use crate::tgcl::{Tgcl, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ParamValue {
    Texture(String),
    Vec4([f32; 4]),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShaderParam {
    pub uniform: String,
    pub value: ParamValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshInstance {
    /// Index of the object in `Tgcl::objects`.
    pub object: u32,
    pub name: String,
    pub resource: String,
    pub shader: String,
    /// Column-major 4×4.
    pub transform: [f32; 16],
    /// Original `enabled` flag (false = switched on later by logic).
    pub enabled: bool,
    pub render: bool,
    pub material: u8,
    pub params: Vec<ShaderParam>,
    /// Indices into the level's event list (`event_names`) of every
    /// ScheduledEvent whose logic graph reaches this object.
    #[serde(default)]
    pub events: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LevelMaterial {
    pub object: u32,
    pub name: String,
    /// Material enum used by terrain vertices and blobs.
    pub material: u8,
    pub shader: String,
    pub custom_shader: bool,
    pub base_color: [f32; 4],
    pub params: Vec<ShaderParam>,
    /// `bstGuid`; Beamo / BeamoDecal objects reference materials by it.
    pub bst_guid: u32,
}

impl ShaderParam {
    pub fn texture(params: &[ShaderParam], uniform: &str) -> Option<String> {
        params.iter().find(|p| p.uniform == uniform).and_then(|p| match &p.value {
            ParamValue::Texture(t) if !t.is_empty() => Some(t.clone()),
            _ => None,
        })
    }
    pub fn vec4(params: &[ShaderParam], uniform: &str) -> Option<[f32; 4]> {
        params.iter().find(|p| p.uniform == uniform).and_then(|p| match &p.value {
            ParamValue::Vec4(v) => Some(*v),
            _ => None,
        })
    }
}

/// Shader parameter structs come in two field spellings:
/// `LevelMeshShaderParam {valueType, vecValue, uniformName, texValue}` and
/// `LevelMaterial` params `{tex, type, name, vec}`.
fn read_params(items: Vec<Vec<(&str, &Value)>>) -> Vec<ShaderParam> {
    let mut out = Vec::new();
    for fields in items {
        let mut uniform = String::new();
        let mut tex = String::new();
        let mut vec = [0f32; 4];
        let mut kind: Option<u32> = None;
        for (name, v) in fields {
            match (name, v) {
                ("uniformName" | "name", Value::Str(s)) => uniform = s.clone(),
                ("texValue" | "tex", Value::Str(s)) => tex = s.clone(),
                ("vecValue" | "vec", Value::Pod(b)) => {
                    for (i, c) in b.chunks_exact(4).take(4).enumerate() {
                        vec[i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    }
                }
                ("valueType" | "type", Value::Pod(b)) => kind = b.first().map(|&x| x as u32),
                _ => {}
            }
        }
        if uniform.is_empty() {
            continue;
        }
        // A non-empty texture name, or a uniform named like a sampler, is a texture.
        let is_tex = !tex.is_empty() || (uniform.ends_with("Tex") && kind != Some(0));
        out.push(ShaderParam { uniform, value: if is_tex { ParamValue::Texture(tex) } else { ParamValue::Vec4(vec) } });
    }
    out
}

pub fn mesh_instances(t: &Tgcl) -> Vec<MeshInstance> {
    t.objects_of("LevelMesh")
        .filter_map(|o| {
            let resource = o.str("resourceName")?.to_string();
            if resource.is_empty() {
                return None;
            }
            Some(MeshInstance {
                object: o.index,
                name: o.obj.name.clone(),
                resource,
                shader: o.str("shaderName").unwrap_or("").to_string(),
                transform: o.floats::<16>("transform").unwrap_or(IDENTITY),
                enabled: o.bool("enabled").unwrap_or(true),
                render: o.bool("render").unwrap_or(true),
                material: o.u8("material").unwrap_or(0),
                params: read_params(o.structs("shaderParams")),
                events: Vec::new(),
            })
        })
        .collect()
}

pub fn materials(t: &Tgcl) -> Vec<LevelMaterial> {
    t.objects_of("LevelMaterial")
        .map(|o| LevelMaterial {
            object: o.index,
            name: o.str("name").unwrap_or(&o.obj.name).to_string(),
            material: o.u8("material").unwrap_or(0),
            shader: o.str("shaderName").unwrap_or("").to_string(),
            custom_shader: o.bool("useCustomShader").unwrap_or(false),
            base_color: o.floats::<4>("baseColor").unwrap_or([1.0; 4]),
            params: read_params(o.structs("shaderParams")),
            bst_guid: o.u32("bstGuid").unwrap_or(0),
        })
        .collect()
}

/// Beamo / BeamoDecal: level geometry pieces. Each has a `transform`, a
/// `meshName` and a `materialBstGuid` naming the `LevelMaterial` (by its
/// `bstGuid`) that supplies shader, textures and colour.
pub fn beamo_instances(t: &Tgcl, mats: &[LevelMaterial]) -> Vec<MeshInstance> {
    let mut out = Vec::new();
    for ty in ["Beamo", "BeamoDecal"] {
        for o in t.objects_of(ty) {
            let Some(resource) = o.str("meshName").filter(|s| !s.is_empty()) else { continue };
            let guid = o.u32("materialBstGuid").unwrap_or(0);
            let mat = mats.iter().find(|m| m.bst_guid == guid && guid != 0);
            out.push(MeshInstance {
                object: o.index,
                name: o.obj.name.clone(),
                resource: resource.to_string(),
                shader: mat.map(|m| m.shader.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "MeshSh".into()),
                transform: o.floats::<16>("transform").unwrap_or(IDENTITY),
                enabled: true,
                render: true,
                material: mat.map(|m| m.material).unwrap_or(0),
                params: mat.map(|m| m.params.clone()).unwrap_or_default(),
                events: Vec::new(),
            });
        }
    }
    out
}

/// Terrain material lookup: material enum → the level material that defines it.
/// Prefers the non-custom-shader definition (terrain), falls back to any.
pub fn terrain_material_table(mats: &[LevelMaterial]) -> Vec<Option<usize>> {
    let mut table = vec![None; 256];
    for (i, m) in mats.iter().enumerate() {
        let slot = &mut table[m.material as usize];
        match slot {
            None => *slot = Some(i),
            Some(j) if mats[*j].custom_shader && !m.custom_shader => *slot = Some(i),
            _ => {}
        }
    }
    table
}

pub const IDENTITY: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

/// Pseudo event name for disabled objects outside every ScheduledEvent graph.
pub const CONDITIONAL_EVENT: &str = "@conditional";

/// Event / season membership.
///
/// Event content is switched by logic graphs rooted at `ScheduledEvent`
/// objects (named `global_bloom`, `season_28`, `treasure_day_village`, …):
/// `onActive` → Enable/IfEnabled/… nodes → `objects`/Clump `data` refs → the
/// meshes. Following every object reference from each ScheduledEvent (not
/// through other ScheduledEvents) yields the objects that event controls.
/// Returns (sorted event names, object index → event indices).
pub fn event_membership(t: &Tgcl) -> (Vec<String>, std::collections::HashMap<u32, Vec<u16>>) {
    use std::collections::{BTreeMap, HashMap, HashSet};
    let n = t.objects.len() as u32;
    let sched = t.type_index("ScheduledEvent");
    let refs = |i: u32| -> Vec<u32> {
        let mut out = Vec::new();
        for v in &t.objects[i as usize].values {
            match v {
                Value::Ref(r) if *r < n => out.push(*r),
                Value::Refs(rs) => out.extend(rs.iter().copied().filter(|r| *r < n)),
                _ => {}
            }
        }
        out
    };
    let mut by_name: BTreeMap<String, HashSet<u32>> = BTreeMap::new();
    for o in t.objects_of("ScheduledEvent") {
        let name = o.str("name").unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let set = by_name.entry(name).or_default();
        let mut seen = HashSet::from([o.index]);
        let mut stack = vec![o.index];
        while let Some(j) = stack.pop() {
            for r in refs(j) {
                if !seen.insert(r) {
                    continue;
                }
                set.insert(r);
                if Some(t.objects[r as usize].ty) != sched {
                    stack.push(r);
                }
            }
        }
    }
    let names: Vec<String> = by_name.keys().cloned().collect();
    let mut member: HashMap<u32, Vec<u16>> = HashMap::new();
    for (ei, (_, set)) in by_name.iter().enumerate() {
        for &o in set {
            member.entry(o).or_default().push(ei as u16);
        }
    }
    (names, member)
}
