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
use std::cell::RefCell;
use crate::occlusion::{Bounds as OcclusionBounds, Occlusion};

use glam::{Mat4, Vec3};
use sky_formats::level::{LevelMaterial, MeshInstance, ShaderParam};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::camera::{aabb_visible, frustum_planes, Camera};
use crate::gl::{self, Caps};
use crate::payload::{ChunkBounds, LevelPayload, MeshData, TerrainData};
use crate::terrain_edits::{chunk_indices, vertex_y};
use sky_formats::baked::TERRAIN_STRIDE;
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
uniform bool u_noMaterials, u_noBaked;
out vec4 o_color;
void main() {
  vec3 n = normalize(v_nrm);
  float ndl = max(dot(n, u_sunDir), 0.0);
  vec3 c;
  vec3 base = u_noMaterials ? vec3(0.5) : v_base;
  vec3 light = u_noBaked ? vec3(1.0) : v_light;
  if (u_view == 1) c = light;
  else if (u_view == 2) c = base;
  else c = base * light * (0.55 + 0.45 * ndl);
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
uniform bool u_foliage, u_noMaterials, u_materialView;
uniform vec2 u_selfLit;
out vec4 o_color;
void main() {
  vec4 a = texture(u_tex1, v_uv1);
  vec4 b = texture(u_tex2, v_uv2);
  // MeshFoliage*: colour from u_diffuse2Tex, cut-out = diffuse1.r × diffuse2.a.
  vec4 t = u_foliage ? vec4(b.rgb, a.r * b.a) : vec4(a.rgb * b.rgb, a.a);
  if (t.a < u_alphaTest) discard;
  vec3 base = u_noMaterials ? vec3(0.5) : t.rgb * u_tint.rgb;
  vec3 n = normalize(v_nrm);
  float ndl = abs(dot(n, u_sunDir));
  vec3 c = base * (0.6 + 0.4 * ndl);
  // u_selfLit = (threshold, strength): bright texels glow.
  float brightness = dot(base, vec3(0.299, 0.587, 0.114));
  float glow = max(0.0, brightness - (1.0 - u_selfLit.x));
  c += base * (u_selfLit.y * glow / max(u_selfLit.x, 0.0001));
  c = mix(u_materialView ? base : c, vec3(0.30, 0.56, 1.0), v_hl * 0.45);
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
    original_bounds_y: [f32; 4],
}

/// A coarser level of detail: switch distance, (pos, normal, uv, index) buffers, index count.
pub(crate) struct GpuLod {
    pub(crate) distance: f32,
    pub(crate) bufs: (WebGlBuffer, WebGlBuffer, WebGlBuffer, WebGlBuffer),
    pub(crate) index_count: i32,
}

pub(crate) struct GpuMesh {
    /// LOD 1.. in increasing distance.
    pub(crate) lods: Vec<GpuLod>,
    pub(crate) bufs: (WebGlBuffer, WebGlBuffer, WebGlBuffer, WebGlBuffer),
    pub(crate) index_count: i32,
    pub(crate) bounds: (Vec3, Vec3),
    pick_positions: Vec<Vec3>,
    pick_indices: Vec<u32>,
    /// LOD0 vertex -> welded id (exact position + normal, first-occurrence order),
    /// the vertex order of the baked mesh light.
    pub(crate) weld: Vec<u32>,
    pub(crate) welded: usize,
    /// Skinned clip: (bind positions 16 B/vertex, bind normals, skin, skeleton).
    anim: Option<(Vec<u8>, Vec<u8>, Vec<u8>, sky_formats::mesh::Skeleton)>,
    skin_input: Option<crate::skinning::SkinInput>,
    skin_time: Option<f32>,
    eye_pose: Option<(Vec3, Vec3)>,
}

/// Everything that makes two instances drawable in one instanced call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BatchKey {
    wing: bool,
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
    wing: bool,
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
    /// Sky Kid part (wardrobe); see `PreviewRenderer::avatar_only`.
    pub avatar: bool,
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
    source_transforms: Vec<[f32; 16]>,
    source_deleted: Vec<bool>,
    source_edited: Vec<bool>,
    source_edit_state: BTreeMap<usize, ([f32; 16], bool)>,
    /// (instance, base transform, BIN motion tracks) for animated instances.
    motion: Vec<(usize, Mat4, Vec<crate::motion::Motion>)>,
    animated_batches: Vec<usize>,
    /// Instances whose transform is simulated outside (dark creatures).
    driven: HashMap<usize, Mat4>,
    skinner: Option<crate::skinning::GpuSkinner>,
    skin_batches: Vec<usize>,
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
    occlusion: RefCell<Occlusion>,
    /// Sky Kid (wardrobe) pose: action pack + current global frame for the avatar parts.
    pub avatar: Option<AvatarPose>,
}

#[derive(Clone, Copy)]
pub struct Lighting {
    pub clouds: bool,
    pub fog: bool,
    pub shadows: bool,
    pub ao: bool,
    pub baked: bool,
    pub materials: bool,
}

impl Default for Lighting {
    fn default() -> Self {
        Self { clouds: true, fog: true, shadows: true, ao: true, baked: true, materials: true }
    }
}

pub struct PreviewRenderer {
    terrain_prog: WebGlProgram,
    mesh_prog: WebGlProgram,
    patrol_light: PatrolLight,
    u_t_vp: Option<WebGlUniformLocation>,
    u_t_mat: Option<WebGlUniformLocation>,
    u_t_sun: Option<WebGlUniformLocation>,
    u_t_view: Option<WebGlUniformLocation>,
    u_t_no_materials: Option<WebGlUniformLocation>,
    u_t_no_baked: Option<WebGlUniformLocation>,
    u_m_no_materials: Option<WebGlUniformLocation>,
    u_m_material_view: Option<WebGlUniformLocation>,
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
    pub lighting: Lighting,
    pub show_candles: bool,
    pub show_wings: bool,
    /// Wardrobe backdrop: draw only Sky Kid parts (plus sky / atmosphere).
    pub avatar_only: bool,
}

fn tex_param(params: &[ShaderParam], names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| ShaderParam::texture(params, n)).map(|t| t.to_ascii_lowercase()).filter(|t| t != "white")
}

// shortcut: one static-geometry ray clips the beam and anchors its footprint; upgrade
// to a light-space depth map for dynamic blockers and shadows across the whole cone.
const PATROL_LIGHT_VS: &str = r#"#version 300 es
uniform mat4 u_viewProj;
uniform vec3 u_eye, u_end, u_side, u_up;
out vec2 v_beam;
out vec3 v_world;
void main() {
    float t = float(gl_VertexID >> 1);
    float side = float(gl_VertexID & 1) * 2.0 - 1.0;
    float width = mix(0.035, 1.0, t);
    v_beam = vec2(side * width, t);
    v_world = dot(u_up, u_up) > 0.0
        ? u_end + u_side * side + u_up * (t * 2.0 - 1.0)
        : mix(u_eye, u_end, t) + u_side * side * width;
    gl_Position = u_viewProj * vec4(v_world, 1.0);
}"#;

const PATROL_LIGHT_FS: &str = r#"#version 300 es
precision highp float;
uniform highp sampler2D u_patrolDepth;
uniform mat4 u_invViewProj;
uniform vec3 u_eye, u_end, u_up, u_hitNormal;
in vec2 v_beam;
in vec3 v_world;
out vec4 o_color;
void main() {
    float strength;
    bool hit = dot(u_hitNormal, u_hitNormal) > 0.0;
    if (dot(u_up, u_up) > 0.0) {
        ivec2 pixel = ivec2(gl_FragCoord.xy);
        float depth = texelFetch(u_patrolDepth, pixel, 0).r;
        if (depth <= 0.0 || any(greaterThanEqual(pixel, textureSize(u_patrolDepth, 0)))) discard;
        vec2 ndc = gl_FragCoord.xy / vec2(textureSize(u_patrolDepth, 0)) * 2.0 - 1.0;
        vec4 world = u_invViewProj * vec4(ndc, depth * 2.0 - 1.0, 1.0);
        vec3 offset = world.xyz / world.w - u_end;
        vec3 axis = normalize(u_end - u_eye);
        float radius = clamp(length(u_end - u_eye) * 0.145, 0.45, 8.0);
        float radial = length(offset - axis * dot(offset, axis)) / radius;
        float planeDistance = abs(dot(offset, u_hitNormal));
        strength = 0.85 * (1.0 - smoothstep(0.05, 1.0, radial))
                        * (1.0 - smoothstep(0.35, 1.8, planeDistance));
    } else {
        if (hit && dot(v_world - u_end, u_hitNormal) < -0.03) discard;
        float width = mix(0.035, 1.0, v_beam.y);
        float across = 1.0 - smoothstep(0.0, 1.0, abs(v_beam.x) / width);
        float along = hit ? 1.0 - 0.53 * v_beam.y : 1.0 - smoothstep(0.12, 1.0, v_beam.y);
        strength = 0.50 * across * along;
    }
    o_color = vec4(0.32, 0.69, 1.0, strength);
}"#;

struct PatrolLight {
    program: WebGlProgram,
    vp: Option<WebGlUniformLocation>,
    inv_vp: Option<WebGlUniformLocation>,
    depth: Option<WebGlUniformLocation>,
    eye: Option<WebGlUniformLocation>,
    end: Option<WebGlUniformLocation>,
    side: Option<WebGlUniformLocation>,
    up: Option<WebGlUniformLocation>,
    hit_normal: Option<WebGlUniformLocation>,
}

impl PatrolLight {
    fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, PATROL_LIGHT_VS, PATROL_LIGHT_FS)?;
        Ok(Self {
            vp: gl::uniform(gl, &program, "u_viewProj"),
            inv_vp: gl::uniform(gl, &program, "u_invViewProj"),
            depth: gl::uniform(gl, &program, "u_patrolDepth"),
            eye: gl::uniform(gl, &program, "u_eye"),
            end: gl::uniform(gl, &program, "u_end"),
            side: gl::uniform(gl, &program, "u_side"),
            up: gl::uniform(gl, &program, "u_up"),
            hit_normal: gl::uniform(gl, &program, "u_hitNormal"),
            program,
        })
    }

    fn draw(&self, gl: &GL, level: &LevelGpu, filter: &BatchFilter<'_>, vp: Mat4,
        camera: Vec3, (eye, direction): (Vec3, Vec3), opaque_depth: &WebGlTexture,
        raycast: &dyn Fn(Vec3, Vec3) -> Option<(f32, Vec3)>, stats: &mut Stats,
    ) {
        let mut started = false;
        for batch in level.batches.iter().filter(|b| b.mesh == "chardarkcreatureanim" && filter.visible(b)) {
            for &index in &batch.instances {
                let instance = &level.instances[index as usize];
                if !instance.render || ShaderParam::vec4(&instance.params, "u_editorPatrolLight").is_none() {
                    continue;
                }
                let model = Mat4::from_cols_array(&instance.transform);
                let eye = model.transform_point3(eye);
                let Some(direction) = model.transform_vector3(direction).try_normalize() else { continue };
                let ray = direction * 80.0;
                let (fraction, normal) = raycast(eye, ray).unwrap_or((1.0, Vec3::ZERO));
                let end = eye + ray * fraction;
                let radius = (ray.length() * fraction * 0.145).clamp(0.45, 8.0);
                let side = direction.cross(camera - eye).try_normalize()
                    .unwrap_or_else(|| direction.any_orthonormal_vector());
                if !started {
                    crate::gl::use_program(&gl, Some(&self.program));
                    gl.bind_vertex_array(None);
                    gl.disable(GL::CULL_FACE);
                    gl.disable(GL::POLYGON_OFFSET_FILL);
                    gl.enable(GL::DEPTH_TEST);
                    gl.depth_func(GL::GEQUAL);
                    gl.depth_mask(false);
                    gl.color_mask(true, true, true, false);
                    gl.enable(GL::BLEND);
                    gl.blend_func(GL::SRC_ALPHA, GL::ONE);
                    gl.uniform_matrix4fv_with_f32_array(self.vp.as_ref(), false, &vp.to_cols_array());
                    gl.uniform_matrix4fv_with_f32_array(self.inv_vp.as_ref(), false, &vp.inverse().to_cols_array());
                    gl.active_texture(GL::TEXTURE0);
                    gl.bind_texture(GL::TEXTURE_2D, Some(opaque_depth));
                    gl.uniform1i(self.depth.as_ref(), 0);
                    started = true;
                }
                let set = |uniform: &Option<WebGlUniformLocation>, v: Vec3| {
                    gl.uniform3f(uniform.as_ref(), v.x, v.y, v.z);
                };
                set(&self.eye, eye);
                set(&self.end, end);
                set(&self.hit_normal, normal);
                set(&self.up, Vec3::ZERO);
                set(&self.side, side * radius);
                gl.draw_arrays(GL::TRIANGLE_STRIP, 0, 4);
                stats.draw_calls += 1;
                stats.triangles += 2;
                if normal != Vec3::ZERO && fraction > 0.001 {
                    let facing = (camera - end).try_normalize().unwrap_or(-direction);
                    let right = facing.any_orthonormal_vector();
                    let extent = radius / (-normal.dot(direction)).max(0.27) + 2.0;
                    set(&self.side, right * extent);
                    set(&self.up, facing.cross(right) * extent);
                    gl.disable(GL::DEPTH_TEST);
                    gl.draw_arrays(GL::TRIANGLE_STRIP, 0, 4);
                    gl.enable(GL::DEPTH_TEST);
                    stats.draw_calls += 1;
                    stats.triangles += 2;
                }
            }
        }
        if started {
            gl.disable(GL::BLEND);
            gl.depth_mask(true);
            gl.color_mask(true, true, true, true);
        }
    }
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
            u_t_no_materials: u(&terrain_prog, "u_noMaterials"),
            u_t_no_baked: u(&terrain_prog, "u_noBaked"),
            u_m_no_materials: u(&mesh_prog, "u_noMaterials"),
            u_m_material_view: u(&mesh_prog, "u_materialView"),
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
            patrol_light: PatrolLight::new(gl)?,
            caps,
            layer_visible: [true, true, true, true, true, true, false],
            hidden_groups: HashSet::new(),
            show_events: true,
            hidden_events: HashSet::new(),
            terrain_view: 0,
            lighting: Lighting::default(),
            show_candles: true,
            show_wings: true,
            avatar_only: false,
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

        let mut terrain = (p.terrain.vertex_count > 0).then(|| {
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
            GpuTerrain { vao, vbo, ibo, chunks: t.chunks.clone(), original_bounds_y: [0.0; 4] }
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
                wing: inst.resource.to_ascii_lowercase().starts_with("wingbuffchild")
                    || inst.params.iter().any(|p| p.uniform == crate::models::WING_HALO),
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
                wing: k.wing,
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
                avatar: instances.iter().any(|&i| p.instances[i as usize].object >= AVATAR_OBJECT_FLOOR),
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
        if let Some(terrain) = &mut terrain {
            terrain.original_bounds_y = [bmin.y, bmax.y, wmin.y, wmax.y];
        }
        LevelGpu {
            name: p.name.clone(),
            terrain,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            texture_bytes: 0,
            batches,
            instances: p.instances.clone(),
            source_transforms: p.instances.iter().map(|i| i.transform).collect(),
            source_deleted: vec![false; p.instances.len()],
            source_edited: vec![false; p.instances.len()],
            source_edit_state: BTreeMap::new(),
            motion,
            animated_batches,
            driven: HashMap::new(),
            skinner: crate::skinning::GpuSkinner::new(gl),
            skin_batches: Vec::new(),
            instance_batch,
            mat_tex,
            bounds_min: bmin,
            bounds_max: bmax,
            world_min: wmin,
            world_max: wmax,
            mesh_failures: HashMap::new(),
            selected: None,
            events: p.events.clone(),
            occlusion: RefCell::new(Occlusion::default()),
            avatar: None,
        }
    }

    /// Upload a mesh and finish every batch that was waiting for it.
    pub fn add_mesh(&self, gl: &GL, level: &mut LevelGpu, m: &MeshData) {
        level.invalidate_occlusion(gl);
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
        let skin_input = m.skeleton.as_ref().filter(|_| level.skinner.is_some())
            .and_then(|s| crate::skinning::SkinInput::new(gl, &m.positions, &m.normals, &m.skin, s.bones.len()));
        let lods = m.lods.iter().map(|lod| GpuLod {
            distance: lod.distance,
            bufs: (gl::buffer_u8(gl, GL::ARRAY_BUFFER, &lod.positions), gl::buffer_u8(gl, GL::ARRAY_BUFFER, &lod.normals),
                gl::buffer_u8(gl, GL::ARRAY_BUFFER, &lod.uvs), gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &lod.indices)),
            index_count: lod.indices.len() as i32,
        }).collect();
        let gm = GpuMesh { lods, pick_positions: decode_pick_positions(&m.positions, 16), pick_indices: m.indices.clone(), skin_input, skin_time: None, eye_pose: None, bufs: (pos, nrm, uv, ibo), index_count: m.indices.len() as i32, bounds: (Vec3::from(m.bounds_min), Vec3::from(m.bounds_max)), weld, welded: ids.len(), anim: m.skeleton.clone().map(|s| (m.positions.clone(), m.normals.clone(), m.skin.clone(), s)) };
        for bi in 0..level.batches.len() {
            if level.batches[bi].mesh == m.key && level.batches[bi].vao.is_none() {
                self.realise_batch(gl, level, bi, &gm);
                if gm.anim.is_some() { level.skin_batches.push(bi); }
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
            data.extend_from_slice(&if level.source_deleted[i as usize] { [0.0; 16] } else { inst.transform });
            let hl = if level.selected == Some(i) { 1.0 } else { 0.0 };
            data.extend_from_slice(&[0.0, hl, 0.0, 0.0]);
            if !level.source_deleted[i as usize] {
                let (lo, hi) = transform_aabb(&m, bmin, bmax);
                wmin = wmin.min(lo);
                wmax = wmax.max(hi);
            }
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

/// Replace the Sky Kid parts in place (wardrobe outfit change). Old avatar batches are emptied
    /// rather than removed so batch indices held elsewhere stay valid; new parts get their own
    /// batch each and are realised at once when their mesh is already resident.
    pub fn set_avatar_parts(&self, gl: &GL, level: &mut LevelGpu, parts: &[MeshInstance], groups: &BTreeMap<String, String>) {
        level.invalidate_occlusion(gl);
        for b in level.batches.iter_mut() {
            if b.instances.iter().any(|&i| level.instances[i as usize].object >= AVATAR_OBJECT_FLOOR) {
                b.instances.clear();
                if let Some(v) = b.vao.take() { gl.delete_vertex_array(Some(&v)); }
                if let Some(ib) = b.inst_buf.take() { gl.delete_buffer(Some(&ib)); }
            }
        }
        for part in parts {
            let index = level.instances.len() as u32;
            level.instances.push(part.clone());
            level.source_transforms.push(part.transform);
            level.source_deleted.push(false);
            level.source_edited.push(false);
            level.instance_batch.push((level.batches.len(), 0));
            let group = groups.get(&part.shader).cloned().unwrap_or_default();
            level.batches.push(Batch {
                wing: false,
                scale1: 1.0,
                off2: [0.0, 0.0],
                tint: [1.0; 3],
                alpha_test: group.starts_with("AlphaTest") || part.shader.contains("AlphaTest"),
                alpha_fade: 0.0,
                self_lit: [0.0; 2],
                mesh: part.resource.to_ascii_lowercase(),
                shader: part.shader.clone(),
                tex1: tex_param(&part.params, &["u_diffuse1Tex", "u_texture", "u_diffuseTex", "u_tex"]),
                tex2: tex_param(&part.params, &["u_diffuse2Tex"]),
                layer: layer_for_group(Some(group.as_str()).filter(|g| !g.is_empty()), &part.shader),
                group,
                events: Vec::new(),
                avatar: true,
                instances: vec![index],
                vao: None,
                inst_buf: None,
                world_min: Vec3::splat(f32::INFINITY),
                world_max: Vec3::splat(f32::NEG_INFINITY),
            });
            let bi = level.batches.len() - 1;
            if let Some(gm) = level.meshes.remove(&level.batches[bi].mesh) {
                self.realise_batch(gl, level, bi, &gm);
                if gm.anim.is_some() { level.skin_batches.push(bi); }
                let key = level.batches[bi].mesh.clone();
                level.meshes.insert(key, gm);
            }
        }
        if let Some(pose) = level.avatar.as_mut() { pose.applied = None; }
    }

    pub fn add_texture(&self, gl: &GL, level: &mut LevelGpu, t: &TextureData) -> Result<(), String> {
        level.invalidate_occlusion(gl);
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

    fn occluded(&self, gl:&GL, level:&LevelGpu, index:usize, vp:Mat4)->bool {
        let b=&level.batches[index];
        // Displaced/camera-facing geometry has no proven conservative bounds.
        if !batch_occlusion_bounds_are_safe(level,b) { return false; }
        let Some(bounds)=OcclusionBounds::expanded(b.world_min,b.world_max) else{return false};
        crate::gl::use_program(&gl, Some(&self.mesh_prog));
        gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(),false,&vp.to_cols_array());
        gl.uniform1f(self.u_m_alpha_test.as_ref(),-1.0);
        gl.uniform1i(self.u_m_foliage.as_ref(),0);
        for unit in [GL::TEXTURE0,GL::TEXTURE1] {gl.active_texture(unit);gl.bind_texture(GL::TEXTURE_2D,Some(&self.white));}
        level.occlusion.borrow_mut().test(gl,index,bounds,vp)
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
        bodycam: bool,
        light_depth: &WebGlTexture,
        raycast: &dyn Fn(Vec3, Vec3) -> Option<(f32, Vec3)>,
    ) -> Stats {
        let mut stats = Stats { draw_calls: 0, triangles: 0, batches_culled: 0 };
        gl.disable(GL::CULL_FACE);
        gl.disable(GL::BLEND);
        gl.disable(GL::POLYGON_OFFSET_FILL);
        let material_view = crate::official::material_view();
        let sun = Vec3::new(0.35, 0.85, 0.4).normalize();

        let main = main_camera(cam, level);
        let planes = frustum_planes(&main.view_proj_gl());
        // Same image orientation as the official (Vulkan) passes.
        let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        // Reversed-Z depth (the engine's convention; see Camera::proj_vulkan_reverse).
        let vp = flip * main.view_proj_reverse_gl();

        crate::gl::use_program(&gl, Some(&self.mesh_prog));
        gl.uniform3f(self.u_m_sun.as_ref(), sun.x, sun.y, sun.z);
        gl.uniform1i(self.u_m_tex1.as_ref(), 0);
        gl.uniform1i(self.u_m_tex2.as_ref(), 1);
        gl.uniform1i(self.u_m_no_materials.as_ref(), 0);
        gl.uniform1i(self.u_m_material_view.as_ref(), i32::from(material_view));

        // 1. Sky: painted first with no depth. The official `SkyDomeFade` dome
        //    replaces the baked skybox meshes entirely once it is ready.
        let mut official_dome = false;
        // Scene alpha stays 0 for the whole scene: FogUpsample treats
        // opaque.w = 1 as "show this surface through the clouds in front".
        gl.color_mask(true, true, true, false);
        if !bodycam && self.layer_visible[Layer::Sky as usize] {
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
                sky.far = ((level.bounds_max - level.bounds_min).length() * 2.0).max(main.far * 2.0);
                crate::gl::use_program(&gl, Some(&self.mesh_prog));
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

        crate::gl::use_program(&gl, Some(&self.mesh_prog));
        gl.uniform1i(self.u_m_no_materials.as_ref(), i32::from(!material_view && !self.lighting.materials));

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
            let show_c = !bodycam && (material_view || (self.lighting.clouds && self.layer_visible[Layer::Clouds as usize]));
            if show_t || show_c {
                crate::gl::use_program(&gl, Some(&self.terrain_prog));
                gl.uniform_matrix4fv_with_f32_array(self.u_t_vp.as_ref(), false, &vp.to_cols_array());
                gl.uniform3f(self.u_t_sun.as_ref(), sun.x, sun.y, sun.z);
                gl.uniform1i(self.u_t_view.as_ref(), if material_view { 2 } else { self.terrain_view });
                gl.uniform1i(self.u_t_no_materials.as_ref(), i32::from(!material_view && !self.lighting.materials));
                gl.uniform1i(self.u_t_no_baked.as_ref(), i32::from(!self.lighting.baked));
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

        crate::gl::use_program(&gl, Some(&self.mesh_prog));
        gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());
        let mut filter = self.batch_filter(level);
        filter.lighting.clouds = !bodycam && (material_view || filter.lighting.clouds);
        let visible = |b: &&Batch| filter.visible(b) && b.vao.is_some();
        // Official material when the batch's shader fits; preview otherwise.
        let mut draw_model = |batch: &Batch, alpha: f32, stats: &mut Stats| {
            if let Some((calls, triangles)) = official_models(&main, batch, None) {
                stats.draw_calls += calls;
                stats.triangles += triangles;
                crate::gl::use_program(&gl, Some(&self.mesh_prog));
            } else {
                self.draw_batch(gl, level, batch, alpha, stats);
            }
        };

        // 3. Opaque, then decals with depth bias (they sit on top of terrain).
        let mut opaque:Vec<usize> = level.batches.iter().enumerate().filter(|(_,b)| matches!(b.layer,Layer::Opaque|Layer::ColliderOnly) && visible(b)).map(|(i,_)|i).collect();
        // Stable occluders first, near-to-far. A query is issued BEFORE its
        // target's own draw, so its depth cannot make it hide itself.
        opaque.sort_by(|&a,&b| {
            let sa=transparent_batch_bounds_are_static(level,&level.batches[a],a);
            let sb=transparent_batch_bounds_are_static(level,&level.batches[b],b);
            sb.cmp(&sa).then_with(|| {
                let distance=|i:usize| {let b=&level.batches[i]; ((b.world_min+b.world_max)*0.5-main.position).length_squared()};
                distance(a).total_cmp(&distance(b))
            })
        });
        let mut dynamics=Vec::new();
        for bi in opaque {
            if !transparent_batch_bounds_are_static(level,&level.batches[bi],bi) {dynamics.push(bi);continue;}
            let b=&level.batches[bi];
            if !aabb_visible(&planes,b.world_min,b.world_max) {stats.batches_culled+=1;continue;}
            if self.occluded(gl,level,bi,vp) {stats.batches_culled+=1;continue;}
            draw_model(b,1.0,&mut stats);
        }
        // Query non-occluders against static opaque depth only. In particular,
        // a moving opaque object must never hide a target in a cached result.
        for (bi,b) in level.batches.iter().enumerate() {
            if (b.layer==Layer::Transparent || dynamics.contains(&bi)) && filter.visible(b) && aabb_visible(&planes,b.world_min,b.world_max) {
                self.occluded(gl,level,bi,vp);
            }
        }
        for bi in dynamics {
            let b=&level.batches[bi];
            if !aabb_visible(&planes,b.world_min,b.world_max) {continue;}
            let hidden=OcclusionBounds::expanded(b.world_min,b.world_max).is_some_and(|bounds|level.occlusion.borrow().hidden(bi,bounds));
            if hidden {stats.batches_culled+=1;continue;}
            draw_model(b,1.0,&mut stats);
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
        crate::gl::use_program(&gl, Some(&self.mesh_prog));
        gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());

        // 4. Transparent, back to front per *instance* (a batch can hold far-apart
        //    instances, e.g. OrbitEnd's huge star-field cards). Official draws go
        //    one instance at a time; batches the official path cannot draw fall
        //    back to the preview once per batch.
        let mut trans: Vec<(f32, usize, u32)> = Vec::new();
        for (bi, b) in level.batches.iter().enumerate() {
            // shortcut: the fog pass is not wired yet. Its proxy geometry must
            // stay out of scene color in both shaded and diagnostic views.
            if b.shader == "FogVolume" || (material_view && matches!(b.group.as_str(), "LensFlare" | "Flames")) {
                continue;
            }
            if b.layer != Layer::Transparent || !filter.visible(b) || b.vao.is_none() {
                continue;
            }
            // Camera-facing and animated geometry can extend beyond its static mesh AABB.
            let static_bounds = transparent_batch_bounds_are_static(level, b, bi);
            if batch_occlusion_bounds_are_safe(level,b) && OcclusionBounds::expanded(b.world_min,b.world_max).is_some_and(|bounds|level.occlusion.borrow().hidden(bi,bounds)) {stats.batches_culled+=1;continue;}
            if static_bounds && !transparent_aabb_visible(&planes, Some((b.world_min, b.world_max))) {
                continue;
            }
            for &i in &b.instances {
                if !level.instance_visible(i) { continue; }
                if static_bounds && !transparent_aabb_visible(&planes, level.instance_world_bounds(i)) {
                    continue;
                }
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
        let mut halos = Vec::new();
        for (_, bi, i) in trans {
            let b = &level.batches[bi];
            if crate::models::is_wing_halo(level, b) {
                halos.push((b, i));
                continue;
            }
            if let Some((calls, triangles)) = official_models(&main, b, Some(i)) {
                stats.draw_calls += calls;
                stats.triangles += triangles;
                crate::gl::use_program(&gl, Some(&self.mesh_prog));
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
            crate::gl::use_program(&gl, Some(&self.mesh_prog));
            gl.uniform_matrix4fv_with_f32_array(self.u_m_vp.as_ref(), false, &vp.to_cols_array());
        }

        if !material_view && !halos.is_empty() {
            gl.enable(GL::BLEND);
            gl.depth_mask(false);
            for (batch, instance) in halos {
                if let Some((calls, triangles)) = official_models(&main, batch, Some(instance)) {
                    stats.draw_calls += calls;
                    stats.triangles += triangles;
                }
            }
            gl.depth_mask(true);
            gl.disable(GL::BLEND);
        }

        // FogUpsample rebuilds sky pixels from scratch, so draw the searchlight
        // into the composited HDR scene while its opaque depth is still bound.
        if let Some(eye) = level.meshes.get("chardarkcreatureanim").and_then(|mesh| mesh.eye_pose).filter(|_| !bodycam && !material_view) {
            self.patrol_light.draw(gl, level, &filter, vp, main.position, eye, light_depth, raycast, &mut stats);
        }
        gl.bind_vertex_array(None);
        stats
    }

    pub fn free_level(&self, gl: &GL, level: LevelGpu) {
        level.occlusion.borrow_mut().free(gl);
        if let Some(t) = &level.terrain {
            gl.delete_vertex_array(Some(&t.vao));
            gl.delete_buffer(Some(&t.vbo));
            gl.delete_buffer(Some(&t.ibo));
        }
        if let Some(skinner) = level.skinner { skinner.free(gl); }
        for m in level.meshes.values() {
            if let Some(input) = &m.skin_input { input.free(gl); }
            for (a, b, c, d) in std::iter::once(&m.bufs).chain(m.lods.iter().map(|lod| &lod.bufs)) {
                for buf in [a, b, c, d] {
                    gl.delete_buffer(Some(buf));
                }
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
        // Static DarkStone can explicitly author a zero tint.
        if inst.shader.contains("DarkStone") || c[0] + c[1] + c[2] > 0.0 {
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

fn transparent_batch_bounds_are_static(level: &LevelGpu, batch: &Batch, index: usize) -> bool {
    batch_occlusion_bounds_are_safe(level, batch)
        && level.animated_batches.binary_search(&index).is_err()
}

// Rigid BIN motion has exact world bounds refreshed before querying. Skinned,
// billboard and shader-displaced effects keep running until proven bounded.
fn batch_occlusion_bounds_are_safe(level: &LevelGpu, batch: &Batch) -> bool {
    batch.layer != Layer::Sky
        && !crate::models::is_wing_halo(level, batch)
        && !matches!(batch.group.as_str(), "Sprites" | "LensFlare" | "Flames" | "Trails" | "Cloud" | "FogVolume")
        && level.meshes.get(&batch.mesh).is_some_and(|mesh| mesh.anim.is_none())
}

fn transparent_aabb_visible(planes: &[glam::Vec4; 6], bounds: Option<(Vec3, Vec3)>) -> bool {
    let Some((min, max)) = bounds else { return true };
    if !min.is_finite() || !max.is_finite() || min.cmpgt(max).any() {
        return true;
    }
    aabb_visible(planes, min, max)
}

#[cfg(test)]
#[test]
fn transparent_culling_handles_separate_instances_and_invalid_bounds() {
    let planes = frustum_planes(&Mat4::IDENTITY);
    let inside = (Vec3::splat(-0.25), Vec3::splat(0.25));
    let outside = (Vec3::new(2.0, -0.25, 0.0), Vec3::new(3.0, 0.25, 0.0));
    assert!(transparent_aabb_visible(&planes, Some((inside.0.min(outside.0), inside.1.max(outside.1)))));
    assert!(transparent_aabb_visible(&planes, Some(inside)));
    assert!(!transparent_aabb_visible(&planes, Some(outside)));
    assert!(transparent_aabb_visible(&planes, Some((Vec3::new(1.0, -0.5, 0.0), Vec3::new(2.0, 0.5, 0.0)))));
    assert!(transparent_aabb_visible(&planes, None));
    assert!(transparent_aabb_visible(&planes, Some((Vec3::NAN, Vec3::ONE))));
    assert!(transparent_aabb_visible(&planes, Some((Vec3::ONE, Vec3::ZERO))));
    let transformed = transform_aabb(&Mat4::from_translation(Vec3::X * 4.0), inside.0, inside.1);
    assert!(!transparent_aabb_visible(&planes, Some(transformed)));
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

pub fn main_camera(cam: &Camera, level: &LevelGpu) -> Camera {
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
    main
}

impl LevelGpu {
    /// Source overrides are absolute transforms; an empty list restores the loaded scene.
    pub fn instance_visible(&self, index: u32) -> bool {
        self.source_deleted.get(index as usize).is_some_and(|deleted| !deleted)
    }

    /// Static walk collision uses the same geometry and edits as rendering.
    pub fn source_collision_triangles(&self, index: u32, original: bool) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let source = (|| {
            let instance = self.instances.get(index as usize)?;
            let batch = self.batches.get(self.instance_batch[index as usize].0)?;
            let mesh = self.meshes.get(&batch.mesh)?;
            if batch.layer != Layer::Opaque || mesh.anim.is_some() || instance.shader == "Candle"
                || !instance.motion.is_empty() || (!original && !self.instance_visible(index))
            {
                return None;
            }
            let transform = if original { &self.source_transforms[index as usize] } else { &instance.transform };
            Some((mesh, Mat4::from_cols_array(transform)))
        })();
        source.into_iter().flat_map(|(mesh, model)| {
            mesh.pick_indices.chunks_exact(3).filter_map(move |ids| {
                let a = mesh.pick_positions.get(ids[0] as usize)?;
                let b = mesh.pick_positions.get(ids[1] as usize)?;
                let c = mesh.pick_positions.get(ids[2] as usize)?;
                Some([model.transform_point3(*a), model.transform_point3(*b), model.transform_point3(*c)])
            })
        })
    }

    pub fn source_instance_overridden(&self, index: u32) -> bool {
        self.source_edited.get(index as usize).copied().unwrap_or(false)
    }

    pub fn set_source_instance_edits(&mut self, gl: &GL, edits: &[(u32, [f32; 16], bool)]) {
        let next: BTreeMap<_, _> = edits.iter().filter_map(|&(index, transform, deleted)| {
            let index = index as usize;
            (index < self.instances.len() && transform.iter().all(|x| x.is_finite()))
                .then_some((index, (transform, deleted)))
        }).collect();
        if self.source_edit_state == next { return; }
        self.invalidate_occlusion(gl);
        let changed = self.source_edit_state.keys()
            .filter(|index| self.source_edit_state.get(index) != next.get(index))
            .chain(next.keys().filter(|index| !self.source_edit_state.contains_key(index)));
        let mut dirty_batches = Vec::new();
        for &index in changed {
            let edit = next.get(&index);
            let (transform, deleted) = edit.copied().unwrap_or((self.source_transforms[index], false));
            self.instances[index].transform = transform;
            self.source_edited[index] = edit.is_some();
            self.source_deleted[index] = deleted;
            dirty_batches.push(self.instance_batch[index].0);
        }
        self.source_edit_state = next;
        dirty_batches.sort_unstable();
        dirty_batches.dedup();
        // Keep stable instance slots for selection/highlight, collapsing deleted fallback geometry.
        for index in dirty_batches {
            let batch = &mut self.batches[index];
            let mut data = Vec::with_capacity(batch.instances.len() * 20);
            batch.world_min = Vec3::splat(f32::INFINITY);
            batch.world_max = Vec3::splat(f32::NEG_INFINITY);
            let mesh = self.meshes.get(&batch.mesh);
            for &index in &batch.instances {
                let transform = self.instances[index as usize].transform;
                let deleted = self.source_deleted[index as usize];
                data.extend_from_slice(&if deleted { [0.0; 16] } else { transform });
                data.extend_from_slice(&[0.0, if self.selected == Some(index) { 1.0 } else { 0.0 }, 0.0, 0.0]);
                if !deleted {
                    if let Some(mesh) = mesh {
                        let (lo, hi) = transform_aabb(&Mat4::from_cols_array(&transform), mesh.bounds.0, mesh.bounds.1);
                        batch.world_min = batch.world_min.min(lo);
                        batch.world_max = batch.world_max.max(hi);
                    }
                }
            }
            if let Some(buffer) = &batch.inst_buf {
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                gl.buffer_data_with_array_buffer_view(GL::ARRAY_BUFFER, &js_sys::Float32Array::from(data.as_slice()), GL::DYNAMIC_DRAW);
            }
        }
        for batch in &self.batches {
            if batch.layer != Layer::Sky && batch.world_min.is_finite() && batch.world_max.is_finite() {
                self.world_min = self.world_min.min(batch.world_min);
                self.world_max = self.world_max.max(batch.world_max);
                self.bounds_min = self.bounds_min.min(batch.world_min);
                self.bounds_max = self.bounds_max.max(batch.world_max);
            }
        }
    }

    /// Upload editor path poses after native motion, without rebuilding entire instance buffers.
    pub fn set_editor_motion(&mut self, gl: &GL, poses: &[(u32, [f32; 16])]) {
        let mut batches = Vec::new();
        for &(index, matrix) in poses {
            let index = index as usize;
            if index >= self.instances.len() || self.source_deleted[index] || self.instances[index].transform == matrix { continue; }
            self.instances[index].transform = matrix;
            let (batch_index, slot) = self.instance_batch[index];
            batches.push(batch_index);
            if let Some(buffer) = &self.batches[batch_index].inst_buf {
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                gl.buffer_sub_data_with_i32_and_array_buffer_view(GL::ARRAY_BUFFER, (slot * 80) as i32,
                    &js_sys::Float32Array::from(matrix.as_slice()));
            }
        }
        batches.sort_unstable(); batches.dedup();
        let changed = !batches.is_empty();
        for index in batches {
            let batch = &mut self.batches[index];
            let Some(mesh) = self.meshes.get(&batch.mesh) else { continue; };
            batch.world_min = Vec3::splat(f32::INFINITY);
            batch.world_max = Vec3::splat(f32::NEG_INFINITY);
            for &i in &batch.instances {
                if self.source_deleted[i as usize] { continue; }
                let model = Mat4::from_cols_array(&self.instances[i as usize].transform);
                let (lo, hi) = transform_aabb(&model, mesh.bounds.0, mesh.bounds.1);
                batch.world_min = batch.world_min.min(lo); batch.world_max = batch.world_max.max(hi);
            }
        }
        if changed { self.invalidate_occlusion(gl); }
    }

    pub fn invalidate_occlusion(&self, gl: &GL) { self.occlusion.borrow_mut().invalidate(gl); }

    fn prepare_occlusion(&self, gl: &GL, view: &Camera, renderer: &PreviewRenderer) {
        let main = main_camera(view, self);
        let mut key: Vec<u32> = main.view_proj_reverse_gl().to_cols_array().map(f32::to_bits).to_vec();
        key.extend([gl.drawing_buffer_width() as u32,gl.drawing_buffer_height() as u32]);
        key.extend(renderer.layer_visible.map(u32::from));
        key.extend([renderer.show_events as u32,renderer.show_candles as u32,renderer.show_wings as u32,renderer.lighting.clouds as u32,renderer.lighting.materials as u32,renderer.terrain_view as u32]);
        for set in [&renderer.hidden_groups,&renderer.hidden_events] { let mut names:Vec<_>=set.iter().collect();names.sort();for name in names {key.push(name.len() as u32);key.extend(name.bytes().map(u32::from));}key.push(u32::MAX); }
        self.occlusion.borrow_mut().begin(gl,key,self.batches.len());
    }
    /// Replace source terrain topology after a non-destructive chunk edit.
    pub fn set_source_terrain(&mut self, gl: &GL, source: &TerrainData) {
        self.invalidate_occlusion(gl);
        let Some(terrain) = &mut self.terrain else { return };
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&terrain.vbo));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &source.vertices, GL::DYNAMIC_DRAW);
        gl.bind_vertex_array(Some(&terrain.vao));
        gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&terrain.ibo));
        gl.buffer_data_with_array_buffer_view(GL::ELEMENT_ARRAY_BUFFER, &js_sys::Uint32Array::from(source.indices.as_slice()), GL::DYNAMIC_DRAW);
        gl.bind_vertex_array(None);
        terrain.chunks.clone_from(&source.chunks);
        let lo = Vec3::from(source.bounds_min);
        let hi = Vec3::from(source.bounds_max);
        if lo.is_finite() && hi.is_finite() {
            self.bounds_min = self.bounds_min.min(lo);
            self.bounds_max = self.bounds_max.max(hi);
            self.world_min = self.world_min.min(lo);
            self.world_max = self.world_max.max(hi);
        }
    }

    /// Upload the editor's replayed vertices and refresh terrain culling bounds.
    pub fn set_terrain_vertices(&mut self, gl: &GL, source: &TerrainData, vertices: &[u8]) {
        self.invalidate_occlusion(gl);
        let Some(terrain) = &mut self.terrain else { return };
        if vertices.len() != source.vertices.len() {
            return;
        }
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&terrain.vbo));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, vertices, GL::DYNAMIC_DRAW);
        let [bmin, bmax, wmin, wmax] = terrain.original_bounds_y;
        (self.bounds_min.y, self.bounds_max.y, self.world_min.y, self.world_max.y) = (bmin, bmax, wmin, wmax);
        terrain.chunks.clone_from(&source.chunks);
        if std::ptr::eq(vertices, source.vertices.as_slice()) {
            return;
        }
        for chunk in terrain.chunks.iter_mut().filter(|chunk| !chunk.extra) {
            for &index in chunk_indices(source, chunk) {
                let start = index as usize * TERRAIN_STRIDE;
                if let Some(vertex) = vertices.get(start..start + TERRAIN_STRIDE) {
                    let y = vertex_y(vertex);
                    chunk.min[1] = chunk.min[1].min(y);
                    chunk.max[1] = chunk.max[1].max(y);
                }
            }
            self.bounds_min.y = self.bounds_min.y.min(chunk.min[1]);
            self.bounds_max.y = self.bounds_max.y.max(chunk.max[1]);
            self.world_min.y = self.world_min.y.min(chunk.min[1]);
            self.world_max.y = self.world_max.y.max(chunk.max[1]);
        }
    }

    /// Update motion and visible skeletal poses for this render sample.
    /// Drive an instance's transform from an outside simulation (applied in `animate`).
    pub fn drive(&mut self, index: usize, transform: Mat4) {
        if index >= self.instances.len() || !transform.is_finite() { return; }
        if !self.motion.iter().any(|(i, _, _)| *i == index) {
            self.motion.push((index, transform, Vec::new()));
            let batch = self.instance_batch[index].0;
            if !self.animated_batches.contains(&batch) { self.animated_batches.push(batch); }
        }
        self.driven.insert(index, transform);
    }

    /// Replace one Vec4 material parameter of an instance (e.g. a creature's eye colour).
    pub fn set_instance_vec4(&mut self, index: usize, uniform: &str, value: [f32; 4]) {
        let Some(instance) = self.instances.get_mut(index) else { return };
        for p in &mut instance.params {
            if p.uniform == uniform { p.value = sky_formats::level::ParamValue::Vec4(value); }
        }
    }

    pub fn animate(&mut self, gl: &GL, time: f32, view: &Camera, renderer: &PreviewRenderer) {
        self.prepare_occlusion(gl,view,renderer);
        for (index, base, tracks) in &self.motion {
            if self.source_edited[*index] { continue; }
            let transform = self.driven.get(index).copied()
                .unwrap_or_else(|| tracks.iter().fold(*base, |model, motion| motion.apply(model, time)));
            self.instances[*index].transform = transform.to_cols_array();
        }
        for &index in &self.animated_batches {
            let batch = &mut self.batches[index];
            let Some(mesh) = self.meshes.get(&batch.mesh) else { continue };
            batch.world_min = Vec3::splat(f32::INFINITY);
            batch.world_max = Vec3::splat(f32::NEG_INFINITY);
            for &i in &batch.instances {
                if self.source_deleted[i as usize] { continue; }
                let model = Mat4::from_cols_array(&self.instances[i as usize].transform);
                let (lo, hi) = transform_aabb(&model, mesh.bounds.0, mesh.bounds.1);
                batch.world_min = batch.world_min.min(lo);
                batch.world_max = batch.world_max.max(hi);
            }
        }
        // Evaluate inexpensive rigid motion to detect emergence, but stop GPU
        // uploads/material submission while its current bounds remain hidden.
        for (index, _, _) in &self.motion {
            if self.source_edited[*index] { continue; }
            let (bi, slot) = self.instance_batch[*index];
            let batch = &self.batches[bi];
            let hidden = batch_occlusion_bounds_are_safe(self,batch) && OcclusionBounds::expanded(batch.world_min,batch.world_max)
                .is_some_and(|bounds|self.occlusion.borrow().hidden(bi,bounds));
            if hidden {continue;}
            if let Some(buffer) = &batch.inst_buf {
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                let matrix = js_sys::Float32Array::from(self.instances[*index].transform.as_slice());
                gl.buffer_sub_data_with_i32_and_array_buffer_view(GL::ARRAY_BUFFER, (slot * 80) as i32, &matrix);
            }
        }
        self.pose_avatar(gl);
        if self.skin_batches.is_empty() { return; }
        let main = main_camera(view, self);
        let frustum = frustum_planes(&main.view_proj_gl());
        let filter = renderer.batch_filter(self);
        for &index in &self.skin_batches {
            let batch = &self.batches[index];
            // Sky Kid parts follow the action pack (pose_avatar), never their own embedded clip.
            if batch.avatar || !filter.visible(batch) { continue; }
            let bend = batch.mesh == "chardarkcreatureanim";
            let pad = (batch.world_max - batch.world_min) * 0.125;
            // A searchlight can enter the view before its source mesh.
            if !bend && batch.layer != Layer::Sky && !aabb_visible(&frustum, batch.world_min - pad, batch.world_max + pad) {
                continue;
            }
            let mesh = self.meshes.get_mut(&batch.mesh).expect("realised skeletal batch");
            if mesh.skin_time == Some(time) { continue; }
            if let Some((pos, nrm, skin, skeleton)) = &mesh.anim {
                if let Some(palette) = skin_palette(skeleton, time, bend) {
                    mesh.eye_pose = if bend { eye_pose(skeleton, &palette) } else { None };
                    if let (Some(skinner), Some(input)) = (&self.skinner, &mesh.skin_input) {
                        skinner.run(gl, input, &mesh.bufs.0, &mesh.bufs.1, &palette);
                    } else {
                        skin_mesh(gl, mesh, pos, nrm, skin, &palette);
                    }
                }
                mesh.skin_time = Some(time);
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
    pub fn pick(&self, origin: Vec3, dir: Vec3, filter: &BatchFilter) -> Option<u32> {
        self.pick_hit(origin, dir, filter).map(|(index, _)| index)
    }

    /// Return the closest model hit as (index in self.instances, world-space distance).
    /// shortcut: uses base mesh triangles, without skeletal pose, shader displacement or per-pixel alpha.
    pub fn pick_hit(&self, origin: Vec3, dir: Vec3, filter: &BatchFilter) -> Option<(u32, f32)> {
        let dir = dir.try_normalize()?;
        if !origin.is_finite() { return None; }
        let material_view = crate::official::material_view();
        // Delayed occlusion results are a draw optimization. Picking resolves depth at the hit point.
        let mut best = None;
        let mut nearest = f32::INFINITY;
        for (i, inst) in self.instances.iter().enumerate() {
            if !inst.render || !self.instance_visible(i as u32) { continue; }
            let Some(&(bi, _)) = self.instance_batch.get(i) else { continue };
            let b = &self.batches[bi];
            if b.vao.is_none() || !filter.visible(b)
                || matches!(b.layer, Layer::Sky | Layer::ColliderOnly)
                || (matches!(b.layer, Layer::Transparent | Layer::Decal) && b.alpha_fade >= 1.0)
                || (b.layer == Layer::Transparent && (b.shader == "FogVolume"
                    || (material_view && matches!(b.group.as_str(), "LensFlare" | "Flames"))))
                || inst.params.iter().any(|p| p.uniform == crate::models::WING_HALO)
            {
                continue;
            }
            let Some(mesh) = self.meshes.get(&b.mesh) else { continue };
            let model = Mat4::from_cols_array(&inst.transform);
            if let Some(distance) = ray_mesh(origin, dir, model, mesh.bounds, &mesh.pick_positions, &mesh.pick_indices, nearest) {
                nearest = distance;
                best = Some((i as u32, distance));
            }
        }
        best
    }
}

/// Per-frame visibility of batches: layer, material group and event switches.
pub struct BatchFilter<'a> {
    layers: [bool; 7],
    hidden_groups: &'a HashSet<String>,
    lighting: Lighting,
    show_candles: bool,
    show_wings: bool,
    avatar_only: bool,
    event_hidden: Vec<bool>,
}

impl BatchFilter<'_> {
    pub fn visible(&self, b: &Batch) -> bool {
        let material_view = crate::official::material_view();
        let cloud = b.layer == Layer::Clouds || b.group == "Cloud";
        let water = b.shader.starts_with("Ocean");
        (self.layers[b.layer as usize] || (material_view && (cloud || water)))
            && (self.lighting.clouds || !cloud)
            && !(material_view && b.group == "FlowerShadows")
            && (self.show_candles || b.shader != "Candle")
            && (self.show_wings || !b.wing)
            && (!self.avatar_only || b.avatar)
            && !self.hidden_groups.contains(&b.group)
            && !b.events.iter().any(|&e| self.event_hidden.get(e as usize).copied().unwrap_or(false))
    }
}

impl PreviewRenderer {
    pub fn batch_filter<'a>(&'a self, level: &LevelGpu) -> BatchFilter<'a> {
        BatchFilter {
            layers: self.layer_visible,
            hidden_groups: &self.hidden_groups,
            lighting: self.lighting,
            show_candles: self.show_candles,
            show_wings: self.show_wings,
            avatar_only: self.avatar_only,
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
    let (mut entry, mut exit) = (0.0_f32, f32::INFINITY);
    for axis in 0..3 {
        if d[axis] == 0.0 {
            if o[axis] < lo[axis] || o[axis] > hi[axis] { return None; }
        } else {
            let a = (lo[axis] - o[axis]) / d[axis];
            let b = (hi[axis] - o[axis]) / d[axis];
            entry = entry.max(a.min(b));
            exit = exit.min(a.max(b));
            if exit < entry { return None; }
        }
    }
    Some(entry)
}

fn decode_pick_positions(vertices: &[u8], stride: usize) -> Vec<Vec3> {
    vertices.chunks_exact(stride).map(|p| Vec3::new(
        f32::from_le_bytes(p[0..4].try_into().unwrap()),
        f32::from_le_bytes(p[4..8].try_into().unwrap()),
        f32::from_le_bytes(p[8..12].try_into().unwrap()),
    )).collect()
}

fn ray_mesh(
    origin: Vec3, dir: Vec3, model: Mat4, bounds: (Vec3, Vec3),
    positions: &[Vec3], indices: &[u32], limit: f32,
) -> Option<f32> {
    if model.determinant() == 0.0 { return None; }
    let inverse = model.inverse();
    let origin = inverse.transform_point3(origin);
    // Keep the direction's length so t stays in world units under nonuniform scale.
    let dir = inverse.transform_vector3(dir);
    if !origin.is_finite() || !dir.is_finite() || ray_aabb(origin, dir, bounds.0, bounds.1)? >= limit {
        return None;
    }
    let mut nearest = limit;
    for tri in indices.chunks_exact(3) {
        let (Some(&a), Some(&b), Some(&c)) = (
            positions.get(tri[0] as usize), positions.get(tri[1] as usize), positions.get(tri[2] as usize),
        ) else { continue };
        let edge1 = b - a;
        let edge2 = c - a;
        let p = dir.cross(edge2);
        let det = edge1.dot(p);
        if det == 0.0 || !det.is_finite() { continue; }
        let offset = origin - a;
        let u = offset.dot(p) / det;
        if !(0.0..=1.0).contains(&u) { continue; }
        let q = offset.cross(edge1);
        let v = dir.dot(q) / det;
        if !(0.0..=1.0 - u).contains(&v) { continue; }
        let t = edge2.dot(q) / det;
        if t >= 0.0 && t < nearest { nearest = t; }
    }
    (nearest < limit).then_some(nearest)
}

#[cfg(test)]
#[test]
fn mesh_pick_passes_through_empty_bounds() {
    let positions = [Vec3::ZERO, Vec3::X, Vec3::Y];
    let bounds = (Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0));
    let origin = Vec3::new(0.8, 0.8, -1.0);
    let hit = |model| ray_mesh(origin, Vec3::Z, model, bounds, &positions, &[0, 1, 2], f32::INFINITY);
    assert_eq!(ray_aabb(origin, Vec3::Z, bounds.0, bounds.1), Some(1.0));
    assert_eq!(hit(Mat4::IDENTITY), None);
    assert_eq!(hit(Mat4::from_translation(Vec3::new(0.6, 0.6, 1.0))), Some(2.0));
}

#[cfg(test)]
#[test]
fn mesh_pick_keeps_nearest_surface_under_nonuniform_scale() {
    let positions = [Vec3::ZERO, Vec3::X, Vec3::Y];
    let bounds = (Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0));
    let origin = Vec3::NEG_Z;
    let hit = |model, limit| ray_mesh(origin, Vec3::Z, model, bounds, &positions, &[2, 1, 0], limit);
    let wall = Mat4::from_scale(Vec3::new(-4.0, 4.0, 3.0));
    let small_behind = Mat4::from_translation(0.25 * Vec3::Z);
    assert_eq!(hit(wall, f32::INFINITY), Some(1.0));
    assert_eq!(hit(small_behind, 1.0), None);
    assert_eq!(hit(wall, 1.25), Some(1.0));
    assert_eq!(hit(Mat4::ZERO, f32::INFINITY), None);
    assert_eq!(ray_aabb(Vec3::new(2.0, 0.0, -1.0), Vec3::Z, bounds.0, bounds.1), None);
}

/// Instances whose `object` lies in this range are Sky Kid parts (see sky-editor avatar.rs).
pub const AVATAR_OBJECT_FLOOR: u32 = u32::MAX - 63;

pub struct AvatarPose {
    pub pack: std::rc::Rc<sky_formats::animpack::AnimPack>,
    /// Global frame of the pack's timeline.
    pub frame: f32,
    applied: Option<(u32, usize)>,
}

impl AvatarPose {
    pub fn new(pack: std::rc::Rc<sky_formats::animpack::AnimPack>, frame: f32) -> Self { Self { pack, frame, applied: None } }
}

fn bone_key(name: &str) -> String { name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase() }

impl LevelGpu {
    /// Skin the avatar parts from the action pack. Palette entry = pack world pose of the bone
    /// with the same name × the mesh skeleton's inverse bind (PC packs store identity binds).
    fn pose_avatar(&mut self, gl: &GL) {
        let Some(pose) = self.avatar.as_mut() else { return };
        let frame = pose.frame.max(0.0) as u32;
        let parts: Vec<String> = self.batches.iter()
            .filter(|b| b.instances.iter().any(|&i| self.instances[i as usize].object >= AVATAR_OBJECT_FLOOR))
            .map(|b| b.mesh.clone()).collect();
        let ready = parts.iter().filter(|m| self.meshes.get(*m).is_some_and(|g| g.anim.is_some())).count();
        if pose.applied == Some((frame, ready)) { return; }
        web_sys::console::log_1(&format!("avatar pose: frame {frame}, parts {parts:?}, skinned {ready}, loaded {}", parts.iter().filter(|m| self.meshes.contains_key(*m)).count()).into());
        let pack = &pose.pack;
        let mut world = vec![Mat4::IDENTITY; pack.bones.len()];
        for (j, bone) in pack.bones.iter().enumerate() {
            let s = pack.pose(frame, j);
            let local = Mat4::from_scale_rotation_translation(Vec3::from(s.scale), glam::Quat::from_array(s.rotation).normalize(), Vec3::from(s.translation));
            world[j] = bone.parent.map_or(local, |p| world[p] * local);
        }
        let index: HashMap<String, usize> = pack.bones.iter().enumerate().map(|(j, b)| (bone_key(&b.name), j)).collect();
        for key in &parts {
            let Some(mesh) = self.meshes.get_mut(key) else { continue };
            let Some((pos, nrm, skin, skeleton)) = &mesh.anim else { continue };
            let palette: Vec<Mat4> = skeleton.bones.iter().map(|b| {
                index.get(&bone_key(&b.name)).map_or(Mat4::IDENTITY, |&j| world[j] * Mat4::from_cols_array(&b.inv_bind))
            }).collect();
            if let (Some(skinner), Some(input)) = (&self.skinner, &mesh.skin_input) {
                skinner.run(gl, input, &mesh.bufs.0, &mesh.bufs.1, &palette);
            } else {
                skin_mesh(gl, mesh, pos, nrm, skin, &palette);
            }
        }
        pose.applied = Some((frame, ready));
    }
}

fn trs_mat(t: &sky_formats::mesh::Trs) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::from(t.s), glam::Quat::from_array(t.q), Vec3::from(t.t))
}

/// Pose the skeleton at `time` (looping, linear between frames).
fn eye_pose(sk: &sky_formats::mesh::Skeleton, palette: &[Mat4]) -> Option<(Vec3, Vec3)> {
    let (index, bone) = sk.bones.iter().enumerate().find(|(_, b)| b.name == "M_eye")?;
    let bind = Mat4::from_cols_array(&bone.inv_bind).inverse();
    let origin = (palette[index] * bind).w_axis.truncate();
    let direction = palette[index].transform_vector3(Vec3::new(0.0, -0.63, -1.0));
    (origin.is_finite() && direction.is_finite()).then_some((origin, direction))
}

#[cfg(test)]
#[test]
fn patrol_light_follows_the_animated_eye() {
    let bind_eye = Vec3::new(0.0, -0.532, -12.2);
    let skeleton = sky_formats::mesh::Skeleton {
        bones: vec![sky_formats::mesh::Bone {
            name: "M_eye".into(),
            inv_bind: Mat4::from_translation(-bind_eye).to_cols_array(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let pose = Mat4::from_translation(Vec3::X) * Mat4::from_rotation_y(0.5);
    let (origin, direction) = eye_pose(&skeleton, &[pose]).unwrap();
    assert!(origin.abs_diff_eq(pose.transform_point3(bind_eye), 1e-5));
    assert!(direction.x < -0.4 && direction.y < 0.0);
}

fn skin_palette(sk: &sky_formats::mesh::Skeleton, time: f32, bend: bool) -> Option<Vec<Mat4>> {
    let n = sk.frames.len();
    if n == 0 {
        return None;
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
        let bone = &sk.bones[b];
        let parent = usize::try_from(bone.parent).ok().filter(|&p| p < b)
            .map_or(Mat4::IDENTITY, |p| global[p]);
        let mut local = trs_mat(&t);
        if bend {
            let angle = creature_bend(&bone.name, time);
            if angle != 0.0 {
                // Rotate around model up at the joint, so the inherited rotation bends the chain.
                let axis = (fix * parent).inverse().transform_vector3(Vec3::Y).normalize_or_zero();
                if axis != Vec3::ZERO {
                    let pivot = Vec3::from(t.t);
                    local = Mat4::from_translation(pivot) * Mat4::from_axis_angle(axis, angle)
                        * Mat4::from_translation(-pivot) * local;
                }
            }
        }
        global[b] = parent * local;
        palette[b] = fix * global[b] * Mat4::from_cols_array(&sk.bones[b].inv_bind);
    }
    Some(palette)
}

// shortcut: a traveling bend approximates the runtime joint simulation in the editor.
fn creature_bend(bone: &str, time: f32) -> f32 {
    let joint = match bone {
        "M_neckLow_Sim" => return 0.12 * (1.8 * time + 0.8).sin(),
        "M_belly_Sim" => 0,
        _ => match bone.strip_prefix("M_tail").and_then(|s| s.strip_suffix("_Sim")) {
            Some("1") => 1,
            Some("2") => 2,
            Some("3") => 3,
            Some("4") => 4,
            Some("5") => 5,
            Some("6") => 6,
            Some("7") => 7,
            _ => return 0.0,
        },
    } as f32;
    (0.17 + 0.02 * joint) * (1.8 * time - 0.54 * joint).sin()
}

#[cfg(test)]
#[test]
fn creature_bend_travels_down_spine_without_rotating_wing_joints() {
    assert_eq!(creature_bend("L_wingARoot", 1.0), 0.0);
    assert!(creature_bend("M_tail1_Sim", 0.9) > 0.1);
    assert!(creature_bend("M_tail7_Sim", 0.9) < -0.1);
}

fn skin_mesh(gl: &GL, gm: &GpuMesh, pos: &[u8], nrm: &[u8], skin: &[u8], palette: &[Mat4]) {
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
