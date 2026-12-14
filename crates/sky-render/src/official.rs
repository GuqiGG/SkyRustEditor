//! Running machine-translated official shaders in WebGL2.
//!
//! - `GlProgram` links a translated program and wires its uniform blocks and
//!   samplers to fixed slots: block slot = stage·8 + binding, sampler units in
//!   declaration order.
//! - `UboData` writes values by official member name (offsets from `.ref` +
//!   SPIR-V), so nothing here hard-codes a layout.
//! - `OfficialTerrain` draws BstBaked terrain with TerrainDepth + the
//!   TerrainMats shaders (GrassSh / RockFaceSh / SandSh / SnowSh).
//!
//! Engine-side semantics (which texture binds where, which material uses which
//! shader, how EnvNode feeds PerFrameUniforms) come from `data/semantics.json`.

use std::{cell::RefCell, collections::{BTreeMap, HashMap}, rc::Rc};

use glam::{Mat4, Vec3, Vec4};
use serde_json::Value;
use sky_core::scene_edits::TerrainCopy;
use sky_formats::level::LevelMaterial;
use sky_spirv::{Program, UboBinding};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::payload::{LevelPayload, TerrainData};
use crate::terrain_edits::{TerrainClayMesh, baked_materials, baked_position, baked_vertex, terrain_copy_indices, terrain_copy_transform};
use sky_formats::baked::TERRAIN_STRIDE;

pub const SEMANTICS: &str = include_str!("../../../data/semantics.json");

pub fn semantics() -> Value {
    serde_json::from_str(SEMANTICS).expect("data/semantics.json is valid JSON")
}

/// Current auto-exposure `averageLum` (bits of an f32), published by the
/// cloud/post chain each measurement; `u_probeExposure` derives from it.
pub static AVERAGE_LUM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// `u_probeExposure` = max(averageLum × 10, 1e-4) (Sky.exe sub_141937560).
pub fn probe_exposure() -> f32 {
    let lum = f32::from_bits(AVERAGE_LUM.load(std::sync::atomic::Ordering::Relaxed));
    (lum * 10.0).max(1e-4)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SurfaceOptions {
    pub shadows: bool,
    pub ao: bool,
    pub baked: bool,
    pub materials: bool,
}

thread_local! {
    static MATERIAL_VIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SURFACE_OPTIONS: std::cell::Cell<SurfaceOptions> = const { std::cell::Cell::new(SurfaceOptions {
        shadows: true, ao: true, baked: true, materials: true,
    }) };
}

pub fn set_render_options(shadows: bool, ao: bool, baked: bool, materials: bool) {
    SURFACE_OPTIONS.set(SurfaceOptions { shadows, ao, baked, materials });
}

/// Temporary render override; user display preferences stay untouched.
pub fn set_material_view(enabled: bool) { MATERIAL_VIEW.set(enabled); }
pub fn material_view() -> bool { MATERIAL_VIEW.get() }

pub(crate) fn surface_options() -> SurfaceOptions {
    SURFACE_OPTIONS.get()
}

const EFFECTS_UNIFORM: &str = "uniform highp ivec4 u_editorDisabledEffects;\nvoid spv_main()";

pub fn terrain_surface(name: &str) -> bool {
    ["GrassSh", "RockFace", "SandSh", "SandRainSh", "SnowSh", "SnowMeshSh"]
        .iter().any(|family| name.starts_with(*family))
}

fn surface_vertex_source(name: &str, src: &str, terrain_albedo: bool) -> String {
    let mut src = src.to_owned();
    // Recognize the packed irradiance decoder. Other shaders use a_lightN for cloud density.
    if src.contains(" = a_light2;") && src.contains(" * 2.007874;")
        && src.contains(" = exp2(") && src.contains(".u_averageSkyColor;")
    {
        src = src.replace(" = a_light0;", " = (u_editorDisabledEffects.z != 0 ? vec4(0.75, 0.75, 0.75, 1.0) : a_light0);")
            .replace(" = a_light1;", " = vec4(u_editorDisabledEffects.z != 0 ? 0.0 : a_light1.x, u_editorDisabledEffects.x != 0 ? 1.0 : a_light1.y, u_editorDisabledEffects.z != 0 ? vec2(0.5, 0.0) : a_light1.zw);")
            .replace(" = a_light2;", " = (u_editorDisabledEffects.z != 0 ? vec4(128.0 / 255.0, 1.0, 128.0 / 255.0, 0.0) : a_light2);");
    }
    if terrain_surface(name) {
        src = surface_material_color(&src);
    }
    if terrain_albedo {
        src = src.replace("void spv_main()", "out vec3 v_editorMaterialColor;\nvoid spv_main()");
        src = src.lines().map(|line| {
            if let Some((lhs, rhs)) = line.split_once(" = ") {
                if rhs.starts_with("ub_") && rhs.ends_with(".u_matColor;") {
                    return format!("{line}\n    v_editorMaterialColor = {};\n", lhs.trim());
                }
            }
            format!("{line}\n")
        }).collect();
    }
    if matches!(name, "GrassBlade" | "Flower") {
        src = src.replace("void main() {\n    spv_main();", "uniform bool u_editorMaterialView;\nvoid main() {\n    spv_main();\n    if (u_editorMaterialView) v_loc0.rgb = a_color.rgb * a_color.rgb;");
    }
    src.replace("void spv_main()", EFFECTS_UNIFORM)
}

fn surface_material_color(src: &str) -> String {
    src.lines().map(|line| {
        if let Some((lhs, rhs)) = line.split_once(" = ") {
            if rhs.starts_with("ub_") && rhs.ends_with(".u_matColor;") {
                return format!("{line}\n    if (u_editorDisabledEffects.w != 0) {}.rgb = vec3(0.7);\n", lhs.trim());
            }
        }
        format!("{line}\n")
    }).collect()
}

fn surface_fragment_source(name: &str, src: &str, terrain_albedo: bool) -> String {
    let mesh_sh = ["MeshSh", "MeshRainSh"].iter().any(|family| name.starts_with(*family));
    let terrain = terrain_surface(name);
    if !mesh_sh && !terrain {
        return src.to_owned();
    }
    let src = if terrain { surface_material_color(src) } else { src.to_owned() };
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        out.push_str(line);
        out.push('\n');
        let Some((lhs, rhs)) = line.split_once(" = texture(") else { continue };
        let Some((sampler, _)) = rhs.split_once(',') else { continue };
        let value = lhs.trim();
        let edit = match sampler {
            // Red attenuates indirect light. Green gates direct sun.
            "u_lightTex" if mesh_sh => format!("if (u_editorDisabledEffects.y != 0) {value}.r = 1.0; if (u_editorDisabledEffects.x != 0) {value}.g = 1.0;"),
            "u_diffuse1Tex" | "u_diffuse2Tex" if mesh_sh => format!("if (u_editorDisabledEffects.w != 0) {value}.rgb = vec3(1.0);"),
            "u_topGeoTexture" | "u_sideGeoTexture" if name.starts_with("RockFace") => format!("if (u_editorDisabledEffects.w != 0) {value} = vec4(0.5019531, 0.5019531, 1.0, 0.75);"),
            _ => continue,
        };
        out.push_str("    ");
        out.push_str(&edit);
        out.push('\n');
    }
    if terrain_albedo {
        out = out.replace("void spv_main()", "in vec3 v_editorMaterialColor;\nuniform bool u_editorMaterialView;\nvoid spv_main()");
        // Rock geo maps pack normal XY, diffuse modulation Z and roughness W.
        // Follow their vec4 blends so unlit rocks retain their authored texture detail.
        let vectors: std::collections::HashSet<_> = out.lines().filter_map(|line| line.trim().strip_prefix("vec4 ").and_then(|s| s.strip_suffix(';')).map(str::to_owned)).collect();
        let mut geo = std::collections::HashSet::<String>::new();
        let mut detail = String::new();
        if name.starts_with("RockFace") {
            out = out.replace("void spv_main() {", "float editorMaterialDetail;\nvoid spv_main() {\n    editorMaterialDetail = 1.0;");
        }
        out = out.lines().map(|line| {
            let mut extra = String::new();
            if name.starts_with("RockFace") {
                if let Some((lhs, rhs)) = line.trim().split_once(" = ") {
                    let inputs: Vec<_> = rhs.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
                    if vectors.contains(lhs) && (rhs.contains("texture(u_sideGeoTexture,") || rhs.contains("texture(u_topGeoTexture,") || inputs.iter().any(|v| geo.contains(*v))) {
                        geo.insert(lhs.to_owned());
                    }
                    if let Some(input) = rhs.strip_suffix(".z;").filter(|v| geo.contains(*v)) {
                        let _ = input;
                        detail = " * editorMaterialDetail".to_owned();
                        extra = format!("\n    editorMaterialDetail = {lhs};");
                    }
                }
            }
            if line.trim_start().starts_with("o_frag0 = ") {
                format!("{line}\n    if (u_editorMaterialView) o_frag0.rgb = v_editorMaterialColor{detail};\n")
            } else { format!("{line}{extra}\n") }
        }).collect();
    }
    out.replace("void spv_main()", EFFECTS_UNIFORM)
}

pub const SLOT_STRIDE: u32 = 8;
/// Debug mode for FogUpsample term inspection (see GlProgram::build).
/// SetEnvDefault registry defaults of the five atmosphere tints (Tool_DefaultValue).
const TINT_DEFAULTS: [(&str, [f32; 3]); 5] = [
    ("tintTop", [0.0707, 0.2505, 1.0]),
    ("tintMidTop", [0.0707, 0.6549, 1.0]),
    ("tintMidMid", [1.0, 1.0, 0.0707]),
    ("tintMidBot", [1.0, 0.3876, 0.0707]),
    ("tintBot", [1.0, 0.0707, 0.0707]),
];
pub static FOG_DEBUG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub struct GlProgram {
    pub name: String,
    pub program: WebGlProgram,
    disabled_effects: Option<web_sys::WebGlUniformLocation>,
    material_view: Option<web_sys::WebGlUniformLocation>,
    pub local_water_blend: Option<web_sys::WebGlUniformLocation>,
    pub editor_no_fog: Option<web_sys::WebGlUniformLocation>,
    pub creature_brightness: Option<web_sys::WebGlUniformLocation>,
    /// (stage 0=vs 1=fs, binding, block info, GL data size)
    pub blocks: Vec<(u32, UboBinding, i32)>,
    /// sampler uniform name → texture unit
    pub samplers: Vec<(String, u32)>,
    /// sampler uniform name → GLSL type (sampler2D, samplerCube, …)
    pub sampler_kinds: HashMap<String, String>,
    /// attribute semantic → location
    pub attribs: Vec<(u8, String, u32)>,
}

impl GlProgram {
    pub fn build(gl: &GL, name: &str, p: &Program) -> Result<GlProgram, String> {
        // Debug (URL ?fogdbg=N): make FogUpsample output intermediate sky terms,
        // encoded so the CompositeHDR decode returns them ×w. Not used normally.
        let mode = FOG_DEBUG.load(std::sync::atomic::Ordering::Relaxed);
        let fs_src = if name == "Creature" && p.fs.source.contains("out vec4 o_frag0;") {
            // Dark patrol actors need a preview brightness control. The translated
            // shader has no material tint and adds specular after sampling the ramp.
            p.fs.source.replace("void main() {\n    spv_main();", concat!(
                "uniform float u_editorCreatureBrightness;\n",
                "void main() {\n    spv_main();\n",
                "    o_frag0.rgb *= u_editorCreatureBrightness;",
            ))
        } else if name == crate::clouds::FOG_CHEAP && p.fs.source.contains("_1137 = (-2.0) * _1136;") {
            // The ocean blend uses view depth, which makes a shallow local pool
            // opaque at grazing angles. Use the vertical separation for local water.
            p.fs.source.replace("void spv_main()",
                "uniform bool u_editorLocalWaterBlend;\nvoid spv_main()")
                .replace("_1137 = (-2.0) * _1136;", concat!(
                    "_1137 = (-2.0) * _1136;\n",
                    "    if (u_editorLocalWaterBlend && !_1027) {\n",
                    "        _1137 = -0.5 * max(0.0, _1136) * abs(_1106.y);\n",
                    "    }",
                ))
        } else if name == "SandSh" && mode >= 20 && p.fs.source.contains("o_frag0 = _2322;") {
            // Scene-colour probes for the sand: read as final HDR = v·w/averageLum.
            let v = match mode {
                20 => "vec3(dot(_1589, vec3(0.3333)), dot(_1606, vec3(0.3333)), dot(_1564, vec3(0.3333)))",
                21 => "vec3(_1598, _1746, _2288)",
                22 => "vec3(_1633, _1706, _1505)",
                23 => "vec3(_1726, _1555, _2187)",
                _ => "vec3(0.0)",
            };
            p.fs.source.replace("o_frag0 = _2322;", &format!("_2322 = vec4(abs({v}), _2322.w);
    o_frag0 = _2322;"))
        } else if name == "FogUpsampleHalf" && mode >= 10 && p.fs.source.contains("_987 = _1578.x;") {
            let v = match mode {
                10 => "vec3(1.0)",
                11 => "vec3(_1074, _1076, _1254)",
                12 => "_1310",
                13 => "vec3(dot(_1322, vec3(0.3333)), dot(_1295, vec3(0.3333)), _1254)",
                14 => "vec3(_729 * 1e-6, _788, _1244)",
                _ => "vec3(0.0)",
            };
            p.fs.source.replace("_987 = _1578.x;", &format!("_1578 = vec3(1.0) / (vec3(1.0) + abs({v}));
    _987 = _1578.x;"))
        } else if name == "FogUpsample" && mode > 0 && mode < 10 && p.fs.source.contains("_1716 = _4425.x;") {
            let v = match mode {
                1 => "vec3(_3164, _3166, _3345)",
                2 => "vec3(_3683, _3685, _3864)",
                3 => "_3401",
                4 => "_3920",
                5 => "vec3(dot(_3413, vec3(0.3333)), dot(_3386, vec3(0.3333)), _3345)",
                6 => "vec3(dot(_3932, vec3(0.3333)), dot(_3905, vec3(0.3333)), _3864)",
                7 => "vec3(ub_fs2.u_atmosphereDensity, ub_fs2.u_fogDensityHeightDist.x, ub_fs2.u_fogDensityHeightDist.y)",
                8 => "vec3(_1441.y * 0.001, _3213 * 0.001, _1312 * 1e-6)",
                9 => "vec3(_3254.x, _3290 * 0.001, _3303.x)",
                _ => "vec3(0.0)",
            };
            p.fs.source.replace("_1716 = _4425.x;", &format!("_4425 = vec3(1.0) / (vec3(1.0) + abs({v}));
    _1716 = _4425.x;"))
        } else {
            p.fs.source.clone()
        };
        // Use the unfogged scene inputs while retaining water/cloud coverage,
        // transparency and the atmospheric sky evaluated on depth-zero pixels.
        use crate::clouds::{FOG, FOG_CHEAP, FOG_CHEAP_HALF, FOG_HALF};
        let fog_terms: &[(&str, &str)] = match name {
            FOG => &[("_3607 = _3604 + _3606;", "_3607 = u_editorNoFog ? _1604 : _3604 + _3606;"),
                     ("_4126 = _4123 + _4125;", "_4126 = u_editorNoFog ? _1666 : _4123 + _4125;")],
            FOG_CHEAP => &[("_3097 = mix(_1342, _3093, _3096);", "_3097 = u_editorNoFog ? _1342 : mix(_1342, _3093, _3096);"),
                           ("_3368 = mix(_1404, _3364, _3367);", "_3368 = u_editorNoFog ? _1404 : mix(_1404, _3364, _3367);")],
            FOG_HALF => &[("_1391 = _1388 + _1390;", "_1391 = u_editorNoFog && !_732 ? _806 : _1388 + _1390;")],
            FOG_CHEAP_HALF => &[("_1005 = mix(_538, _1001, _1004);", "_1005 = u_editorNoFog && !_450 ? _538 : mix(_538, _1001, _1004);")],
            _ => &[],
        };
        let mut fs_src = fs_src;
        if !fog_terms.is_empty() && fog_terms.iter().all(|(term, _)| fs_src.contains(term)) {
            fs_src = fs_src.replace("void spv_main()", "uniform bool u_editorNoFog;\nvoid spv_main()");
            for (term, replacement) in fog_terms {
                fs_src = fs_src.replace(term, replacement);
            }
        }
        let terrain_albedo = terrain_surface(name) && p.vs.source.lines().any(|line| line.split_once(" = ").is_some_and(|(_, rhs)| rhs.starts_with("ub_") && rhs.ends_with(".u_matColor;"))) && fs_src.contains("out vec4 o_frag0;");
        let vs_src = surface_vertex_source(name, &p.vs.source, terrain_albedo);
        let fs_src = surface_fragment_source(name, &fs_src, terrain_albedo);
        let program = gl::program(gl, &vs_src, &fs_src).map_err(|e| format!("{name}: {e}"))?;
        let mut blocks = Vec::new();
        for (stage, out) in [(0u32, &p.vs), (1u32, &p.fs)] {
            for u in &out.ubos {
                let idx = gl.get_uniform_block_index(&program, &u.block);
                if idx == GL::INVALID_INDEX {
                    continue; // optimised away
                }
                let slot = stage * SLOT_STRIDE + u.binding;
                gl.uniform_block_binding(&program, idx, slot);
                let size = gl
                    .get_active_uniform_block_parameter(&program, idx, GL::UNIFORM_BLOCK_DATA_SIZE)
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(u.size as f64) as i32;
                blocks.push((stage, u.clone(), size));
            }
        }
        crate::gl::use_program(&gl, Some(&program));
        let mut samplers: Vec<(String, u32)> = Vec::new();
        let mut sampler_kinds = HashMap::new();
        for s in p.vs.samplers.iter().chain(p.fs.samplers.iter()) {
            if samplers.iter().any(|x| x.0 == s.name) {
                continue;
            }
            let unit = samplers.len() as u32;
            if let Some(loc) = gl.get_uniform_location(&program, &s.name) {
                sampler_kinds.insert(s.name.clone(), s.kind.clone());
                gl.uniform1i(Some(&loc), unit as i32);
            }
            samplers.push((s.name.clone(), unit));
        }
        let attribs = p.vs.attribs.iter().map(|a| (a.semantic, a.name.clone(), a.location)).collect();
        let creature_brightness = if name == "Creature" {
            let location = gl.get_uniform_location(&program, "u_editorCreatureBrightness");
            gl.uniform1f(location.as_ref(), 1.0);
            location
        } else {
            None
        };
        let local_water_blend = gl.get_uniform_location(&program, "u_editorLocalWaterBlend");
        let editor_no_fog = gl.get_uniform_location(&program, "u_editorNoFog");
        let disabled_effects = gl.get_uniform_location(&program, "u_editorDisabledEffects");
        let material_view = gl.get_uniform_location(&program, "u_editorMaterialView");
        Ok(GlProgram { material_view, disabled_effects, name: name.to_string(), program, creature_brightness, local_water_blend, editor_no_fog, blocks, samplers, sampler_kinds, attribs })
    }

    pub(crate) fn bind_render_options(&self, gl: &GL) {
        gl.uniform1i(self.material_view.as_ref(), i32::from(material_view()));
        if let Some(location) = &self.disabled_effects {
            let SurfaceOptions { shadows, ao, baked, materials } = surface_options();
            gl.uniform4i(Some(location), i32::from(!shadows), i32::from(!ao), i32::from(!baked), i32::from(!materials));
        }
    }

    pub fn attrib(&self, semantic: u8) -> Option<u32> {
        self.attribs.iter().find(|a| a.0 == semantic).map(|a| a.2)
    }

    pub fn block(&self, stage: u32, binding: u32) -> Option<&(u32, UboBinding, i32)> {
        self.blocks.iter().find(|b| b.0 == stage && b.1.binding == binding)
    }

    pub fn block_named(&self, stage: u32, ref_name: &str) -> Option<&(u32, UboBinding, i32)> {
        self.blocks.iter().find(|b| b.0 == stage && b.1.ref_name == ref_name)
    }
}

/// CPU-side contents of one uniform block, written by official member name.
pub struct UboData {
    pub bytes: Vec<u8>,
    offsets: HashMap<String, u32>,
    material_sizes: HashMap<String, usize>,
}

impl UboData {
    pub fn new(b: &UboBinding, size: i32) -> UboData {
        let bytes = vec![0; size.max(16) as usize];
        let offsets: HashMap<String, u32> = b.members.iter().map(|(n, o)| (n.clone(), *o)).collect();
        let material_sizes = offsets.iter().map(|(name, &offset)| {
            let end = offsets.values().copied().filter(|&other| other > offset).min().unwrap_or(bytes.len() as u32);
            (name.clone(), (end.saturating_sub(offset) / 4) as usize)
        }).collect();
        UboData { bytes, offsets, material_sizes }
    }
    pub fn has(&self, name: &str) -> bool {
        self.offsets.contains_key(name)
    }
    pub fn set(&mut self, name: &str, vals: &[f32]) {
        let Some(&o) = self.offsets.get(name) else { return };
        for (i, v) in vals.iter().enumerate() {
            let p = o as usize + i * 4;
            if p + 4 <= self.bytes.len() {
                self.bytes[p..p + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    pub(crate) fn set_i32(&mut self, name: &str, value: i32) {
        let Some(&offset) = self.offsets.get(name) else { return };
        let offset = offset as usize;
        if let Some(bytes) = self.bytes.get_mut(offset..offset + 4) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
    pub fn set_mat4(&mut self, name: &str, m: &Mat4) {
        self.set(name, &m.to_cols_array());
    }
    /// Set a material parameter, clipped to the member's size in the block.
    pub fn set_material_param(&mut self, name: &str, values: &[f32]) {
        if !self.offsets.contains_key(name) { return; }
        let count = self.material_sizes.get(name).copied().unwrap_or(0);
        self.set(name, &values[..values.len().min(count)]);
    }
    pub fn upload(&self, gl: &GL, buf: &WebGlBuffer) {
        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(buf));
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &self.bytes, GL::DYNAMIC_DRAW);
    }
}

#[cfg(test)]
#[test]
fn material_size_cache_clips_values_without_touching_next_member() {
    let binding = UboBinding { block: "test".into(), ref_name: "PerObjectUniforms".into(), set: 0, binding: 0, size: 32,
        members: vec![("scalar".into(), 0), ("vector".into(), 4), ("tail".into(), 20)] };
    let mut data = UboData::new(&binding, 32);
    data.set_material_param("vector", &[2.0; 4]);
    let vector = data.bytes[4..20].to_vec();
    data.set_material_param("scalar", &[1.0; 4]);
    assert_eq!(&data.bytes[..4], &1.0f32.to_le_bytes());
    assert_eq!(&data.bytes[4..20], vector.as_slice());
    data.set_material_param("tail", &[3.0; 4]);
    assert_eq!(data.bytes.len(), 32);
    assert_eq!(&data.bytes[28..32], &3.0f32.to_le_bytes());
    let before = data.bytes.clone();
    data.set_material_param("absent", &[9.0; 4]);
    assert_eq!(data.bytes, before);
}

/// All uniform blocks of one program in a single buffer, one aligned slice per block.
pub(crate) struct ProgramUniforms {
    buffer: WebGlBuffer,
    blocks: Vec<(u32, usize, String, UboData)>,
    bytes: Vec<u8>,
}

impl ProgramUniforms {
    pub(crate) fn new(gl: &GL, program: &GlProgram) -> Result<Self, String> {
        Self::new_filtered(gl, program, |_| true)
    }

    pub(crate) fn new_filtered(gl: &GL, program: &GlProgram, include: impl Fn(&str) -> bool) -> Result<Self, String> {
        let alignment = gl.get_parameter(GL::UNIFORM_BUFFER_OFFSET_ALIGNMENT).ok().and_then(|v| v.as_f64()).unwrap_or(256.0).max(1.0) as usize;
        let mut length: usize = 0;
        let blocks = program
            .blocks
            .iter()
            .filter(|(_, block, _)| include(&block.ref_name))
            .map(|(stage, block, size)| {
                let offset = length.div_ceil(alignment) * alignment;
                let data = UboData::new(block, *size);
                length = offset + data.bytes.len();
                (stage * SLOT_STRIDE + block.binding, offset, block.ref_name.clone(), data)
            })
            .collect();
        Ok(Self { buffer: gl.create_buffer().ok_or("uniform buffer allocation failed")?, blocks, bytes: vec![0; length] })
    }

    pub(crate) fn update(&mut self, gl: &GL, mut fill: impl FnMut(&str, &mut UboData)) {
        if self.bytes.is_empty() { return; }
        for (_, offset, name, block) in &mut self.blocks {
            fill(name, block);
            self.bytes[*offset..*offset + block.bytes.len()].copy_from_slice(&block.bytes);
        }
        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(&self.buffer));
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &self.bytes, GL::DYNAMIC_DRAW);
    }

    pub(crate) fn bind_ranges(&self, gl: &GL) {
        for (slot, offset, _, block) in &self.blocks {
            crate::gl::bind_ubo_range(&gl, *slot, &self.buffer, *offset as i32, block.bytes.len() as i32);
        }
    }

    pub(crate) fn bind(&mut self, gl: &GL, fill: impl FnMut(&str, &mut UboData)) {
        self.update(gl, fill);
        self.bind_ranges(gl);
    }

    pub(crate) fn free(self, gl: &GL) {
        gl.delete_buffer(Some(&self.buffer));
    }
}

/// Terrain programs can have different frame and pass layouts on the same platform.
#[derive(Default)]
pub struct TerrainUniforms(HashMap<String, ProgramUniforms>);

impl TerrainUniforms {
    pub fn clear(&mut self, gl: &GL) {
        for (_, uniforms) in self.0.drain() {
            uniforms.free(gl);
        }
    }
}

/// Vulkan-convention projection (y down, z 0..1), as the official shaders expect.
pub fn proj_vulkan(cam: &Camera) -> Mat4 {
    // Reversed-Z, infinite far (see Camera::proj_vulkan_reverse).
    let mut p = cam.proj_vulkan_reverse();
    p.y_axis.y = -p.y_axis.y;
    p
}

/// Environment values from the level-wide EnvNode, mapped per `semantics.json`.
/// Half extent of an EnvNode box in its local space.
const HALF: f32 = 0.5;

pub struct Environment {
    /// Fields in effect at the current camera position (base + volumes).
    pub fields: BTreeMap<String, Vec<f32>>,
    /// SetEnvDefault (or fallback EnvNode) fields.
    base: BTreeMap<String, Vec<f32>>,
    volumes: Vec<(Mat4, Vec3, f32, u32, BTreeMap<String, Vec<f32>>)>,
    camera: Option<Vec3>,
    /// Time-of-day override applied over the base (CandleSpace slider).
    time_fields: BTreeMap<String, Vec<f32>>,
    /// Last ambience integral, keyed by camera position (one per frame).
    ambience_cache: std::cell::Cell<Option<(Vec3, crate::atmosphere::Ambience)>>,
}

impl Environment {
    pub fn from_payload(p: &LevelPayload) -> Self {
        let mut base: BTreeMap<String, Vec<f32>> = p.env.iter().cloned().collect();
        // SetEnvDefault registration defaults: a BIN that omits a tint must not
        // turn the sky black.
        for (name, tint) in [
            ("tintTop", [0.0707, 0.2505, 1.0]),
            ("tintMidTop", [0.0707, 0.6549, 1.0]),
            ("tintMidMid", [1.0, 1.0, 0.0707]),
            ("tintMidBot", [1.0, 0.3876, 0.0707]),
            ("tintBot", [1.0, 0.0707, 0.0707]),
        ] {
            base.entry(name.to_owned()).or_insert_with(|| tint.to_vec());
        }
        let mut volumes: Vec<_> = p
            .env_volumes
            .iter()
            .map(|v| {
                let m = Mat4::from_cols_array(&v.transform);
                let scale = Vec3::new(m.x_axis.truncate().length(), m.y_axis.truncate().length(), m.z_axis.truncate().length());
                // An EnvNode is a complete environment: fields left empty in the BIN
                // take the SetEnvDefault registry defaults (verified bit-exact for the
                // five tints, see PROGRESS "11:50"), not the level's base values.
                let mut f: BTreeMap<String, Vec<f32>> = v.fields.iter().cloned().collect();
                for (name, tint) in TINT_DEFAULTS {
                    f.entry(name.to_owned()).or_insert_with(|| tint.to_vec());
                }
                (m.inverse(), scale, v.falloff, v.layer, f)
            })
            .collect();
        volumes.sort_by_key(|v| v.3);
        Environment { fields: base.clone(), base, volumes, camera: None, time_fields: BTreeMap::new(), ambience_cache: std::cell::Cell::new(None) }
    }
    pub(crate) fn v(&self, k: &str, n: usize, default: &[f32]) -> Vec<f32> {
        self.fields.get(k).filter(|v| v.len() >= n).map(|v| v[..n].to_vec()).unwrap_or_else(|| default.to_vec())
    }
    /// Sun direction, using the exact formula the official `SkyDomeFade`
    /// fragment shader applies to `u_sunAngles` (degrees):
    /// `normalize(vec3(sin(xz)·cos(y), sin(y), cos(xz)·cos(y)))`.
    pub fn sun_dir(&self) -> Vec3 {
        let (xz, y) = self.sun_angles();
        let (xz, y) = (xz.to_radians(), y.to_radians());
        Vec3::new(xz.sin() * y.cos(), y.sin(), xz.cos() * y.cos()).normalize()
    }
    /// `(sunAngleXZ, sunAngleY)` in degrees, straight from the EnvNode.
    pub fn sun_angles(&self) -> (f32, f32) {
        (self.v("sunAngleXZ", 1, &[45.0])[0], self.v("sunAngleY", 1, &[45.0])[0])
    }
    pub fn sun_size(&self) -> f32 {
        self.v("sunSize", 1, &[1.0])[0]
    }
    pub fn sun_intensity(&self) -> f32 {
        self.v("sunInt", 1, &[1.0])[0]
    }
    pub fn exposure(&self) -> f32 {
        self.v("exposure", 1, &[1.0])[0]
    }
    /// EnvNode `bloomIntensity` (official BloomDownOld/BloomUpOld strength).
    pub fn bloom_intensity(&self) -> f32 {
        self.v("bloomIntensity", 1, &[0.0])[0].clamp(0.0, 1.0)
    }
    /// EnvNode `cheapFogEnabled` (ambience +0x120): the level uses the simple
    /// fog (FogUpsampleCheap / FogUpsampleCheapHalf, u_cheapFog*).
    pub fn cheap_fog(&self) -> bool {
        self.v("cheapFogEnabled", 1, &[0.0])[0] >= 0.5
    }
    /// The five atmosphere ramp stops; with the simple fog on, the
    /// `cheapFogTint*` set replaces `tint*` (friend's version, inferred — the
    /// engine's cheap branch of sub_141937560 is not fully read yet).
    pub fn fog_tints(&self) -> [Vec3; 5] {
        let cheap = self.cheap_fog();
        ["Top", "MidTop", "MidMid", "MidBot", "Bot"].map(|stop| {
            let key = format!("cheapFogTint{stop}");
            if cheap && self.fields.contains_key(&key) {
                self.tint(&key)
            } else {
                self.tint(&format!("tint{stop}"))
            }
        })
    }
    /// One EnvNode colour ramp stop (`tintTop` … `tintBot`, `grassTint`, …).
    pub fn tint(&self, name: &str) -> Vec3 {
        let c = self.v(name, 3, &[0.0, 0.0, 0.0]);
        Vec3::new(c[0], c[1], c[2])
    }
    pub fn sun_color(&self) -> Vec3 {
        let c = self.v("sunColor", 3, &[1.0, 1.0, 1.0]);
        Vec3::new(c[0], c[1], c[2]) * self.v("sunInt", 1, &[1.0])[0]
    }
    /// `u_pointLight` (ambience +0x69440, sub_141937560): pointColor (+0x2A0)
    /// × pointIntensity (+0x2B0, × dword_1423D1A1C = 1) / 1000 (dword_141DD9FF8).
    /// It scales the point light baked into LOD0/GEO0 light (v_light0.w).
    pub fn point_light(&self) -> Vec3 {
        let c = self.v("pointColor", 3, &[0.0, 0.0, 0.0]);
        Vec3::new(c[0], c[1], c[2]) * self.v("pointIntensity", 1, &[0.0])[0] / 1000.0
    }
    /// Re-evaluate the environment for a camera position: start from the
    /// default environment and blend every enabled EnvNode volume that contains
    /// the camera, lowest layer first. Weight = depth inside the box (world
    /// units, nearest face) / falloff, clamped to 0..1.
    /// NOTE: inferred from the data (box, falloff, layer); the engine's exact
    /// blend function is not reverse-engineered yet.
    /// Returns true when the fields changed.
    /// Blend the authored [night, day, sunset] environments for `hour` (0–24):
    /// 0→12 night→day, 12→18 day→sunset, 18→24 sunset→night. None restores
    /// the level's own environment.
    pub fn set_time(&mut self, profiles: &[Vec<(String, Vec<f32>)>], hour: Option<f32>) {
        self.time_fields.clear();
        self.camera = None;
        let ([night, day, sunset], Some(hour)) = (profiles, hour) else { return };
        // Home's OnLocalTime triggers switch day on at 5:00 and night on at 21:00;
        // sunset sits between. Hold each profile, with a one-hour blend at each
        // switch (blend length inferred, the switch hours are the level's).
        let hour = hour.rem_euclid(24.0);
        let (from, to, t) = match hour {
            h if h < 5.0 => (night, night, 0.0),
            h if h < 6.0 => (night, day, h - 5.0),
            h if h < 17.0 => (day, day, 0.0),
            h if h < 18.0 => (day, sunset, h - 17.0),
            h if h < 20.0 => (sunset, sunset, 0.0),
            h if h < 21.0 => (sunset, night, h - 20.0),
            _ => (night, night, 0.0),
        };
        for (key, a) in from {
            let Some((_, b)) = to.iter().find(|(n, _)| n == key) else { continue };
            let v = a
                .iter()
                .zip(b)
                .map(|(&a, &b)| {
                    let d = if key == "sunAngleXZ" { (b - a + 180.0).rem_euclid(360.0) - 180.0 } else { b - a };
                    a + d * t
                })
                .collect();
            self.time_fields.insert(key.clone(), v);
        }
    }

    pub fn set_camera(&mut self, cam: Vec3) -> bool {
        if self.camera.map(|c| c.distance_squared(cam) < 1e-6).unwrap_or(false) {
            return false;
        }
        self.camera = Some(cam);
        let mut f = self.base.clone();
        f.extend(self.time_fields.iter().map(|(k, v)| (k.clone(), v.clone())));
        // Friend's version (confirmed in-game look): the volume box is the unit
        // cube −1…1 in the node's local space; inside it the volume applies
        // fully, outside it fades out over `falloff` world units. Volumes apply
        // in layer order; angles blend the short way round.
        let blend = |f: &mut BTreeMap<String, Vec<f32>>, fields: &BTreeMap<String, Vec<f32>>, w: f32| {
            for (k, v) in fields {
                if k == "cheapFogEnabled" {
                    if w >= 0.5 {
                        f.insert(k.clone(), v.clone());
                    }
                    continue;
                }
                let cur = f.entry(k.clone()).or_insert_with(|| v.clone());
                for (c, n) in cur.iter_mut().zip(v) {
                    let d = if k == "sunAngleXZ" { (*n - *c + 180.0).rem_euclid(360.0) - 180.0 } else { *n - *c };
                    *c += d * w;
                }
            }
        };
        let mut any = false;
        for (inv, scale, falloff, _layer, fields) in &self.volumes {
            let p = inv.transform_point3(cam).abs();
            let outside = ((p - Vec3::splat(HALF)).max(Vec3::ZERO) * *scale).length();
            let w = if outside == 0.0 {
                1.0
            } else if *falloff > 0.0 {
                (1.0 - outside / falloff).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if w > 0.0 {
                any = true;
                blend(&mut f, fields, w);
            }
        }
        // Editor camera outside every volume (e.g. the overview, far above the
        // level, where the default environment is often a placeholder): use the
        // nearest volume (lowest layer first) at full weight.
        if !any {
            let nearest = self
                .volumes
                .iter()
                .map(|(inv, scale, _, layer, fields)| {
                    let p = inv.transform_point3(cam).abs();
                    (*layer, ((p - Vec3::splat(HALF)).max(Vec3::ZERO) * *scale).length(), fields)
                })
                .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            if let Some((_, _, fields)) = nearest {
                blend(&mut f, fields, 1.0);
            }
        }
        // A chosen time of day (Home's night/day/sunset EnvNodes) replaces the
        // volume result: those nodes are the level's own complete environments.
        f.extend(self.time_fields.iter().map(|(k, v)| (k.clone(), v.clone())));
        let changed = f != self.fields;
        self.fields = f;
        if changed {
            self.ambience_cache.set(None);
        }
        changed
    }
    /// The ambience block inputs (Sky.exe sub_141935860 / sub_141937560).
    pub fn atmosphere_inputs(&self) -> crate::atmosphere::AtmosphereInputs {
        crate::atmosphere::AtmosphereInputs {
            tints: self.fog_tints(),
            to_sun: self.sun_dir(),
            sun_color: self.sun_color(),
            sun_to_moon: self.v("sunToMoon", 1, &[0.0])[0],
            atmosphere_density: self.v("atmosphereDensity", 1, &[1.0])[0],
            // ambience+0x204 = fogDensity × 0.01 (dword_141DCC5CC), +0x208 =
            // fogHeight with 0 replaced by 0.001 (dword_141DCC750); sub_141937560.
            fog_density: self.v("fogDensity", 1, &[1.0])[0] * 0.01,
            fog_height: {
                let h = self.v("fogHeight", 1, &[0.1])[0];
                if h == 0.0 { 0.001 } else { h }
            },
        }
    }
    /// `u_averageSkyColor` / `u_averageSkyboxColor` / `u_averageSkyOcclusion`
    /// for a camera position (the engine integrates 256 directions per frame).
    pub fn ambience(&self, cam: Vec3) -> crate::atmosphere::Ambience {
        if let Some((p, a)) = self.ambience_cache.get() {
            if p == cam {
                return a;
            }
        }
        let a = crate::atmosphere::ambience(&self.atmosphere_inputs(), cam);
        self.ambience_cache.set(Some((cam, a)));
        a
    }
    /// Fallback guess, only used before the ambience port existed.
    pub fn average_sky(&self) -> Vec3 {
        let a = |k: &str| {
            let c = self.v(k, 3, &[0.5, 0.6, 0.8]);
            Vec3::new(c[0], c[1], c[2])
        };
        (a("tintTop") + a("tintMidTop") + a("tintMidMid")) / 3.0 * 0.5
    }
}

/// Fill PerFrameUniforms. Everything not set stays zero.
pub fn fill_frame(u: &mut UboData, cam: &Camera, env: &Environment, time: f32, width: f32, height: f32) {
    // CloudBarn (Sky.exe sub_141492DC0): scrollSpace += noiseScrollVelocity × dt × 0.4,
    // velocity defaulting to (10, 0, 0) ("Game default is (10, 0, 0)").
    u.set("u_cloudWindScrollSpace", &[10.0 * 0.4 * time, 0.0, 0.0, 0.0]);
    let view = cam.view();
    let proj = proj_vulkan(cam);
    let vp = proj * view;
    let cam_mat = view.inverse();
    u.set("u_texSizeFull", &[width, height, 1.0 / width, 1.0 / height]);
    u.set("u_texSizeHalf", &[width * 0.5, height * 0.5, 2.0 / width, 2.0 / height]);
    u.set_mat4("u_view", &view);
    u.set_mat4("u_proj", &proj);
    u.set_mat4("u_viewProj", &vp);
    u.set_mat4("u_viewProjInv", &vp.inverse());
    u.set_mat4("u_viewProjOld", &vp);
    u.set_mat4("u_viewProjCull", &vp);
    u.set_mat4("u_camMat", &cam_mat);
    u.set("u_camNearPlane", &[cam.near, cam.far, 0.0, 0.0]);
    u.set("u_lightShadowConsts", &[0.0, 0.0, 1.0, 1.0]);
    u.set("u_eyePos", &cam.position.to_array());
    // Sky.exe sub_14154FA20: u_unitHeightFrac = 0.5 * camera.proj[1][1]
    // (u_proj lives at camera+496, the source float at +516). Point sprites only.
    u.set("u_unitHeightFrac", &[0.5 * proj.y_axis.y.abs()]);
    u.set("u_dt", &[1.0 / 60.0]);
    u.set("u_time", &[time]);
    u.set("u_levelTime", &[time]);
    u.set("u_averagedt", &[1.0 / 60.0]);
    u.set("u_zNear", &[cam.near]);
    u.set("u_zFar", &[cam.far]);
    // The engine's u_sunDir is the light's travel direction (ambience+0x69430 =
    // −dir(sunAngles)); every official shader lights with dot(N, −u_sunDir).
    u.set("u_sunDir", &(-env.sun_dir()).to_array());
    u.set("u_sunColor", &env.sun_color().to_array());
    u.set("u_pointLight", &env.point_light().to_array());
    let amb = env.ambience(cam.position);
    u.set("u_averageSkyColor", &amb.average_sky.to_array());
    u.set("u_averageSkyboxColor", &amb.average_skybox.to_array());
    u.set("u_averageSkyOcclusion", &[amb.sky_occlusion]);
    u.set("u_atmosphereSample", &[amb.sample]);
    u.set("u_atmosphereSunColor", &env.sun_color().to_array());
    let ai = env.atmosphere_inputs();
    u.set("u_atmosphereDensity", &[ai.atmosphere_density]);
    // +0x20C = EnvNode drawDistance.
    u.set("u_fogDensityHeightDist", &[ai.fog_density, ai.fog_height, env.v("drawDistance", 1, &[15000.0])[0]]);
    {
        let near = env.v("cheapFogNear", 1, &[0.0])[0];
        let far = env.v("cheapFogFar", 1, &[3000.0])[0].max(near + 1.0);
        u.set("u_cheapFog", &[near, far, env.v("cheapFogLumReduction", 1, &[0.0])[0], 1.0 / (far - near)]);
        u.set("u_cheapFog2", &[env.v("cheapFogHeight", 1, &[0.0])[0], env.v("cheapFogHeightDensity", 1, &[0.0])[0]]);
    }
    u.set("u_sunSizeIntMoonPhase", &[env.sun_size(), env.sun_intensity(), ai.sun_to_moon, env.v("moonPhase", 1, &[0.0])[0]]);
    let g = env.v("grassTint", 3, &[1.0, 1.0, 1.0]);
    u.set("u_grassSpecularTint", &g);
    // sub_141937560: ambience+0x69A24 = max(post averageLum (+0x15C) × 10
    // (dword_141DCC7C0), 1e-4 (dword_141DCC560)). Not a constant 1: in dark
    // levels it scales the ambient/probe light down with the exposure.
    u.set("u_probeExposure", &[probe_exposure()]);
    u.set("u_sunAccess", &[1.0, 1.0]);
    u.set("u_windVec", &[1.0, 0.0, 0.0]);
    u.set("u_windScroll0", &[time * 0.017, time * 0.011, 0.0, 0.0]);
    u.set("u_windScroll1", &[time * 0.02, time * 0.013, 0.0, 0.0]);
    u.set("u_windScroll2", &[-time * 0.011, time * 0.017, 0.0, 0.0]);
    // Post object +0xB8 (sub_141445490): 1.0 in normal play. Ocean.frag divides
    // by it, so 0 turns the whole sea into NaN.
    u.set("u_oceanBlendPow", &[1.0]);
    // xmmword_141F6AC40 (ambience+0x79BC0).
    u.set("u_earthPosRad", &crate::atmosphere::EARTH.to_array());
    // Full-screen passes (QuadFS.vert) build the view ray as
    // origin + U·uv.x + V·uv.y: the eye-relative vector to the view-space plane
    // at depth 1 (CloudFluffy computes distance = (zNear / depth) · |ray|).
    // uv (0, 0) is the top-left of the Vulkan-oriented image.
    let ty = (cam.fov_y * 0.5).tan();
    let tx = ty * cam.aspect;
    let rot = glam::Mat3::from_mat4(cam_mat);
    let origin = rot * Vec3::new(-tx, ty, -1.0);
    let pu = rot * Vec3::new(2.0 * tx, 0.0, 0.0);
    let pv = rot * Vec3::new(0.0, -2.0 * ty, 0.0);
    for (k, v) in [("u_projPlaneOrigin", origin), ("u_projPlaneOriginOld", origin), ("u_projPlaneU", pu), ("u_projPlaneUOld", pu), ("u_projPlaneV", pv), ("u_projPlaneVOld", pv)] {
        u.set(k, &v.to_array());
    }
    let _ = Vec4::ZERO;
}

pub fn solid_texture(gl: &GL, rgba: [u8; 4]) -> WebGlTexture {
    crate::texture::solid(gl, rgba)
}

pub fn solid_cube(gl: &GL, rgba: [u8; 4]) -> WebGlTexture {
    let tex = gl.create_texture().expect("texture");
    gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(&tex));
    for f in 0..6 {
        let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
            GL::TEXTURE_CUBE_MAP_POSITIVE_X + f,
            0,
            GL::RGBA8 as i32,
            1,
            1,
            0,
            GL::RGBA,
            GL::UNSIGNED_BYTE,
            Some(&rgba),
        );
    }
    gl.tex_parameteri(GL::TEXTURE_CUBE_MAP, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
    gl.tex_parameteri(GL::TEXTURE_CUBE_MAP, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
    tex
}

#[derive(Default)]
struct TerrainCopyBatch {
    vertices: Vec<u8>,
    source_vertices: Vec<u32>,
    indices: Vec<u32>,
    materials: HashMap<u8, Vec<u32>>,
}

impl TerrainCopyBatch {
    fn build(source: &TerrainData, copies: &[TerrainCopy]) -> Self {
        let mut batch = Self::default();
        for copy in copies {
            let Some(transform) = terrain_copy_transform(source, copy) else { continue };
            let mut remapped = HashMap::new();
            for tri in terrain_copy_indices(source, copy.chunk) {
                let vertices = tri.map(|i| baked_vertex(source, i).unwrap());
                let indices: [u32; 3] = std::array::from_fn(|i| {
                    *remapped.entry(tri[i]).or_insert_with(|| {
                        let index = batch.source_vertices.len() as u32;
                        batch.source_vertices.push(tri[i]);
                        let vertex = vertices[i];
                        let position = baked_position(vertex) * transform.w + transform.truncate();
                        for axis in position.to_array() {
                            batch.vertices.extend_from_slice(&axis.to_le_bytes());
                        }
                        batch.vertices.extend_from_slice(&vertex[12..]);
                        index
                    })
                });
                batch.indices.extend_from_slice(&indices);
                let mut seen = [false; 256];
                for mat in vertices.into_iter().flat_map(baked_materials) {
                    if !seen[mat as usize] {
                        seen[mat as usize] = true;
                        batch.materials.entry(mat).or_default().extend_from_slice(&indices);
                    }
                }
            }
        }
        batch
    }
}

#[cfg(test)]
#[test]
fn material_view_preserves_coverage_and_rock_detail() {
    let fragment = "#version 300 es\nprecision highp float;\nout vec4 o_frag0;\nvoid spv_main() {\n    vec4 _1;\n    vec4 _2;\n    float _3;\n    _1 = texture(u_sideGeoTexture, uv);\n    _2 = _1 * 0.5;\n    _3 = _2.z;\n    o_frag0 = vec4(lit, coverage);\n}\nvoid main() {\n    spv_main();\n}";
    let rock = surface_fragment_source("RockFaceSh", fragment, true);
    assert!(rock.contains("editorMaterialDetail = _3;"));
    assert!(rock.contains("o_frag0.rgb = v_editorMaterialColor * editorMaterialDetail;"));
    assert!(rock.contains("o_frag0 = vec4(lit, coverage);"));
    assert!(!rock.contains("o_frag0.a ="));
    let grass = surface_fragment_source("GrassSh", fragment, true);
    assert!(grass.contains("o_frag0.rgb = v_editorMaterialColor;"));
    assert!(!grass.contains("editorMaterialDetail"));
    assert_eq!(surface_fragment_source("Ocean", fragment, false), fragment);
    assert_eq!(surface_fragment_source("CloudShMesh", fragment, false), fragment);
    let vertex = surface_vertex_source("GrassSh", "void spv_main() {\n    _1 = ub_vs0.u_matColor;\n}", true);
    assert!(vertex.contains("v_editorMaterialColor = _1;"));
}

#[cfg(test)]
#[test]
fn placed_terrain_preserves_baked_layout_and_matches_collision() {
    use crate::payload::ChunkBounds;
    use crate::terrain_edits::terrain_copy_triangles;

    let points = [[1.0_f32, 2.0, 3.0], [5.0, 2.0, 3.0], [1.0, 4.0, 7.0], [5.0, 4.0, 7.0]];
    let mut source = TerrainData {
        vertices: vec![0; points.len() * TERRAIN_STRIDE],
        indices: vec![0, 1, 2, 1, 3, 2, 3, 3, 3, 0, 2, 1],
        chunks: vec![
            ChunkBounds { index_start: 0, index_count: 9, min: points[0], max: points[3], extra: false },
            ChunkBounds { index_start: 9, index_count: 3, min: points[0], max: points[3], extra: true },
        ],
        ..Default::default()
    };
    let cloud = crate::clouds::CLOUD_MATERIAL;
    for (i, (vertex, point)) in source.vertices.chunks_exact_mut(TERRAIN_STRIDE).zip(points).enumerate() {
        for (bytes, axis) in vertex[..12].chunks_exact_mut(4).zip(point) {
            bytes.copy_from_slice(&axis.to_le_bytes());
        }
        vertex[12..16].copy_from_slice(&[10 + i as u8, 100, 20, 0]);
        vertex[16] = [1, 2, 1, cloud][i];
        vertex[20] = 255;
        vertex[24..].fill(100 + i as u8);
    }
    let original = source.vertices.clone();
    let first = TerrainCopy { chunk: 0, position: [10.0, 20.0, 30.0], scale: 0.5 };
    let second = TerrainCopy { position: [50.0, 60.0, 70.0], ..first };
    let extra = TerrainCopy { chunk: 1, ..first };
    let missing = TerrainCopy { chunk: 2, ..first };
    let batch = TerrainCopyBatch::build(&source, &[first, second, extra, missing]);
    assert_eq!(batch.source_vertices, [0, 1, 2, 3, 0, 1, 2, 3]);
    assert_eq!(batch.indices, [0, 1, 2, 1, 3, 2, 4, 5, 6, 5, 7, 6]);
    assert_eq!(batch.materials[&1], batch.indices);
    assert_eq!(batch.materials[&2], batch.indices);
    assert_eq!(batch.materials[&cloud], [1, 3, 2, 5, 7, 6]);
    let collision: Vec<Vec3> = [first, second, extra, missing].iter()
        .flat_map(|copy| terrain_copy_triangles(&source, copy)).flatten().collect();
    let rendered: Vec<Vec3> = batch.indices.iter().map(|&i| {
        let start = i as usize * TERRAIN_STRIDE;
        let vertex = &batch.vertices[start..start + TERRAIN_STRIDE];
        assert_eq!(vertex[12..], baked_vertex(&source, batch.source_vertices[i as usize]).unwrap()[12..]);
        baked_position(vertex)
    }).collect();
    assert_eq!(rendered, collision);
    assert_eq!(rendered[0], Vec3::new(9.0, 20.0, 29.0));
    assert_eq!(rendered[6], Vec3::new(49.0, 60.0, 69.0));
    assert_eq!(source.vertices, original);
}

const TERRAIN_BLOCK_INDICES: usize = 256 * 3;
const TERRAIN_MAX_RUNS: usize = 8;

struct TerrainIndexBlock {
    first: usize,
    count: usize,
    bounds: Option<(Vec3, Vec3)>,
}

fn terrain_index_blocks(vertices: &[u8], indices: &[u32]) -> Vec<TerrainIndexBlock> {
    indices.chunks(TERRAIN_BLOCK_INDICES).enumerate().map(|(block, indices)| {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let valid = indices.iter().all(|&index| {
            let Some(start) = (index as usize).checked_mul(TERRAIN_STRIDE) else { return false };
            let Some(vertex) = vertices.get(start..start.saturating_add(12)) else { return false };
            let p = baked_position(vertex);
            if !p.is_finite() { return false; }
            lo = lo.min(p);
            hi = hi.max(p);
            true
        });
        // Keep a conservative margin for shader displacement and roundoff at clip boundaries.
        let pad = Vec3::splat(1.0);
        TerrainIndexBlock { first: block * TERRAIN_BLOCK_INDICES, count: indices.len(), bounds: valid.then_some((lo - pad, hi + pad)) }
    }).collect()
}

fn terrain_frustum(cam: &Camera) -> [Vec4; 6] {
    let vp = proj_vulkan(cam) * cam.view();
    let (x, y, z, w) = (vp.row(0), vp.row(1), vp.row(2), vp.row(3));
    // Official terrain uses reversed-Z Vulkan clip coordinates: 0 <= z <= w.
    [w + x, w - x, w + y, w - y, z, w - z]
}

struct TerrainIndexRuns {
    runs: [(usize, usize); TERRAIN_MAX_RUNS],
    len: usize,
}

impl TerrainIndexRuns {
    fn full(count: usize) -> Self {
        let mut result = Self { runs: [(0, 0); TERRAIN_MAX_RUNS], len: usize::from(count > 0) };
        result.runs[0] = (0, count);
        result
    }
}

fn terrain_visible_runs(blocks: &[TerrainIndexBlock], count: usize, planes: &[Vec4; 6]) -> TerrainIndexRuns {
    if planes.iter().any(|p| !p.is_finite()) { return TerrainIndexRuns::full(count); }
    let mut result = TerrainIndexRuns { runs: [(0, 0); TERRAIN_MAX_RUNS], len: 0 };
    let mut visible = 0;
    for block in blocks {
        if block.bounds.is_some_and(|(lo, hi)| !crate::camera::aabb_visible(planes, lo, hi)) { continue; }
        visible += block.count;
        if result.len > 0 && result.runs[result.len - 1].0 + result.runs[result.len - 1].1 == block.first {
            result.runs[result.len - 1].1 += block.count;
        } else {
            if result.len == TERRAIN_MAX_RUNS { return TerrainIndexRuns::full(count); }
            result.runs[result.len] = (block.first, block.count);
            result.len += 1;
        }
    }
    // Extra draw calls only pay off when at least one fifth of indices are avoided.
    if visible as u64 * 5 > count as u64 * 4 { TerrainIndexRuns::full(count) } else { result }
}

struct TerrainDrawBuffers {
    vao: WebGlVertexArrayObject,
    ibo: WebGlBuffer,
    indices: Vec<u32>,
    blocks: RefCell<Vec<TerrainIndexBlock>>,
}

impl TerrainDrawBuffers {
    fn new(gl: &GL, vbo: &WebGlBuffer, attrs: &[(u32, i32)], normal: Option<(u32, &WebGlBuffer)>, vertices: &[u8], indices: &[u32]) -> Self {
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(vbo));
        for &(loc, off) in attrs {
            if off == 0 {
                gl::attr(gl, loc, 3, GL::FLOAT, false, TERRAIN_STRIDE as i32, off);
            } else {
                gl::attr(gl, loc, 4, GL::UNSIGNED_BYTE, true, TERRAIN_STRIDE as i32, off);
            }
        }
        if let Some((loc, nbo)) = normal {
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(nbo));
            gl::attr(gl, loc, 4, GL::BYTE, true, 4, 0);
        }
        let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, indices);
        gl.bind_vertex_array(None);
        Self { vao, ibo, indices: indices.to_vec(), blocks: RefCell::new(terrain_index_blocks(vertices, indices)) }
    }

    fn update_bounds(&self, vertices: &[u8]) {
        *self.blocks.borrow_mut() = terrain_index_blocks(vertices, &self.indices);
    }

    fn draw(&self, gl: &GL, planes: Option<&[Vec4; 6]>) -> (u32, u64) {
        let blocks = self.blocks.borrow();
        let runs = match planes {
            Some(planes) => terrain_visible_runs(&blocks, self.indices.len(), planes),
            None => TerrainIndexRuns::full(self.indices.len()),
        };
        if runs.len == 0 { return (0, 0); }
        gl.bind_vertex_array(Some(&self.vao));
        let mut indices = 0;
        for &(first, count) in &runs.runs[..runs.len] {
            gl.draw_elements_with_i32(GL::TRIANGLES, count as i32, GL::UNSIGNED_INT, (first * 4) as i32);
            indices += count;
        }
        (runs.len as u32, indices as u64 / 3)
    }

    fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.ibo));
    }
}

fn terrain_cull_planes<'a>(shader: &str, planes: &'a [Vec4; 6]) -> Option<&'a [Vec4; 6]> {
    // UNDULATE displacement is not bounded by the static vertex AABB.
    // CloudShMesh can move vertically by 5.5 * u_cloudUndulationScale.
    if shader.starts_with("CloudSh") || shader.contains("Undulate") { None } else { Some(planes) }
}

#[cfg(test)]
mod terrain_visibility_tests {
    use super::*;

    fn planes() -> [Vec4; 6] {
        let p = Mat4::IDENTITY;
        [p.row(3) + p.row(0), p.row(3) - p.row(0), p.row(3) + p.row(1), p.row(3) - p.row(1), p.row(2), p.row(3) - p.row(2)]
    }

    fn blocks(visible: &[bool]) -> Vec<TerrainIndexBlock> {
        visible.iter().enumerate().map(|(i, &visible)| {
            let centre = if visible { Vec3::new(0.0, 0.0, 0.5) } else { Vec3::new(4.0, 0.0, 0.5) };
            TerrainIndexBlock { first: i * 768, count: 768, bounds: Some((centre - Vec3::splat(0.1), centre + Vec3::splat(0.1))) }
        }).collect()
    }

    #[test]
    fn undulate_surfaces_keep_all_indices_for_each_terrain_batch() {
        let p = planes();
        assert!(terrain_cull_planes("CloudShMesh", &p).is_none());
        assert!(terrain_cull_planes("CloudSh", &p).is_none());
        assert!(terrain_cull_planes("CloudFluffyUndulate", &p).is_none());
        assert!(terrain_cull_planes("GrassSh", &p).is_some());
        assert!(terrain_cull_planes("RockFaceSh", &p).is_some());
    }

    #[test]
    fn terrain_runs_merge_adjacent_indices_without_reordering() {
        let blocks = blocks(&[true, true, false, true, false, true, true, false]);
        let result = terrain_visible_runs(&blocks, blocks.len() * 768, &planes());
        assert_eq!(&result.runs[..result.len], &[(0, 1536), (2304, 768), (3840, 1536)]);
        let actual: Vec<_> = result.runs[..result.len].iter().flat_map(|&(first, count)| first..first + count).collect();
        let expected: Vec<_> = blocks.iter().filter(|block| block.bounds.unwrap().0.x < 1.0).flat_map(|b| b.first..b.first + b.count).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn terrain_runs_fallback_at_savings_and_fragmentation_limits() {
        let eighty = blocks(&[true, true, true, true, false]);
        let result = terrain_visible_runs(&eighty, 3840, &planes());
        assert_eq!(&result.runs[..result.len], &[(0, 3072)]);
        let ninety = blocks(&[true, true, true, true, true, true, true, true, true, false]);
        let result = terrain_visible_runs(&ninety, 7680, &planes());
        assert_eq!(&result.runs[..result.len], &[(0, 7680)]);
        let fragmented = blocks(&(0..18).map(|i| i % 2 == 0).collect::<Vec<_>>());
        let result = terrain_visible_runs(&fragmented, 18 * 768, &planes());
        assert_eq!(&result.runs[..result.len], &[(0, 18 * 768)]);
        let hidden = blocks(&[false, false]);
        assert_eq!(terrain_visible_runs(&hidden, 1536, &planes()).len, 0);
    }

    #[test]
    fn terrain_bounds_are_conservative_and_refresh_after_vertex_moves() {
        let vertex = |position: [f32; 3]| {
            let mut bytes = vec![0; TERRAIN_STRIDE];
            for (i, value) in position.iter().enumerate() { bytes[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes()); }
            bytes
        };
        let indices = vec![0; 769];
        let before = terrain_index_blocks(&vertex([0.0, 0.0, 0.5]), &indices);
        assert_eq!(before.len(), 2);
        assert_eq!((before[1].first, before[1].count), (768, 1));
        assert_eq!(terrain_visible_runs(&before, indices.len(), &planes()).runs[0], (0, indices.len()));
        let after = terrain_index_blocks(&vertex([3.0, 0.0, 0.5]), &indices);
        assert_eq!(terrain_visible_runs(&after, indices.len(), &planes()).len, 0);
        let edge = terrain_index_blocks(&vertex([2.0, 0.0, 0.5]), &indices);
        assert_eq!(terrain_visible_runs(&edge, indices.len(), &planes()).len, 1, "touching clip plane stays visible");
        let invalid = terrain_index_blocks(&vertex([f32::NAN, 0.0, 0.0]), &indices);
        assert_eq!(terrain_visible_runs(&invalid, indices.len(), &planes()).len, 1);
        let missing = terrain_index_blocks(&[], &indices);
        assert_eq!(terrain_visible_runs(&missing, indices.len(), &planes()).len, 1);
        let mut bad_planes = planes();
        bad_planes[0].x = f32::NAN;
        assert_eq!(terrain_visible_runs(&after, indices.len(), &bad_planes).len, 1);
    }

    #[test]
    fn terrain_frustum_uses_reversed_z_near_and_infinite_far() {
        let cam = Camera::default();
        let p = terrain_frustum(&cam);
        let inv = cam.view().inverse();
        let visible = |point: Vec3| {
            let world = inv.transform_point3(point);
            crate::camera::aabb_visible(&p, world, world)
        };
        assert!(visible(Vec3::new(0.0, 0.0, -10.0)));
        assert!(visible(Vec3::new(0.0, 0.0, -1.0e6)));
        assert!(!visible(Vec3::new(0.0, 0.0, 1.0)));
        assert!(!visible(Vec3::new(0.0, 0.0, -0.00001)));
        assert!(!visible(Vec3::new(1000.0, 0.0, -10.0)));
    }
}

struct MaterialDraw {
    material: u8,
    shader: String,
    /// sampler → image name (lower-case key into the texture map)
    textures: Vec<(String, String)>,
    base: TerrainDrawBuffers,
    copy: Option<(TerrainDrawBuffers, WebGlBuffer)>,
    clay: Option<(TerrainDrawBuffers, WebGlBuffer)>,
    attrs: Vec<(u32, i32)>,
    normal_loc: Option<u32>,
    nbo: WebGlBuffer,
    vs_obj: Option<WebGlBuffer>,
    fs_obj: Option<WebGlBuffer>,
}

struct TerrainPreviewBuffers {
    mesh: Rc<TerrainClayMesh>,
    vbo: WebGlBuffer,
    depth: Option<TerrainDrawBuffers>,
    materials: HashMap<u8, (TerrainDrawBuffers, WebGlBuffer)>,
}

impl TerrainPreviewBuffers {
    fn free(self, gl: &GL) {
        if let Some(depth) = self.depth { depth.free(gl); }
        for (_, (buffers, normals)) in self.materials {
            buffers.free(gl);
            gl.delete_buffer(Some(&normals));
        }
        gl.delete_buffer(Some(&self.vbo));
    }
}

/// Terrain rendered with the official TerrainMats shaders.
pub struct OfficialTerrain {
    depth: Option<TerrainDrawBuffers>,
    depth_attrs: Vec<(u32, i32)>,
    vbo: WebGlBuffer,
    copy_depth: Option<TerrainDrawBuffers>,
    copy_vbo: Option<WebGlBuffer>,
    copies: Vec<TerrainCopy>,
    clay_depth: Option<TerrainDrawBuffers>,
    clay_vbo: Option<WebGlBuffer>,
    draws: Vec<MaterialDraw>,
    preview: RefCell<Option<TerrainPreviewBuffers>>,
}

/// Engine terrain material entry (semantics.json `terrain.materials`, reverse-engineered
/// from Sky.exe), or the default entry.
pub fn material_entry(sem: &Value, id: u8) -> &Value {
    let m = &sem["terrain"]["materials"][id.to_string()];
    if m.is_object() {
        m
    } else {
        &sem["terrain"]["default"]
    }
}

/// Which official shader draws a terrain material.
pub fn shader_for_material(sem: &Value, id: u8) -> String {
    let s = material_entry(sem, id)["shader"].as_str().unwrap_or("RockFaceSh");
    // The material table names `CloudSh` (material 80), but ShaderDefs.lua only
    // defines `CloudShMesh` (Terrain.vert/.frag, CLOUD UNDULATE MESH), the same
    // terrain shader with the cloud path. EXPERIMENT: use it for the terrain's
    // cloud material; the engine's own mapping is not confirmed yet.
    if s == "CloudSh" { "CloudShMesh".to_string() } else { s.to_string() }
}

/// (sampler, image) pairs the engine binds for a terrain material.
pub fn material_textures(sem: &Value, id: u8) -> Vec<(String, String)> {
    material_entry(sem, id)["textures"]
        .as_object()
        .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|i| (k.clone(), i.to_string()))).collect())
        .unwrap_or_default()
}

impl OfficialTerrain {
    /// Shaders this level's terrain needs (depth + one per material family).
    pub fn required_shaders(p: &LevelPayload, sem: &Value) -> Vec<String> {
        let mut v: Vec<String> = p.terrain.materials.iter().map(|m| shader_for_material(sem, m.material)).collect();
        v.push(sem["terrain"]["depthShader"]["name"].as_str().unwrap_or("TerrainDepth").to_string());
        v.sort();
        v.dedup();
        v
    }

    pub fn build(gl: &GL, p: &LevelPayload, sem: &Value, programs: &HashMap<String, GlProgram>) -> Result<OfficialTerrain, String> {
        let t = &p.terrain;
        let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &t.vertices);
        // Cloud-only triangles must leave depth clear for volumetric clouds.
        let all: Vec<u32> = (0..t.chunks.len() as u32).flat_map(|i| terrain_copy_indices(t, i)).flatten().collect();
        let depth_name = sem["terrain"]["depthShader"]["name"].as_str().unwrap_or("TerrainDepth");
        let depth_program = programs.get(depth_name);
        let depth_attrs: Vec<_> = depth_program.and_then(|prog| prog.attrib(1)).map(|loc| (loc, 0)).into_iter().collect();
        let depth = depth_program.map(|_| TerrainDrawBuffers::new(gl, &vbo, &depth_attrs, None, &t.vertices, &all));
        let table = sky_formats::level::terrain_material_table(&p.materials);
        let mut draws = Vec::new();
        for m in &t.materials {
            let shader = shader_for_material(sem, m.material);
            let Some(prog) = programs.get(&shader) else { continue };
            let attrs: Vec<_> = [(1u8, 0), (13, 24), (14, 28), (15, 32)].into_iter()
                .filter_map(|(id, offset)| prog.attrib(id).map(|loc| (loc, offset))).collect();
            let nbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.normals);
            let normal_loc = prog.attrib(3);
            let base_draw = TerrainDrawBuffers::new(gl, &vbo, &attrs, normal_loc.map(|loc| (loc, &nbo)), &t.vertices, &m.indices);

            // Per-object blocks for this material.
            let base = table[m.material as usize].map(|i| &p.materials[i]);
            let color = material_color(sem, m.material, base);
            let vs_obj = prog.block_named(0, "PerObjectUniforms").map(|(_, b, size)| {
                let mut u = UboData::new(b, *size);
                write_material(&mut u, color, sem, m.material, t.bounds_min, t.bounds_max);
                let buf = gl.create_buffer().unwrap();
                u.upload(gl, &buf);
                buf
            });
            let fs_obj = prog.block_named(1, "PerObjectUniforms").map(|(_, b, size)| {
                let mut u = UboData::new(b, *size);
                write_material(&mut u, color, sem, m.material, t.bounds_min, t.bounds_max);
                let buf = gl.create_buffer().unwrap();
                u.upload(gl, &buf);
                buf
            });
            let textures = material_textures(sem, m.material).into_iter().map(|(s, i)| (s, i.to_ascii_lowercase())).collect();
            draws.push(MaterialDraw { material: m.material, shader, textures, base: base_draw, copy: None, clay: None, attrs, normal_loc, nbo, vs_obj, fs_obj });
        }
        let order: Vec<String> = sem["terrain"]["drawOrder"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        draws.sort_by_key(|d| order.iter().position(|o| *o == d.shader).unwrap_or(99));
        Ok(OfficialTerrain {
            depth,
            depth_attrs,
            vbo,
            copy_depth: None,
            copy_vbo: None,
            copies: Vec::new(),
            clay_depth: None,
            clay_vbo: None,
            draws,
            preview: RefCell::new(None),
        })
    }

    /// Replace authored topology for all stock depth/material/cloud terrain passes.
    pub fn set_source_terrain(&mut self, gl: &GL, source: &TerrainData) {
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.vbo));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &source.vertices, GL::DYNAMIC_DRAW);
        if let Some(old) = self.depth.take() {
            old.free(gl);
            let indices: Vec<_> = (0..source.chunks.len() as u32).flat_map(|id| terrain_copy_indices(source, id)).flatten().collect();
            self.depth = Some(TerrainDrawBuffers::new(gl, &self.vbo, &self.depth_attrs, None, &source.vertices, &indices));
        }
        for draw in &mut self.draws {
            let material = source.materials.iter().find(|m| m.material == draw.material);
            let indices = material.map_or(&[][..], |m| m.indices.as_slice());
            let normals = material.map_or(&[][..], |m| m.normals.as_slice());
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&draw.nbo));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, normals, GL::DYNAMIC_DRAW);
            let next = TerrainDrawBuffers::new(gl, &self.vbo, &draw.attrs, draw.normal_loc.map(|loc| (loc, &draw.nbo)), &source.vertices, indices);
            std::mem::replace(&mut draw.base, next).free(gl);
        }
    }

    /// Rebuild the separate draw batch from the currently loaded map's original terrain.
    pub fn set_terrain_copies(&mut self, gl: &GL, source: &TerrainData, copies: &[TerrainCopy]) {
        // The baked source is fixed for the lifetime of this level renderer.
        if self.copies == copies {
            return;
        }
        self.copies.clear();
        self.copies.extend_from_slice(copies);
        self.free_terrain_copies(gl);
        if copies.is_empty() {
            return;
        }
        let batch = TerrainCopyBatch::build(source, copies);
        if batch.indices.is_empty() {
            return;
        }
        let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &batch.vertices);
        if self.depth.is_some() {
            self.copy_depth = Some(TerrainDrawBuffers::new(gl, &vbo, &self.depth_attrs, None, &batch.vertices, &batch.indices));
        }
        for draw in &mut self.draws {
            let Some(indices) = batch.materials.get(&draw.material) else { continue };
            let Some(material) = source.materials.iter().find(|m| m.material == draw.material) else { continue };
            let normals: Vec<u8> = batch.source_vertices.iter().flat_map(|&index| {
                let start = index as usize * 4;
                material.normals[start..start + 4].iter().copied()
            }).collect();
            let nbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &normals);
            let buffers = TerrainDrawBuffers::new(gl, &vbo, &draw.attrs, draw.normal_loc.map(|loc| (loc, &nbo)), &batch.vertices, indices);
            draw.copy = Some((buffers, nbo));
        }
        self.copy_vbo = Some(vbo);
    }

    /// Upload the generated world-space surface to the stock depth and material passes.
    pub fn set_terrain_clay(&mut self, gl: &GL, mesh: &TerrainClayMesh) {
        self.free_terrain_clay(gl);
        if mesh.indices.is_empty() {
            return;
        }
        let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.vertices);
        if self.depth.is_some() {
            self.clay_depth = Some(TerrainDrawBuffers::new(gl, &vbo, &self.depth_attrs, None, &mesh.vertices, &mesh.indices));
        }
        for draw in &mut self.draws {
            let Some(indices) = mesh.materials.get(&draw.material) else { continue };
            let nbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.normals(draw.material));
            let buffers = TerrainDrawBuffers::new(gl, &vbo, &draw.attrs, draw.normal_loc.map(|loc| (loc, &nbo)), &mesh.vertices, indices);
            draw.clay = Some((buffers, nbo));
        }
        self.clay_vbo = Some(vbo);
    }

    fn free_terrain_clay(&mut self, gl: &GL) {
        if let Some(depth) = self.clay_depth.take() {
            depth.free(gl);
        }
        for draw in &mut self.draws {
            if let Some((buffers, normals)) = draw.clay.take() {
                buffers.free(gl);
                gl.delete_buffer(Some(&normals));
            }
        }
        if let Some(vbo) = self.clay_vbo.take() {
            gl.delete_buffer(Some(&vbo));
        }
    }

    fn free_terrain_copies(&mut self, gl: &GL) {
        if let Some(depth) = self.copy_depth.take() {
            depth.free(gl);
        }
        for draw in &mut self.draws {
            if let Some((buffers, normals)) = draw.copy.take() {
                buffers.free(gl);
                gl.delete_buffer(Some(&normals));
            }
        }
        if let Some(vbo) = self.copy_vbo.take() {
            gl.delete_buffer(Some(&vbo));
        }
    }
    /// Upload the same positions for the official depth and material passes.
    pub fn set_terrain_vertices(&self, gl: &GL, source: &TerrainData, vertices: &[u8]) {
        if vertices.len() != source.vertices.len() {
            return;
        }
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.vbo));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, vertices, GL::DYNAMIC_DRAW);
        if let Some(depth) = &self.depth { depth.update_bounds(vertices); }
        for draw in &self.draws { draw.base.update_bounds(vertices); }
        let original = std::ptr::eq(vertices, source.vertices.as_slice());
        let mut normals = Vec::new();
        for draw in &self.draws {
            let Some(material) = source.materials.iter().find(|m| m.material == draw.material) else { continue };
            let data = if original {
                material.normals.as_slice()
            } else {
                normals.clone_from(&material.normals);
                for (normal, vertex) in normals.chunks_exact_mut(4).zip(vertices.chunks_exact(TERRAIN_STRIDE)) {
                    normal[..3].copy_from_slice(&vertex[12..15]);
                }
                normals.as_slice()
            };
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&draw.nbo));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, data, GL::DYNAMIC_DRAW);
        }
    }

    pub fn material_count(&self) -> usize {
        self.draws.len()
    }

    /// Bind a program's sampler units: the material's engine-bound images, else fallbacks.
    fn bind_textures(gl: &GL, prog: &GlProgram, draw: &MaterialDraw, textures: &HashMap<String, WebGlTexture>, fallback: &WebGlTexture, cube: &WebGlTexture, light_tiles: &crate::light_tiles::LightTiles) {
        for (name, unit) in &prog.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            if name == "u_probeCube" {
                gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(cube));
                continue;
            }
            let tex = light_tiles.texture(name).or_else(|| draw.textures.iter().find(|(s, _)| s == name).and_then(|(_, img)| textures.get(img))).unwrap_or(fallback);
            gl.bind_texture(GL::TEXTURE_2D, Some(tex));
        }
    }

    /// Draw into the current framebuffer (Vulkan orientation). Returns (draw calls, triangles).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        gl: &GL,
        programs: &HashMap<String, GlProgram>,
        common: &mut TerrainUniforms,
        cam: &Camera,
        env: &Environment,
        time: f32,
        size: (i32, i32),
        textures: &HashMap<String, WebGlTexture>,
        fallback: &WebGlTexture,
        cube: &WebGlTexture,
        sem: &Value,
        light_tiles: &crate::light_tiles::LightTiles,
    ) -> (u32, u64) {
        self.draw_passes(gl, programs, common, cam, env, time, size, textures, fallback, cube, sem, light_tiles, None)
    }

    pub fn has_grass_brush(&self, programs: &HashMap<String, GlProgram>, textures: &HashMap<String, WebGlTexture>) -> bool {
        self.depth.is_some() && self.draws.iter().any(|d| {
            crate::terrain_edits::is_grass_material(d.material) && d.shader.starts_with("GrassSh")
                && programs.contains_key(&d.shader) && d.textures.iter().all(|(_, image)| textures.contains_key(image))
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_passes(
        &self, gl: &GL, programs: &HashMap<String, GlProgram>, common: &mut TerrainUniforms,
        cam: &Camera, env: &Environment, time: f32, size: (i32, i32),
        textures: &HashMap<String, WebGlTexture>, fallback: &WebGlTexture, cube: &WebGlTexture,
        sem: &Value, light_tiles: &crate::light_tiles::LightTiles, preview: Option<&Rc<TerrainClayMesh>>,
    ) -> (u32, u64) {
        if let Some(mesh) = preview {
            let mut cached = self.preview.borrow_mut();
            if cached.as_ref().is_none_or(|cache| !Rc::ptr_eq(&cache.mesh, mesh)) {
                if let Some(old) = cached.take() { old.free(gl); }
                let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.vertices);
                let depth = self.depth.as_ref().map(|_| TerrainDrawBuffers::new(gl, &vbo, &self.depth_attrs, None, &mesh.vertices, &mesh.indices));
                let mut materials = HashMap::new();
                for draw in &self.draws {
                    let Some(indices) = mesh.materials.get(&draw.material) else { continue };
                    let normals = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh.normals(draw.material));
                    let buffers = TerrainDrawBuffers::new(gl, &vbo, &draw.attrs, draw.normal_loc.map(|loc| (loc, &normals)), &mesh.vertices, indices);
                    materials.insert(draw.material, (buffers, normals));
                }
                *cached = Some(TerrainPreviewBuffers { mesh: Rc::clone(mesh), vbo, depth, materials });
            }
        }
        let cached = self.preview.borrow();
        let preview_buffers = preview.and_then(|_| cached.as_ref());
        let mut calls = 0;
        let mut tris = 0u64;
        let planes = terrain_frustum(cam);
        let viewport = [size.0 as f32, size.1 as f32, 1.0 / size.0 as f32, 1.0 / size.1 as f32];
        let mut bind_common = |prog: &GlProgram| {
            use std::collections::hash_map::Entry;
            let uniforms = match common.0.entry(prog.name.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let Ok(uniforms) = ProgramUniforms::new_filtered(gl, prog, |name| {
                        matches!(name, "PerFrameUniforms" | "PerPassUniforms")
                    }) else {
                        return false;
                    };
                    entry.insert(uniforms)
                }
            };
            uniforms.bind(gl, |name, block| match name {
                "PerFrameUniforms" => fill_frame(block, cam, env, time, viewport[0], viewport[1]),
                "PerPassUniforms" => block.set("u_viewportSize", &viewport),
                _ => {}
            });
            true
        };

        // 1. Depth prepass with the official TerrainDepth shader.
        let depth_name = sem["terrain"]["depthShader"]["name"].as_str().unwrap_or("TerrainDepth");
        if let (Some(prog), Some(depth)) = (programs.get(depth_name), &self.depth) {
            crate::gl::use_program(&gl, Some(&prog.program));
            if !bind_common(prog) { return (0, 0); }
            // TerrainDepth outputs zero. Seed covered RGB so fractional
            // material weights do not reveal the scene background.
            gl.disable(GL::BLEND);
            gl.color_mask(true, true, true, false);
            gl.enable(GL::DEPTH_TEST);
            gl.depth_func(GL::GREATER);
            gl.depth_mask(true);
            for depth in (preview.is_none()).then_some(depth).into_iter().chain(self.copy_depth.iter().chain(&self.clay_depth).filter(|_| preview.is_none())) {
                calls += depth.draw(gl, Some(&planes)).0;
            }
            if let Some(buffers) = preview_buffers.and_then(|cache| cache.depth.as_ref()) {
                calls += buffers.draw(gl, Some(&planes)).0;
            }
        }

        // 2. Each material as a blended overlay at equal depth. The scene alpha
        //    is NOT written: FogUpsample reads opaque.w as "draw this surface
        //    over clouds that are in front of it" (mix(cloud, opaque, w·[cloud
        //    in front])), so ordinary ground must leave it 0 or clouds turn
        //    see-through.
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        gl.color_mask(true, true, true, false);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(self.depth.is_none());
        for d in &self.draws {
            let Some(prog) = programs.get(&d.shader) else { continue };
            crate::gl::use_program(&gl, Some(&prog.program));
            prog.bind_render_options(gl);
            if !bind_common(prog) { continue; }
            if let (Some((st, b, _)), Some(buf)) = (prog.block_named(0, "PerObjectUniforms"), &d.vs_obj) {
                crate::gl::bind_ubo_base(&gl, st * SLOT_STRIDE + b.binding, Some(buf));
            }
            if let (Some((st, b, _)), Some(buf)) = (prog.block_named(1, "PerObjectUniforms"), &d.fs_obj) {
                crate::gl::bind_ubo_base(&gl, st * SLOT_STRIDE + b.binding, Some(buf));
            }
            Self::bind_textures(gl, prog, d, textures, fallback, cube, light_tiles);
            // Terrain VAOs have no vertex colour: feed CloudShMesh's a_color as white.
            if let Some(&(_, _, loc)) = prog.attribs.iter().find(|a| a.1 == "a_color") {
                gl.vertex_attrib4f(loc, 1.0, 1.0, 1.0, 1.0);
            }
            let cull_planes = terrain_cull_planes(&d.shader, &planes);
            for buffers in std::iter::once(&d.base).chain(d.copy.iter().chain(&d.clay).map(|(buffers, _)| buffers)).filter(|_| preview.is_none()) {
                let (draws, triangles) = buffers.draw(gl, cull_planes);
                calls += draws;
                tris += triangles;
            }
            if let Some((buffers, _)) = preview_buffers.and_then(|cache| cache.materials.get(&d.material)) {
                let (draws, triangles) = buffers.draw(gl, cull_planes);
                calls += draws;
                tris += triangles;
            }
        }
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.bind_vertex_array(None);
        (calls, tris)
    }

    pub fn free(mut self, gl: &GL) {
        self.free_terrain_copies(gl);
        self.free_terrain_clay(gl);
        if let Some(preview) = self.preview.get_mut().take() { preview.free(gl); }
        gl.delete_buffer(Some(&self.vbo));
        if let Some(depth) = self.depth {
            depth.free(gl);
        }
        for d in self.draws {
            d.base.free(gl);
            gl.delete_buffer(Some(&d.nbo));
            for b in [d.vs_obj, d.fs_obj].into_iter().flatten() {
                gl.delete_buffer(Some(&b));
            }
        }
    }
}

/// Engine colour of a terrain material; a level's LevelMaterial.baseColor replaces
/// it when the level sets one (anything other than white).
pub fn material_color(sem: &Value, id: u8, level: Option<&LevelMaterial>) -> [f32; 3] {
    if let Some(m) = level {
        let c = m.base_color;
        if (c[0] - 1.0).abs() > 1e-3 || (c[1] - 1.0).abs() > 1e-3 || (c[2] - 1.0).abs() > 1e-3 {
            return [c[0], c[1], c[2]];
        }
    }
    let e = &material_entry(sem, id)["color"];
    match e.as_array() {
        Some(a) if a.len() == 3 => [a[0].as_f64().unwrap_or(1.0) as f32, a[1].as_f64().unwrap_or(1.0) as f32, a[2].as_f64().unwrap_or(1.0) as f32],
        _ => [1.0, 1.0, 1.0],
    }
}

/// Per-material `u_matMetalness` / `u_matRoughness` / `u_matUvScale`
/// (material struct +0x84 / +0x88 / +0x8C, Sky.exe sub_140F65D00), falling
/// back to the semantics defaults.
pub fn material_surface(sem: &Value, id: u8) -> (f32, f32, f32) {
    let po = &sem["terrain"]["perObject"];
    let e = material_entry(sem, id);
    let get = |k: &str, d: &str, def: f64| e[k].as_f64().or_else(|| po[d]["value"].as_f64()).unwrap_or(def) as f32;
    (get("metalness", "u_matMetalness", 0.0), get("roughness", "u_matRoughness", 0.5), get("uvScale", "u_matUvScale", 1.0))
}

fn write_material(u: &mut UboData, c: [f32; 3], sem: &Value, id: u8, bmin: [f32; 3], bmax: [f32; 3]) {
    let (metal, rough, uv) = material_surface(sem, id);
    u.set("u_matColor", &c);
    u.set("u_matUvScale", &[uv]);
    u.set("u_matMetalness", &[metal]);
    u.set("u_matRoughness", &[rough]);
    if u.has("u_worldToLevel") {
        // World → normalised level coordinates (0..1 over the terrain bounds).
        let lo = Vec3::from(bmin);
        let size = (Vec3::from(bmax) - lo).max(Vec3::splat(1.0));
        let m = Mat4::from_scale(Vec3::ONE / size) * Mat4::from_translation(-lo);
        u.set_mat4("u_worldToLevel", &m);
    }
}

/// Every image the engine binds for the terrain materials present in this level.
pub fn terrain_texture_images(sem: &Value, p: &LevelPayload) -> Vec<String> {
    let mut v: Vec<String> = p.terrain.materials.iter().flat_map(|m| material_textures(sem, m.material)).map(|(_, i)| i).collect();
    if p.ocean.is_some() {
        v.push(crate::clouds::OCEAN_NORMAL.to_string());
    }
    v.sort();
    v.dedup();
    v
}
