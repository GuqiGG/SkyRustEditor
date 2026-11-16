//! Editor preview rendering.
//!
//! These programs are the editor's own inspection view: each material's
//! textures on the UV channels the official shaders use, times the baked
//! light for terrain. It is labelled in the UI as "预览着色" and is NOT a
//! re-implementation of the game's lighting; the official `.spv` pipeline
//! replaces it per material once wired in.
//!
//! Draw classification comes from the official `ShaderDefs.lua` groups, so
//! decals get depth bias, blended groups are sorted, and the skybox gets its
//! own depth range (this is what keeps the image from flickering).

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{Mat4, Vec3};
use sky_formats::level::{LevelMaterial, MeshInstance, ShaderParam};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::camera::{aabb_visible, frustum_planes, Camera};
use crate::gl::{self, Caps};
use crate::payload::{ChunkBounds, LevelPayload, MeshData};
use crate::texture::{self, TextureData};

const TERRAIN_VS: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_pos;
layout(location=1) in vec4 a_nrm;
layout(location=2) in uvec4 a_mat;
layout(location=3) in vec4 a_wgt;
layout(location=4) in vec4 a_light0;
uniform mat4 u_viewProj;
uniform highp sampler2D u_matTex;
out vec3 v_base;
out vec3 v_light;
out vec3 v_nrm;
void main() {
  vec4 w = a_wgt;
  float s = max(w.x + w.y + w.z + w.w, 1e-4);
  vec3 c = texelFetch(u_matTex, ivec2(int(a_mat.x), 0), 0).rgb * w.x
         + texelFetch(u_matTex, ivec2(int(a_mat.y), 0), 0).rgb * w.y
         + texelFetch(u_matTex, ivec2(int(a_mat.z), 0), 0).rgb * w.z
         + texelFetch(u_matTex, ivec2(int(a_mat.w), 0), 0).rgb * w.w;
  v_base = c / s;
  v_light = a_light0.rgb;
  v_nrm = a_nrm.xyz;
  gl_Position = u_viewProj * vec4(a_pos, 1.0);
}"#;

const TERRAIN_FS: &str = r#"#version 300 es
precision highp float;
in vec3 v_base;
in vec3 v_light;
in vec3 v_nrm;
uniform vec3 u_sunDir;
uniform int u_view;
out vec4 o_color;
void main() {
  vec3 n = normalize(v_nrm);
  float ndl = max(dot(n, u_sunDir), 0.0);
  vec3 c;
  if (u_view == 1) c = v_light;
  else if (u_view == 2) c = v_base;
  else c = v_base * v_light * (0.55 + 0.45 * ndl);
  o_color = vec4(max(c, 0.0), 1.0);
}"#;

const MESH_VS: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_pos;
layout(location=2) in vec4 a_nrm;
layout(location=3) in vec4 a_uv0;
layout(location=4) in vec4 a_uv1;
layout(location=8) in vec4 i_m0;
layout(location=9) in vec4 i_m1;
layout(location=10) in vec4 i_m2;
layout(location=11) in vec4 i_m3;
layout(location=12) in vec4 i_extra; // y = highlight
uniform mat4 u_viewProj;
uniform float u_scale1;
uniform vec2 u_off2;
out vec2 v_uv1;
out vec2 v_uv2;
out vec3 v_nrm;
out float v_hl;
void main() {
  mat4 m = mat4(i_m0, i_m1, i_m2, i_m3);
  v_uv1 = a_uv0.xy * u_scale1;   // u_diffuse1Tex: uv0.xy × u_diffuse1TexScale
  v_uv2 = a_uv1.zw + u_off2;     // u_diffuse2Tex: uv1.zw + u_diffuse2TexOffset
  v_nrm = mat3(m) * a_nrm.xyz;
  v_hl = i_extra.y;
  gl_Position = u_viewProj * (m * vec4(a_pos, 1.0));
}"#;

const MESH_FS: &str = r#"#version 300 es
precision highp float;
in vec2 v_uv1;
in vec2 v_uv2;
in vec3 v_nrm;
in float v_hl;
uniform sampler2D u_tex1;
uniform sampler2D u_tex2;
uniform vec3 u_sunDir;
uniform vec4 u_tint;
uniform float u_alpha;
uniform float u_alphaTest;
out vec4 o_color;
void main() {
  vec4 a = texture(u_tex1, v_uv1);
  vec4 b = texture(u_tex2, v_uv2);
  vec4 t = vec4(a.rgb * b.rgb, a.a);
  if (t.a < u_alphaTest) discard;
  vec3 n = normalize(v_nrm);
  float ndl = abs(dot(n, u_sunDir));
  vec3 c = t.rgb * u_tint.rgb * (0.6 + 0.4 * ndl);
  c = mix(c, vec3(0.30, 0.56, 1.0), v_hl * 0.45);
  o_color = vec4(max(c, 0.0), t.a * u_alpha);
}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    Sky = 0,
    Terrain = 1,
    Clouds = 2,
    Opaque = 3,
    Decal = 4,
    Transparent = 5,
    ColliderOnly = 6,
}

pub const LAYERS: [Layer; 7] = [Layer::Sky, Layer::Terrain, Layer::Clouds, Layer::Opaque, Layer::Decal, Layer::Transparent, Layer::ColliderOnly];

impl Layer {
    pub fn label(self) -> &'static str {
        match self {
            Layer::Sky => "天空",
            Layer::Terrain => "地形",
            Layer::Clouds => "云海（烘焙）",
            Layer::Opaque => "不透明模型",
            Layer::Decal => "贴花 / 裙边",
            Layer::Transparent => "半透明模型",
            Layer::ColliderOnly => "仅碰撞体",
        }
    }
}

/// Map an official shader group (ShaderDefs.lua) to a preview layer.
pub fn layer_for_group(group: Option<&str>, shader: &str) -> Layer {
    match group {
        Some("Skybox" | "Pano" | "BlendedBackground") => Layer::Sky,
        Some("Decal" | "ObjectDecal" | "ObjectSkirt") => Layer::Decal,
        Some(g) if g.starts_with("Blended") || matches!(g, "Ghostly" | "Trails" | "Flames" | "Sprites" | "LensFlare" | "Cloud" | "FogVolume") => Layer::Transparent,
        Some(_) => Layer::Opaque,
        None => {
            let s = shader.to_ascii_lowercase();
            if s.contains("skybox") {
                Layer::Sky
            } else if ["alpha", "cloud", "fog", "glow", "aurora", "sprite"].iter().any(|k| s.contains(k)) {
                Layer::Transparent
            } else {
                Layer::Opaque
            }
        }
    }
}

struct GpuTerrain {
    vao: WebGlVertexArrayObject,
    vbo: WebGlBuffer,
    ibo: WebGlBuffer,
    chunks: Vec<ChunkBounds>,
}

struct GpuMesh {
    bufs: (WebGlBuffer, WebGlBuffer, WebGlBuffer, WebGlBuffer),
    index_count: i32,
    bounds: (Vec3, Vec3),
}

/// Everything that makes two instances drawable in one instanced call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BatchKey {
    mesh: String,
    tex1: Option<String>,
    tex2: Option<String>,
    scale1: u32,
    off2: (u32, u32),
    tint: [u32; 3],
    alpha_test: bool,
    layer: Layer,
    group: String,
    events: Vec<u16>,
}

pub struct Batch {
    pub mesh: String,
    pub tex1: Option<String>,
    pub tex2: Option<String>,
    pub layer: Layer,
    /// Official ShaderDefs group of the instances' shader ("" = none).
    pub group: String,
    /// Indices into `LevelGpu::events` of the ScheduledEvents controlling these instances.
    pub events: Vec<u16>,
    pub instances: Vec<u32>,
    scale1: f32,
    off2: [f32; 2],
    tint: [f32; 3],
    alpha_test: bool,
    vao: Option<WebGlVertexArrayObject>,
    inst_buf: Option<WebGlBuffer>,
    world_min: Vec3,
    world_max: Vec3,
}

pub struct Stats {
    pub draw_calls: u32,
    pub triangles: u64,
    pub batches_culled: u32,
}

pub struct LevelGpu {
    pub name: String,
    terrain: Option<GpuTerrain>,
    meshes: HashMap<String, GpuMesh>,
    pub textures: HashMap<String, WebGlTexture>,
    pub texture_bytes: u64,
    pub batches: Vec<Batch>,
    pub instances: Vec<MeshInstance>,
    instance_batch: Vec<(usize, usize)>,
    mat_tex: WebGlTexture,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// Bounds of everything except the sky layer (drives the main depth range).
    pub world_min: Vec3,
    pub world_max: Vec3,
    pub mesh_failures: HashMap<String, String>,
    pub selected: Option<u32>,
    /// ScheduledEvent names (seasons, days, …); `Batch::events` indexes this.
    pub events: Vec<String>,
}

pub struct PreviewRenderer {
    terrain_prog: WebGlProgram,
    mesh_prog: WebGlProgram,
    u_t_vp: Option<WebGlUniformLocation>,
    u_t_mat: Option<WebGlUniformLocation>,
    u_t_sun: Option<WebGlUniformLocation>,
    u_t_view: Option<WebGlUniformLocation>,
    u_m_vp: Option<WebGlUniformLocation>,
    u_m_tex1: Option<WebGlUniformLocation>,
    u_m_tex2: Option<WebGlUniformLocation>,
    u_m_scale1: Option<WebGlUniformLocation>,
    u_m_off2: Option<WebGlUniformLocation>,
    u_m_sun: Option<WebGlUniformLocation>,
    u_m_tint: Option<WebGlUniformLocation>,
    u_m_alpha: Option<WebGlUniformLocation>,
    u_m_alpha_test: Option<WebGlUniformLocation>,
    white: WebGlTexture,
    pub caps: Caps,
    pub layer_visible: [bool; 7],
    /// Official material groups switched off in the layers panel.
    pub hidden_groups: HashSet<String>,
    /// Master switch for event-controlled objects (seasons, days, spirits).
    pub show_events: bool,
    /// Individual events switched off, by name (kept across level switches).
    pub hidden_events: HashSet<String>,
    /// 0 = shaded, 1 = baked light only, 2 = material colour only.
    pub terrain_view: i32,
}

fn tex_param(params: &[ShaderParam], names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| ShaderParam::texture(params, n)).map(|t| t.to_ascii_lowercase()).filter(|t| t != "white")
}

impl PreviewRenderer {
    pub fn new(gl: &GL) -> Result<Self, String> {
        let caps = gl::detect_caps(gl);
        let terrain_prog = gl::program(gl, TERRAIN_VS, TERRAIN_FS)?;
        let mesh_prog = gl::program(gl, MESH_VS, MESH_FS)?;
        let u = |p: &WebGlProgram, n: &str| gl::uniform(gl, p, n);
        Ok(Self {
            u_t_vp: u(&terrain_prog, "u_viewProj"),
            u_t_mat: u(&terrain_prog, "u_matTex"),
            u_t_sun: u(&terrain_prog, "u_sunDir"),
            u_t_view: u(&terrain_prog, "u_view"),
            u_m_vp: u(&mesh_prog, "u_viewProj"),
            u_m_tex1: u(&mesh_prog, "u_tex1"),
            u_m_tex2: u(&mesh_prog, "u_tex2"),
            u_m_scale1: u(&mesh_prog, "u_scale1"),
            u_m_off2: u(&mesh_prog, "u_off2"),
            u_m_sun: u(&mesh_prog, "u_sunDir"),
            u_m_tint: u(&mesh_prog, "u_tint"),
            u_m_alpha: u(&mesh_prog, "u_alpha"),
            u_m_alpha_test: u(&mesh_prog, "u_alphaTest"),
            white: texture::solid(gl, [255, 255, 255, 255]),
            terrain_prog,
            mesh_prog,
            caps,
            layer_visible: [true, true, true, true, true, true, false],
            hidden_groups: HashSet::new(),
            show_events: true,
            hidden_events: HashSet::new(),
            terrain_view: 0,
        })
    }

    pub fn build_level(&self, gl: &GL, p: &LevelPayload, groups: &BTreeMap<String, String>) -> LevelGpu {
        // Terrain material colours: 256 × 1 RGBA32F texture indexed by material enum.
        let table = sky_formats::level::terrain_material_table(&p.materials);
        let mut colors = vec![1.0f32; 256 * 4];
        for (id, slot) in table.iter().enumerate() {
            if let Some(i) = slot {
                let c = p.materials[*i].base_color;
                colors[id * 4..id * 4 + 4].copy_from_slice(&[c[0], c[1], c[2], 1.0]);
            }
        }
        let mat_tex = gl.create_texture().expect("texture");
        gl.bind_texture(GL::TEXTURE_2D, Some(&mat_tex));
        let arr = js_sys::Float32Array::from(colors.as_slice());
        let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_array_buffer_view(
            GL::TEXTURE_2D,
            0,
            GL::RGBA32F as i32,
            256,
            1,
            0,
            GL::RGBA,
            GL::FLOAT,
            Some(&arr),
        );
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);

        let terrain = (p.terrain.vertex_count > 0).then(|| {
            let t = &p.terrain;
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &t.vertices);
            gl::attr(gl, 0, 3, GL::FLOAT, false, 36, 0);
            gl::attr(gl, 1, 4, GL::BYTE, true, 36, 12);
            gl::attr_int(gl, 2, 4, GL::UNSIGNED_BYTE, 36, 16);
            gl::attr(gl, 3, 4, GL::UNSIGNED_BYTE, true, 36, 20);
            gl::attr(gl, 4, 4, GL::UNSIGNED_BYTE, true, 36, 24);
            let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &t.indices);
            gl.bind_vertex_array(None);
            GpuTerrain { vao, vbo, ibo, chunks: t.chunks.clone() }
        });

        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        if p.terrain.vertex_count > 0 {
            bmin = Vec3::from(p.terrain.bounds_min);
            bmax = Vec3::from(p.terrain.bounds_max);
        }
        let (mut wmin, mut wmax) = (bmin, bmax);

        let mut groups_map: HashMap<BatchKey, Vec<u32>> = HashMap::new();
        for (i, inst) in p.instances.iter().enumerate() {
            let layer = if !inst.render { Layer::ColliderOnly } else { layer_for_group(groups.get(&inst.shader).map(String::as_str), &inst.shader) };
            let tex1 = tex_param(&inst.params, &["u_diffuse1Tex", "u_texture", "u_diffuseTex", "u_tex"]);
            let tex2 = tex_param(&inst.params, &["u_diffuse2Tex"]);
            let scale1 = ShaderParam::vec4(&inst.params, "u_diffuse1TexScale").map(|v| v[0]).filter(|s| *s > 0.0).unwrap_or(1.0);
            let off2 = ShaderParam::vec4(&inst.params, "u_diffuse2TexOffset").map(|v| [v[0], v[1]]).unwrap_or([0.0, 0.0]);
            let tint = instance_tint(inst, &p.materials, tex1.is_some() || tex2.is_some());
            let group = groups.get(&inst.shader).map(String::as_str).unwrap_or("");
            let key = BatchKey {
                mesh: inst.resource.to_ascii_lowercase(),
                tex1,
                tex2,
                scale1: scale1.to_bits(),
                off2: (off2[0].to_bits(), off2[1].to_bits()),
                tint: [tint[0].to_bits(), tint[1].to_bits(), tint[2].to_bits()],
                alpha_test: group.starts_with("AlphaTest") || inst.shader.contains("AlphaTest"),
                layer,
                group: group.to_string(),
                events: {
                    let mut e = inst.events.clone();
                    e.sort_unstable();
                    e
                },
            };
            groups_map.entry(key).or_default().push(i as u32);
            let t = Mat4::from_cols_array(&inst.transform).w_axis.truncate();
            bmin = bmin.min(t);
            bmax = bmax.max(t);
            if layer != Layer::Sky {
                wmin = wmin.min(t);
                wmax = wmax.max(t);
            }
        }
        let mut batches: Vec<Batch> = groups_map
            .into_iter()
            .map(|(k, instances)| Batch {
                scale1: f32::from_bits(k.scale1),
                off2: [f32::from_bits(k.off2.0), f32::from_bits(k.off2.1)],
                tint: [f32::from_bits(k.tint[0]), f32::from_bits(k.tint[1]), f32::from_bits(k.tint[2])],
                alpha_test: k.alpha_test,
                mesh: k.mesh,
                tex1: k.tex1,
                tex2: k.tex2,
                layer: k.layer,
                group: k.group,
                events: k.events,
                instances,
                vao: None,
                inst_buf: None,
                world_min: Vec3::splat(f32::INFINITY),
                world_max: Vec3::splat(f32::NEG_INFINITY),
            })
            .collect();
        batches.sort_by(|a, b| (a.layer, &a.mesh, &a.tex1).cmp(&(b.layer, &b.mesh, &b.tex1)));
        let mut instance_batch = vec![(0, 0); p.instances.len()];
        for (bi, b) in batches.iter().enumerate() {
            for (k, &i) in b.instances.iter().enumerate() {
                instance_batch[i as usize] = (bi, k);
            }
        }
        if !bmin.is_finite() {
            bmin = Vec3::splat(-100.0);
            bmax = Vec3::splat(100.0);
        }
        if !wmin.is_finite() {
            wmin = bmin;
            wmax = bmax;
        }
        LevelGpu {
            name: p.name.clone(),
            terrain,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            texture_bytes: 0,
            batches,
            instances: p.instances.clone(),
            instance_batch,
            mat_tex,
            bounds_min: bmin,
            bounds_max: bmax,
            world_min: wmin,
            world_max: wmax,
            mesh_failures: HashMap::new(),
            selected: None,
            events: p.events.clone(),
        }
    }

    /// Upload a mesh and finish every batch that was waiting for it.
    pub fn add_mesh(&self, gl: &GL, level: &mut LevelGpu, m: &MeshData) {
        let pos = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.positions);
        let nrm = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.normals);
        let uv = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.uvs);
        let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &m.indices);
        let gm = GpuMesh { bufs: (pos, nrm, uv, ibo), index_count: m.indices.len() as i32, bounds: (Vec3::from(m.bounds_min), Vec3::from(m.bounds_max)) };
        for bi in 0..level.batches.len() {
            if level.batches[bi].mesh == m.key && level.batches[bi].vao.is_none() {
                self.realise_batch(gl, level, bi, &gm);
            }
        }
        level.meshes.insert(m.key.clone(), gm);
    }

    fn realise_batch(&self, gl: &GL, level: &mut LevelGpu, bi: usize, gm: &GpuMesh) {
        let (bmin, bmax) = gm.bounds;
        let mut data: Vec<f32> = Vec::with_capacity(level.batches[bi].instances.len() * 20);
        let mut wmin = Vec3::splat(f32::INFINITY);
        let mut wmax = Vec3::splat(f32::NEG_INFINITY);
        for &i in &level.batches[bi].instances {
            let inst = &level.instances[i as usize];
            let m = Mat4::from_cols_array(&inst.transform);
            data.extend_from_slice(&inst.transform);
            let hl = if level.selected == Some(i) { 1.0 } else { 0.0 };
            data.extend_from_slice(&[0.0, hl, 0.0, 0.0]);
            let (lo, hi) = transform_aabb(&m, bmin, bmax);
            wmin = wmin.min(lo);
            wmax = wmax.max(hi);
        }
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        let (pos, nrm, uv, ibo) = &gm.bufs;
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(pos));
        gl::attr(gl, 0, 3, GL::FLOAT, false, 16, 0);
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(nrm));
        gl::attr(gl, 2, 4, GL::BYTE, true, 4, 0);
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(uv));
        gl::attr(gl, 3, 4, GL::HALF_FLOAT, false, 16, 0);
        gl::attr(gl, 4, 4, GL::HALF_FLOAT, false, 16, 8);
        let ib = gl::buffer_f32(gl, GL::ARRAY_BUFFER, &data);
        gl::attr_mat4_instanced(gl, 8, 80, 0);
        gl.enable_vertex_attrib_array(12);
        gl.vertex_attrib_pointer_with_i32(12, 4, GL::FLOAT, false, 80, 64);
        gl.vertex_attrib_divisor(12, 1);
        gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(ibo));
        gl.bind_vertex_array(None);
        let b = &mut level.batches[bi];
        b.vao = Some(vao);
        b.inst_buf = Some(ib);
        b.world_min = wmin;
        b.world_max = wmax;
    }

    pub fn add_texture(&self, gl: &GL, level: &mut LevelGpu, t: &TextureData) -> Result<(), String> {
        let tex = texture::upload(gl, &self.caps, t)?;
        level.texture_bytes += texture::gpu_bytes(t);
        level.textures.insert(t.name.to_ascii_lowercase(), tex);
        Ok(())
    }

    /// Highlight one instance (or none) by rewriting its per-instance flag.
    pub fn set_selected(&self, gl: &GL, level: &mut LevelGpu, sel: Option<u32>) {
        let prev = level.selected;
        level.selected = sel;
        for (i, v) in [(prev, 0.0f32), (sel, 1.0f32)] {
            let Some(i) = i else { continue };
            let Some(&(bi, k)) = level.instance_batch.get(i as usize) else { continue };
            if let Some(buf) = &level.batches[bi].inst_buf {
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buf));
                let arr = js_sys::Float32Array::from([v].as_slice());
                gl.buffer_sub_data_with_i32_and_array_buffer_view(GL::ARRAY_BUFFER, (k * 80 + 68) as i32, &arr);
            }
        }
    }

    fn draw_batch(&self, gl: &GL, level: &LevelGpu, b: &Batch, alpha: f32, stats: &mut Stats) {
        let (Some(vao), Some(gm)) = (&b.vao, level.meshes.get(&b.mesh)) else { return };
        let t1 = b.tex1.as_ref().and_then(|t| level.textures.get(t)).unwrap_or(&self.white);
        let t2 = b.tex2.as_ref().and_then(|t| level.textures.get(t)).unwrap_or(&self.white);
        gl.active_texture(GL::TEXTURE0);
        gl.bind_texture(GL::TEXTURE_2D, Some(t1));
        gl.active_texture(GL::TEXTURE1);
        gl.bind_texture(GL::TEXTURE_2D, Some(t2));
        gl.uniform1f(self.u_m_scale1.as_ref(), b.scale1);
        gl.uniform2f(self.u_m_off2.as_ref(), b.off2[0], b.off2[1]);
        gl.uniform4f(self.u_m_tint.as_ref(), b.tint[0], b.tint[1], b.tint[2], 1.0);
        gl.uniform1f(self.u_m_alpha.as_ref(), alpha);
        gl.uniform1f(self.u_m_alpha_test.as_ref(), if b.alpha_test { 0.5 } else { -1.0 });
        gl.bind_vertex_array(Some(vao));
        gl.draw_elements_instanced_with_i32(GL::TRIANGLES, gm.index_count, GL::UNSIGNED_INT, 0, b.instances.len() as i32);
        stats.draw_calls += 1;
        stats.triangles += (gm.index_count as u64 / 3) * b.instances.len() as u64;
    }

    /// Draw into the bound scene target (Vulkan orientation: row 0 = top).
    /// `official_sky` draws the level's SkyboxCloud instances with the official
    /// program; when it does, the preview skybox batches are skipped. `official_terrain` draws the terrain with the official shaders and
    /// returns `Some((calls, tris))`; when it does, the preview terrain is skipped
    /// (the cloud-sea group still uses the preview).
    pub fn draw(
        &self,
        gl: &GL,
        level: &LevelGpu,
        cam: &Camera,
        official_sky: &mut dyn FnMut(&Camera) -> Option<(u32, u64)>,
        official_terrain: &mut dyn FnMut(&Camera) -> Option<(u32, u64)>,
        official_clouds: &mut dyn FnMut(&Camera) -> Option<(u32, u64)>,
    ) -> Stats {
        let mut stats = Stats { draw_calls: 0, triangles: 0, batches_culled: 0 };
        gl.disable(GL::CULL_FACE);
        gl.disable(GL::BLEND);
        gl.disable(GL::POLYGON_OFFSET_FILL);
        let sun = Vec3::new(0.35, 0.85, 0.4).normalize();

        // Main depth range: from the camera to the far side of the playable
        // world (not the skybox), with a near plane scaled to that distance.
        // Keeps 24-bit depth precise enough that coplanar geometry doesn't shimmer.
        let far = {
            let c = (level.world_min + level.world_max) * 0.5;
            let r = (level.world_max - level.world_min).length() * 0.5;
            ((cam.position - c).length() + r).max(200.0)
        };
        let mut main = *cam;
        main.far = far;
        main.near = (far / 20000.0).clamp(0.05, 2.0);
        let planes = frustum_planes(&main.view_proj_gl());
        // Same image orientation as the official (Vulkan) passes.
        let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        // Reversed-Z depth (the engine's convention; see Camera::proj_vulkan_reverse).
        let vp = flip * main.view_proj_reverse_gl();

        gl.use_program(Some(&self.mesh_prog));
        gl.uniform3f(self.u_m_sun.as_ref(), sun.x, sun.y, sun.z);
        gl.uniform1i(self.u_m_tex1.as_ref(), 0);
        gl.uniform1i(self.u_m_tex2.as_ref(), 1);

        // 1. Sky: painted first with no depth. The official `SkyDomeFade` dome
        //    replaces the baked skybox meshes entirely once it is ready.
        let mut official_dome = false;
        if self.layer_visible[Layer::Sky as usize] {
            gl.disable(GL::DEPTH_TEST);
            gl.depth_mask(false);
            let mut sky_cam = *cam;
            sky_cam.near = 1.0;
            sky_cam.far = 1.0e6;
            if let Some((c, t)) = official_sky(&sky_cam) {
                stats.draw_calls += c;
                stats.triangles += t;
                official_dome = true;
            }
            if !official_dome {
                let mut sky = *cam;
                sky.near = 1.0;
                sky.far = ((level.bounds_max - level.bounds_min).length() * 2.0).max(far * 2.0);
                gl.use_program(Some(&self.mesh_prog));
                gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &(flip * sky.view_proj_gl()).to_cols_array());
                gl.enable(GL::BLEND);
                gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
                for b in level.batches.iter().filter(|b| b.layer == Layer::Sky) {
                    self.draw_batch(gl, level, b, 1.0, &mut stats);
                }
                gl.disable(GL::BLEND);
            }
        }

        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);

        // 2. Terrain (official shaders when ready) and baked cloud sea.
        let mut show_t = self.layer_visible[Layer::Terrain as usize];
        if show_t {
            if let Some((c, t)) = official_terrain(&main) {
                stats.draw_calls += c;
                stats.triangles += t;
                show_t = false;
            }
        }
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        if let Some(t) = &level.terrain {
            let show_c = self.layer_visible[Layer::Clouds as usize];
            if show_t || show_c {
                gl.use_program(Some(&self.terrain_prog));
                gl.uniform_matrix4fv_with_f32_array(self.u_t_vp.as_ref(), false, &vp.to_cols_array());
                gl.uniform3f(self.u_t_sun.as_ref(), sun.x, sun.y, sun.z);
                gl.uniform1i(self.u_t_view.as_ref(), self.terrain_view);
                gl.active_texture(GL::TEXTURE0);
                gl.bind_texture(GL::TEXTURE_2D, Some(&level.mat_tex));
                gl.uniform1i(self.u_t_mat.as_ref(), 0);
                gl.bind_vertex_array(Some(&t.vao));
                let mut run: Option<(u32, u32)> = None;
                let flush = |run: &mut Option<(u32, u32)>, stats: &mut Stats| {
                    if let Some((s, c)) = run.take() {
                        gl.draw_elements_with_i32(GL::TRIANGLES, c as i32, GL::UNSIGNED_INT, (s * 4) as i32);
                        stats.draw_calls += 1;
                        stats.triangles += c as u64 / 3;
                    }
                };
                for c in &t.chunks {
                    let on = if c.extra { show_c } else { show_t };
                    if on && aabb_visible(&planes, Vec3::from(c.min), Vec3::from(c.max)) {
                        match &mut run {
                            Some((s, n)) if *s + *n == c.index_start => *n += c.index_count,
                            _ => {
                                flush(&mut run, &mut stats);
                                run = Some((c.index_start, c.index_count));
                            }
                        }
                    } else {
                        flush(&mut run, &mut stats);
                    }
                }
                flush(&mut run, &mut stats);
            }
        }

        gl.use_program(Some(&self.mesh_prog));
        gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());
        let filter = self.batch_filter(level);
        let visible = |b: &&Batch| filter.visible(b) && b.vao.is_some();

        // 3. Opaque, then decals with depth bias (they sit on top of terrain).
        for b in level.batches.iter().filter(|b| b.layer == Layer::Opaque || b.layer == Layer::ColliderOnly).filter(visible) {
            if !aabb_visible(&planes, b.world_min, b.world_max) {
                stats.batches_culled += 1;
                continue;
            }
            self.draw_batch(gl, level, b, 1.0, &mut stats);
        }
        gl.enable(GL::POLYGON_OFFSET_FILL);
        gl.polygon_offset(1.0, 4.0); // reversed Z: towards the camera is larger
        for b in level.batches.iter().filter(|b| b.layer == Layer::Decal).filter(visible) {
            if aabb_visible(&planes, b.world_min, b.world_max) {
                self.draw_batch(gl, level, b, 1.0, &mut stats);
            }
        }
        gl.disable(GL::POLYGON_OFFSET_FILL);

        // 3b. Official volumetric clouds ("Cloud/Semi-opaque", before Blended).
        if let Some((c, t)) = official_clouds(&main) {
            stats.draw_calls += c;
            stats.triangles += t;
            gl.use_program(Some(&self.mesh_prog));
            gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());
        }

        // 4. Transparent, back to front by batch centre (stable from frame to frame).
        let mut trans: Vec<(f32, &Batch)> = level
            .batches
            .iter()
            .filter(|b| b.layer == Layer::Transparent)
            .filter(visible)
            .filter(|b| aabb_visible(&planes, b.world_min, b.world_max))
            .map(|b| (((b.world_min + b.world_max) * 0.5 - cam.position).length_squared(), b))
            .collect();
        trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        gl.depth_mask(false);
        for (_, b) in trans {
            self.draw_batch(gl, level, b, 0.85, &mut stats);
        }
        gl.depth_mask(true);
        gl.disable(GL::BLEND);
        gl.bind_vertex_array(None);
        stats
    }

    pub fn free_level(&self, gl: &GL, level: LevelGpu) {
        if let Some(t) = &level.terrain {
            gl.delete_vertex_array(Some(&t.vao));
            gl.delete_buffer(Some(&t.vbo));
            gl.delete_buffer(Some(&t.ibo));
        }
        for m in level.meshes.values() {
            let (a, b, c, d) = &m.bufs;
            for buf in [a, b, c, d] {
                gl.delete_buffer(Some(buf));
            }
        }
        for b in &level.batches {
            if let Some(v) = &b.vao {
                gl.delete_vertex_array(Some(v));
            }
            if let Some(ib) = &b.inst_buf {
                gl.delete_buffer(Some(ib));
            }
        }
        for t in level.textures.values() {
            gl.delete_texture(Some(t));
        }
        gl.delete_texture(Some(&level.mat_tex));
    }
}

/// Untextured shaders: show the matching level material's base colour if the
/// level defines one for this shader + material id, otherwise neutral grey.
fn instance_tint(inst: &MeshInstance, mats: &[LevelMaterial], textured: bool) -> [f32; 3] {
    if let Some(c) = ShaderParam::vec4(&inst.params, "u_diffuseColor").or_else(|| ShaderParam::vec4(&inst.params, "u_color")) {
        if c[0] + c[1] + c[2] > 0.0 {
            return [c[0], c[1], c[2]];
        }
    }
    if textured {
        return [1.0; 3];
    }
    mats.iter()
        .find(|m| m.material == inst.material && m.shader == inst.shader)
        .or_else(|| mats.iter().find(|m| m.material == inst.material && m.custom_shader))
        .map(|m| [m.base_color[0], m.base_color[1], m.base_color[2]])
        .unwrap_or([0.55, 0.57, 0.6])
}

fn transform_aabb(m: &Mat4, lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
    let mut a = Vec3::splat(f32::INFINITY);
    let mut b = Vec3::splat(f32::NEG_INFINITY);
    for corner in 0..8 {
        let c = Vec3::new(if corner & 1 == 0 { lo.x } else { hi.x }, if corner & 2 == 0 { lo.y } else { hi.y }, if corner & 4 == 0 { lo.z } else { hi.z });
        let w = m.transform_point3(c);
        a = a.min(w);
        b = b.max(w);
    }
    (a, b)
}

impl LevelGpu {
    pub fn pending_meshes(&self) -> Vec<String> {
        let mut v: Vec<String> = self.batches.iter().filter(|b| b.vao.is_none()).map(|b| b.mesh.clone()).collect();
        v.sort();
        v.dedup();
        v.retain(|m| !self.mesh_failures.contains_key(m));
        v
    }
    pub fn wanted_textures(&self) -> Vec<String> {
        let mut v: Vec<String> = self.batches.iter().flat_map(|b| [b.tex1.clone(), b.tex2.clone()]).flatten().collect();
        v.sort();
        v.dedup();
        v
    }
    pub fn instance_world_bounds(&self, i: u32) -> Option<(Vec3, Vec3)> {
        let inst = self.instances.get(i as usize)?;
        let gm = self.meshes.get(&inst.resource.to_ascii_lowercase())?;
        Some(transform_aabb(&Mat4::from_cols_array(&inst.transform), gm.bounds.0, gm.bounds.1))
    }
    /// CPU pick: nearest visible instance whose world AABB the ray hits.
    pub fn pick(&self, origin: Vec3, dir: Vec3, filter: &BatchFilter) -> Option<u32> {
        let mut best: Option<(f32, f32, u32)> = None;
        for (i, inst) in self.instances.iter().enumerate() {
            let Some(&(bi, _)) = self.instance_batch.get(i) else { continue };
            let b = &self.batches[bi];
            if !inst.render || b.layer == Layer::Sky || !filter.visible(b) {
                continue;
            }
            let Some((lo, hi)) = self.instance_world_bounds(i as u32) else { continue };
            if let Some(t) = ray_aabb(origin, dir, lo, hi) {
                let size = (hi - lo).length();
                if best.map(|b| t < b.0 - 0.5 || (t < b.0 + 0.5 && size < b.1)).unwrap_or(true) {
                    best = Some((t, size, i as u32));
                }
            }
        }
        best.map(|b| b.2)
    }
}

/// Per-frame visibility of batches: layer, material group and event switches.
pub struct BatchFilter<'a> {
    layers: [bool; 7],
    hidden_groups: &'a HashSet<String>,
    event_hidden: Vec<bool>,
}

impl BatchFilter<'_> {
    pub fn visible(&self, b: &Batch) -> bool {
        self.layers[b.layer as usize]
            && !self.hidden_groups.contains(&b.group)
            && !b.events.iter().any(|&e| self.event_hidden.get(e as usize).copied().unwrap_or(false))
    }
}

impl PreviewRenderer {
    pub fn batch_filter<'a>(&'a self, level: &LevelGpu) -> BatchFilter<'a> {
        BatchFilter {
            layers: self.layer_visible,
            hidden_groups: &self.hidden_groups,
            // The "default-off" pseudo event has its own switch, independent of the activity master toggle.
            event_hidden: level
                .events
                .iter()
                .map(|n| self.hidden_events.contains(n) || (!self.show_events && n != sky_formats::level::CONDITIONAL_EVENT))
                .collect(),
        }
    }
}

pub fn ray_aabb(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    let inv = Vec3::ONE / d;
    let t0 = (lo - o) * inv;
    let t1 = (hi - o) * inv;
    let tmin = t0.min(t1).max_element();
    let tmax = t0.max(t1).min_element();
    (tmax >= tmin.max(0.0)).then_some(tmin.max(0.0))
}
