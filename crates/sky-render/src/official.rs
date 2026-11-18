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

use std::collections::{BTreeMap, HashMap};

use glam::{Mat4, Vec3, Vec4};
use serde_json::Value;
use sky_formats::level::LevelMaterial;
use sky_spirv::{Program, UboBinding};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::payload::LevelPayload;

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
        let fs_src = if name == "SandSh" && mode >= 20 && p.fs.source.contains("o_frag0 = _2322;") {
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
        let program = gl::program(gl, &p.vs.source, &fs_src).map_err(|e| format!("{name}: {e}"))?;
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
        gl.use_program(Some(&program));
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
        Ok(GlProgram { name: name.to_string(), program, blocks, samplers, sampler_kinds, attribs })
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
}

impl UboData {
    pub fn new(b: &UboBinding, size: i32) -> UboData {
        UboData { bytes: vec![0; size.max(16) as usize], offsets: b.members.iter().map(|(n, o)| (n.clone(), *o)).collect() }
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
    pub fn set_mat4(&mut self, name: &str, m: &Mat4) {
        self.set(name, &m.to_cols_array());
    }
    /// Set a material parameter, clipped to the member's size in the block.
    pub fn set_material_param(&mut self, name: &str, values: &[f32]) {
        let Some(&offset) = self.offsets.get(name) else { return };
        let end = self.offsets.values().copied().filter(|&other| other > offset).min().unwrap_or(self.bytes.len() as u32);
        let count = ((end.saturating_sub(offset)) / 4) as usize;
        self.set(name, &values[..values.len().min(count)]);
    }
    pub fn upload(&self, gl: &GL, buf: &WebGlBuffer) {
        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(buf));
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &self.bytes, GL::DYNAMIC_DRAW);
    }
}

/// All uniform blocks of one program in a single buffer, one aligned slice per block.
pub(crate) struct ProgramUniforms {
    buffer: WebGlBuffer,
    blocks: Vec<(u32, usize, String, UboData)>,
    bytes: Vec<u8>,
}

impl ProgramUniforms {
    pub(crate) fn new(gl: &GL, program: &GlProgram) -> Result<Self, String> {
        let alignment = gl.get_parameter(GL::UNIFORM_BUFFER_OFFSET_ALIGNMENT).ok().and_then(|v| v.as_f64()).unwrap_or(256.0).max(1.0) as usize;
        let mut length: usize = 0;
        let blocks = program
            .blocks
            .iter()
            .map(|(stage, block, size)| {
                let offset = length.div_ceil(alignment) * alignment;
                let data = UboData::new(block, *size);
                length = offset + data.bytes.len();
                (stage * SLOT_STRIDE + block.binding, offset, block.ref_name.clone(), data)
            })
            .collect();
        Ok(Self { buffer: gl.create_buffer().ok_or("uniform buffer allocation failed")?, blocks, bytes: vec![0; length] })
    }

    pub(crate) fn bind(&mut self, gl: &GL, mut fill: impl FnMut(&str, &mut UboData)) {
        for (_, offset, name, block) in &mut self.blocks {
            fill(name, block);
            self.bytes[*offset..*offset + block.bytes.len()].copy_from_slice(&block.bytes);
        }
        if !self.bytes.is_empty() {
            gl.bind_buffer(GL::UNIFORM_BUFFER, Some(&self.buffer));
            gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &self.bytes, GL::DYNAMIC_DRAW);
            for (slot, offset, _, block) in &self.blocks {
                gl.bind_buffer_range_with_i32_and_i32(GL::UNIFORM_BUFFER, *slot, Some(&self.buffer), *offset as i32, block.bytes.len() as i32);
            }
        }
    }

    pub(crate) fn free(self, gl: &GL) {
        gl.delete_buffer(Some(&self.buffer));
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
    u.set("u_unitHeightFrac", &[1.0]);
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

struct MaterialDraw {
    material: u8,
    shader: String,
    /// sampler → image name (lower-case key into the texture map)
    textures: Vec<(String, String)>,
    vao: WebGlVertexArrayObject,
    ibo: WebGlBuffer,
    nbo: WebGlBuffer,
    count: i32,
    vs_obj: Option<WebGlBuffer>,
    fs_obj: Option<WebGlBuffer>,
}

/// Terrain rendered with the official TerrainMats shaders.
pub struct OfficialTerrain {
    depth_vao: Option<WebGlVertexArrayObject>,
    vbo: WebGlBuffer,
    all_ibo: WebGlBuffer,
    all_count: i32,
    draws: Vec<MaterialDraw>,
    pass_buf: WebGlBuffer,
    pub frame_buf: WebGlBuffer,
    order: Vec<String>,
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
        // Terrain-only indices for the depth prepass. Triangles painted only
        // by the cloud material (80, `CloudSh`) are left out: no surface shader
        // exists for it (ShaderDefs has only CloudShMesh); in the game those
        // regions are the volumetric clouds, so their depth must not occlude them.
        let solid = |v: u32| -> bool {
            let o = v as usize * 36;
            let Some(vx) = t.vertices.get(o..o + 36) else { return true };
            (0..4).any(|k| vx[20 + k] > 0 && vx[16 + k] != sky_render_cloud_material())
        };
        let mut all: Vec<u32> = Vec::new();
        for c in t.chunks.iter().filter(|c| !c.extra) {
            for tri in t.indices[c.index_start as usize..(c.index_start + c.index_count) as usize].chunks_exact(3) {
                if tri.iter().any(|&v| solid(v)) {
                    all.extend_from_slice(tri);
                }
            }
        }
        let all_ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &all);
        let depth_name = sem["terrain"]["depthShader"]["name"].as_str().unwrap_or("TerrainDepth");
        let depth_vao = programs.get(depth_name).map(|prog| {
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&vbo));
            if let Some(loc) = prog.attrib(1) {
                gl::attr(gl, loc, 3, GL::FLOAT, false, 36, 0);
            }
            gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&all_ibo));
            gl.bind_vertex_array(None);
            vao
        });
        let table = sky_formats::level::terrain_material_table(&p.materials);
        let mut draws = Vec::new();
        for m in &t.materials {
            let shader = shader_for_material(sem, m.material);
            let Some(prog) = programs.get(&shader) else { continue };
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&vbo));
            for (sem_id, off) in [(1u8, 0), (13, 24), (14, 28), (15, 32)] {
                if let Some(loc) = prog.attrib(sem_id) {
                    if sem_id == 1 {
                        gl::attr(gl, loc, 3, GL::FLOAT, false, 36, off);
                    } else {
                        gl::attr(gl, loc, 4, GL::UNSIGNED_BYTE, true, 36, off);
                    }
                }
            }
            let nbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.normals);
            if let Some(loc) = prog.attrib(3) {
                gl::attr(gl, loc, 4, GL::BYTE, true, 4, 0);
            }
            let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &m.indices);
            gl.bind_vertex_array(None);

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
            draws.push(MaterialDraw { material: m.material, shader, textures, vao, ibo, nbo, count: m.indices.len() as i32, vs_obj, fs_obj });
        }
        let order: Vec<String> = sem["terrain"]["drawOrder"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        draws.sort_by_key(|d| order.iter().position(|o| *o == d.shader).unwrap_or(99));
        Ok(OfficialTerrain {
            depth_vao,
            vbo,
            all_ibo,
            all_count: all.len() as i32,
            draws,
            pass_buf: gl.create_buffer().unwrap(),
            frame_buf: gl.create_buffer().unwrap(),
            order,
        })
    }

    pub fn material_count(&self) -> usize {
        self.draws.len()
    }

    /// Bind a program's sampler units: the material's engine-bound images, else fallbacks.
    fn bind_textures(gl: &GL, prog: &GlProgram, draw: &MaterialDraw, textures: &HashMap<String, WebGlTexture>, fallback: &WebGlTexture, cube: &WebGlTexture) {
        for (name, unit) in &prog.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            if name == "u_probeCube" {
                gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(cube));
                continue;
            }
            let tex = draw.textures.iter().find(|(s, _)| s == name).and_then(|(_, img)| textures.get(img)).unwrap_or(fallback);
            gl.bind_texture(GL::TEXTURE_2D, Some(tex));
        }
    }

    /// Draw into the current framebuffer (Vulkan orientation). Returns (draw calls, triangles).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        gl: &GL,
        programs: &HashMap<String, GlProgram>,
        frame: &mut Option<UboData>,
        cam: &Camera,
        env: &Environment,
        time: f32,
        size: (i32, i32),
        textures: &HashMap<String, WebGlTexture>,
        fallback: &WebGlTexture,
        cube: &WebGlTexture,
        sem: &Value,
    ) -> (u32, u64) {
        let mut calls = 0;
        let mut tris = 0u64;
        // PerFrameUniforms: same layout for every program; take it from the first one.
        if frame.is_none() {
            if let Some((_, b, sz)) = programs.values().find_map(|p| p.block_named(0, "PerFrameUniforms").or_else(|| p.block_named(1, "PerFrameUniforms"))) {
                *frame = Some(UboData::new(b, *sz));
            }
        }
        let Some(fu) = frame.as_mut() else { return (0, 0) };
        fill_frame(fu, cam, env, time, size.0 as f32, size.1 as f32);
        fu.upload(gl, &self.frame_buf);
        let pass = [size.0 as f32, size.1 as f32, 1.0 / size.0 as f32, 1.0 / size.1 as f32];
        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(&self.pass_buf));
        let pass_bytes: Vec<u8> = pass.iter().flat_map(|v| v.to_le_bytes()).collect();
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &pass_bytes, GL::DYNAMIC_DRAW);

        let bind_common = |prog: &GlProgram| {
            for (stage, b, _) in &prog.blocks {
                let slot = stage * SLOT_STRIDE + b.binding;
                match b.ref_name.as_str() {
                    "PerFrameUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf)),
                    "PerPassUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.pass_buf)),
                    _ => {}
                }
            }
        };

        // 1. Depth prepass with the official TerrainDepth shader.
        let depth_name = sem["terrain"]["depthShader"]["name"].as_str().unwrap_or("TerrainDepth");
        if let (Some(prog), Some(vao)) = (programs.get(depth_name), &self.depth_vao) {
            gl.use_program(Some(&prog.program));
            bind_common(prog);
            gl.color_mask(false, false, false, false);
            gl.enable(GL::DEPTH_TEST);
            gl.depth_func(GL::GREATER);
            gl.depth_mask(true);
            gl.bind_vertex_array(Some(vao));
            gl.draw_elements_with_i32(GL::TRIANGLES, self.all_count, GL::UNSIGNED_INT, 0);
            gl.color_mask(true, true, true, true);
            calls += 1;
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
        gl.depth_mask(self.depth_vao.is_none());
        for d in &self.draws {
            let Some(prog) = programs.get(&d.shader) else { continue };
            gl.use_program(Some(&prog.program));
            bind_common(prog);
            if let (Some((st, b, _)), Some(buf)) = (prog.block_named(0, "PerObjectUniforms"), &d.vs_obj) {
                gl.bind_buffer_base(GL::UNIFORM_BUFFER, st * SLOT_STRIDE + b.binding, Some(buf));
            }
            if let (Some((st, b, _)), Some(buf)) = (prog.block_named(1, "PerObjectUniforms"), &d.fs_obj) {
                gl.bind_buffer_base(GL::UNIFORM_BUFFER, st * SLOT_STRIDE + b.binding, Some(buf));
            }
            Self::bind_textures(gl, prog, d, textures, fallback, cube);
            gl.bind_vertex_array(Some(&d.vao));
            // Terrain has no vertex colour: feed CloudShMesh's a_color as white.
            if let Some(&(_, _, loc)) = prog.attribs.iter().find(|a| a.1 == "a_color") {
                gl.disable_vertex_attrib_array(loc);
                gl.vertex_attrib4f(loc, 1.0, 1.0, 1.0, 1.0);
            }
            gl.draw_elements_with_i32(GL::TRIANGLES, d.count, GL::UNSIGNED_INT, 0);
            calls += 1;
            tris += d.count as u64 / 3;
        }
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.bind_vertex_array(None);
        let _ = (&self.order, &self.all_ibo, &self.vbo);
        let _ = self.draws.iter().map(|d| (d.material, &d.ibo, &d.nbo)).count();
        (calls, tris)
    }

    pub fn free(self, gl: &GL) {
        gl.delete_buffer(Some(&self.vbo));
        gl.delete_buffer(Some(&self.all_ibo));
        gl.delete_buffer(Some(&self.pass_buf));
        gl.delete_buffer(Some(&self.frame_buf));
        if let Some(v) = &self.depth_vao {
            gl.delete_vertex_array(Some(v));
        }
        for d in self.draws {
            gl.delete_vertex_array(Some(&d.vao));
            gl.delete_buffer(Some(&d.ibo));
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

fn sky_render_cloud_material() -> u8 {
    crate::clouds::CLOUD_MATERIAL
}
