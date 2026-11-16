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

pub const SLOT_STRIDE: u32 = 8;

pub struct GlProgram {
    pub name: String,
    pub program: WebGlProgram,
    /// (stage 0=vs 1=fs, binding, block info, GL data size)
    pub blocks: Vec<(u32, UboBinding, i32)>,
    /// sampler uniform name → texture unit
    pub samplers: Vec<(String, u32)>,
    /// attribute semantic → location
    pub attribs: Vec<(u8, String, u32)>,
}

impl GlProgram {
    pub fn build(gl: &GL, name: &str, p: &Program) -> Result<GlProgram, String> {
        let program = gl::program(gl, &p.vs.source, &p.fs.source).map_err(|e| format!("{name}: {e}"))?;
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
        for s in p.vs.samplers.iter().chain(p.fs.samplers.iter()) {
            if samplers.iter().any(|x| x.0 == s.name) {
                continue;
            }
            let unit = samplers.len() as u32;
            if let Some(loc) = gl.get_uniform_location(&program, &s.name) {
                gl.uniform1i(Some(&loc), unit as i32);
            }
            samplers.push((s.name.clone(), unit));
        }
        let attribs = p.vs.attribs.iter().map(|a| (a.semantic, a.name.clone(), a.location)).collect();
        Ok(GlProgram { name: name.to_string(), program, blocks, samplers, attribs })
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
    pub fn upload(&self, gl: &GL, buf: &WebGlBuffer) {
        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(buf));
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &self.bytes, GL::DYNAMIC_DRAW);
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
pub struct Environment {
    pub fields: BTreeMap<String, Vec<f32>>,
    /// Last ambience integral, keyed by camera position (one per frame).
    ambience_cache: std::cell::Cell<Option<(Vec3, crate::atmosphere::Ambience)>>,
}

impl Environment {
    pub fn from_payload(p: &LevelPayload) -> Self {
        Environment { fields: p.env.iter().cloned().collect(), ambience_cache: std::cell::Cell::new(None) }
    }
    fn v(&self, k: &str, n: usize, default: &[f32]) -> Vec<f32> {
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
    /// One EnvNode colour ramp stop (`tintTop` … `tintBot`, `grassTint`, …).
    pub fn tint(&self, name: &str) -> Vec3 {
        let c = self.v(name, 3, &[0.0, 0.0, 0.0]);
        Vec3::new(c[0], c[1], c[2])
    }
    pub fn sun_color(&self) -> Vec3 {
        let c = self.v("sunColor", 3, &[1.0, 1.0, 1.0]);
        Vec3::new(c[0], c[1], c[2]) * self.v("sunInt", 1, &[1.0])[0]
    }
    pub fn point_light(&self) -> Vec3 {
        let c = self.v("pointColor", 3, &[0.0, 0.0, 0.0]);
        Vec3::new(c[0], c[1], c[2]) * self.v("pointIntensity", 1, &[0.0])[0]
    }
    /// The ambience block inputs (Sky.exe sub_141935860 / sub_141937560).
    pub fn atmosphere_inputs(&self) -> crate::atmosphere::AtmosphereInputs {
        crate::atmosphere::AtmosphereInputs {
            tints: ["tintTop", "tintMidTop", "tintMidMid", "tintMidBot", "tintBot"].map(|n| self.tint(n)),
            to_sun: self.sun_dir(),
            sun_color: self.sun_color(),
            sun_to_moon: self.v("sunToMoon", 1, &[0.0])[0],
            atmosphere_density: self.v("atmosphereDensity", 1, &[1.0])[0],
            // Engine initial values at ambience+0x204: (1.0, 0.1, 15000).
            fog_density: self.v("fogDensity", 1, &[1.0])[0],
            fog_height: self.v("fogHeight", 1, &[0.1])[0].max(1e-4),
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
    u.set("u_fogDensityHeightDist", &[ai.fog_density, ai.fog_height, 15000.0]);
    u.set("u_sunSizeIntMoonPhase", &[env.sun_size(), env.sun_intensity(), ai.sun_to_moon, env.v("moonPhase", 1, &[0.0])[0]]);
    let g = env.v("grassTint", 3, &[1.0, 1.0, 1.0]);
    u.set("u_grassSpecularTint", &g);
    u.set("u_probeExposure", &[1.0]);
    u.set("u_sunAccess", &[1.0, 1.0]);
    u.set("u_windVec", &[1.0, 0.0, 0.0]);
    u.set("u_windScroll0", &[time * 0.017, time * 0.011, 0.0, 0.0]);
    u.set("u_windScroll1", &[time * 0.02, time * 0.013, 0.0, 0.0]);
    u.set("u_windScroll2", &[-time * 0.011, time * 0.017, 0.0, 0.0]);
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
    material_entry(sem, id)["shader"].as_str().unwrap_or("RockFaceSh").to_string()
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
        // Terrain-only indices for the depth prepass.
        let mut all: Vec<u32> = Vec::new();
        for c in t.chunks.iter().filter(|c| !c.extra) {
            all.extend_from_slice(&t.indices[c.index_start as usize..(c.index_start + c.index_count) as usize]);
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
                write_material(&mut u, color, sem, t.bounds_min, t.bounds_max);
                let buf = gl.create_buffer().unwrap();
                u.upload(gl, &buf);
                buf
            });
            let fs_obj = prog.block_named(1, "PerObjectUniforms").map(|(_, b, size)| {
                let mut u = UboData::new(b, *size);
                write_material(&mut u, color, sem, t.bounds_min, t.bounds_max);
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

        // 2. Each material as a blended overlay at equal depth.
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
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
fn material_color(sem: &Value, id: u8, level: Option<&LevelMaterial>) -> [f32; 3] {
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

fn write_material(u: &mut UboData, c: [f32; 3], sem: &Value, bmin: [f32; 3], bmax: [f32; 3]) {
    let po = &sem["terrain"]["perObject"];
    u.set("u_matColor", &c);
    u.set("u_matUvScale", &[po["u_matUvScale"]["value"].as_f64().unwrap_or(1.0) as f32]);
    u.set("u_matMetalness", &[po["u_matMetalness"]["value"].as_f64().unwrap_or(0.0) as f32]);
    u.set("u_matRoughness", &[po["u_matRoughness"]["value"].as_f64().unwrap_or(0.5) as f32]);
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
    v.sort();
    v.dedup();
    v
}
