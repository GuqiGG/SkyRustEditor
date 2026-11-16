//! The official `Tonemap_rec709_sRGB` pass.
//!
//! Before this pass existed the viewport only clamped and sRGB-encoded the HDR
//! buffer, which is why an over-bright sky read as flat white: the game's
//! shoulder curve, its black lift and its sRGB output transfer were missing.
//! Everything here is the machine-translated official `.spv`; the numbers the
//! engine supplies come from `data/semantics.json` → `tonemap`, each tagged
//! with how it was obtained.
//!
//! The official vertex shader builds a full-screen triangle from
//! `gl_VertexID` alone, so no vertex buffer is needed — only an empty VAO.
//! Its fragment shader already writes sRGB-encoded values.
//!
//! Three details are easy to get wrong, and all three were:
//!
//! * The vertex stage reads `u_viewportSize` from `PerPassUniforms`, so that
//!   block must be bound to a real buffer. WebGL2 rejects a draw whose program
//!   has an active uniform block with no buffer bound, which is why the pass
//!   first came out as `INVALID_OPERATION` and a black frame.
//! * `u_lensDistortion.x` scales the view-space offset fed to the lens LUT;
//!   zero collapses every row onto one scanline, so it stays at 1.
//! * `u_lensLUT` is an *identity* lookup table: the shader multiplies the
//!   offset by the sampled texel, so a black LUT pulls every pixel onto the
//!   centre of the HDR image. A white 1×1 texture makes the lookup an exact
//!   identity.

use serde_json::Value;
use web_sys::{
    WebGl2RenderingContext as GL, WebGlBuffer, WebGlTexture, WebGlVertexArrayObject,
};

use crate::camera::Camera;
use crate::official::{fill_frame, Environment, GlProgram, UboData, SLOT_STRIDE};

pub const TONEMAP_SHADER: &str = "Tonemap_rec709_sRGB";

pub struct OfficialTonemap {
    vao: WebGlVertexArrayObject,
    fs_obj: WebGlBuffer,
    frame_buf: WebGlBuffer,
    pass_buf: WebGlBuffer,
    obj_data: UboData,
    frame_data: Option<UboData>,
    pass_data: Option<UboData>,
}

impl OfficialTonemap {
    pub fn required_shaders() -> Vec<String> {
        vec![TONEMAP_SHADER.to_string()]
    }

    pub fn build(gl: &GL, sem: &Value, prog: &GlProgram) -> Result<OfficialTonemap, String> {
        let vao = gl
            .create_vertex_array()
            .ok_or("create_vertex_array failed for the tonemap pass")?;
        let (_, obj_block, size) = prog
            .block_named(1, "PerObjectUniforms")
            .ok_or("Tonemap_rec709_sRGB has no fragment PerObjectUniforms block")?;
        let obj_data = UboData::new(obj_block, *size);
        let fs_obj = gl.create_buffer().ok_or("create_buffer failed")?;
        let frame_buf = gl.create_buffer().ok_or("create_buffer failed")?;
        let pass_buf = gl.create_buffer().ok_or("create_buffer failed")?;
        for buf in [&fs_obj, &frame_buf, &pass_buf] {
            gl.bind_buffer(GL::UNIFORM_BUFFER, Some(buf));
            gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &[0u8; 16], GL::DYNAMIC_DRAW);
        }
        gl.bind_buffer(GL::UNIFORM_BUFFER, None);

        let mut t = OfficialTonemap {
            vao,
            fs_obj,
            frame_buf,
            pass_buf,
            obj_data,
            frame_data: None,
            pass_data: None,
        };
        t.write_params(gl, sem);
        Ok(t)
    }

    /// Re-read the per-object parameters from `semantics.json` (exposure, the
    /// shoulder curve, tint). Called once at build time.
    fn write_params(&mut self, gl: &GL, sem: &Value) {
        let spec = &sem["tonemap"];
        let at = |key: &str, i: usize, default: f32| {
            spec[key]["value"]
                .as_array()
                .and_then(|a| a.get(i))
                .and_then(|v| v.as_f64())
                .map(|v| v as f32)
                .unwrap_or(default)
        };
        let one = |key: &str, default: f32| at(key, 0, default);

        let u = &mut self.obj_data;
        u.set(
            "u_tint",
            &[
                one("u_tint_r", 1.0),
                one("u_tint_g", 1.0),
                one("u_tint_b", 1.0),
            ],
        );
        u.set("u_desaturate", &[one("u_desaturate", 0.0)]);
        u.set("u_paperwhite", &[one("u_paperwhite", 1.0)]);
        u.set(
            "u_tonemapParams",
            &[
                one("u_tonemapParams_x", 1.0),
                one("u_tonemapParams_y", 0.0),
                one("u_tonemapParams_z", 0.0),
                one("u_tonemapParams_w", 1.0),
            ],
        );
        u.set("u_useHud", &[0.0]);
        u.set("u_chromaticAberration", &[0.0]);
        u.set("u_colorblindSimMode", &[0.0]);
        // The watermark path is gated on z != 0, so keep it disabled.
        u.set("u_qrWatermarkParams", &[0.0, 0.0, 0.0, 0.0]);

        gl.bind_buffer(GL::UNIFORM_BUFFER, Some(&self.fs_obj));
        gl.buffer_data_with_u8_array(GL::UNIFORM_BUFFER, &u.bytes, GL::DYNAMIC_DRAW);
        gl.bind_buffer(GL::UNIFORM_BUFFER, None);
    }

    /// Draw the official tonemap into whatever framebuffer is bound.
    ///
    /// `hdr` is the scene colour attachment; `identity_lut` a 1×1 white texture
    /// standing in for the engine's lens LUT; `black` fills the HUD, LDR and
    /// watermark slots, which stay unused because every parameter that would
    /// consult them is zero.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gl: &GL,
        prog: &GlProgram,
        cam: &Camera,
        env: &Environment,
        time: f32,
        size: (i32, i32),
        hdr: &WebGlTexture,
        identity_lut: &WebGlTexture,
        black: &WebGlTexture,
    ) -> (u32, u64) {
        if self.frame_data.is_none() {
            if let Some((_, b, n)) = prog
                .block_named(1, "PerFrameUniforms")
                .or_else(|| prog.block_named(0, "PerFrameUniforms"))
            {
                let mut d = UboData::new(b, *n);
                // `.x` scales the offset before the lens LUT (1 = unchanged),
                // `.z` is the edge-mask threshold (2 = the whole frame passes).
                d.set("u_lensDistortion", &[1.0, 0.0, 2.0, 0.0]);
                d.set("u_postParams2", &[0.0, 0.0, 1.0, 0.0]);
                d.set("u_displayShoulderCutoff", &[0.0]);
                self.frame_data = Some(d);
            }
        }
        let frame = match self.frame_data.as_mut() {
            Some(f) => f,
            None => return (0, 0),
        };
        fill_frame(frame, cam, env, time, size.0 as f32, size.1 as f32);
        frame.upload(gl, &self.frame_buf);

        if self.pass_data.is_none() {
            self.pass_data = prog
                .block_named(0, "PerPassUniforms")
                .or_else(|| prog.block_named(1, "PerPassUniforms"))
                .map(|(_, b, n)| UboData::new(b, *n));
        }
        if let Some(p) = self.pass_data.as_mut() {
            p.set(
                "u_viewportSize",
                &[
                    size.0 as f32,
                    size.1 as f32,
                    1.0 / size.0.max(1) as f32,
                    1.0 / size.1.max(1) as f32,
                ],
            );
            p.upload(gl, &self.pass_buf);
        }

        gl.use_program(Some(&prog.program));
        for (stage, b, _) in &prog.blocks {
            let slot = stage * SLOT_STRIDE + b.binding;
            match b.ref_name.as_str() {
                "PerFrameUniforms" => {
                    gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf))
                }
                "PerPassUniforms" => {
                    gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.pass_buf))
                }
                "PerObjectUniforms" => {
                    gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.fs_obj))
                }
                _ => {}
            }
        }
        // Units come from the program's own sampler list: `GlProgram::build`
        // assigns `uniform1i` by declaration order, so a hand-written order
        // would point `u_hdr` at the wrong unit.
        for (name, unit) in &prog.samplers {
            let tex = match name.as_str() {
                "u_hdr" => hdr,
                "u_lensLUT" => identity_lut,
                _ => black,
            };
            gl.active_texture(GL::TEXTURE0 + *unit);
            gl.bind_texture(GL::TEXTURE_2D, Some(tex));
        }
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(&self.vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.depth_mask(true);
        gl.enable(GL::DEPTH_TEST);
        (1, 1)
    }

    pub fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.fs_obj));
        gl.delete_buffer(Some(&self.frame_buf));
        gl.delete_buffer(Some(&self.pass_buf));
    }
}
