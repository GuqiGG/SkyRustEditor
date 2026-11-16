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
//! The engine runs (4) at half resolution and upsamples; here it runs at full
//! resolution, which is the same shader math on more pixels. The scene depth
//! is copied first because the pass samples it while the scene's own depth
//! buffer is the attachment being tested.
//!
//! Inputs: the six 3D textures from the level's baked cloud grid
//! (`sky_formats::clouds`) plus the runtime `CloudNoise3D` volume.

use std::collections::HashMap;

use js_sys::Uint16Array;
use sky_formats::clouds::CloudTextures;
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

pub fn required_shaders() -> Vec<String> {
    [DEPTH, SUPER_COARSE, COARSE, FULL].iter().map(|s| s.to_string()).collect()
}

struct Rt {
    tex: WebGlTexture,
    fbo: WebGlFramebuffer,
    w: i32,
    h: i32,
}

impl Rt {
    fn color(gl: &GL, w: i32, h: i32, ifmt: u32, fmt: u32, linear: bool) -> Result<Rt, String> {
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
    fn depth(gl: &GL, w: i32, h: i32) -> Result<Rt, String> {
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
    fn free(&self, gl: &GL) {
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

    /// Run the four passes. `scene_fbo` is the HDR scene framebuffer (colour +
    /// reversed-Z depth); it is bound again on return. `cam` must be the camera
    /// the scene was drawn with (its `near` is the depth scale).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, gl: &GL, programs: &HashMap<String, GlProgram>, cam: &Camera, env: &Environment, time: f32, scene_fbo: &WebGlFramebuffer, size: (i32, i32), black: &WebGlTexture) -> Result<(u32, u64), String> {
        let progs: Vec<&GlProgram> = [DEPTH, SUPER_COARSE, COARSE, FULL].iter().filter_map(|n| programs.get(*n)).collect();
        if progs.len() != 4 {
            return Ok((0, 0));
        }
        if self.size != size || self.targets.is_none() {
            if let Some(t) = self.targets.take() {
                t.free(gl);
            }
            self.targets = Some(Targets::new(gl, size.0, size.1)?);
            self.size = size;
        }
        // Taken out for the duration so `upload` can borrow `self` mutably.
        let targets = self.targets.take().unwrap();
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

        let passes: [(&GlProgram, Option<&Rt>, Option<&WebGlTexture>); 4] =
            [(progs[0], Some(&t.quarter_depth), None), (progs[1], Some(&t.eighth), None), (progs[2], Some(&t.quarter), Some(&t.eighth.tex)), (progs[3], None, Some(&t.quarter.tex))];
        for (prog, target, input) in passes {
            let (w, h) = match target {
                Some(rt) => {
                    gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&rt.fbo));
                    (rt.w, rt.h)
                }
                None => {
                    // 4. Into the scene, depth-tested against the opaque world.
                    gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
                    gl.enable(GL::DEPTH_TEST);
                    gl.depth_func(GL::GREATER);
                    gl.depth_mask(true);
                    size
                }
            };
            gl.viewport(0, 0, w, h);
            self.upload(gl, prog, cam, env, time, size, (w, h));
            gl.use_program(Some(&prog.program));
            for (stage, b, _) in &prog.blocks {
                let slot = stage * SLOT_STRIDE + b.binding;
                match b.ref_name.as_str() {
                    "PerFrameUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf)),
                    "PerPassUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.pass_buf)),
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
                if let Some(tex) = three_d {
                    gl.bind_texture(GL::TEXTURE_3D, Some(tex));
                    continue;
                }
                let tex = match name.as_str() {
                    "u_opaqueDepth" => &t.depth_copy.tex,
                    "u_opaqueQuarterDepth" => &t.quarter_depth.tex,
                    "u_cloudInput" => input.unwrap_or(black),
                    _ => black,
                };
                gl.bind_texture(GL::TEXTURE_2D, Some(tex));
            }
            gl.bind_vertex_array(Some(&self.vao));
            gl.draw_arrays(GL::TRIANGLES, 0, 3);
        }
        gl.bind_vertex_array(None);
        self.targets = Some(targets);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(scene_fbo));
        gl.viewport(0, 0, size.0, size.1);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        Ok((4, 4))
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
        frame.upload(gl, &self.frame_buf);
        if let Some((_, b, n)) = prog.block_named(0, "PerPassUniforms").or_else(|| prog.block_named(1, "PerPassUniforms")) {
            let pass = self.passes.entry(prog.name.clone()).or_insert_with(|| UboData::new(b, *n));
            pass.set("u_viewportSize", &[vp.0 as f32, vp.1 as f32, 1.0 / vp.0.max(1) as f32, 1.0 / vp.1.max(1) as f32]);
            pass.upload(gl, &self.pass_buf);
        }
    }

    pub fn free(mut self, gl: &GL) {
        for t in [&self.sparse, &self.sparse_dist, &self.dist, &self.amb0, &self.amb1, &self.amb2, &self.noise] {
            gl.delete_texture(Some(t));
        }
        if let Some(t) = self.targets.take() {
            t.free(gl);
        }
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.frame_buf));
        gl.delete_buffer(Some(&self.pass_buf));
    }
}
