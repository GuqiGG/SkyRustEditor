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

use js_sys::Uint16Array;
use sky_formats::clouds::CloudTextures;

use crate::payload::OceanParams;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlFramebuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, Environment, GlProgram, UboData, SLOT_STRIDE};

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

pub struct OfficialClouds {
    sparse: WebGlTexture,
    sparse_dist: WebGlTexture,
    dist: WebGlTexture,
    amb0: WebGlTexture,
    amb1: WebGlTexture,
    amb2: WebGlTexture,
    noise: WebGlTexture,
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
    ocean: Option<OceanGrid>,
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
    /// 64×64 RGBA16F downsample of the final HDR, mipmapped to 1×1 for readback.
    lum_tex: Option<(WebGlTexture, WebGlFramebuffer, WebGlFramebuffer)>,
    /// Async luminance readback: pixel-pack buffer + the fence of the pending
    /// read and the averageLum it was taken with (no CPU stall on the GPU).
    lum_pbo: Option<web_sys::WebGlBuffer>,
    lum_pending: Option<(web_sys::WebGlSync, f32)>,
    targets: Option<Targets>,
    size: (i32, i32),
    voxel_scales: [f32; 4],
    bin_min: [f32; 3],
    bin_range: [f32; 3],
    packed_inv: f32,
    mat: [f32; 4],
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

impl OfficialClouds {
    /// Upload the level's cloud volumes. `mat_rgb` is terrain material 80's
    /// colour; `noise` the 64³ `CloudNoise3D` built from `CloudFluffy.vol`.
    pub fn build(gl: &GL, t: &CloudTextures, mat_rgb: [f32; 3], noise_size: u32, noise: &[u8]) -> Result<OfficialClouds, String> {
        let max3d = gl.get_parameter(GL::MAX_3D_TEXTURE_SIZE).ok().and_then(|v| v.as_f64()).unwrap_or(256.0) as u32;
        for s in [t.dist_size, t.amb_size, t.dims] {
            if s.iter().any(|&n| n > max3d) {
                return Err(format!("cloud volume {s:?} exceeds MAX_3D_TEXTURE_SIZE {max3d}"));
            }
        }
        let sparse = tex3d(gl, GL::RG8, GL::RG, t.dims, &t.sparse, false, false)?;
        let sparse_dist = {
            let tex = gl.create_texture().ok_or("3D texture")?;
            gl.bind_texture(GL::TEXTURE_3D, Some(&tex));
            gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
            let view = Uint16Array::from(t.sparse_dist.as_slice());
            gl.tex_image_3d_with_opt_array_buffer_view(GL::TEXTURE_3D, 0, GL::R16F as i32, t.dims[0] as i32, t.dims[1] as i32, t.dims[2] as i32, 0, GL::RED, GL::HALF_FLOAT, Some(&view))
                .map_err(|e| format!("CloudSparseDist: {e:?}"))?;
            params_3d(gl, true, false);
            tex
        };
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
        let noise = tex3d(gl, GL::R8, GL::RED, [noise_size; 3], noise, true, true)?;
        let frame_buf = gl.create_buffer().ok_or("buffer")?;
        let pass_buf = gl.create_buffer().ok_or("buffer")?;
        let obj_buf = gl.create_buffer().ok_or("buffer")?;
        Ok(OfficialClouds {
            sparse,
            sparse_dist,
            dist,
            amb0,
            amb1,
            amb2,
            noise,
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
            ocean: None,
            ocean_logged: false,
            ocean_level: None,
            probe: None,
            avg_lum: 1.0,
            auto_exposure: true,
            probe_log: false,
            lum_tex: None,
            lum_pbo: None,
            lum_pending: None,
            targets: None,
            size: (0, 0),
            voxel_scales: t.voxel_scales(),
            bin_min: t.bin_min_world(),
            bin_range: t.bin_range_world(),
            packed_inv: t.packed_bin_dim_inv(),
            mat: [mat_rgb[0], mat_rgb[1], mat_rgb[2], t.density_scale],
            bins: (t.atlas * t.atlas) as usize,
        })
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
    ) -> Result<(u32, u64), String> {
        // Sea level (earth sphere surface) when the engine ocean is on.
        self.ocean_level = ocean.map(|_| 0.0);
        let get = |n: &str| programs.get(n);
        let (Some(p_depth), Some(p_sc), Some(p_c), Some(p_full)) = (get(DEPTH), get(SUPER_COARSE), get(COARSE), get(FULL)) else {
            return Ok((0, 0));
        };
        // Levels with the simple fog switch use the Cheap variants of the composite.
        let (fog_half_name, fog_name) = if env.cheap_fog() && get(FOG_CHEAP_HALF).is_some() && get(FOG_CHEAP).is_some() {
            (FOG_CHEAP_HALF, FOG_CHEAP)
        } else {
            (FOG_HALF, FOG)
        };
        let chain = match (get(fog_half_name), get(BLUR), get(fog_name), get(FXAA), get(COMPOSITE_HDR)) {
            (Some(a), Some(b), Some(c), Some(d), Some(e)) => Some((a, b, c, d, e)),
            _ => None,
        };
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
        if let (Some(_), Some(c)) = (ocean_prog, comp.as_ref()) {
            gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
            gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&c.opaque_fbo));
            gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, size.0, size.1, GL::COLOR_BUFFER_BIT, GL::NEAREST);
            gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, None);
        }

        let tx = |tex: &WebGlTexture| Some(tex.clone());
        // 1-3.
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&t.quarter_depth.fbo));
        self.run(gl, p_depth, cam, env, time, size, (t.quarter_depth.w, t.quarter_depth.h), &|n| if n == "u_opaqueDepth" { tx(&t.depth_copy.tex) } else { None }, black);
        let cloud_tex = |n: &str, input: &WebGlTexture| -> Option<WebGlTexture> {
            match n {
                "u_opaqueDepth" => tx(&t.depth_copy.tex),
                "u_opaqueQuarterDepth" => tx(&t.quarter_depth.tex),
                "u_cloudInput" => tx(input),
                _ => None,
            }
        };
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&t.eighth.fbo));
        self.run(gl, p_sc, cam, env, time, size, (t.eighth.w, t.eighth.h), &|n| cloud_tex(n, black), black);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&t.quarter.fbo));
        self.run(gl, p_c, cam, env, time, size, (t.quarter.w, t.quarter.h), &|n| cloud_tex(n, &t.eighth.tex), black);

        let mut calls = 3;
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
                self.run(gl, p_full, cam, env, time, size, half, &|n| cloud_tex(n, &t.quarter.tex), black);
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
                let prev = 1 - cur;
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
                        "u_cloudCache" => tx(&c.cache[prev]),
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
                let (alpha0, alpha1) = match &self.alpha_layer { Some(l) => (Some(l.tex0.clone()), Some(l.tex1.clone())), None => (None, None) };
                self.run(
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
                );
                // 8. Antialias.
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&c.resolve_fbo));
                self.run(gl, p_fxaa, cam, env, time, size, size, &|n| if n == "u_texColor" { tx(&c.ldr) } else { None }, black);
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
                        "u_texFull" => tx(&c.resolve),
                        "u_bloomTex" | "u_texMotionBlur" => tx(&zero),
                        _ => None,
                    },
                    black,
                );
                self.frame_index = self.frame_index.wrapping_add(1);
                calls += 6;
                if self.auto_exposure {
                    self.measure_luminance(gl, scene_fbo, size, env);
                }
            }
            _ => {
                // Fallback: (4) straight into the scene, depth-tested.
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
                gl.enable(GL::DEPTH_TEST);
                gl.depth_func(GL::GREATER);
                gl.depth_mask(true);
                self.run(gl, p_full, cam, env, time, size, size, &|n| cloud_tex(n, &t.quarter.tex), black);
                calls += 1;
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

    /// One official full-screen pass into the bound framebuffer. `tex` maps a
    /// 2D sampler name to its texture; the cloud volumes are bound by name.
    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, full: (i32, i32), vp: (i32, i32), tex: &dyn Fn(&str) -> Option<WebGlTexture>, black: &WebGlTexture) {
        gl.viewport(0, 0, vp.0, vp.1);
        self.upload(gl, prog, cam, env, time, full, vp);
        gl.use_program(Some(&prog.program));
        for (stage, b, _) in &prog.blocks {
            let slot = stage * SLOT_STRIDE + b.binding;
            match b.ref_name.as_str() {
                "PerFrameUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf)),
                "PerPassUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.pass_buf)),
                "PerObjectUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.obj_buf)),
                _ => {}
            }
        }
        for (name, unit) in &prog.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            let three_d = match name.as_str() {
                "u_cloudNoise3D" => Some(&self.noise),
                "u_cloudSparse" => Some(&self.sparse),
                "u_cloudSparseDist" => Some(&self.sparse_dist),
                "u_cloudDist" => Some(&self.dist),
                "u_cloudAmb0" => Some(&self.amb0),
                "u_cloudAmb1" => Some(&self.amb1),
                "u_cloudAmb2" => Some(&self.amb2),
                _ => None,
            };
            if let Some(t3) = three_d {
                gl.bind_texture(GL::TEXTURE_3D, Some(t3));
                continue;
            }
            let t2 = tex(name).unwrap_or_else(|| black.clone());
            gl.bind_texture(GL::TEXTURE_2D, Some(&t2));
        }
        gl.bind_vertex_array(Some(&self.vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
    }

    #[allow(clippy::too_many_arguments)]
    fn upload(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, full: (i32, i32), vp: (i32, i32)) {
        let frame = self.frames.entry(prog.name.clone()).or_insert_with(|| {
            let (_, b, n) = prog.block_named(1, "PerFrameUniforms").or_else(|| prog.block_named(0, "PerFrameUniforms")).expect("cloud programs have PerFrameUniforms");
            UboData::new(b, *n)
        });
        fill_frame(frame, cam, env, time, full.0 as f32, full.1 as f32);
        frame.set("u_cloudVoxelScales", &self.voxel_scales);
        frame.set("u_cloudBinMinWorld", &self.bin_min);
        frame.set("u_cloudBinRangeWorld", &self.bin_range);
        frame.set("u_cloudPackedBinDimInv", &[self.packed_inv]);
        frame.set("u_cloudMat", &self.mat);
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
        frame.set("u_postParams1", &[0.0, 0.0, 0.0, (1.0 - b) * 0.25 * env.exposure()]);
        // No ocean in the editor yet: keep the water plane far below everything.
        // w = sea level: FogUpsample tints everything below it by water depth
        // (shallow water shows the ground). No ocean → far below everything.
        frame.set("u_oceanOffsetHeight", &[0.0, 0.0, 0.0, self.ocean_level.unwrap_or(-1.0e6)]);
        frame.upload(gl, &self.frame_buf);
        if let Some((_, b, n)) = prog.block_named(1, "PerObjectUniforms").or_else(|| prog.block_named(0, "PerObjectUniforms")) {
            let obj = self.objects.entry(prog.name.clone()).or_insert_with(|| UboData::new(b, *n));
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
        const N: i32 = 64;
        if self.lum_tex.is_none() {
            let Ok(tex) = tex2d(gl, N, N, GL::RGBA16F, GL::RGBA, true) else { return };
            gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
            gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR_MIPMAP_LINEAR as i32);
            gl.generate_mipmap(GL::TEXTURE_2D);
            let Ok(top) = fbo_with(gl, &[&tex], None) else { return };
            let Some(last) = gl.create_framebuffer() else { return };
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&last));
            gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0, GL::TEXTURE_2D, Some(&tex), 6); // 64 → 1
            gl.bind_framebuffer(GL::FRAMEBUFFER, None);
            self.lum_tex = Some((tex, top, last));
        }
        let (tex, top, last) = self.lum_tex.as_ref().unwrap();
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(scene_fbo));
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(top));
        gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, N, N, GL::COLOR_BUFFER_BIT, GL::LINEAR);
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, None);
        // Log-average (geometric mean) luminance of a 64×64 downsample, so a
        // few very bright clouds do not darken the whole frame.
        let _ = (tex, last);
        // Async readback: collect the previous request if the GPU has finished
        // it (never wait), then queue the next one into the pixel-pack buffer.
        const BYTES: i32 = N * N * 4 * 4;
        if self.lum_pbo.is_none() {
            let Some(b) = gl.create_buffer() else { return };
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&b));
            gl.buffer_data_with_i32(GL::PIXEL_PACK_BUFFER, BYTES, GL::STREAM_READ);
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
            self.lum_pbo = Some(b);
        }
        let pbo = self.lum_pbo.clone().unwrap();
        let mut ready: Option<(Vec<f32>, f32)> = None;
        if let Some((fence, lum_at)) = &self.lum_pending {
            let status = gl.client_wait_sync_with_u32(fence, 0, 0);
            if status == GL::TIMEOUT_EXPIRED || status == GL::WAIT_FAILED {
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
                return;
            }
            let mut px = vec![0f32; (N * N * 4) as usize];
            let view = unsafe { js_sys::Float32Array::view_mut_raw(px.as_mut_ptr(), px.len()) };
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&pbo));
            gl.get_buffer_sub_data_with_i32_and_array_buffer_view(GL::PIXEL_PACK_BUFFER, 0, &view);
            gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
            gl.delete_sync(Some(fence));
            ready = Some((px, *lum_at));
            self.lum_pending = None;
        }
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(top));
        gl.bind_buffer(GL::PIXEL_PACK_BUFFER, Some(&pbo));
        let queued = gl.read_pixels_with_i32(0, 0, N, N, GL::RGBA, GL::FLOAT, 0).is_ok();
        gl.bind_buffer(GL::PIXEL_PACK_BUFFER, None);
        if queued {
            if let Some(f) = gl.fence_sync(GL::SYNC_GPU_COMMANDS_COMPLETE, 0) {
                self.lum_pending = Some((f, self.avg_lum));
            }
        }
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
        let Some((px, lum_at)) = ready else { return };
        // The pixels were exposed with the averageLum of their frame.
        let current = self.avg_lum;
        self.avg_lum = lum_at;
        // Official LumFeedback.vert (LumFeedback-13f.win.vs.spv, read with
        // spirv-cross): lum = averageLum · dot(rgb, Rec.601), clamped to
        // [1/256, 200]; weight = max(1 − |uv − ½|², 0) · lum^¼; the weighted mean
        // of log2(lum) is mixed with log2(averageLum) by the adaptation rate and
        // clamped to [−8, 7.643856]; averageLum = exp2 of that. The engine takes
        // 64 hashed samples of the exposed scene; here every texel of a 64×64
        // downsample (our final HDR = scene·w/averageLum, so exposed = final/w).
        let w = ((1.0 - crate::bloom::bloom_factor(env)) * 0.25 * env.exposure()).max(1e-4);
        let (mut sum_w, mut sum_l) = (0.0f64, 0.0f64);
        for y in 0..N {
            for x in 0..N {
                let i = ((y * N + x) * 4) as usize;
                let rgb = [px[i], px[i + 1], px[i + 2]];
                let l = self.avg_lum * (0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]) / w;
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
        // Adapt from the current value (the read-back frame's value was only
        // needed to undo its exposure).
        self.avg_lum = current;
        if sum_w <= 0.0 {
            return;
        }
        if self.probe_log {
            let at = |x: i32, y: i32| {
                let i = ((y * N + x) * 4) as usize;
                [px[i], px[i + 1], px[i + 2]]
            };
            web_sys::console::log_1(&format!(
                "probe: avgLum {:.5} w {:.3} | top {:?} mid {:?} bottom {:?} (final HDR, row 0 = bottom)",
                self.avg_lum, w, at(N / 2, N - 4), at(N / 2, N / 2), at(N / 2, 4)
            ).into());
        }
        // Adaptation rate (LumFeedback _m1): set by the engine per frame, value not
        // yet read; 0.08 per measurement here.
        let cur = (self.avg_lum as f64).log2();
        let next = (cur + ((sum_l / sum_w) - cur) * 0.08).clamp(-8.0, 7.643856048583984);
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
        const STEP: f32 = 64.0;
        let centre = ((cam.position.x / STEP).round() * STEP, (cam.position.z / STEP).round() * STEP);
        if self.ocean.as_ref().map(|o| o.centre != centre).unwrap_or(true) {
            if let Some(o) = self.ocean.take() {
                o.free(gl);
            }
            match OceanGrid::new(gl, prog, centre) {
                Some(o) => self.ocean = Some(o),
                None => return,
            }
        }
        // Frame + pass blocks via the shared path, then the two PerObject blocks.
        // `full` stays the full-resolution size (u_texSizeFull/u_texSizeHalf are
        // authored against it) while `vp` is the target being drawn into.
        self.upload(gl, prog, cam, env, time, size, vp);
        let o = self.ocean.as_mut().unwrap();
        if let Some((_, b, n)) = prog.block_named(0, "PerObjectUniforms") {
            let mut u = UboData::new(b, *n);
            u.set_mat4("u_model", &glam::Mat4::IDENTITY);
            u.set("u_sectorSimple", &[0.0, 0.0, 0.0, 0.0]);
            u.set("u_waveUpdateTime", &[time]);
            u.upload(gl, &o.vs_obj);
        }
        if let Some((_, b, n)) = prog.block_named(1, "PerObjectUniforms") {
            let mut u = UboData::new(b, *n);
            u.set("u_specScale", &[1.0]);
            u.set("u_brightenOcean", &[params.brighten]);
            u.set("u_useBlueTear", &[params.blue_tear]);
            u.set("u_stopBlend", &[0.0]);
            u.set("u_rippleAngle", &[params.ripple_angle]);
            u.set("u_rippleSpeedScale", &[params.ripple_speed]);
            u.set("u_sectorSimple", &[0.0, 0.0, 0.0, 0.0]);
            u.upload(gl, &o.fs_obj);
        }
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(target));
        gl.viewport(0, 0, vp.0, vp.1);
        gl.use_program(Some(&prog.program));
        for (stage, b, _) in &prog.blocks {
            let slot = stage * SLOT_STRIDE + b.binding;
            match (b.ref_name.as_str(), stage) {
                ("PerFrameUniforms", _) => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf)),
                ("PerPassUniforms", _) => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.pass_buf)),
                ("PerObjectUniforms", 0) => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&o.vs_obj)),
                ("PerObjectUniforms", _) => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&o.fs_obj)),
                _ => {}
            }
        }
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

    pub fn free(mut self, gl: &GL) {
        if let Some(o) = self.ocean.take() {
            o.free(gl);
        }
        if let Some((t, _)) = self.probe.take() {
            gl.delete_texture(Some(&t));
        }
        for t in [&self.sparse, &self.sparse_dist, &self.dist, &self.amb0, &self.amb1, &self.amb2, &self.noise] {
            gl.delete_texture(Some(t));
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
        if let Some((t, a, b)) = self.lum_tex.take() {
            gl.delete_texture(Some(&t));
            gl.delete_framebuffer(Some(&a));
            gl.delete_framebuffer(Some(&b));
        }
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

/// Camera-centred ocean grid on the earth sphere. Vertex spacing grows
/// quadratically away from the centre (dense near the camera, out to 30 km).
struct OceanGrid {
    centre: (f32, f32),
    vao: WebGlVertexArrayObject,
    vbo: WebGlBuffer,
    nbo: WebGlBuffer,
    ibo: WebGlBuffer,
    count: i32,
    vs_obj: WebGlBuffer,
    fs_obj: WebGlBuffer,
}

impl OceanGrid {
    fn new(gl: &GL, prog: &GlProgram, centre: (f32, f32)) -> Option<OceanGrid> {
        const N: usize = 160;
        const EXTENT: f32 = 30000.0;
        let r = crate::atmosphere::EARTH.w;
        let mut pos: Vec<f32> = Vec::with_capacity((N + 1) * (N + 1) * 4);
        let mut nrm: Vec<f32> = Vec::with_capacity((N + 1) * (N + 1) * 4);
        let axis = |i: usize| {
            let t = i as f32 / N as f32 * 2.0 - 1.0;
            t.signum() * t * t * EXTENT
        };
        for j in 0..=N {
            for i in 0..=N {
                let (x, z) = (centre.0 + axis(i), centre.1 + axis(j));
                let y = (r * r - (x * x + z * z)).max(0.0).sqrt() - r;
                pos.extend_from_slice(&[x, y, z, 1.0]);
                nrm.extend_from_slice(&[0.0, 1.0, 0.0, 0.0]);
            }
        }
        let mut idx: Vec<u32> = Vec::with_capacity(N * N * 6);
        for j in 0..N {
            for i in 0..N {
                let a = (j * (N + 1) + i) as u32;
                let b = a + 1;
                let c = a + (N + 1) as u32;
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
        Some(OceanGrid { centre, vao, vbo, nbo, ibo, count: idx.len() as i32, vs_obj: gl.create_buffer()?, fs_obj: gl.create_buffer()? })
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
