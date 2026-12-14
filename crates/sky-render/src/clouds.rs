//! The official volumetric clouds (`CloudFluffy`), driven exactly the way
//! Sky.exe drives them (render graph in the "Cloud (Compute)" setup, uniforms
//! in `sub_141493390` / `sub_141492DC0`):
//!
//! 1. `CloudDepth` (DepthDownsample TO_QUARTER): scene depth → ¼-res depth.
//! 2. `CloudFluffySuperCoarse`: ⅛-res first march.
//! 3. `CloudFluffyCoarse`, `u_cloudInput` = (2): ¼-res refinement.
//! 4. `CloudFluffy`, `u_cloudInput` = (3): final march; writes cloud radiance
//!    with a 0/1 hit flag and `gl_FragDepth` (reversed Z), so it is drawn
//!    straight into the scene with a depth test — clouds are depth-correct
//!    soft surfaces in front of or behind the opaque world.
//!
//! Then, as in the engine, the half-resolution cloud layer is composited by the
//! official fog chain (render graph "Half Composite" / "Half Blur" /
//! "Composite" / "Antialias", and `CompositeHDR` from the post pass):
//!
//! 5. `FogUpsampleHalf` (u_cloudColorMotion = (4) colour, u_cloudDepth = (4)
//!    depth, u_cloudCache = last frame's o1) → o0 rtMotionBlurred, o1 cache.
//!    Temporal accumulation + atmospheric scattering on the clouds.
//! 6. `CloudBlur` (u_fogTex = o0) → the cloud layer FogUpsample reads as `u_cloudFog`.
//! 7. `FogUpsample` (u_opaqueColor = scene copy, u_opaqueDepth, u_cloudDepth,
//!    u_cloudFog, u_atmosphereTex) → rtFullLdr, stored as 1/(1+c/averageLum).
//! 8. `Fxaa` → rtResolve.
//! 9. `CompositeHDR` → back to linear HDR: (1/y − 1)·u_postParams1.w + bloom·u_postParams1.xyz,
//!    written into the scene colour that the official tonemap then reads.
//!
//! Engine values used here: u_averageLum starts at 1.0 (post object +0x15C,
//! sub_141432790) and u_postParams1.w must match it for the round trip; there
//! is no FogVolume pass yet, so rtFogHalf is cleared to 0, and there is no
//! separate blended layer (u_alphaTex0/1 transparent: their w = 0 disables them).
//! If any composite program is missing, (4) falls back to drawing straight
//! into the scene with a depth test.
//!
//! Inputs: the six 3D textures from the level's baked cloud grid
//! (`sky_formats::clouds`) plus the runtime `CloudNoise3D` volume.

use std::collections::HashMap;

use glam::{Mat3, Mat4, Vec3, Vec4};
use js_sys::Uint16Array;
use sky_formats::clouds::{CloudTextures, BIN_SIZE};
use sky_formats::level::DesaturationEffect;

use crate::motion::Motion;
use crate::payload::{LocalWater, OceanParams};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlFramebuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, proj_vulkan, Environment, GlProgram, UboData, SLOT_STRIDE};

pub const DEPTH: &str = "CloudDepth";
pub const SUPER_COARSE: &str = "CloudFluffySuperCoarse";
pub const COARSE: &str = "CloudFluffyCoarse";
pub const FULL: &str = "CloudFluffy";

/// Colour of terrain material 80 (`CloudSh`) in the Sky.exe material table:
/// `u_cloudMat.rgb` (`sub_140F65AD0(table, 80) + 0x50`).
pub const CLOUD_MATERIAL: u8 = 80;

pub const FOG_HALF: &str = "FogUpsampleHalf";
pub const BLUR: &str = "CloudBlur";
pub const FOG: &str = "FogUpsample";
pub const FOG_SAT: &str = "FogUpsampleSaturationSpheres";
pub const FXAA: &str = "Fxaa";
pub const COMPOSITE_HDR: &str = "CompositeHDR";
pub const OCEAN: &str = "Ocean";
/// Ocean normal map (Images/Bin/BC/Ocean1_N.ktx).
pub const OCEAN_NORMAL: &str = "Ocean1_N";

/// Simple-fog variants (EnvNode cheapFogEnabled).
pub const FOG_CHEAP: &str = "FogUpsampleCheap";
pub const FOG_CHEAP_HALF: &str = "FogUpsampleCheapHalf";

pub fn required_shaders() -> Vec<String> {
    [DEPTH, SUPER_COARSE, COARSE, FULL, FOG_HALF, BLUR, FOG, FXAA, COMPOSITE_HDR, OCEAN, FOG_CHEAP_HALF, FOG_CHEAP].iter().map(|s| s.to_string()).collect()
}

fn tex2d(gl: &GL, w: i32, h: i32, ifmt: u32, fmt: u32, linear: bool) -> Result<WebGlTexture, String> {
    let tex = gl.create_texture().ok_or("texture")?;
    gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
    gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, ifmt as i32, w, h, 0, fmt, GL::FLOAT, None)
        .map_err(|e| format!("texture {w}×{h}: {e:?}"))?;
    params_2d(gl);
    if linear {
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
    }
    Ok(tex)
}

fn fbo_with(gl: &GL, colors: &[&WebGlTexture], depth: Option<&WebGlTexture>) -> Result<WebGlFramebuffer, String> {
    let fbo = gl.create_framebuffer().ok_or("framebuffer")?;
    gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&fbo));
    for (i, c) in colors.iter().enumerate() {
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0 + i as u32, GL::TEXTURE_2D, Some(c), 0);
    }
    if let Some(d) = depth {
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::DEPTH_ATTACHMENT, GL::TEXTURE_2D, Some(d), 0);
    }
    let status = gl.check_framebuffer_status(GL::FRAMEBUFFER);
    gl.bind_framebuffer(GL::FRAMEBUFFER, None);
    if status != GL::FRAMEBUFFER_COMPLETE {
        return Err(format!("framebuffer incomplete ({status:#x})"));
    }
    Ok(fbo)
}

/// Targets of the half-resolution cloud layer and the composite chain.
struct Composite {
    hw: i32,
    hh: i32,
    /// (4): rtCloudColor (RGBA16F) + dtCloudDepth (DEPTH32F).
    cloud_color: WebGlTexture,
    cloud_depth: WebGlTexture,
    cloud_fbo: WebGlFramebuffer,
    /// rtFogHalf: no FogVolume pass yet, cleared to 0.
    fog: WebGlTexture,
    fog_fbo: WebGlFramebuffer,
    /// (5) o0 and the two o1 history buffers (ping-pong).
    motion: WebGlTexture,
    cache: [WebGlTexture; 2],
    mrt: [WebGlFramebuffer; 2],
    /// (6) output = u_cloudFog.
    blurred: WebGlTexture,
    blurred_fbo: WebGlFramebuffer,
    /// Full-resolution: scene colour copy, rtFullLdr, rtResolve.
    opaque: WebGlTexture,
    opaque_fbo: WebGlFramebuffer,
    ldr: WebGlTexture,
    ldr_fbo: WebGlFramebuffer,
    resolve: WebGlTexture,
    resolve_fbo: WebGlFramebuffer,
}

impl Composite {
    fn new(gl: &GL, w: i32, h: i32) -> Result<Composite, String> {
        let (hw, hh) = (((w + 1) / 2).max(1), ((h + 1) / 2).max(1));
        let cloud_color = tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?;
        let cloud_depth = {
            let t = gl.create_texture().ok_or("texture")?;
            gl.bind_texture(GL::TEXTURE_2D, Some(&t));
            gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, GL::DEPTH_COMPONENT32F as i32, hw, hh, 0, GL::DEPTH_COMPONENT, GL::FLOAT, None)
                .map_err(|e| format!("cloud depth: {e:?}"))?;
            params_2d(gl);
            t
        };
        let cloud_fbo = fbo_with(gl, &[&cloud_color], Some(&cloud_depth))?;
        let fog = tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?;
        let fog_fbo = fbo_with(gl, &[&fog], None)?;
        let motion = tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?;
        let cache = [tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?, tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?];
        let mrt = [fbo_with(gl, &[&motion, &cache[0]], None)?, fbo_with(gl, &[&motion, &cache[1]], None)?];
        let blurred = tex2d(gl, hw, hh, GL::RGBA16F, GL::RGBA, true)?;
        let blurred_fbo = fbo_with(gl, &[&blurred], None)?;
        let opaque = tex2d(gl, w, h, GL::RGBA16F, GL::RGBA, true)?;
        let opaque_fbo = fbo_with(gl, &[&opaque], None)?;
        let ldr = tex2d(gl, w, h, GL::RGBA16F, GL::RGBA, true)?;
        let ldr_fbo = fbo_with(gl, &[&ldr], None)?;
        let resolve = tex2d(gl, w, h, GL::RGBA16F, GL::RGBA, true)?;
        let resolve_fbo = fbo_with(gl, &[&resolve], None)?;
        // Start with empty history and no fog.
        for f in [&mrt[0], &mrt[1], &fog_fbo] {
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(f));
            gl.draw_buffers(&js_sys::Array::of2(&GL::COLOR_ATTACHMENT0.into(), &GL::COLOR_ATTACHMENT1.into()));
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(GL::COLOR_BUFFER_BIT);
        }
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&fog_fbo));
        gl.draw_buffers(&js_sys::Array::of1(&GL::COLOR_ATTACHMENT0.into()));
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
        Ok(Composite { hw, hh, cloud_color, cloud_depth, cloud_fbo, fog, fog_fbo, motion, cache, mrt, blurred, blurred_fbo, opaque, opaque_fbo, ldr, ldr_fbo, resolve, resolve_fbo })
    }
    fn free(&self, gl: &GL) {
        for t in [&self.cloud_color, &self.cloud_depth, &self.fog, &self.motion, &self.cache[0], &self.cache[1], &self.blurred, &self.opaque, &self.ldr, &self.resolve] {
            gl.delete_texture(Some(t));
        }
        for f in [&self.cloud_fbo, &self.fog_fbo, &self.mrt[0], &self.mrt[1], &self.blurred_fbo, &self.opaque_fbo, &self.ldr_fbo, &self.resolve_fbo] {
            gl.delete_framebuffer(Some(f));
        }
    }
}

pub(crate) struct Rt {
    pub(crate) tex: WebGlTexture,
    pub(crate) fbo: WebGlFramebuffer,
    pub(crate) w: i32,
    pub(crate) h: i32,
}

impl Rt {
    pub(crate) fn color(gl: &GL, w: i32, h: i32, ifmt: u32, fmt: u32, linear: bool) -> Result<Rt, String> {
        let tex = gl.create_texture().ok_or("cloud target texture")?;
        gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
        gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, ifmt as i32, w, h, 0, fmt, GL::FLOAT, None)
            .map_err(|e| format!("cloud target: {e:?}"))?;
        params_2d(gl);
        if linear {
            // `u_cloudInput` is bound with a filtering sampler in the engine.
            gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR as i32);
            gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
        }
        let fbo = gl.create_framebuffer().ok_or("cloud framebuffer")?;
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&fbo));
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0, GL::TEXTURE_2D, Some(&tex), 0);
        let status = gl.check_framebuffer_status(GL::FRAMEBUFFER);
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
        if status != GL::FRAMEBUFFER_COMPLETE {
            return Err(format!("cloud target {w}×{h} incomplete ({status:#x})"));
        }
        Ok(Rt { tex, fbo, w, h })
    }
    pub(crate) fn depth(gl: &GL, w: i32, h: i32) -> Result<Rt, String> {
        let tex = gl.create_texture().ok_or("cloud depth texture")?;
        gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
        gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, GL::DEPTH_COMPONENT32F as i32, w, h, 0, GL::DEPTH_COMPONENT, GL::FLOAT, None)
            .map_err(|e| format!("cloud depth copy: {e:?}"))?;
        params_2d(gl);
        let fbo = gl.create_framebuffer().ok_or("cloud framebuffer")?;
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&fbo));
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::DEPTH_ATTACHMENT, GL::TEXTURE_2D, Some(&tex), 0);
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
        Ok(Rt { tex, fbo, w, h })
    }
    pub(crate) fn free(&self, gl: &GL) {
        gl.delete_texture(Some(&self.tex));
        gl.delete_framebuffer(Some(&self.fbo));
    }
}

fn params_2d(gl: &GL) {
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
}

struct Targets {
    depth_copy: Rt,
    quarter_depth: Rt,
    eighth: Rt,
    quarter: Rt,
}

impl Targets {
    fn new(gl: &GL, w: i32, h: i32) -> Result<Targets, String> {
        let div = |n: i32, d: i32| ((n + d - 1) / d).max(1);
        let float_linear = gl.get_extension("OES_texture_float_linear").ok().flatten().is_some();
        Ok(Targets {
            depth_copy: Rt::depth(gl, w, h)?,
            quarter_depth: Rt::color(gl, div(w, 4), div(h, 4), GL::R32F, GL::RED, false)?,
            eighth: Rt::color(gl, div(w, 8), div(h, 8), GL::RGBA32F, GL::RGBA, float_linear)?,
            quarter: Rt::color(gl, div(w, 4), div(h, 4), GL::RGBA32F, GL::RGBA, float_linear)?,
        })
    }
    fn free(&self, gl: &GL) {
        for t in [&self.depth_copy, &self.quarter_depth, &self.eighth, &self.quarter] {
            t.free(gl);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct GridUniforms {
    voxel_scales: [f32; 4],
    bin_min: [f32; 3],
    bin_range: [f32; 3],
    packed_inv: f32,
    mat: [f32; 4],
}

impl GridUniforms {
    fn new(t: &CloudTextures, [r, g, b]: [f32; 3]) -> Self {
        Self {
            voxel_scales: t.voxel_scales(),
            bin_min: t.bin_min_world(),
            bin_range: t.bin_range_world(),
            packed_inv: t.packed_bin_dim_inv(),
            mat: [r, g, b, t.density_scale],
        }
    }
}

/// The installed surface atlas supplies coarse shape variation and baked lighting.
struct BrushSource {
    uniforms: GridUniforms,
    surface: Vec<u8>,
    res: usize,
    light: [u8; 9],
    tile_bin: usize,
}

impl BrushSource {
    fn new(t: &CloudTextures, uniforms: GridUniforms) -> Option<Self> {
        let res = t.dist_res as usize;
        let edge = res + 1;
        let mut best = None;
        let mut best_score = 0;
        let step = (res / 4).max(1);
        let samples = res.div_ceil(step).pow(3);
        for (bin, tile) in t.sparse.chunks_exact(2).enumerate().filter(|(_, tile)| *tile != [0, 0]) {
            let mut inside = 0;
            for z in (0..res).step_by(step) {
                for y in (0..res).step_by(step) {
                    for x in (0..res).step_by(step) {
                        let i = atlas_index(t.atlas as usize, edge, [tile[0] as usize, tile[1] as usize], [x, y, z]);
                        inside += usize::from(*t.dist.get(i)? >= 128);
                    }
                }
            }
            let score = inside.min(samples - inside);
            if score > best_score {
                best = Some((bin, [tile[0] as usize, tile[1] as usize]));
                best_score = score;
            }
        }
        let (tile_bin, tile) = best?;
        let mut surface = Vec::with_capacity(edge.pow(3));
        for z in 0..edge {
            for y in 0..edge {
                let i = atlas_index(t.atlas as usize, edge, tile, [0, y, z]);
                surface.extend_from_slice(t.dist.get(i..i + edge)?);
            }
        }
        let amb = t.amb_res as usize;
        let i = atlas_index(t.atlas as usize, amb + 1, tile, [amb / 2; 3]);
        let mut light = [0; 9];
        light[..4].copy_from_slice(t.amb0.get(4 * i..4 * i + 4)?);
        light[4..8].copy_from_slice(t.amb1.get(4 * i..4 * i + 4)?);
        light[8] = *t.amb2.get(i)?;
        Some(Self { uniforms, surface, res, light, tile_bin })
    }

    fn variation(&self, p: Vec3) -> f32 {
        // Mirror the tile so atlas sample values stay continuous across its repetitions.
        let q = p / 28.0;
        let q = (q - q.floor()) * 2.0 - Vec3::ONE;
        let q = q.abs() * self.res as f32;
        let i = q.as_ivec3().to_array().map(|v| v as usize);
        let j = i.map(|v| (v + 1).min(self.res));
        let f = q.fract();
        let edge = self.res + 1;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let row = |y, z| {
            let sample = |x| self.surface[x + edge * (y + edge * z)] as i8 as f32 / 128.0;
            lerp(sample(i[0]), sample(j[0]), f.x)
        };
        lerp(lerp(row(i[1], i[2]), row(j[1], i[2]), f.y), lerp(row(i[1], j[2]), row(j[1], j[2]), f.y), f.z)
    }
}

fn atlas_index(atlas: usize, edge: usize, [tx, ty]: [usize; 2], [x, y, z]: [usize; 3]) -> usize {
    x + edge * (tx + atlas * (y + edge * (ty + atlas * z)))
}

struct BrushStamp {
    transform: Mat4,
    inverse: Mat4,
    lo: Vec3,
    hi: Vec3,
    radius: f32,
}

impl BrushStamp {
    fn new(transform: Mat4) -> Option<Self> {
        let bounds = authored_bounds(transform);
        let inverse = bounds.inverse();
        let radius = bounds.x_axis.truncate().length().min(bounds.y_axis.truncate().length() * 0.5).min(bounds.z_axis.truncate().length());
        if !inverse.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return None;
        }
        let centre = bounds.transform_point3(Vec3::Y * 0.5);
        let extent = bounds.x_axis.truncate().abs() + bounds.y_axis.truncate().abs() * 0.5 + bounds.z_axis.truncate().abs();
        let pad = extent + Vec3::splat(radius * 0.6);
        Some(Self { transform, inverse, lo: centre - pad, hi: centre + pad, radius })
    }

    fn distance(&self, point: Vec3) -> f32 {
        let local = self.inverse.transform_point3(point) * Vec3::new(1.0, 2.0, 1.0) - Vec3::Y;
        (local.length() - 1.0) * self.radius
    }
}

fn brush_groups(transforms: &[Mat4]) -> Vec<Vec<BrushStamp>> {
    let stamps: Vec<_> = transforms.iter().filter_map(|&t| BrushStamp::new(t)).collect();
    let lo = stamps.iter().fold(Vec3::splat(f32::INFINITY), |lo, s| lo.min(s.lo));
    let hi = stamps.iter().fold(Vec3::splat(f32::NEG_INFINITY), |hi, s| hi.max(s.hi));
    let span = hi - lo;
    let axis = if span.x >= span.y && span.x >= span.z { 0 } else if span.y >= span.z { 1 } else { 2 };
    let mut order: Vec<_> = (0..stamps.len()).collect();
    order.sort_by(|&a, &b| stamps[a].lo[axis].total_cmp(&stamps[b].lo[axis]));
    let mut parents: Vec<_> = (0..stamps.len()).collect();
    fn root(parents: &mut [usize], mut i: usize) -> usize {
        while parents[i] != i {
            parents[i] = parents[parents[i]];
            i = parents[i];
        }
        i
    }
    // Sweep the widest axis. Distant strokes leave the active set instead of
    // being compared with every later stroke.
    let mut active: Vec<usize> = Vec::new();
    for i in order {
        active.retain(|&j| stamps[j].hi[axis] >= stamps[i].lo[axis]);
        for &j in &active {
            let a = root(&mut parents, i);
            let b = root(&mut parents, j);
            if a != b && stamps[i].lo.cmple(stamps[j].hi).all() && stamps[i].hi.cmpge(stamps[j].lo).all() {
                parents[a.max(b)] = a.min(b);
            }
        }
        active.push(i);
    }
    let mut groups = std::collections::BTreeMap::<usize, Vec<BrushStamp>>::new();
    for (i, stamp) in stamps.into_iter().enumerate() {
        groups.entry(root(&mut parents, i)).or_default().push(stamp);
    }
    groups.into_values().map(|mut group| {
        // Canonical order keeps an unchanged connected field reusable after node reordering.
        group.sort_by(|a, b| a.transform.to_cols_array().iter().zip(b.transform.to_cols_array()).find_map(|(a, b)| {
            let order = a.total_cmp(&b);
            (order != std::cmp::Ordering::Equal).then_some(order)
        }).unwrap_or(std::cmp::Ordering::Equal));
        group
    }).collect()
}

fn brush_group_key(transforms: impl Iterator<Item = Mat4>) -> Vec<[u32; 16]> {
    transforms.map(|m| m.to_cols_array().map(|v| if v == 0.0 { 0 } else { v.to_bits() })).collect()
}

fn brush_distance<'a>(stamps: impl IntoIterator<Item = &'a BrushStamp>, point: Vec3) -> f32 {
    let mut first = f32::INFINITY;
    let mut second = f32::INFINITY;
    let mut blend: f32 = 0.0;
    for stamp in stamps {
        let distance = stamp.distance(point);
        if distance < first {
            second = first;
            first = distance;
            blend = stamp.radius * 0.9;
        } else {
            second = second.min(distance);
        }
    }
    // Blend only the two closest surfaces so dense or repeated strokes do not inflate the cloud indefinitely.
    let h = (blend - (second - first)).max(0.0);
    first - h * h / (4.0 * blend.max(f32::MIN_POSITIVE))
}

/// CPU brush sampling for the native world-space cloud grid. The WebGL brush
/// uses a remapped grid, while the exported volume samples at engine voxel centers.
pub struct NativeCloudBrush {
    stamps: Vec<BrushStamp>,
    stock: BrushSource,
}

impl NativeCloudBrush {
    pub fn new(stock: &CloudTextures, transforms: &[Mat4]) -> Option<Self> {
        let stock = BrushSource::new(stock, GridUniforms::new(stock, [0.0; 3]))?;
        let stamps = transforms.iter().copied().map(BrushStamp::new).collect::<Option<Vec<_>>>()?;
        Some(Self { stamps, stock })
    }

    pub fn bounds(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.stamps.iter().map(|s| (s.lo - Vec3::splat(6.0), s.hi + Vec3::splat(6.0)))
    }

    pub fn light(&self) -> [u8; 9] { self.stock.light }

    pub fn sample(&self, point: Vec3, candidates: &[usize]) -> i8 {
        let distance = brush_distance(candidates.iter().map(|&i| &self.stamps[i]), point);
        let distance = distance + 0.35 * self.stock.variation(point);
        (distance * (127.0 / 5.0)).round().clamp(-127.0, 127.0) as i8
    }
}

struct BrushField {
    stamps: Vec<Mat4>,
    volumes: [WebGlTexture; 6],
    uniforms: GridUniforms,
    world: Mat4,
    source: Mat4,
}

impl BrushField {
    fn build(gl: &GL, stock: &BrushSource, stamps: &[BrushStamp]) -> Result<Self, String> {
        let lo = stamps.iter().fold(Vec3::splat(f32::INFINITY), |p, s| p.min(s.lo));
        let hi = stamps.iter().fold(Vec3::splat(f32::NEG_INFINITY), |p, s| p.max(s.hi));
        let span = hi - lo;
        let radius = stamps.iter().map(|s| s.radius).fold(0.0, f32::max);
        let max3d = max_3d_size(gl).min(512) as usize;
        const RES: usize = 8;
        let edge = RES + 1;
        let atlas_limit = max3d / edge;
        // shortcut: coarsen very large connected groups to fit one native atlas, until the editor supports streamed bricks.
        let mut scale = (radius / 13.0).max(span.max_element() / (20.0 * BIN_SIZE));
        let (dims, bins, atlas) = loop {
            let dims = ((span / (scale * BIN_SIZE)).ceil().as_uvec3() + glam::UVec3::ONE * 2).to_array();
            let mut bins = vec![Vec::new(); dims.iter().product::<u32>() as usize];
            for stamp in stamps {
                let first = ((stamp.lo - lo) / (scale * BIN_SIZE)).as_uvec3().to_array();
                let last = ((stamp.hi - lo) / (scale * BIN_SIZE)).as_uvec3().to_array();
                for z in first[2]..=last[2] + 1 {
                    for y in first[1]..=last[1] + 1 {
                        for x in first[0]..=last[0] + 1 {
                            bins[(x + dims[0] * (y + dims[1] * z)) as usize].push(stamp);
                        }
                    }
                }
            }
            let atlas = ((1 + bins.iter().filter(|b| !b.is_empty()).count()) as f32).sqrt().ceil() as usize;
            if atlas <= atlas_limit {
                break (dims, bins, atlas);
            }
            // WebGL2 guarantees at least 256, but leave the bound explicit for lost contexts.
            if atlas_limit < 3 {
                return Err("3D texture limit too small for cloud brush".into());
            }
            scale *= 1.35;
        };
        let origin = lo - Vec3::splat(BIN_SIZE * scale);
        let range = Vec3::from_array(dims.map(|v| v as f32)) * BIN_SIZE;
        let world = base_box(origin, origin + range * scale);
        let source = base_box(Vec3::ZERO, range);
        let mut grid = CloudTextures {
            dims, atlas: atlas as u32, dist_res: RES as u32, amb_res: 1,
            dist_size: [(atlas * edge) as u32, (atlas * edge) as u32, edge as u32],
            amb_size: [(atlas * 2) as u32, (atlas * 2) as u32, 2],
            sparse: vec![0; bins.len() * 2], sparse_dist: vec![0x4500; bins.len()], // half-float 5.0
            dist: vec![127; atlas * atlas * edge.pow(3)],
            amb0: Vec::new(), amb1: Vec::new(), amb2: Vec::new(), ..CloudTextures::default()
        };
        let n = grid.amb_size.iter().product::<u32>() as usize;
        grid.amb0 = stock.light[..4].repeat(n);
        grid.amb1 = stock.light[4..8].repeat(n);
        grid.amb2 = vec![stock.light[8]; n];
        let mut tile = 1;
        for (i, candidates) in bins.iter().enumerate().filter(|(_, b)| !b.is_empty()) {
            let [w, h, _] = dims.map(|v| v as usize);
            let start = Vec3::new((i % w) as f32, (i / w % h) as f32, (i / w / h) as f32) * BIN_SIZE;
            let atlas_tile = [tile % atlas, tile / atlas];
            grid.sparse[i * 2..i * 2 + 2].copy_from_slice(&atlas_tile.map(|v| v as u8));
            for z in 0..edge {
                for y in 0..edge {
                    for x in 0..edge {
                        let p = start + Vec3::new(x as f32, y as f32, z as f32) * (BIN_SIZE / RES as f32);
                        let point = origin + p * scale;
                        let distance = brush_distance(candidates.iter().copied(), point) / scale + 0.8 * stock.variation(point / scale);
                        let index = atlas_index(atlas, edge, atlas_tile, [x, y, z]);
                        grid.dist[index] = (distance * (127.0 / 5.0)).round().clamp(-127.0, 127.0) as i8 as u8;
                    }
                }
            }
            tile += 1;
        }
        let mut uniforms = GridUniforms::new(&grid, [0.0; 3]);
        uniforms.bin_min = [0.0; 3];
        uniforms.bin_range = range.to_array();
        uniforms.mat = stock.uniforms.mat;
        Ok(Self { stamps: stamps.iter().map(|s| s.transform).collect(), volumes: upload_grid(gl, &grid)?, uniforms, world, source })
    }

    /// Copy a neighbourhood of baked bins and their atlas samples byte for byte.
    fn stock(gl: &GL, t: &CloudTextures, brush: &BrushSource) -> Result<Self, String> {
        let [w, h, d] = t.dims.map(|n| n as usize);
        let bin = brush.tile_bin;
        let center = [bin % w, bin / w % h, bin / w / h];
        let lo = center.map(|n| n.saturating_sub(1));
        let hi = std::array::from_fn::<_, 3, _>(|i| (center[i] + 2).min([w, h, d][i]));
        let dims = std::array::from_fn(|i| (hi[i] - lo[i]) as u32);
        let atlas = 6usize; // at most 27 occupied bins plus the reserved empty tile
        let dist_edge = t.dist_res as usize + 1;
        let amb_edge = t.amb_res as usize + 1;
        let size = |edge: usize| [(atlas * edge) as u32, (atlas * edge) as u32, edge as u32];
        let mut crop = CloudTextures {
            dims, atlas: atlas as u32, dist_res: t.dist_res, amb_res: t.amb_res,
            density_scale: t.density_scale, dist_size: size(dist_edge), amb_size: size(amb_edge),
            dist: vec![127; atlas * atlas * dist_edge.pow(3)],
            amb0: vec![0; 4 * atlas * atlas * amb_edge.pow(3)],
            amb1: vec![0; 4 * atlas * atlas * amb_edge.pow(3)],
            amb2: vec![0; atlas * atlas * amb_edge.pow(3)],
            ..CloudTextures::default()
        };
        let mut next = 1;
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let index = x + w * (y + h * z);
                    let old = [t.sparse[2 * index] as usize, t.sparse[2 * index + 1] as usize];
                    crop.sparse_dist.push(t.sparse_dist[index]);
                    if old == [0, 0] {
                        crop.sparse.extend_from_slice(&[0, 0]);
                        continue;
                    }
                    let new = [next % atlas, next / atlas];
                    next += 1;
                    crop.sparse.extend_from_slice(&new.map(|n| n as u8));
                    let copy = |edge: usize, channels: usize, source: &[u8], dest: &mut [u8]| {
                        for z in 0..edge {
                            for y in 0..edge {
                                let from = channels * atlas_index(t.atlas as usize, edge, old, [0, y, z]);
                                let to = channels * atlas_index(atlas, edge, new, [0, y, z]);
                                let len = edge * channels;
                                dest[to..to + len].copy_from_slice(&source[from..from + len]);
                            }
                        }
                    };
                    copy(dist_edge, 1, &t.dist, &mut crop.dist);
                    copy(amb_edge, 4, &t.amb0, &mut crop.amb0);
                    copy(amb_edge, 4, &t.amb1, &mut crop.amb1);
                    copy(amb_edge, 1, &t.amb2, &mut crop.amb2);
                }
            }
        }
        let uniforms = GridUniforms::new(&crop, brush.uniforms.mat[..3].try_into().unwrap());
        let min = Vec3::from_array(uniforms.bin_min);
        let source = base_box(min, min + Vec3::from_array(uniforms.bin_range));
        Ok(Self { stamps: Vec::new(), volumes: upload_grid(gl, &crop)?, uniforms, world: source, source })
    }

    fn free(self, gl: &GL) {
        for texture in self.volumes {
            gl.delete_texture(Some(&texture));
        }
    }
}

/// Map [-1,1] in X/Z and [0,1] in Y onto a base-centred box.
fn base_box(lo: Vec3, hi: Vec3) -> Mat4 {
    let span = hi - lo;
    Mat4::from_scale_rotation_translation(
        span * Vec3::new(0.5, 1.0, 0.5), glam::Quat::IDENTITY,
        lo + span * Vec3::new(0.5, 0.0, 0.5),
    )
}

pub fn authored_cloud_local_bounds() -> (Vec3, Vec3) {
    (Vec3::new(-0.64, 0.0, -0.44), Vec3::new(0.64, 0.68, 0.44))
}

fn authored_bounds(transform: Mat4) -> Mat4 {
    let (lo, hi) = authored_cloud_local_bounds();
    transform * base_box(lo, hi)
}

fn brush_remap(world: Mat4, source: Mat4, view_proj: Mat4) -> Option<Mat4> {
    if !world.is_finite() || world.determinant() == 0.0 {
        return None;
    }
    let p = view_proj * world;
    let mut bb = 0b11_1111;
    for x in [-1.0, 1.0] {
        for y in [0.0, 1.0] {
            for z in [-1.0, 1.0] {
                let q = p * Vec4::new(x, y, z, 1.0);
                let outside = [q.x < -q.w, q.x > q.w, q.y < -q.w, q.y > q.w, q.z < 0.0, q.z > q.w];
                let mask = outside.into_iter().enumerate().fold(0, |m, (i, b)| m | (u8::from(b) << i));
                bb &= mask;
            }
        }
    }
    let remap = source * world.inverse();
    (bb == 0 && remap.is_finite()).then_some(remap)
}

// Restrict the expensive final ray march to the field's projected bounds. Keep
// the coarse passes full-screen: their filtered inputs must not contain stale
// pixels left by the preceding field. Near-plane intersections fall back safely.
fn brush_scissor(world: Mat4, view_proj: Mat4, viewport: (i32, i32)) -> (i32, i32, i32, i32) {
    let full = (0, 0, viewport.0, viewport.1);
    let p = view_proj * world;
    let mut lo = glam::Vec2::ONE;
    let mut hi = -glam::Vec2::ONE;
    for x in [-1.0, 1.0] {
        for y in [0.0, 1.0] {
            for z in [-1.0, 1.0] {
                let q = p * Vec4::new(x, y, z, 1.0);
                if !q.is_finite() || q.w <= 0.0 || q.z > q.w { return full; }
                let xy = glam::Vec2::new(q.x, q.y) / q.w;
                lo = lo.min(xy);
                hi = hi.max(xy);
            }
        }
    }
    let size = glam::Vec2::new(viewport.0 as f32, viewport.1 as f32);
    let lo = ((lo * 0.5 + glam::Vec2::splat(0.5)) * size - glam::Vec2::splat(2.0)).floor().max(glam::Vec2::ZERO).min(size).as_ivec2();
    let hi = ((hi * 0.5 + glam::Vec2::splat(0.5)) * size + glam::Vec2::splat(2.0)).ceil().max(glam::Vec2::ZERO).min(size).as_ivec2();
    (lo.x, lo.y, (hi.x - lo.x).max(0), (hi.y - lo.y).max(0))
}

const SAT_SPHERES: usize = 12;

fn nearest_sat_spheres(spheres: &[[f32; 4]], camera: Vec3) -> Vec<[f32; 4]> {
    // shortcut: select by camera distance until the native visibility and time weighting are available.
    let mut nearest: Vec<_> = spheres.iter().filter_map(|&sphere| {
        let [x, y, z, radius] = sphere;
        let distance = camera.distance_squared(Vec3::new(x, y, z));
        (distance.is_finite() && radius > 0.0 && radius <= f32::MAX.sqrt()).then_some((distance, sphere))
    }).collect();
    nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
    nearest.into_iter().take(SAT_SPHERES).map(|(_, sphere)| sphere).collect()
}

#[cfg(test)]
mod authored_tests {
    use super::*;

    #[test]
    fn brush_final_scissor_contains_projected_corners_and_handles_near_plane() {
        let world = Mat4::from_scale_rotation_translation(Vec3::new(0.1, 0.2, 0.1), glam::Quat::IDENTITY, Vec3::new(0.4, 0.2, 0.5));
        let (x, y, w, h) = brush_scissor(world, Mat4::IDENTITY, (100, 100));
        assert!(w < 30 && h < 30);
        for px in [-1.0, 1.0] {
            for py in [0.0, 1.0] {
                for pz in [-1.0, 1.0] {
                    let q = world * Vec4::new(px, py, pz, 1.0);
                    let sx = (q.x / q.w * 0.5 + 0.5) * 100.0;
                    let sy = (q.y / q.w * 0.5 + 0.5) * 100.0;
                    assert!(sx >= x as f32 && sx <= (x + w) as f32);
                    assert!(sy >= y as f32 && sy <= (y + h) as f32);
                }
            }
        }
        let near = Mat4::from_translation(Vec3::Z * 0.5);
        assert_eq!(brush_scissor(near, Mat4::IDENTITY, (100, 60)), (0, 0, 100, 60));
    }

    #[test]
    fn reordered_nodes_keep_connected_field_cache_order() {
        let at = |x| Mat4::from_translation(Vec3::X * x);
        let input = [at(0.0), at(1.35), at(2.7)];
        let a = brush_groups(&input);
        let b = brush_groups(&[input[2], input[0], input[1]]);
        assert!(a[0].iter().map(|s| s.transform).eq(b[0].iter().map(|s| s.transform)));
    }

    #[test]
    fn sweep_groups_match_brute_force_connected_components() {
        let transforms: Vec<_> = (0..192).map(|i| {
            let x = ((i * 37) % 29) as f32 * 1.7;
            let y = ((i * 17) % 13) as f32 * 0.6;
            let z = ((i * 11) % 23) as f32 * 1.3;
            Mat4::from_scale_rotation_translation(Vec3::new(1.0, 0.7, 1.4), glam::Quat::from_rotation_y(i as f32 * 0.17), Vec3::new(x, y, z))
        }).collect();
        let stamps: Vec<_> = transforms.iter().map(|&t| BrushStamp::new(t).unwrap()).collect();
        let mut expected = vec![usize::MAX; stamps.len()];
        for seed in 0..stamps.len() {
            if expected[seed] != usize::MAX { continue; }
            expected[seed] = seed;
            let mut pending = vec![seed];
            while let Some(i) = pending.pop() {
                for j in 0..stamps.len() {
                    if expected[j] == usize::MAX && stamps[i].lo.cmple(stamps[j].hi).all() && stamps[i].hi.cmpge(stamps[j].lo).all() {
                        expected[j] = seed;
                        pending.push(j);
                    }
                }
            }
        }
        let groups = brush_groups(&transforms);
        let actual: Vec<_> = transforms.iter().map(|transform| groups.iter().position(|g| g.iter().any(|s| s.transform == *transform)).unwrap()).collect();
        for i in 0..stamps.len() {
            for j in 0..stamps.len() {
                assert_eq!(expected[i] == expected[j], actual[i] == actual[j]);
            }
        }
        assert!(brush_groups(&[]).is_empty());
    }

    #[test]
    fn saturation_uses_at_most_twelve_nearest_valid_spheres() {
        let mut spheres: Vec<_> = (0..16).rev().map(|x| [x as f32, 0.0, 0.0, 2.0]).collect();
        spheres.extend([[0.0, 0.0, 0.0, 0.0], [f32::NAN, 0.0, 0.0, 2.0]]);
        let nearest = nearest_sat_spheres(&spheres, Vec3::X);
        assert_eq!(nearest.len(), SAT_SPHERES);
        assert_eq!(nearest[0], [1.0, 0.0, 0.0, 2.0]);
        assert_eq!(nearest[11], [11.0, 0.0, 0.0, 2.0]);
    }

    #[test]
    fn close_stamps_share_density_and_distant_stamps_stay_separate() {
        let at = |x| Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        let groups = brush_groups(&[at(0.0), at(1.35), at(10.0), at(2.70), Mat4::ZERO]);
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [3, 1]);
        let centre = Vec3::new(0.675, 0.34, 0.0);
        assert!(groups[0].iter().all(|s| s.distance(centre) > 0.0));
        assert!(brush_distance(&groups[0], centre) < 0.0);
        assert!(brush_distance(groups.iter().flatten(), Vec3::new(6.0, 0.34, 0.0)) > 0.0);
    }

    #[test]
    fn installed_surface_tile_and_ambient_sample_use_native_atlas_layout() {
        let mut t = CloudTextures {
            atlas: 2, dist_res: 2, amb_res: 1, sparse: vec![1, 0],
            dist: vec![127; 6 * 6 * 3], amb0: vec![16; 4 * 4 * 2 * 4],
            amb1: vec![32; 4 * 4 * 2 * 4], amb2: vec![64; 4 * 4 * 2],
            ..CloudTextures::default()
        };
        assert!(BrushSource::new(&t, GridUniforms::default()).is_none());
        t.dist[3] = 128;
        let source = BrushSource::new(&t, GridUniforms::default()).unwrap();
        assert_eq!(source.surface[0], 128);
        assert_eq!(source.variation(Vec3::splat(14.0)), -1.0);
        assert_eq!(source.light, [16, 16, 16, 16, 32, 32, 32, 32, 64]);
    }

    #[test]
    fn affine_brush_rays_preserve_screen_depth_under_nonuniform_scale() {
        let cam = Camera { position: Vec3::new(5.0, 4.0, 20.0), yaw: 0.1, pitch: -0.1, roll: 0.3, ..Camera::default() };
        let pivot = cam.position + cam.forward() * 10.0;
        let placement = Mat4::from_scale_rotation_translation(Vec3::new(5.0, 2.0, 3.0), glam::Quat::from_rotation_z(0.3), pivot);
        let source = base_box(Vec3::new(100.0, 22.0, 74.0), Vec3::new(176.0, 55.0, 144.0));
        let vp = proj_vulkan(&cam) * cam.view();
        let remap = brush_remap(authored_bounds(placement), source, vp).unwrap();
        assert!(remap.transform_point3(pivot).abs_diff_eq(source.transform_point3(Vec3::ZERO), 1e-4));
        assert!(brush_remap(Mat4::from_translation(cam.position - cam.forward() * 10.0), source, vp).is_none());

        let ray = Vec3::new(0.28, -0.35, -1.0);
        let world_point = cam.view().inverse().transform_point3(ray * 17.0);
        let source_cam = remap * cam.view().inverse();
        let march_distance = (remap.transform_point3(world_point) - source_cam.w_axis.truncate()).length();
        let brush_depth = cam.near * source_cam.transform_vector3(ray).length() / march_distance;
        let clip = vp * world_point.extend(1.0);
        assert!((brush_depth - clip.z / clip.w).abs() < 1e-6);
    }
}

pub struct OfficialClouds {
    volumes: Option<[WebGlTexture; 7]>,
    brush_noise: Option<WebGlTexture>,
    brush: Option<BrushSource>,
    brush_fields: Vec<BrushField>,
    stock_preview: Option<BrushField>,
    brush_hover: Option<Mat4>,
    brush_dirty: bool,
    authored_clouds: Vec<Mat4>,
    authored_changed: bool,
    vao: WebGlVertexArrayObject,
    frame_buf: WebGlBuffer,
    pass_buf: WebGlBuffer,
    frames: HashMap<String, UboData>,
    passes: HashMap<String, UboData>,
    objects: HashMap<String, UboData>,
    obj_buf: WebGlBuffer,
    composite: Option<Composite>,
    /// AtmosphereTex (64×64 R11F_G11F_B10F), built from the level's tints.
    atmosphere: Option<WebGlTexture>,
    /// Tints the AtmosphereTex was built from (rebuilt when the camera's
    /// environment volume changes them).
    atmosphere_tints: [glam::Vec3; 5],
    /// The engine's blended layer (rtAlpha0/1): official Blended shaders write
    /// o_frag0 = colour·alpha and o_frag1 = (log-distance code, 0, 0, alpha) with
    /// alpha blending; FogUpsample divides by alpha, decodes the distance and
    /// composites it over clouds and sky (u_alphaTex0/1).
    alpha_layer: Option<AlphaLayer>,
    /// 1×1 (0,0,0,0): empty blended layers / bloom / motion blur.
    zero: WebGlTexture,
    frame_index: u32,
    history_visibility: (bool, bool),
    pub show_clouds: bool,
    drew_cloud_layer: bool,
    pub show_fog: bool,
    ocean: Option<OceanGrid>,
    local_water: Vec<OceanGrid>,
    /// One-shot diagnostic for the ocean draw (see `draw_ocean`).
    ocean_logged: bool,
    /// Sea level for u_oceanOffsetHeight.w when the level has an ocean.
    ocean_level: Option<f32>,
    /// Sky probe cube built from the atmosphere (rebuilt when the tints change).
    probe: Option<(WebGlTexture, [glam::Vec3; 5])>,
    /// Auto exposure: u_averageLum (post object +0x15C, starts at 1.0).
    avg_lum: f32,
    /// Debug: false keeps u_averageLum at 1.0 (URL ?ae=0).
    pub auto_exposure: bool,
    /// Debug: log probe pixels each measurement (URL ?probe=1).
    pub probe_log: bool,
    /// 64×64 RGBA16F downsample of the composited HDR scene.
    lum_target: Option<Rt>,
    /// Async luminance readback: pixel-pack buffer + the fence of the pending
    /// read and the exposure scale of that frame.
    lum_pbo: Option<web_sys::WebGlBuffer>,
    lum_pending: Option<(web_sys::WebGlSync, f32)>,
    lum_frame: u32,
    lum_last_adapt: Option<u32>,
    targets: Option<Targets>,
    size: (i32, i32),
    grid: GridUniforms,
    pub bins: usize,
}

#[allow(clippy::too_many_arguments)]
fn tex3d(gl: &GL, ifmt: u32, fmt: u32, size: [u32; 3], data: &[u8], linear: bool, repeat: bool) -> Result<WebGlTexture, String> {
    let t = gl.create_texture().ok_or("3D texture")?;
    gl.bind_texture(GL::TEXTURE_3D, Some(&t));
    gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
    gl.tex_image_3d_with_opt_u8_array(GL::TEXTURE_3D, 0, ifmt as i32, size[0] as i32, size[1] as i32, size[2] as i32, 0, fmt, GL::UNSIGNED_BYTE, Some(data))
        .map_err(|e| format!("3D texture {size:?}: {e:?}"))?;
    params_3d(gl, linear, repeat);
    Ok(t)
}

fn params_3d(gl: &GL, linear: bool, repeat: bool) {
    let f = if linear { GL::LINEAR } else { GL::NEAREST } as i32;
    let w = if repeat { GL::REPEAT } else { GL::CLAMP_TO_EDGE } as i32;
    gl.tex_parameteri(GL::TEXTURE_3D, GL::TEXTURE_MIN_FILTER, f);
    gl.tex_parameteri(GL::TEXTURE_3D, GL::TEXTURE_MAG_FILTER, f);
    for p in [GL::TEXTURE_WRAP_S, GL::TEXTURE_WRAP_T, GL::TEXTURE_WRAP_R] {
        gl.tex_parameteri(GL::TEXTURE_3D, p, w);
    }
}

fn upload_sparse_dist(gl: &GL, dims: [u32; 3], bits: &[u16]) -> Result<WebGlTexture, String> {
    let tex = gl.create_texture().ok_or("3D texture")?;
    gl.bind_texture(GL::TEXTURE_3D, Some(&tex));
    gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
    let view = Uint16Array::from(bits);
    let [w, h, d] = dims;
    gl.tex_image_3d_with_opt_array_buffer_view(GL::TEXTURE_3D, 0, GL::R16F as i32, w as i32, h as i32, d as i32, 0, GL::RED, GL::HALF_FLOAT, Some(&view))
        .map_err(|e| format!("CloudSparseDist: {e:?}"))?;
    params_3d(gl, true, false);
    Ok(tex)
}

fn max_3d_size(gl: &GL) -> u32 {
    gl.get_parameter(GL::MAX_3D_TEXTURE_SIZE).ok().and_then(|v| v.as_f64()).unwrap_or(256.0) as u32
}

fn upload_grid(gl: &GL, t: &CloudTextures) -> Result<[WebGlTexture; 6], String> {
    let max3d = max_3d_size(gl);
    for s in [t.dist_size, t.amb_size, t.dims] {
        if s.iter().any(|&n| n > max3d) {
            return Err(format!("cloud volume {s:?} exceeds MAX_3D_TEXTURE_SIZE {max3d}"));
        }
    }
    let sparse = tex3d(gl, GL::RG8, GL::RG, t.dims, &t.sparse, false, false)?;
    let sparse_dist = upload_sparse_dist(gl, t.dims, &t.sparse_dist)?;
    // Engine format 3 = R8_SNORM (format 2, used for its 1×1 fallback, is
    // R8_UNORM): the baked distances saturate at 127 (+1, outside) and
    // 128 (−1, inside), so reading them unsigned erases the cloud surface.
    let dist = {
        let tex = gl.create_texture().ok_or("3D texture")?;
        gl.bind_texture(GL::TEXTURE_3D, Some(&tex));
        gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
        // Same bytes, viewed as i8 (WebGL requires an Int8Array for BYTE).
        let view = js_sys::Int8Array::new_with_length(t.dist.len() as u32);
        view.copy_from(bytemuck::cast_slice::<u8, i8>(&t.dist));
        let [w, h, d] = t.dist_size;
        gl.tex_image_3d_with_opt_array_buffer_view(GL::TEXTURE_3D, 0, GL::R8_SNORM as i32, w as i32, h as i32, d as i32, 0, GL::RED, GL::BYTE, Some(&view))
            .map_err(|e| format!("CloudPackedDistGrid: {e:?}"))?;
        params_3d(gl, true, false);
        tex
    };
    let amb0 = tex3d(gl, GL::RGBA8, GL::RGBA, t.amb_size, &t.amb0, true, false)?;
    let amb1 = tex3d(gl, GL::RGBA8, GL::RGBA, t.amb_size, &t.amb1, true, false)?;
    let amb2 = tex3d(gl, GL::R8, GL::RED, t.amb_size, &t.amb2, true, false)?;
    Ok([sparse, sparse_dist, dist, amb0, amb1, amb2])
}

fn upload_noise(gl: &GL, size: u32, noise: &[u8]) -> Result<WebGlTexture, String> {
    tex3d(gl, GL::R8, GL::RED, [size; 3], noise, true, true)
}

fn upload_volumes(gl: &GL, t: &CloudTextures, noise_size: u32, noise: &[u8]) -> Result<[WebGlTexture; 7], String> {
    let noise = upload_noise(gl, noise_size, noise)?;
    match upload_grid(gl, t) {
        Ok([sparse, sparse_dist, dist, amb0, amb1, amb2]) => Ok([sparse, sparse_dist, dist, amb0, amb1, amb2, noise]),
        Err(error) => {
            gl.delete_texture(Some(&noise));
            Err(error)
        }
    }
}

impl OfficialClouds {
    /// Build the atmosphere pipeline, with optional baked volumetric clouds.
    pub fn build(gl: &GL, grid: Option<(&CloudTextures, [f32; 3], u32, &[u8])>) -> Result<OfficialClouds, String> {
        let uniforms = grid.map_or_else(GridUniforms::default, |(t, rgb, ..)| GridUniforms::new(t, rgb));
        let brush = grid.and_then(|(t, ..)| BrushSource::new(t, uniforms));
        let volumes = grid.map(|(t, _, noise_size, noise)| upload_volumes(gl, t, noise_size, noise)).transpose()?;
        let frame_buf = gl.create_buffer().ok_or("buffer")?;
        let pass_buf = gl.create_buffer().ok_or("buffer")?;
        let obj_buf = gl.create_buffer().ok_or("buffer")?;
        Ok(OfficialClouds {
            volumes,
            brush_noise: None,
            stock_preview: grid.zip(brush.as_ref()).and_then(|((t, ..), b)| BrushField::stock(gl, t, b).ok()),
            brush,
            brush_fields: Vec::new(),
            brush_hover: None,
            brush_dirty: false,
            authored_clouds: Vec::new(),
            authored_changed: false,
            vao: gl::vao(gl),
            frame_buf,
            pass_buf,
            frames: HashMap::new(),
            passes: HashMap::new(),
            objects: HashMap::new(),
            obj_buf,
            composite: None,
            atmosphere: None,
            atmosphere_tints: [glam::Vec3::NAN; 5],
            alpha_layer: None,
            zero: crate::texture::solid(gl, [0, 0, 0, 0]),
            frame_index: 0,
            history_visibility: (true, true),
            show_clouds: true,
            drew_cloud_layer: false,
            show_fog: true,
            ocean: None,
            local_water: Vec::new(),
            ocean_logged: false,
            ocean_level: None,
            probe: None,
            avg_lum: 1.0,
            auto_exposure: true,
            probe_log: false,
            lum_target: None,
            lum_pbo: None,
            lum_pending: None,
            lum_frame: 0,
            lum_last_adapt: None,
            targets: None,
            size: (0, 0),
            grid: uniforms,
            bins: grid.map_or(0, |(t, ..)| (t.atlas * t.atlas) as usize),
        })
    }

    /// Update the placed stamps. An unchanged list preserves fields and fog history.
    pub fn set_authored_clouds(&mut self, clouds: &[Mat4]) {
        if self.authored_clouds != clouds {
            self.authored_clouds.clear();
            self.authored_clouds.extend_from_slice(clouds);
            self.brush_dirty = true;
            self.authored_changed = true;
        }
    }

    pub fn has_cloud_brush(&self) -> bool { self.brush.is_some() }

    pub fn has_stock_preview(&self) -> bool { self.stock_preview.is_some() }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_stock_thumbnail(&mut self, gl: &GL, programs: &HashMap<String, GlProgram>, cam: &Camera, env: &Environment, target: &WebGlFramebuffer, size: (i32, i32), black: &WebGlTexture) -> Result<u32, String> {
        let (Some(depth), Some(sc), Some(coarse), Some(full)) = (programs.get(DEPTH), programs.get(SUPER_COARSE), programs.get(COARSE), programs.get(FULL)) else {
            return Ok(0);
        };
        let targets = Targets::new(gl, size.0, size.1)?;
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&targets.depth_copy.fbo));
        gl.depth_mask(true);
        gl.clear_depth(0.0);
        gl.clear(GL::DEPTH_BUFFER_BIT);
        gl.disable(GL::CULL_FACE);
        gl.disable(GL::BLEND);
        gl.disable(GL::DEPTH_TEST);
        gl.depth_mask(false);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&targets.quarter_depth.fbo));
        self.run(gl, depth, cam, env, 0.0, size, (targets.quarter_depth.w, targets.quarter_depth.h), &|n| (n == "u_opaqueDepth").then(|| targets.depth_copy.tex.clone()), black);
        // Preserve the original grid's proportions; the placement brush's authored
        // box otherwise squeezes a native cloud crop into a tall, unfamiliar blob.
        let Some(stock) = self.stock_preview.as_ref() else { targets.free(gl); return Ok(0) };
        let extent = Vec3::from_array(stock.uniforms.bin_range);
        let span = extent * (74.0 / extent.max_element().max(1.0));
        let world = base_box(Vec3::new(-span.x * 0.5, 0.0, -span.z * 0.5), Vec3::new(span.x * 0.5, span.y, span.z * 0.5));
        let authored = base_box(Vec3::new(-0.64, 0.0, -0.44), Vec3::new(0.64, 0.68, 0.44));
        let hover = self.brush_hover.replace(world * authored.inverse());
        let fields = std::mem::take(&mut self.brush_fields);
        let calls = self.draw_authored(gl, (sc, coarse, full), cam, env, 0.0, size, size, &targets, target, black);
        self.brush_fields = fields;
        self.brush_hover = hover;
        targets.free(gl);
        Ok(calls)
    }

    pub fn set_brush_hover(&mut self, hover: Option<Mat4>) { self.brush_hover = hover; }

    /// Supply locally installed baked data for the brush when the level has no usable crop.
    pub fn set_authored_cloud_grid(&mut self, gl: &GL, grid: (&CloudTextures, [f32; 3], u32, &[u8])) -> Result<(), String> {
        if self.brush.is_some() {
            return Ok(());
        }
        let (t, rgb, noise_size, noise) = grid;
        let brush = BrushSource::new(t, GridUniforms::new(t, rgb)).ok_or("installed cloud grid has no usable surface bins")?;
        self.brush_noise = Some(upload_noise(gl, noise_size, noise)?);
        self.stock_preview = BrushField::stock(gl, t, &brush).ok();
        self.brush = Some(brush);
        self.brush_dirty = true;
        self.authored_changed = true;
        Ok(())
    }

    pub fn cloud_layer(&self) -> Option<(&WebGlTexture, &WebGlTexture)> {
        self.composite.as_ref().filter(|_| self.drew_cloud_layer).map(|c| (&c.cloud_color, &c.cloud_depth))
    }

    /// Run the cloud passes and, when the official composite programs are
    /// available, the fog composite chain (see the module docs). `scene_fbo` is
    /// the HDR scene framebuffer (colour + reversed-Z depth); it is bound again
    /// on return. `cam` must be the camera the scene was drawn with.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gl: &GL,
        programs: &HashMap<String, GlProgram>,
        cam: &Camera,
        env: &Environment,
        time: f32,
        scene_fbo: &WebGlFramebuffer,
        size: (i32, i32),
        black: &WebGlTexture,
        ocean: Option<(&OceanParams, &HashMap<String, WebGlTexture>, &WebGlTexture)>,
        effect: Option<&DesaturationEffect>,
    ) -> Result<(u32, u64), String> {
        self.drew_cloud_layer = false;
        // Sea level (earth sphere surface) when the engine ocean is on.
        self.ocean_level = ocean.filter(|(params, _, _)| params.global).map(|_| 0.0);
        let get = |n: &str| programs.get(n);
        let passes = match (get(DEPTH), get(SUPER_COARSE), get(COARSE), get(FULL)) {
            (Some(depth), Some(sc), Some(coarse), Some(full)) => Some((depth, sc, coarse, full)),
            _ => None,
        };
        let effect = effect.filter(|fx| self.show_fog && fx.intensity > 0.0 && get(FOG_SAT).is_some() && get(FOG_HALF).is_some());
        let (fog_half_name, fog_name) = if effect.is_some() {
            (FOG_HALF, FOG_SAT)
        } else if env.cheap_fog() && get(FOG_CHEAP_HALF).is_some() && get(FOG_CHEAP).is_some() {
            (FOG_CHEAP_HALF, FOG_CHEAP)
        } else {
            (FOG_HALF, FOG)
        };
        let chain = match (get(fog_half_name), get(BLUR), get(fog_name), get(FXAA), get(COMPOSITE_HDR)) {
            (Some(a), Some(b), Some(c), Some(d), Some(e)) => Some((a, b, c, d, e)),
            _ => None,
        };
        let cloud_passes = passes.filter(|_| self.show_clouds && self.volumes.is_some());
        if std::mem::take(&mut self.brush_dirty) {
            let mut previous: HashMap<_, _> = std::mem::take(&mut self.brush_fields).into_iter()
                .map(|field| (brush_group_key(field.stamps.iter().copied()), field)).collect();
            if let Some(stock) = self.brush.as_ref() {
                for group in brush_groups(&self.authored_clouds) {
                    if let Some(field) = previous.remove(&brush_group_key(group.iter().map(|s| s.transform))) {
                        self.brush_fields.push(field);
                    } else {
                        match BrushField::build(gl, stock, &group) {
                            Ok(field) => self.brush_fields.push(field),
                            Err(e) => web_sys::console::error_1(&format!("cloud brush: {e}").into()),
                        }
                    }
                }
            }
            for field in previous.into_values() {
                field.free(gl);
            }
        }
        let authored_passes = passes.filter(|_| self.show_clouds && (!self.brush_fields.is_empty() || self.brush_hover.is_some() && self.stock_preview.is_some()));
        if chain.is_none() && cloud_passes.is_none() && authored_passes.is_none() {
            return Ok((0, 0));
        }
        if self.size != size || self.targets.is_none() {
            if let Some(t) = self.targets.take() {
                t.free(gl);
            }
            if let Some(c) = self.composite.take() {
                c.free(gl);
            }
            self.targets = Some(Targets::new(gl, size.0, size.1)?);
            self.size = size;
        }
        if chain.is_some() && self.composite.is_none() {
            self.composite = Some(Composite::new(gl, size.0, size.1)?);
        }
        let tints = env.atmosphere_inputs().tints;
        if self.atmosphere.is_none() || tints != self.atmosphere_tints {
            if let Some(old) = self.atmosphere.take() {
                gl.delete_texture(Some(&old));
            }
            self.atmosphere = Some(atmosphere_texture(gl, env)?);
            self.atmosphere_tints = tints;
        }
        // Taken out for the duration so `run` can borrow `self` mutably.
        let targets = self.targets.take().unwrap();
        let comp = self.composite.take();
        let atmo = self.atmosphere.clone().unwrap();
        let zero = self.zero.clone();
        let t = &targets;

        // 0. Copy the scene depth so the passes can sample it.
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&t.depth_copy.fbo));
        gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, size.0, size.1, GL::DEPTH_BUFFER_BIT, GL::NEAREST);
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, None);

        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.disable(GL::DEPTH_TEST);
        gl.depth_mask(false);
        gl.color_mask(true, true, true, true);

        // The ocean samples a copy of the scene colour (the ground under the
        // surface) while it draws. Take it first; the ocean itself is submitted
        // into the cloud layer below, exactly like the engine's draw list 11
        // (OceanModel) inside the "Cloud/Semi-opaque" pass.
        let ocean_prog = ocean.and_then(|_| programs.get(OCEAN));
        if let (Some((params, _, _)), Some(prog)) = (ocean, ocean_prog) {
            const STEP: f32 = 64.0;
            let centre = ((cam.position.x / STEP).round() * STEP, (cam.position.z / STEP).round() * STEP);
            if params.global && self.ocean.as_ref().is_none_or(|grid| grid.centre != centre) {
                if let Some(grid) = self.ocean.take() {
                    grid.free(gl);
                }
                self.ocean = OceanGrid::new(gl, prog, centre, None);
            }
            if self.local_water.is_empty() {
                self.local_water.extend(params.local.iter().filter_map(|water| OceanGrid::new(gl, prog, (0.0, 0.0), Some(water))));
            }
        }
        if let (Some(_), Some(c)) = (ocean_prog, comp.as_ref()) {
            gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
            gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&c.opaque_fbo));
            gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, size.0, size.1, GL::COLOR_BUFFER_BIT, GL::NEAREST);
            gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, None);
        }

        let tx = |tex: &WebGlTexture| Some(tex.clone());
        let cloud_tex = |n: &str, input: &WebGlTexture| -> Option<WebGlTexture> {
            match n {
                "u_opaqueDepth" => tx(&t.depth_copy.tex),
                "u_opaqueQuarterDepth" => tx(&t.quarter_depth.tex),
                "u_cloudInput" => tx(input),
                _ => None,
            }
        };
        let mut calls = 0;
        if let Some((p_depth, _, _, _)) = cloud_passes.or(authored_passes) {
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&t.quarter_depth.fbo));
            self.run(gl, p_depth, cam, env, time, size, (t.quarter_depth.w, t.quarter_depth.h), &|n| if n == "u_opaqueDepth" { tx(&t.depth_copy.tex) } else { None }, black);
            calls += 1;
        }
        if let Some((_, p_sc, p_c, _)) = cloud_passes {
            self.march_clouds(gl, p_sc, p_c, cam, env, time, size, t, black, None);
            calls += 2;
        }
        match (chain, comp.as_ref()) {
            (Some((p_fh, p_blur, p_fog, p_fxaa, p_hdr)), Some(c)) => {
                let half = (c.hw, c.hh);
                // 4. Cloud layer at half resolution: rtCloudColor + dtCloudDepth.
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.cloud_fbo));
                gl.viewport(0, 0, half.0, half.1);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear_depth(0.0);
                gl.depth_mask(true);
                gl.clear(GL::COLOR_BUFFER_BIT | GL::DEPTH_BUFFER_BIT);
                gl.enable(GL::DEPTH_TEST);
                gl.depth_func(GL::ALWAYS);
                if let Some((_, _, _, p_full)) = cloud_passes {
                    self.run(gl, p_full, cam, env, time, size, half, &|n| cloud_tex(n, &t.quarter.tex), black);
                    self.drew_cloud_layer = true;
                    calls += 1;
                }
                if let Some((_, sc, coarse, full)) = authored_passes {
                    let count = self.draw_authored(gl, (sc, coarse, full), cam, env, time, size, half, t, &c.cloud_fbo, black);
                    self.drew_cloud_layer |= count > 0;
                    calls += count;
                }
                gl.disable(GL::DEPTH_TEST);
                gl.depth_mask(false);

                // 4b. Ocean (engine draw list 11, group "OceanModel") shares this
                // pass: rtCloudColor + dtCloudDepth. dtCloudDepth is what
                // FogUpsample compares against u_opaqueDepth; the difference is
                // the water thickness it uses to reveal the ground under shallow
                // water. Without the ocean's depth here the thickness is always
                // zero and the sea covers the sand. Depth test GEQUAL keeps
                // clouds in front of it, and the alpha channel is left alone so
                // the cloud coverage survives.
                if let (Some((params, textures, cube)), Some(prog)) = (ocean, ocean_prog) {
                    self.draw_ocean(gl, prog, cam, env, time, &c.cloud_fbo, size, half, params, textures, cube, black, &c.opaque, &t.depth_copy.tex);
                    gl.disable(GL::DEPTH_TEST);
                    gl.depth_mask(false);
                    gl.color_mask(true, true, true, true);
                }

                // 5. Half Composite (MRT: o0 motion, o1 history).
                let cur = (self.frame_index & 1) as usize;
                let visibility = (self.show_clouds, self.show_fog);
                let history = if !std::mem::take(&mut self.authored_changed) && self.history_visibility == visibility { &c.cache[1 - cur] } else { &zero };
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.mrt[cur]));
                gl.draw_buffers(&js_sys::Array::of2(&GL::COLOR_ATTACHMENT0.into(), &GL::COLOR_ATTACHMENT1.into()));
                self.run(
                    gl,
                    p_fh,
                    cam,
                    env,
                    time,
                    size,
                    half,
                    &|n| match n {
                        "u_fogTex" => tx(&c.fog),
                        "u_cloudColorMotion" => tx(&c.cloud_color),
                        "u_cloudDepth" => tx(&c.cloud_depth),
                        "u_cloudCache" => tx(history),
                        "u_atmosphereTex" => tx(&atmo),
                        _ => None,
                    },
                    black,
                );
                // 6. Half Blur → u_cloudFog.
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.blurred_fbo));
                self.run(gl, p_blur, cam, env, time, size, half, &|n| if n == "u_fogTex" { tx(&c.motion) } else { None }, black);

                // 7. Composite: scene colour copy → FogUpsample → rtFullLdr.
                gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
                gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&c.opaque_fbo));
                gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, size.0, size.1, GL::COLOR_BUFFER_BIT, GL::NEAREST);
                gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
                gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, None);
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.ldr_fbo));
                if let Some(loc) = p_fog.local_water_blend.as_ref() {
                    let local = ocean_prog.is_some() && ocean.is_some_and(|(params, _, _)| !params.global) && !self.local_water.is_empty();
                    crate::gl::use_program(&gl, Some(&p_fog.program));
                    gl.uniform1i(Some(loc), i32::from(local));
                }
                let (alpha0, alpha1) = match &self.alpha_layer { Some(l) => (Some(l.tex0.clone()), Some(l.tex1.clone())), None => (None, None) };
                self.run_cloud(
                    gl,
                    p_fog,
                    cam,
                    env,
                    time,
                    size,
                    size,
                    &|n| match n {
                        "u_opaqueColor" => tx(&c.opaque),
                        "u_opaqueDepth" => tx(&t.depth_copy.tex),
                        "u_cloudDepth" => tx(&c.cloud_depth),
                        "u_cloudFog" => tx(&c.blurred),
                        "u_fogTex" => tx(&c.fog),
                        "u_alphaTex0" => alpha0.clone().or(tx(&zero)),
                        "u_alphaTex1" => alpha1.clone().or(tx(&zero)),
                        "u_atmosphereTex" => tx(&atmo),
                        _ => None,
                    },
                    black,
                    None,
                    effect,
                );
                // 8. Antialias in the regular display path only.
                let material_view = crate::official::material_view();
                if !material_view {
                    gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.resolve_fbo));
                    self.run(gl, p_fxaa, cam, env, time, size, size, &|n| if n == "u_texColor" { tx(&c.ldr) } else { None }, black);
                    calls += 1;
                }
                // 9. CompositeHDR back into the scene colour (depth untouched).
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
                self.run(
                    gl,
                    p_hdr,
                    cam,
                    env,
                    time,
                    size,
                    size,
                    &|n| match n {
                        "u_texFull" => tx(if material_view { &c.ldr } else { &c.resolve }),
                        "u_bloomTex" | "u_texMotionBlur" => tx(&zero),
                        _ => None,
                    },
                    black,
                );
                self.history_visibility = visibility;
                self.frame_index = self.frame_index.wrapping_add(1);
                calls += 4;
                if self.auto_exposure && !material_view {
                    self.measure_luminance(gl, scene_fbo, size, env);
                }
            }
            _ => {
                // Fallback: (4) straight into the scene, depth-tested.
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
                gl.enable(GL::DEPTH_TEST);
                gl.depth_func(GL::GREATER);
                gl.depth_mask(true);
                if let Some((_, _, _, p_full)) = cloud_passes {
                    self.run(gl, p_full, cam, env, time, size, size, &|n| cloud_tex(n, &t.quarter.tex), black);
                    calls += 1;
                }
                if let Some((_, sc, coarse, full)) = authored_passes {
                    calls += self.draw_authored(gl, (sc, coarse, full), cam, env, time, size, size, t, scene_fbo, black);
                }
            }
        }
        gl.bind_vertex_array(None);
        self.targets = Some(targets);
        self.composite = comp;
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
        gl.viewport(0, 0, size.0, size.1);
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        Ok((calls, calls as u64))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_authored(&mut self, gl: &GL, (sc, coarse, full): (&GlProgram, &GlProgram, &GlProgram), cam: &Camera, env: &Environment, time: f32, size: (i32, i32), vp: (i32, i32), t: &Targets, target: &WebGlFramebuffer, black: &WebGlTexture) -> u32 {
        let view_proj = proj_vulkan(cam) * cam.view();
        let mut calls = 0;
        let fields = std::mem::take(&mut self.brush_fields);
        let stock = self.stock_preview.take();
        for (field, world) in fields.iter().map(|f| (f, f.world)).chain(stock.as_ref().zip(self.brush_hover.map(authored_bounds))) {
            let Some(remap) = brush_remap(world, field.source, view_proj) else { continue };
            let brush = Some((remap, field));
            gl.disable(GL::DEPTH_TEST);
            gl.depth_mask(false);
            self.march_clouds(gl, sc, coarse, cam, env, time, size, t, black, brush);
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(target));
            gl.enable(GL::DEPTH_TEST);
            gl.depth_mask(true);
            // The official final pass writes zero depth on miss. A strict comparison
            // keeps misses from erasing the previous cloud, and resolves overlaps.
            gl.depth_func(GL::GREATER);
            let (x, y, w, h) = brush_scissor(world, view_proj, vp);
            gl.enable(GL::SCISSOR_TEST);
            gl.scissor(x, y, w, h);
            self.run_cloud(gl, full, cam, env, time, size, vp, &|n| match n {
                "u_opaqueDepth" => Some(t.depth_copy.tex.clone()),
                "u_opaqueQuarterDepth" => Some(t.quarter_depth.tex.clone()),
                "u_cloudInput" => Some(t.quarter.tex.clone()),
                _ => None,
            }, black, brush, None);
            gl.disable(GL::SCISSOR_TEST);
            calls += 3;
        }
        self.brush_fields = fields;
        self.stock_preview = stock;
        calls
    }

    #[allow(clippy::too_many_arguments)]
    fn march_clouds(&mut self, gl: &GL, sc: &GlProgram, coarse: &GlProgram, cam: &Camera, env: &Environment, time: f32, size: (i32, i32), t: &Targets, black: &WebGlTexture, brush: Option<(Mat4, &BrushField)>) {
        for (program, output, input) in [(sc, &t.eighth, black), (coarse, &t.quarter, &t.eighth.tex)] {
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&output.fbo));
            self.run_cloud(gl, program, cam, env, time, size, (output.w, output.h), &|n| match n {
                "u_opaqueDepth" => Some(t.depth_copy.tex.clone()),
                "u_opaqueQuarterDepth" => Some(t.quarter_depth.tex.clone()),
                "u_cloudInput" => Some(input.clone()),
                _ => None,
            }, black, brush, None);
        }
    }

    /// One official full-screen pass into the bound framebuffer. `tex` maps a
    /// 2D sampler name to its texture; the cloud volumes are bound by name.
    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, full: (i32, i32), vp: (i32, i32), tex: &dyn Fn(&str) -> Option<WebGlTexture>, black: &WebGlTexture) {
        self.run_cloud(gl, prog, cam, env, time, full, vp, tex, black, None, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_cloud(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, full: (i32, i32), vp: (i32, i32), tex: &dyn Fn(&str) -> Option<WebGlTexture>, black: &WebGlTexture, brush: Option<(Mat4, &BrushField)>, effect: Option<&DesaturationEffect>) {
        gl.viewport(0, 0, vp.0, vp.1);
        self.upload(gl, prog, cam, env, time, full, vp, brush, effect);
        crate::gl::use_program(&gl, Some(&prog.program));
        if let Some(loc) = prog.editor_no_fog.as_ref() {
            gl.uniform1i(Some(loc), i32::from(!self.show_fog || crate::official::material_view()));
        }
        for (stage, b, _) in &prog.blocks {
            let slot = stage * SLOT_STRIDE + b.binding;
            match b.ref_name.as_str() {
                "PerFrameUniforms" => crate::gl::bind_ubo_base(&gl, slot, Some(&self.frame_buf)),
                "PerPassUniforms" => crate::gl::bind_ubo_base(&gl, slot, Some(&self.pass_buf)),
                "PerObjectUniforms" => crate::gl::bind_ubo_base(&gl, slot, Some(&self.obj_buf)),
                _ => {}
            }
        }
        for (name, unit) in &prog.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            let volume_slot = match name.as_str() {
                "u_cloudSparse" => Some(0),
                "u_cloudSparseDist" => Some(1),
                "u_cloudDist" => Some(2),
                "u_cloudAmb0" => Some(3),
                "u_cloudAmb1" => Some(4),
                "u_cloudAmb2" => Some(5),
                "u_cloudNoise3D" => Some(6),
                _ => None,
            };
            if let Some(slot) = volume_slot {
                let volume = match brush {
                    Some((_, field)) if slot < field.volumes.len() => Some(&field.volumes[slot]),
                    Some(_) => self.brush_noise.as_ref().or_else(|| self.volumes.as_ref().map(|v| &v[6])),
                    None => self.volumes.as_ref().map(|v| &v[slot]),
                };
                gl.bind_texture(GL::TEXTURE_3D, volume);
                continue;
            }
            let t2 = tex(name).unwrap_or_else(|| black.clone());
            gl.bind_texture(GL::TEXTURE_2D, Some(&t2));
        }
        gl.bind_vertex_array(Some(&self.vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
    }

    #[allow(clippy::too_many_arguments)]
    fn upload(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, full: (i32, i32), vp: (i32, i32), brush: Option<(Mat4, &BrushField)>, effect: Option<&DesaturationEffect>) {
        let frame = self.frames.entry(prog.name.clone()).or_insert_with(|| {
            let (_, b, n) = prog.block_named(1, "PerFrameUniforms").or_else(|| prog.block_named(0, "PerFrameUniforms")).expect("cloud programs have PerFrameUniforms");
            UboData::new(b, *n)
        });
        fill_frame(frame, cam, env, time, full.0 as f32, full.1 as f32);
        let grid = if let Some((remap, field)) = brush {
            let source_cam = remap * cam.view().inverse();
            let view = source_cam.inverse();
            let vp = proj_vulkan(cam) * view;
            frame.set_mat4("u_camMat", &source_cam);
            frame.set_mat4("u_view", &view);
            frame.set_mat4("u_viewProj", &vp);
            frame.set_mat4("u_viewProjInv", &vp.inverse());
            frame.set_mat4("u_viewProjOld", &vp);
            frame.set_mat4("u_viewProjCull", &vp);
            frame.set("u_eyePos", &source_cam.w_axis.truncate().to_array());
            let basis = Mat3::from_mat4(source_cam);
            let ty = (cam.fov_y * 0.5).tan();
            let tx = ty * cam.aspect;
            // Do not normalise these affine rays. The official passes use their length
            // to convert between march distance and scene depth with the original near plane.
            for (name, ray) in [
                ("u_projPlaneOrigin", Vec3::new(-tx, ty, -1.0)),
                ("u_projPlaneU", Vec3::new(2.0 * tx, 0.0, 0.0)),
                ("u_projPlaneV", Vec3::new(0.0, -2.0 * ty, 0.0)),
            ] {
                frame.set(name, &(basis * ray).to_array());
            }
            frame.set("u_sunDir", &remap.transform_vector3(-env.sun_dir()).normalize_or_zero().to_array());
            frame.set("u_localAvatarPos", &[0.0, -1.0e6, 0.0]);
            field.uniforms
        } else {
            frame.set("u_localAvatarPos", &[0.0; 3]);
            self.grid
        };
        frame.set("u_cloudVoxelScales", &grid.voxel_scales);
        frame.set("u_cloudBinMinWorld", &grid.bin_min);
        frame.set("u_cloudBinRangeWorld", &grid.bin_range);
        frame.set("u_cloudPackedBinDimInv", &[grid.packed_inv]);
        frame.set("u_cloudMat", &grid.mat);
        frame.set("u_cloudUndulationScale", &[0.0]);
        frame.set("u_cloudGeoScrollSpeed", &[0.0]);
        // sub_141492DC0 with no wind: moveNoise = (10, 0, 0)·dt·0.4, w = max(2.5, 0.001);
        // scrollSpace accumulates moveNoise.xyz (fill_frame sets xyz = 4·t).
        frame.set("u_cloudWindMoveNoise", &[10.0 * 0.4 / 60.0, 0.0, 0.0, 2.5]);
        frame.set("u_cloudWindScrollSpace", &[10.0 * 0.4 * time, 0.0, 0.0, 2.5]);
        // Post object initial values (sub_141432790): averageLum 1.0; CompositeHDR
        // decodes with u_postParams1.w, which must equal it; no bloom yet.
        // Engine (sub_141445490): u_postParams1.w = (1 − bloom)·0.25·exposure
        // (qword_141DE64D0 = 0.25; exposure = EnvNode exposure × ambience+0x284,
        // taken as 1); xyz = bloom tint, 0 until bloom exists. The final
        // brightness is scene·w / averageLum.
        frame.set("u_averageLum", &[self.avg_lum]);
        // w = (1 − b) × 0.25 × exposure (sub_141445490); the bloom term
        // b × exposure × tint is added by the bloom pass afterwards.
        let b = crate::bloom::bloom_factor(env);
        // Match the fog encoder for a unity exposure round trip in material view.
        let decode_scale = if crate::official::material_view() { self.avg_lum } else { (1.0 - b) * 0.25 * env.exposure() };
        frame.set("u_postParams1", &[0.0, 0.0, 0.0, decode_scale]);
        // No ocean in the editor yet: keep the water plane far below everything.
        // w = sea level: FogUpsample tints everything below it by water depth
        // (shallow water shows the ground). No ocean → far below everything.
        frame.set("u_oceanOffsetHeight", &[0.0, 0.0, 0.0, self.ocean_level.unwrap_or(-1.0e6)]);
        frame.upload(gl, &self.frame_buf);
        if let Some((_, b, n)) = prog.block_named(1, "PerObjectUniforms").or_else(|| prog.block_named(0, "PerObjectUniforms")) {
            let obj = self.objects.entry(prog.name.clone()).or_insert_with(|| UboData::new(b, *n));
            if let Some(effect) = effect {
                let mut spheres = [0.0; SAT_SPHERES * 4];
                let mut cham = [0.0; SAT_SPHERES * 4];
                let nearest = nearest_sat_spheres(&effect.spheres, cam.position);
                for (i, &[x, y, z, radius]) in nearest.iter().enumerate() {
                    // sub_141513410 squares raw radii above one.
                    let shader_radius = if radius > 1.0 { radius * radius } else { radius };
                    spheres[i * 4..][..4].copy_from_slice(&[x, y, z, shader_radius]);
                    // shortcut: leave the animated Cham edge neutral until native marker dynamics are available.
                    cham[i * 4 + 2] = radius;
                }
                obj.set("u_satSphere", &spheres);
                obj.set("u_satSphereCham", &cham);
                obj.set("u_satSphereIntensity", &[effect.intensity.clamp(0.0, 1.0)]);
                obj.set("u_satSphereInvert", &[effect.invert.clamp(0.0, 1.0)]);
                obj.set("u_satSphereDesaturationLum", &effect.luminance);
                obj.set_i32("u_satSphereCount", nearest.len() as i32);
            }
            obj.upload(gl, &self.obj_buf);
        }
        if let Some((_, b, n)) = prog.block_named(0, "PerPassUniforms").or_else(|| prog.block_named(1, "PerPassUniforms")) {
            let pass = self.passes.entry(prog.name.clone()).or_insert_with(|| UboData::new(b, *n));
            pass.set("u_viewportSize", &[vp.0 as f32, vp.1 as f32, 1.0 / vp.0.max(1) as f32, 1.0 / vp.1.max(1) as f32]);
            pass.upload(gl, &self.pass_buf);
        }
    }

    /// Auto exposure (APPROXIMATION): the engine measures luminance with
    /// `LumFeedback` into an SSBO, which WebGL2 cannot run, and adapts
    /// u_averageLum from it (+0x2C0DC → +0x15C). Here the final HDR is reduced
    /// to 64×64 by a GL blit (no shader), its log-average luminance is
    /// converted back to scene units (× averageLum / w) and averageLum eases
    /// towards it. The engine's exact measurement is not reverse-engineered.
    fn measure_luminance(&mut self, gl: &GL, scene_fbo: &WebGlFramebuffer, size: (i32, i32), env: &Environment) {
        self.lum_frame = self.lum_frame.wrapping_add(1);
        // Keep the same measurement resolution, but cross the GPU/CPU boundary only
        // once per four rendered frames. A pending fence is always polled with timeout 0.
        if self.lum_frame.wrapping_sub(1) % 4 != 0 { return; }
        // 32×32 is plenty for a log-average (the engine itself takes 64 samples) and
        // cuts the synchronous readback copy and the CPU loop to a quarter.
        const N: i32 = 32;
        if self.lum_target.is_none() {
            let Ok(target) = Rt::color(gl, N, N, GL::RGBA16F, GL::RGBA, true) else { return };
            self.lum_target = Some(target);
        }
        let target = self.lum_target.as_ref().unwrap();
        const BYTES: i32 = N * N * 4 * 4;
        if self.lum_pbo.is_none() {
            let Some(b) = gl.create_buffer() else { return };
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&b));
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
            self.lum_pbo = Some(b);
        }
        let pbo = self.lum_pbo.clone().unwrap();
        let mut ready: Option<(Vec<f32>, f32)> = None;
        if let Some((fence, scale)) = &self.lum_pending {
            let status = gl.client_wait_sync_with_u32(fence, 0, 0);
            if status == GL::TIMEOUT_EXPIRED {
                return;
            }
            if status == GL::WAIT_FAILED {
                gl.delete_sync(Some(fence));
                self.lum_pending = None;
                return;
            }
            let mut px = vec![0f32; (N * N * 4) as usize];
            let view = unsafe { js_sys::Float32Array::view_mut_raw(px.as_mut_ptr(), px.len()) };
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&pbo));
            gl.get_buffer_sub_data_with_i32_and_array_buffer_view(GL::PIXEL_PACK_BUFFER, 0, &view);
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
            gl.delete_sync(Some(fence));
            ready = Some((px, *scale));
            self.lum_pending = None;
        }
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&target.fbo));
        gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, N, N, GL::COLOR_BUFFER_BIT, GL::LINEAR);
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(&target.fbo));
        gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&pbo));
        // Give this read fresh storage so ANGLE can retire the previous shadow copy.
        gl.buffer_data_with_i32(GL::PIXEL_PACK_BUFFER, BYTES, GL::STREAM_READ);
        let queued = gl.read_pixels_with_i32(0, 0, N, N, GL::RGBA, GL::FLOAT, 0).is_ok();
        gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
        if queued {
            if let Some(f) = gl.fence_sync(GL::SYNC_GPU_COMMANDS_COMPLETE, 0) {
                let w = ((1.0 - crate::bloom::bloom_factor(env)) * 0.25 * env.exposure()).max(1e-4);
                self.lum_pending = Some((f, self.avg_lum / w));
            }
        }
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
        let Some((px, scale)) = ready else { return };
        // Official LumFeedback.vert (LumFeedback-13f.win.vs.spv, read with
        // spirv-cross): lum = averageLum · dot(rgb, Rec.601), clamped to
        // [1/256, 200]; weight = max(1 − |uv − ½|², 0) · lum^¼; the weighted mean
        // of log2(lum) is mixed with log2(averageLum) by the adaptation rate and
        // clamped to [−8, 7.643856]; averageLum = exp2 of that. The engine takes
        // 64 hashed samples of the exposed scene; here every texel of a 64×64
        // downsample (our final HDR = scene·w/averageLum, so exposed = final/w).
        let (mut sum_w, mut sum_l) = (0.0f64, 0.0f64);
        for y in 0..N {
            for x in 0..N {
                let i = ((y * N + x) * 4) as usize;
                let rgb = [px[i], px[i + 1], px[i + 2]];
                let l = scale * (0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]);
                if !l.is_finite() {
                    continue;
                }
                let l = l.clamp(0.00390625, 200.0) as f64;
                let (u, v) = ((x as f64 + 0.5) / N as f64 - 0.5, (y as f64 + 0.5) / N as f64 - 0.5);
                let wt = (1.0 - (u * u + v * v)).max(0.0) * l.powf(0.25);
                sum_w += wt;
                sum_l += wt * l.log2();
            }
        }
        if sum_w <= 0.0 {
            return;
        }
        if self.probe_log {
            let at = |x: i32, y: i32| {
                let i = ((y * N + x) * 4) as usize;
                [px[i], px[i + 1], px[i + 2]]
            };
            web_sys::console::log_1(&format!(
                "probe: avgLum {:.5} readback scale {:.3} | top {:?} mid {:?} bottom {:?} (final HDR, row 0 = bottom)",
                self.avg_lum, scale, at(N / 2, N - 4), at(N / 2, N / 2), at(N / 2, 4)
            ).into());
        }
        // Adaptation rate (LumFeedback _m1): set by the engine per frame, value not
        // yet read; 0.08 per measurement here.
        let cur = (self.avg_lum as f64).log2();
        let elapsed = self.lum_last_adapt.replace(self.lum_frame)
            .map_or(4, |last| self.lum_frame.wrapping_sub(last));
        let next = (cur + ((sum_l / sum_w) - cur) * exposure_adaptation(elapsed)).clamp(-8.0, 7.643856048583984);
        if next.is_finite() {
            self.avg_lum = (2.0f64).powf(next) as f32;
            crate::official::AVERAGE_LUM.store(self.avg_lum.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The official `Ocean` program on a camera-centred grid lying on the
    /// earth sphere (centre (0, −640000, 0), radius 640000 → sea level y ≈ 0;
    /// Ocean.vert computes its normal as normalize(pos − u_earthPosRad.xyz)).
    /// The engine builds a "simple sector" quad from the view frustum
    /// (sub_140DEDF60, not fully reverse-engineered); the grid here is geometry
    /// data only, all shading is the official shader.
    #[allow(clippy::too_many_arguments)]
    fn draw_ocean(
        &mut self,
        gl: &GL,
        prog: &GlProgram,
        cam: &Camera,
        env: &Environment,
        time: f32,
        target: &WebGlFramebuffer,
        size: (i32, i32),
        vp: (i32, i32),
        params: &OceanParams,
        textures: &HashMap<String, WebGlTexture>,
        cube: &WebGlTexture,
        black: &WebGlTexture,
        opaque: &WebGlTexture,
        depth: &WebGlTexture,
    ) {
        // The composite has a single sea-level uniform. Multiple bounded surfaces
        // supply their own depths through the shared water pass instead.
        if !params.global && self.local_water.len() == 1 {
            self.ocean_level = self.local_water[0].local_height.map(|height| height + self.local_water[0].model(time).w_axis.y);
        }
        // Frame + pass blocks via the shared path, then the two PerObject blocks.
        // `full` stays the full-resolution size (u_texSizeFull/u_texSizeHalf are
        // authored against it) while `vp` is the target being drawn into.
        self.upload(gl, prog, cam, env, time, size, vp, None, None);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(target));
        gl.viewport(0, 0, vp.0, vp.1);
        crate::gl::use_program(&gl, Some(&prog.program));
        let normal = textures.get(&OCEAN_NORMAL.to_ascii_lowercase()).unwrap_or(black);
        let _ = cube;
        let tints = env.atmosphere_inputs().tints;
        if self.probe.as_ref().map(|p| p.1 != tints).unwrap_or(true) {
            if let Some((t, _)) = self.probe.take() {
                gl.delete_texture(Some(&t));
            }
            if let Some(t) = sky_probe_texture(gl, env, cam.position) {
                self.probe = Some((t, tints));
            }
        }
        let cube = self.probe.as_ref().map(|p| &p.0).unwrap_or(cube);
        for (name, unit) in &prog.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            if name == "u_probeCube" {
                gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(cube));
                continue;
            }
            let t = match name.as_str() {
                "u_opaqueColor" => opaque,
                "u_opaqueDepth" => depth,
                "u_normalTex" => normal,
                _ => black,
            };
            gl.bind_texture(GL::TEXTURE_2D, Some(t));
        }
        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        gl.color_mask(true, true, true, false);
        for o in self.ocean.iter().filter(|_| params.global).chain(&self.local_water) {
            let model = o.model(time);
            let global = o.local_height.is_none();
            if let Some((_, b, n)) = prog.block_named(0, "PerObjectUniforms") {
                let mut u = UboData::new(b, *n);
                u.set_mat4("u_model", &model);
                u.set("u_sectorSimple", &[0.0, 0.0, 0.0, 0.0]);
                u.set("u_waveUpdateTime", &[time]);
                u.upload(gl, &o.vs_obj);
            }
            if let Some((_, b, n)) = prog.block_named(1, "PerObjectUniforms") {
                let mut u = UboData::new(b, *n);
                u.set("u_specScale", &[1.0]);
                u.set("u_brightenOcean", &[if global { params.brighten } else { 0.0 }]);
                u.set("u_useBlueTear", &[if global { params.blue_tear } else { 0.0 }]);
                u.set("u_stopBlend", &[0.0]);
                u.set("u_rippleAngle", &[if global { params.ripple_angle } else { 0.0 }]);
                u.set("u_rippleSpeedScale", &[if global { params.ripple_speed } else { 1.0 }]);
                u.set("u_sectorSimple", &[0.0, 0.0, 0.0, 0.0]);
                u.upload(gl, &o.fs_obj);
            }
            for (stage, b, _) in &prog.blocks {
                let slot = stage * SLOT_STRIDE + b.binding;
                match (b.ref_name.as_str(), stage) {
                    ("PerFrameUniforms", _) => crate::gl::bind_ubo_base(&gl, slot, Some(&self.frame_buf)),
                    ("PerPassUniforms", _) => crate::gl::bind_ubo_base(&gl, slot, Some(&self.pass_buf)),
                    ("PerObjectUniforms", 0) => crate::gl::bind_ubo_base(&gl, slot, Some(&o.vs_obj)),
                    ("PerObjectUniforms", _) => crate::gl::bind_ubo_base(&gl, slot, Some(&o.fs_obj)),
                    _ => {}
                }
            }
            gl.bind_vertex_array(Some(&o.vao));
            gl.draw_elements_with_i32(GL::TRIANGLES, o.count, GL::UNSIGNED_INT, 0);
            gl.bind_vertex_array(None);
            if !self.ocean_logged {
                self.ocean_logged = true;
                let err = gl.get_error();
                web_sys::console::log_1(&format!(
                    "ocean draw: {} elems, {} attribs, {} samplers, vp {:?}, glerr {:#x}",
                    o.count,
                    prog.attribs.len(),
                    prog.samplers.len(),
                    vp,
                    err
                ).into());
            }
        }
    }

    pub fn free(mut self, gl: &GL) {
        for o in self.ocean.take().into_iter().chain(self.local_water.drain(..)) {
            o.free(gl);
        }
        if let Some((t, _)) = self.probe.take() {
            gl.delete_texture(Some(&t));
        }
        for field in self.brush_fields.drain(..) {
            field.free(gl);
        }
        if let Some(stock) = self.stock_preview.take() { stock.free(gl); }
        gl.delete_texture(self.brush_noise.as_ref());
        if let Some(volumes) = self.volumes.take() {
            for t in &volumes {
                gl.delete_texture(Some(t));
            }
        }
        if let Some(t) = self.targets.take() {
            t.free(gl);
        }
        if let Some(c) = self.composite.take() {
            c.free(gl);
        }
        if let Some(a) = self.atmosphere.take() {
            gl.delete_texture(Some(&a));
        }
        gl.delete_texture(Some(&self.zero));
        if let Some(target) = self.lum_target.take() {
            target.free(gl);
        }
        if let Some((fence, _)) = self.lum_pending.take() {
            gl.delete_sync(Some(&fence));
        }
        gl.delete_buffer(self.lum_pbo.as_ref());
        gl.delete_buffer(Some(&self.obj_buf));
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.frame_buf));
        gl.delete_buffer(Some(&self.pass_buf));
    }
}

/// Upload `AtmosphereTex` (64×64 R11F_G11F_B10F) from the level's EnvNode tints.
fn atmosphere_texture(gl: &GL, env: &Environment) -> Result<WebGlTexture, String> {
    let rows = crate::atmosphere::atmosphere_texture(&env.atmosphere_inputs().tints);
    let rgb: Vec<f32> = rows.iter().flat_map(|c| [c.x, c.y, c.z]).collect();
    let tex = gl.create_texture().ok_or("AtmosphereTex")?;
    gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
    gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
    let view = js_sys::Float32Array::from(rgb.as_slice());
    gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_array_buffer_view(GL::TEXTURE_2D, 0, GL::R11F_G11F_B10F as i32, 64, 64, 0, GL::RGB, GL::FLOAT, Some(&view))
        .map_err(|e| format!("AtmosphereTex: {e:?}"))?;
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
    Ok(tex)
}

// Combining N identical 8% log-luminance steps preserves the original response
// speed when measurements are less frequent or a GPU fence needs extra frames.
fn exposure_adaptation(elapsed_frames: u32) -> f64 {
    1.0 - 0.92f64.powi(elapsed_frames.clamp(1, 120) as i32)
}

#[cfg(test)]
mod exposure_tests {
    use super::exposure_adaptation;

    #[test]
    fn sparse_samples_preserve_per_frame_adaptation() {
        for frames in [1, 4, 8, 20] {
            let mut full_rate = -2.0;
            for _ in 0..frames { full_rate += (3.0 - full_rate) * 0.08; }
            let sparse = -2.0 + (3.0 + 2.0) * exposure_adaptation(frames);
            assert!((sparse - full_rate).abs() < 1e-12);
        }
        assert!(exposure_adaptation(u32::MAX).is_finite());
        assert!(exposure_adaptation(0) > 0.0);
        assert!(exposure_adaptation(u32::MAX) <= 1.0);
    }
}

/// Camera-centred ocean grid on the earth sphere. Vertex spacing grows
/// quadratically away from the centre (dense near the camera, out to 30 km).
struct OceanGrid {
    centre: (f32, f32),
    local_height: Option<f32>,
    motion: Vec<Motion>,
    vao: WebGlVertexArrayObject,
    vbo: WebGlBuffer,
    nbo: WebGlBuffer,
    ibo: WebGlBuffer,
    count: i32,
    vs_obj: WebGlBuffer,
    fs_obj: WebGlBuffer,
}

impl OceanGrid {
    fn model(&self, time: f32) -> glam::Mat4 {
        self.motion.iter().fold(glam::Mat4::IDENTITY, |model, motion| motion.apply(model, time))
    }

    fn new(gl: &GL, prog: &GlProgram, centre: (f32, f32), local: Option<&LocalWater>) -> Option<OceanGrid> {
        let n = if local.is_some() { 64 } else { 160 };
        const EXTENT: f32 = 30000.0;
        let r = crate::atmosphere::EARTH.w;
        let volume = local.map(|water| glam::Mat4::from_cols_array(&water.transform));
        let normal = volume.map(|m| m.z_axis.truncate().cross(m.x_axis.truncate()).normalize_or_zero())
            .unwrap_or(glam::Vec3::Y);
        let mut pos = Vec::with_capacity((n + 1) * (n + 1) * 4);
        let mut nrm = Vec::with_capacity(pos.capacity());
        let axis = |i: usize| i as f32 / n as f32 * 2.0 - 1.0;
        for j in 0..=n {
            for i in 0..=n {
                let (u, v) = (axis(i), axis(j));
                let [x, y, z] = if let Some(volume) = volume {
                    volume.transform_point3(glam::Vec3::new(u * 0.5, 0.5, v * 0.5)).to_array()
                } else {
                    let x = centre.0 + u.signum() * u * u * EXTENT;
                    let z = centre.1 + v.signum() * v * v * EXTENT;
                    [x, (r * r - (x * x + z * z)).max(0.0).sqrt() - r, z]
                };
                pos.extend_from_slice(&[x, y, z, 1.0]);
                nrm.extend_from_slice(&normal.extend(0.0).to_array());
            }
        }
        let mut idx = Vec::with_capacity(n * n * 6);
        for j in 0..n {
            for i in 0..n {
                let a = (j * (n + 1) + i) as u32;
                let b = a + 1;
                let c = a + (n + 1) as u32;
                let d = c + 1;
                idx.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        let vbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, bytemuck::cast_slice(&pos));
        if let Some(loc) = prog.attribs.iter().find(|a| a.1 == "a_position").map(|a| a.2) {
            gl::attr(gl, loc, 4, GL::FLOAT, false, 16, 0);
        }
        let nbo = gl::buffer_u8(gl, GL::ARRAY_BUFFER, bytemuck::cast_slice(&nrm));
        if let Some(loc) = prog.attribs.iter().find(|a| a.1 == "a_normal").map(|a| a.2) {
            gl::attr(gl, loc, 4, GL::FLOAT, false, 16, 0);
        }
        let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &idx);
        gl.bind_vertex_array(None);
        Some(OceanGrid {
            centre,
            local_height: volume.map(|m| m.w_axis.y + m.y_axis.y * 0.5),
            motion: local.into_iter().flat_map(|water| &water.motion).filter_map(Motion::new).collect(),
            vao, vbo, nbo, ibo, count: idx.len() as i32,
            vs_obj: gl.create_buffer()?, fs_obj: gl.create_buffer()?,
        })
    }
    fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        for b in [&self.vbo, &self.nbo, &self.ibo, &self.vs_obj, &self.fs_obj] {
            gl.delete_buffer(Some(b));
        }
    }
}

/// Upload `atmosphere::sky_probe` as a mipmapped RGBA16F cube map.
fn sky_probe_texture(gl: &GL, env: &Environment, cam: glam::Vec3) -> Option<WebGlTexture> {
    const N: usize = 32;
    let faces = crate::atmosphere::sky_probe(&env.atmosphere_inputs(), cam, N);
    let tex = gl.create_texture()?;
    gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(&tex));
    for (i, f) in faces.iter().enumerate() {
        let flat: Vec<f32> = f.iter().flatten().copied().collect();
        let view = js_sys::Float32Array::from(flat.as_slice());
        gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_array_buffer_view(GL::TEXTURE_CUBE_MAP_POSITIVE_X + i as u32, 0, GL::RGBA16F as i32, N as i32, N as i32, 0, GL::RGBA, GL::FLOAT, Some(&view)).ok()?;
    }
    gl.tex_parameteri(GL::TEXTURE_CUBE_MAP, GL::TEXTURE_MIN_FILTER, GL::LINEAR_MIPMAP_LINEAR as i32);
    gl.tex_parameteri(GL::TEXTURE_CUBE_MAP, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
    gl.generate_mipmap(GL::TEXTURE_CUBE_MAP);
    Some(tex)
}

/// Full-resolution blended layer (see `OfficialClouds::alpha_layer`).
struct AlphaLayer {
    w: i32,
    h: i32,
    fbo: WebGlFramebuffer,
    tex0: WebGlTexture,
    tex1: WebGlTexture,
}

impl OfficialClouds {
    /// The blended-layer framebuffer for this frame: (re)created at `size`
    /// with the scene depth attached (depth test only), cleared to 0.
    pub fn begin_alpha_layer(&mut self, gl: &GL, size: (i32, i32), scene_depth: &WebGlTexture) -> Option<WebGlFramebuffer> {
        if self.alpha_layer.as_ref().map(|l| (l.w, l.h) != size).unwrap_or(true) {
            if let Some(l) = self.alpha_layer.take() {
                gl.delete_framebuffer(Some(&l.fbo));
                gl.delete_texture(Some(&l.tex0));
                gl.delete_texture(Some(&l.tex1));
            }
            let mk = || -> Option<WebGlTexture> {
                let t = gl.create_texture()?;
                gl.bind_texture(GL::TEXTURE_2D, Some(&t));
                gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, GL::RGBA16F as i32, size.0, size.1, 0, GL::RGBA, GL::FLOAT, None).ok()?;
                params_2d(gl);
                Some(t)
            };
            let (tex0, tex1) = (mk()?, mk()?);
            let fbo = gl.create_framebuffer()?;
            self.alpha_layer = Some(AlphaLayer { w: size.0, h: size.1, fbo, tex0, tex1 });
        }
        let l = self.alpha_layer.as_ref()?;
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&l.fbo));
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0, GL::TEXTURE_2D, Some(&l.tex0), 0);
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT1, GL::TEXTURE_2D, Some(&l.tex1), 0);
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::DEPTH_ATTACHMENT, GL::TEXTURE_2D, Some(scene_depth), 0);
        let bufs = js_sys::Array::of2(&GL::COLOR_ATTACHMENT0.into(), &GL::COLOR_ATTACHMENT1.into());
        gl.draw_buffers(&bufs);
        gl.color_mask(true, true, true, true);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(GL::COLOR_BUFFER_BIT);
        Some(l.fbo.clone())
    }
}
