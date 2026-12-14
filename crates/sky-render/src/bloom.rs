//! Official bloom (BloomDownOld / BloomUpOld), chained the way Sky.exe's render
//! graph does it (sub_141433AE0, "BloomOld" passes; constants from
//! sub_141445490):
//!
//! - rtBloom (½ resolution) holds the linear scene; rtBloomChain_1..7 are
//!   ¼ … 1/256. Seven BloomDownOld passes fill the chain (max levels
//!   dword_142266F54 = 7).
//! - Up: for level 6 → 0, BloomUpOld samples level i+1 and blends into level i
//!   with its output alpha = u_mix (SRC_ALPHA / ONE_MINUS_SRC_ALPHA).
//!   u_mix(level 0) = 1, u_mix(level i) = 1 − 1/(1 + k + … + k^(7−i)) with
//!   k = 0.75 (dword_142266F74); u_scalar = 5.5 (unk_142266F58).
//! - CompositeHDR adds rtBloom × u_postParams1.xyz to the scene, with
//!   xyz = b × exposure × (2.2, 2.0, 1.8) (xmmword_141F2E6D0) and the scene
//!   scaled by w = (1 − b) × 0.25 × exposure; b = bloomIntensity × 0.5
//!   (dword_142266F5C) + bloomOverbright.
//!
//! Our CompositeHDR runs before the chain exists, so the scene already holds
//! decoded × w; the bloom is added afterwards with a constant blend factor
//! xyz / w, which is the same sum (all steps are linear).

use std::collections::HashMap;
use web_sys::{WebGl2RenderingContext as GL, WebGlVertexArrayObject};

use crate::clouds::Rt;
use crate::official::{Environment, GlProgram, ProgramUniforms};
use crate::target::SceneTarget;

pub const SHADERS: [&str; 2] = ["BloomDownOld", "BloomUpOld"];
const LEVELS: usize = 8; // rtBloom + rtBloomChain_1..7
const K: f32 = 0.75;
const SCALAR: f32 = 5.5;
const TINT: [f32; 3] = [2.2, 2.0, 1.8];
/// BloomUpOld weights its 4 taps 4+2+2+1 = 9 × 0.3 = 2.7; dividing by this in
/// the final add makes that pass a plain (filtered) upsample.
const UNITY: f32 = 2.7;

/// The bloom factor b of the current environment (see module docs).
pub fn bloom_factor(env: &Environment) -> f32 {
    let dbg = f32::from_bits(BLOOM_DEBUG.load(std::sync::atomic::Ordering::Relaxed));
    if dbg > 0.0 {
        return dbg.clamp(0.0, 0.95);
    }
    (env.bloom_intensity() * 0.5 + env.v("bloomOverbright", 1, &[0.0])[0]).clamp(0.0, 1.0)
}

/// Debug override of b (URL `?bloom=0.5`); 0 = off.
pub static BLOOM_DEBUG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub struct Bloom {
    down: ProgramUniforms,
    up: ProgramUniforms,
    vao: WebGlVertexArrayObject,
    chain: Vec<Rt>,
    size: (i32, i32),
}

impl Bloom {
    pub fn build(gl: &GL, programs: &HashMap<String, GlProgram>) -> Option<Self> {
        let down = programs.get(SHADERS[0])?;
        let up = programs.get(SHADERS[1])?;
        Some(Self {
            down: ProgramUniforms::new(gl, down).ok()?,
            up: ProgramUniforms::new(gl, up).ok()?,
            vao: gl.create_vertex_array()?,
            chain: Vec::new(),
            size: (0, 0),
        })
    }

    fn ensure(&mut self, gl: &GL, w: i32, h: i32) -> Result<(), String> {
        if self.size == (w, h) && self.chain.len() == LEVELS {
            return Ok(());
        }
        for rt in self.chain.drain(..) {
            rt.free(gl);
        }
        let (mut cw, mut ch) = (w, h);
        for _ in 0..LEVELS {
            cw = ((cw + 1) / 2).max(1);
            ch = ((ch + 1) / 2).max(1);
            self.chain.push(Rt::color(gl, cw, ch, GL::RGBA16F, GL::RGBA, true)?);
        }
        self.size = (w, h);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(gl: &GL, program: &GlProgram, uniforms: &mut ProgramUniforms, vao: &WebGlVertexArrayObject,
        input: &web_sys::WebGlTexture, hi: [f32; 2], lo: [f32; 2], mix: f32, scalar: f32) {
        crate::gl::use_program(&gl, Some(&program.program));
        uniforms.bind(gl, |_, data| {
            data.set("u_texSizeHi", &hi);
            data.set("u_texSizeLo", &lo);
            data.set("u_mix", &[mix]);
            data.set("u_scalar", &[scalar]);
        });
        for (_, unit) in &program.samplers {
            gl.active_texture(GL::TEXTURE0 + *unit);
            gl.bind_texture(GL::TEXTURE_2D, Some(input));
        }
        gl.bind_vertex_array(Some(vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
    }

    /// Run the chain on the composited HDR scene and add it back in.
    pub fn draw(&mut self, gl: &GL, programs: &HashMap<String, GlProgram>, scene: &SceneTarget, env: &Environment) -> Result<(), String> {
        let b = bloom_factor(env);
        if !scene.hdr || b <= 1e-5 {
            return Ok(());
        }
        let exposure = env.exposure();
        let w = ((1.0 - b) * 0.25 * exposure).max(1e-6);
        self.ensure(gl, scene.width, scene.height)?;
        let (down_p, up_p) = (&programs[SHADERS[0]], &programs[SHADERS[1]]);
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::CULL_FACE);
        gl.depth_mask(false);
        gl.disable(GL::BLEND);
        let size = |rt: &Rt| [rt.w as f32, rt.h as f32];
        // rtBloom: the linear scene at half resolution.
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, Some(&scene.fbo));
        gl.bind_framebuffer(GL::DRAW_FRAMEBUFFER, Some(&self.chain[0].fbo));
        gl.blit_framebuffer(0, 0, scene.width, scene.height, 0, 0, self.chain[0].w, self.chain[0].h, GL::COLOR_BUFFER_BIT, GL::LINEAR);
        gl.bind_framebuffer(GL::READ_FRAMEBUFFER, None);
        // Down: chain[i] = BloomDownOld(chain[i-1]).
        for i in 1..LEVELS {
            let (hi, lo) = (&self.chain[i - 1], &self.chain[i]);
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&lo.fbo));
            gl.viewport(0, 0, lo.w, lo.h);
            Self::pass(gl, down_p, &mut self.down, &self.vao, &hi.tex, size(hi), size(lo), 1.0, SCALAR);
        }
        // Up: level i ← mix(level i, BloomUpOld(level i+1), u_mix).
        gl.enable(GL::BLEND);
        gl.blend_func_separate(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA, GL::ZERO, GL::ONE);
        for i in (0..LEVELS - 1).rev() {
            let n = (LEVELS - 1 - i) as i32; // terms after the 1: k … k^n
            let mix = if i == 0 { 1.0 } else { 1.0 - 1.0 / (0..=n).map(|j| K.powi(j)).sum::<f32>() };
            let (hi, lo) = (&self.chain[i], &self.chain[i + 1]);
            gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&hi.fbo));
            gl.viewport(0, 0, hi.w, hi.h);
            Self::pass(gl, up_p, &mut self.up, &self.vao, &lo.tex, size(hi), size(lo), mix, SCALAR);
        }
        // Add rtBloom × (xyz / w) to the scene (scene = decoded × w).
        let k = b * exposure / w;
        scene.bind(gl);
        gl.blend_color(TINT[0] * k, TINT[1] * k, TINT[2] * k, 1.0);
        gl.blend_func_separate(GL::CONSTANT_COLOR, GL::ONE, GL::ZERO, GL::ONE);
        let full = [scene.width as f32, scene.height as f32];
        Self::pass(gl, up_p, &mut self.up, &self.vao, &self.chain[0].tex, full, size(&self.chain[0]), 1.0, UNITY);
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.bind_vertex_array(None);
        Ok(())
    }

    pub fn free(self, gl: &GL) {
        self.down.free(gl);
        self.up.free(gl);
        for rt in self.chain {
            rt.free(gl);
        }
        gl.delete_vertex_array(Some(&self.vao));
    }
}
