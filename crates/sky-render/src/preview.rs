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
uniform bool u_foliage;
uniform vec2 u_selfLit;
out vec4 o_color;
void main() {
  vec4 a = texture(u_tex1, v_uv1);
  vec4 b = texture(u_tex2, v_uv2);
  // MeshFoliage*: colour from u_diffuse2Tex, cut-out = diffuse1.r × diffuse2.a.
  vec4 t = u_foliage ? vec4(b.rgb, a.r * b.a) : vec4(a.rgb * b.rgb, a.a);
  if (t.a < u_alphaTest) discard;
  vec3 n = normalize(v_nrm);
  float ndl = abs(dot(n, u_sunDir));
  vec3 c = t.rgb * u_tint.rgb * (0.6 + 0.4 * ndl);
  // u_selfLit = (threshold, strength): bright texels glow.
  float brightness = dot(t.rgb * u_tint.rgb, vec3(0.299, 0.587, 0.114));
  float glow = max(0.0, brightness - (1.0 - u_selfLit.x));
  c += t.rgb * u_tint.rgb * (u_selfLit.y * glow / max(u_selfLit.x, 0.0001));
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
        // BlendedBackground (e.g. LitAlphaColorBackground god lights, distant storm
        // cards) is a blended list in the engine: it goes through the blended layer
        // that FogUpsample composites over the atmosphere, not the hidden sky pass.
        Some("Skybox" | "Pano") => Layer::Sky,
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

pub(crate) struct GpuMesh {
    pub(crate) bufs: (WebGlBuffer, WebGlBuffer, WebGlBuffer, WebGlBuffer),
    pub(crate) index_count: i32,
    bounds: (Vec3, Vec3),
    /// LOD0 vertex -> welded id (exact position + normal, first-occurrence order),
    /// the vertex order of the baked mesh light.
    pub(crate) weld: Vec<u32>,
    pub(crate) welded: usize,
    /// Skinned clip: (bind positions 16 B/vertex, bind normals, skin, skeleton).
    anim: Option<(Vec<u8>, Vec<u8>, Vec<u8>, sky_formats::mesh::Skeleton)>,
}

/// Everything that makes two instances drawable in one instanced call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BatchKey {
    mesh: String,
    shader: String,
    tex1: Option<String>,
    tex2: Option<String>,
    scale1: u32,
    off2: (u32, u32),
    tint: [u32; 3],
    alpha_test: bool,
    alpha_fade: u32,
    self_lit: [u32; 2],
    layer: Layer,
    group: String,
    events: Vec<u16>,
}

pub struct Batch {
    pub mesh: String,
    /// Official shader of the instances (drawn by `models::OfficialModels` when possible).
    pub shader: String,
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
    alpha_fade: f32,
    self_lit: [f32; 2],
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
    pub(crate) meshes: HashMap<String, GpuMesh>,
    pub textures: HashMap<String, WebGlTexture>,
    pub texture_bytes: u64,
    pub batches: Vec<Batch>,
    pub instances: Vec<MeshInstance>,
    /// (instance, base transform, BIN motion tracks) for animated instances.
    motion: Vec<(usize, Mat4, Vec<crate::motion::Motion>)>,
    animated_batches: Vec<usize>,
    skin_tick: i64,
    /// Last time (s) each skinned mesh was re-skinned.
    skin_last: HashMap<String, f32>,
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
    u_m_foliage: Option<WebGlUniformLocation>,
    u_m_self_lit: Option<WebGlUniformLocation>,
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
            u_m_foliage: u(&mesh_prog, "u_foliage"),
            u_m_self_lit: u(&mesh_prog, "u_selfLit"),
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
                shader: inst.shader.clone(),
                tex1,
                tex2,
                scale1: scale1.to_bits(),
                off2: (off2[0].to_bits(), off2[1].to_bits()),
                tint: [tint[0].to_bits(), tint[1].to_bits(), tint[2].to_bits()],
                alpha_test: group.starts_with("AlphaTest") || inst.shader.contains("AlphaTest"),
                alpha_fade: ShaderParam::vec4(&inst.params, "u_alphaFade").map_or(0.0, |v| v[0].clamp(0.0, 1.0)).to_bits(),
                self_lit: ShaderParam::vec4(&inst.params, "u_selfLit").map_or([0; 2], |v| [v[0].clamp(0.0, 1.0).to_bits(), v[1].max(0.0).to_bits()]),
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
                alpha_fade: f32::from_bits(k.alpha_fade),
                self_lit: k.self_lit.map(f32::from_bits),
                mesh: k.mesh,
                shader: k.shader,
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
        let motion: Vec<_> = p
            .instances
            .iter()
            .enumerate()
            .filter_map(|(i, instance)| {
                let tracks: Vec<_> = instance.motion.iter().filter_map(crate::motion::Motion::new).collect();
                (!tracks.is_empty()).then_some((i, Mat4::from_cols_array(&instance.transform), tracks))
            })
            .collect();
        let mut animated_batches: Vec<_> = motion.iter().map(|(i, _, _)| instance_batch[*i].0).collect();
        animated_batches.sort_unstable();
        animated_batches.dedup();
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
            motion,
            animated_batches,
            skin_tick: -1,
            skin_last: HashMap::new(),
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
        let mut ids: HashMap<[u8; 15], u32> = HashMap::new();
        let weld: Vec<u32> = (0..m.vertex_count as usize)
            .map(|v| {
                let mut k = [0u8; 15];
                k[..12].copy_from_slice(&m.positions[v * 16..v * 16 + 12]);
                k[12..].copy_from_slice(&m.normals[v * 4..v * 4 + 3]);
                let n = ids.len() as u32;
                *ids.entry(k).or_insert(n)
            })
            .collect();
        let gm = GpuMesh { bufs: (pos, nrm, uv, ibo), index_count: m.indices.len() as i32, bounds: (Vec3::from(m.bounds_min), Vec3::from(m.bounds_max)), weld, welded: ids.len(), anim: m.skeleton.clone().map(|s| (m.positions.clone(), m.normals.clone(), m.skin.clone(), s)) };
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
        let foliage = b.shader.starts_with("MeshFoliage");
        // Authored u_alphaFade, as the official shaders apply it: alpha × (1 − fade).
        gl.uniform1f(self.u_m_alpha.as_ref(), alpha * (1.0 - b.alpha_fade));
        gl.uniform1f(self.u_m_alpha_test.as_ref(), if foliage { 0.4 } else if b.alpha_test { 0.5 } else { -1.0 });
        gl.uniform1i(self.u_m_foliage.as_ref(), i32::from(foliage));
        gl.uniform2f(self.u_m_self_lit.as_ref(), b.self_lit[0], b.self_lit[1]);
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
        official_models: &mut dyn FnMut(&Camera, &Batch, Option<u32>) -> Option<(u32, u64)>,
        opaque_ready: &mut dyn FnMut(&Camera),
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
        // Scene alpha stays 0 for the whole scene: FogUpsample treats
        // opaque.w = 1 as "show this surface through the clouds in front".
        gl.color_mask(true, true, true, false);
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
        // Official material when the batch's shader fits; preview otherwise.
        let mut draw_model = |batch: &Batch, alpha: f32, stats: &mut Stats| {
            if let Some((calls, triangles)) = official_models(&main, batch, None) {
                stats.draw_calls += calls;
                stats.triangles += triangles;
                gl.use_program(Some(&self.mesh_prog));
            } else {
                self.draw_batch(gl, level, batch, alpha, stats);
            }
        };

        // 3. Opaque, then decals with depth bias (they sit on top of terrain).
        for b in level.batches.iter().filter(|b| b.layer == Layer::Opaque || b.layer == Layer::ColliderOnly).filter(visible) {
            if !aabb_visible(&planes, b.world_min, b.world_max) {
                stats.batches_culled += 1;
                continue;
            }
            draw_model(b, 1.0, &mut stats);
        }
        gl.enable(GL::POLYGON_OFFSET_FILL);
        gl.polygon_offset(1.0, 4.0); // reversed Z: towards the camera is larger
        // Decal group (e.g. MeshShAlpha = "BAKED DECAL": glass, stickers) outputs an
        // alpha and is blended over the opaque scene; scene alpha stays untouched.
        gl.enable(GL::BLEND);
        gl.blend_func_separate(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA, GL::ZERO, GL::ONE);
        gl.depth_mask(false);
        for b in level.batches.iter().filter(|b| b.layer == Layer::Decal).filter(visible) {
            if aabb_visible(&planes, b.world_min, b.world_max) {
                draw_model(b, 1.0, &mut stats);
            }
        }
        gl.depth_mask(true);
        gl.disable(GL::BLEND);
        gl.disable(GL::POLYGON_OFFSET_FILL);

        // Opaque depth is final here: let the caller copy it for soft blended shaders.
        opaque_ready(&main);
        gl.use_program(Some(&self.mesh_prog));
        gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());

        // 4. Transparent, back to front per *instance* (a batch can hold far-apart
        //    instances, e.g. OrbitEnd's huge star-field cards). Official draws go
        //    one instance at a time; batches the official path cannot draw fall
        //    back to the preview once per batch.
        let mut trans: Vec<(f32, usize, u32)> = Vec::new();
        for (bi, b) in level.batches.iter().enumerate() {
            if b.layer != Layer::Transparent || !filter.visible(b) || b.vao.is_none() || !aabb_visible(&planes, b.world_min, b.world_max) {
                continue;
            }
            for &i in &b.instances {
                let t = &level.instances[i as usize].transform;
                let d = (Vec3::new(t[12], t[13], t[14]) - cam.position).length_squared();
                trans.push((d, bi, i));
            }
        }
        trans.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        gl.depth_mask(false);
        let mut preview_done: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for (_, bi, i) in trans {
            let b = &level.batches[bi];
            if let Some((calls, triangles)) = official_models(&main, b, Some(i)) {
                stats.draw_calls += calls;
                stats.triangles += triangles;
                gl.use_program(Some(&self.mesh_prog));
            } else if preview_done.insert(bi) {
                self.draw_batch(gl, level, b, 0.85, &mut stats);
            }
        }
        gl.depth_mask(true);
        gl.disable(GL::BLEND);
        gl.color_mask(true, true, true, true);
        // 5. Official volumetric clouds + fog composite. Runs last so the
        //    composite fogs everything drawn so far (the engine composites its
        //    blended layers the same way, via u_alphaTex0/1).
        if let Some((c, t)) = official_clouds(&main) {
            stats.draw_calls += c;
            stats.triangles += t;
            gl.use_program(Some(&self.mesh_prog));
            gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());
        }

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
    /// Advance BIN motion (RotateObject / MoveObjectAlongRail) to `time` seconds,
    /// and play the embedded skeletal clips (CPU skinning of LOD 0).
    pub fn animate(&mut self, gl: &GL, time: f32, view: &Camera) {
        let cam = view.position;
        // CPU skinning is the costly part. Skin a mesh only while one of its
        // instances is on screen (bounds padded 25% for poses that leave the
        // bind-pose box) and within 250 m, and refresh it less often with
        // distance: 30 Hz under 60 m, 15 Hz under 150 m, 8 Hz beyond.
        let tick = (time * 30.0).floor() as i64;
        if self.skin_tick != tick {
            self.skin_tick = tick;
            let frustum = frustum_planes(&view.view_proj_gl());
            let mut due: HashMap<&str, f32> = HashMap::new();
            for b in &self.batches {
                if b.vao.is_none() || !self.meshes.get(&b.mesh).is_some_and(|m| m.anim.is_some()) {
                    continue;
                }
                let pad = (b.world_max - b.world_min) * 0.125;
                let (lo, hi) = (b.world_min - pad, b.world_max + pad);
                let d = (cam.clamp(lo, hi) - cam).length();
                if d >= 250.0 || !aabb_visible(&frustum, lo, hi) {
                    continue;
                }
                let e = due.entry(b.mesh.as_str()).or_insert(f32::MAX);
                *e = e.min(d);
            }
            for (key, gm) in &self.meshes {
                let (Some((pos, nrm, skin, sk)), Some(&d)) = (&gm.anim, due.get(key.as_str())) else { continue };
                let interval = if d < 60.0 { 1.0 / 30.0 } else if d < 150.0 { 1.0 / 15.0 } else { 1.0 / 8.0 };
                let last = self.skin_last.get(key).copied().unwrap_or(f32::NEG_INFINITY);
                if time - last >= interval * 0.999 {
                    skin_mesh(gl, gm, pos, nrm, skin, sk, time);
                    self.skin_last.insert(key.clone(), time);
                }
            }
        }
        for (index, base, tracks) in &self.motion {
            let transform = tracks.iter().fold(*base, |model, motion| motion.apply(model, time));
            self.instances[*index].transform = transform.to_cols_array();
            let (batch, slot) = self.instance_batch[*index];
            if let Some(buffer) = &self.batches[batch].inst_buf {
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                let matrix = js_sys::Float32Array::from(self.instances[*index].transform.as_slice());
                gl.buffer_sub_data_with_i32_and_array_buffer_view(GL::ARRAY_BUFFER, (slot * 80) as i32, &matrix);
            }
        }
        for &index in &self.animated_batches {
            let batch = &mut self.batches[index];
            let Some(mesh) = self.meshes.get(&batch.mesh) else { continue };
            batch.world_min = Vec3::splat(f32::INFINITY);
            batch.world_max = Vec3::splat(f32::NEG_INFINITY);
            for &i in &batch.instances {
                let model = Mat4::from_cols_array(&self.instances[i as usize].transform);
                let (lo, hi) = transform_aabb(&model, mesh.bounds.0, mesh.bounds.1);
                batch.world_min = batch.world_min.min(lo);
                batch.world_max = batch.world_max.max(hi);
            }
        }
    }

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

fn trs_mat(t: &sky_formats::mesh::Trs) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::from(t.s), glam::Quat::from_array(t.q), Vec3::from(t.t))
}

/// Pose the skeleton at `time` (looping, linear between frames), skin the bind
/// vertices and upload them into the mesh's position / normal buffers.
fn skin_mesh(gl: &GL, gm: &GpuMesh, pos: &[u8], nrm: &[u8], skin: &[u8], sk: &sky_formats::mesh::Skeleton, time: f32) {
    let n = sk.frames.len();
    if n == 0 {
        return;
    }
    let f = (time * sk.fps).rem_euclid(n as f32);
    let (i0, k) = (f.floor() as usize % n, f.fract());
    let i1 = (i0 + 1) % n;
    let nb = sk.bones.len();
    // Clip space → mesh space correction: the reference pose times the root's
    // inverse bind is not always identity (DawnFlagsAnim_03: a uniform ×0.62
    // scale + rotation for every bone). Removing it makes the reference pose
    // reproduce the bind mesh exactly; the clip then animates relative to it.
    let fix = sk
        .bones
        .iter()
        .position(|b| b.parent < 0)
        .map(|r| (trs_mat(&sk.rest[r]) * Mat4::from_cols_array(&sk.bones[r].inv_bind)).inverse())
        .filter(|m| m.is_finite())
        .unwrap_or(Mat4::IDENTITY);
    let mut global = vec![Mat4::IDENTITY; nb];
    let mut palette = vec![Mat4::IDENTITY; nb];
    for b in 0..nb {
        let (a, c) = (&sk.frames[i0][b], &sk.frames[i1][b]);
        let qa = glam::Quat::from_array(a.q);
        let mut qc = glam::Quat::from_array(c.q);
        if qa.dot(qc) < 0.0 {
            qc = -qc;
        }
        let t = sky_formats::mesh::Trs {
            s: (Vec3::from(a.s).lerp(Vec3::from(c.s), k)).to_array(),
            q: qa.lerp(qc, k).normalize().to_array(),
            t: (Vec3::from(a.t).lerp(Vec3::from(c.t), k)).to_array(),
        };
        let local = trs_mat(&t);
        let p = sk.bones[b].parent;
        global[b] = if p >= 0 && (p as usize) < b { global[p as usize] * local } else { local };
        palette[b] = fix * global[b] * Mat4::from_cols_array(&sk.bones[b].inv_bind);
    }
    let vc = pos.len() / 16;
    let mut out_p = pos.to_vec();
    let mut out_n = nrm.to_vec();
    for v in 0..vc {
        let s = &skin[v * 8..v * 8 + 8];
        let p = Vec3::new(
            f32::from_le_bytes(pos[v * 16..v * 16 + 4].try_into().unwrap()),
            f32::from_le_bytes(pos[v * 16 + 4..v * 16 + 8].try_into().unwrap()),
            f32::from_le_bytes(pos[v * 16 + 8..v * 16 + 12].try_into().unwrap()),
        );
        let nv = Vec3::new(nrm[v * 4] as i8 as f32, nrm[v * 4 + 1] as i8 as f32, nrm[v * 4 + 2] as i8 as f32) / 127.0;
        let (mut sp, mut sn, mut wsum) = (Vec3::ZERO, Vec3::ZERO, 0.0);
        for j in 0..4 {
            let w = s[4 + j] as f32 / 255.0;
            if w <= 0.0 {
                continue;
            }
            // Bone indices are 1-based (max index = bone count; verified by edge
            // stretch on CharFishGroupAnim: 0.12 vs 1.0 for 0-based); 0 = no bone.
            let m = if s[j] == 0 { Mat4::IDENTITY } else { palette.get(s[j] as usize - 1).copied().unwrap_or(Mat4::IDENTITY) };
            sp += m.transform_point3(p) * w;
            sn += m.transform_vector3(nv) * w;
            wsum += w;
        }
        if wsum <= 0.0 {
            continue;
        }
        let sp = sp / wsum;
        let sn = sn.normalize_or_zero();
        out_p[v * 16..v * 16 + 4].copy_from_slice(&sp.x.to_le_bytes());
        out_p[v * 16 + 4..v * 16 + 8].copy_from_slice(&sp.y.to_le_bytes());
        out_p[v * 16 + 8..v * 16 + 12].copy_from_slice(&sp.z.to_le_bytes());
        out_n[v * 4] = (sn.x * 127.0).round() as i8 as u8;
        out_n[v * 4 + 1] = (sn.y * 127.0).round() as i8 as u8;
        out_n[v * 4 + 2] = (sn.z * 127.0).round() as i8 as u8;
    }
    gl.bind_buffer(GL::ARRAY_BUFFER, Some(&gm.bufs.0));
    gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &out_p, GL::DYNAMIC_DRAW);
    gl.bind_buffer(GL::ARRAY_BUFFER, Some(&gm.bufs.1));
    gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &out_n, GL::DYNAMIC_DRAW);
}
