//! Official BloomDownOld/BloomUpOld on the editor's linear HDR scene.

use std::collections::HashMap;
use web_sys::{WebGl2RenderingContext as GL, WebGlVertexArrayObject};

use crate::clouds::Rt;
use crate::official::{Environment, GlProgram, ProgramUniforms};
use crate::target::SceneTarget;

pub const SHADERS: [&str; 2] = ["BloomDownOld", "BloomUpOld"];

pub struct Bloom {
    uniforms: [ProgramUniforms; 2],
    vao: WebGlVertexArrayObject,
    half: Option<Rt>,
    size: (i32, i32),
}

impl Bloom {
    pub fn build(gl: &GL, programs: &HashMap<String, GlProgram>) -> Option<Self> {
        let down = programs.get(SHADERS[0])?;
        let up = programs.get(SHADERS[1])?;
        Some(Self {
            uniforms: [ProgramUniforms::new(gl, down).ok()?, ProgramUniforms::new(gl, up).ok()?],
            vao: gl.create_vertex_array()?,
            half: None,
            size: (0, 0),
        })
    }

    pub fn draw(&mut self, gl: &GL, programs: &HashMap<String, GlProgram>, scene: &SceneTarget, env: &Environment) -> Result<(), String> {
        let intensity = env.bloom_intensity();
        if !scene.hdr || intensity <= 1e-5 {
            return Ok(());
        }
        let size = ((scene.width + 1) / 2, (scene.height + 1) / 2);
        if self.size != size {
            let half = Rt::color(gl, size.0, size.1, GL::RGBA16F, GL::RGBA, true)?;
            if let Some(old) = self.half.replace(half) {
                old.free(gl);
            }
            self.size = size;
        }
        let half = self.half.as_ref().unwrap();
        let hi = [scene.width as f32, scene.height as f32];
        let lo = [size.0 as f32, size.1 as f32];
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::CULL_FACE);
        gl.disable(GL::BLEND);
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(&self.vao));
        for (index, name) in SHADERS.iter().enumerate() {
            let program = &programs[*name];
            if index == 0 {
                gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&half.fbo));
                gl.viewport(0, 0, size.0, size.1);
            } else {
                scene.bind(gl);
                // The scene is already linear HDR. Add the official upsample's
                // contribution before our existing tone mapping pass.
                gl.enable(GL::BLEND);
                gl.blend_func_separate(GL::ONE, GL::ONE, GL::ZERO, GL::ONE);
            }
            gl.use_program(Some(&program.program));
            self.uniforms[index].bind(gl, |_, data| {
                data.set("u_texSizeHi", &hi);
                data.set("u_texSizeLo", &lo);
                data.set("u_mix", &[1.0]);
                data.set("u_scalar", &[intensity.recip()]);
            });
            for (_, unit) in &program.samplers {
                gl.active_texture(GL::TEXTURE0 + *unit);
                gl.bind_texture(GL::TEXTURE_2D, Some(if index == 0 { &scene.color } else { &half.tex }));
            }
            gl.draw_arrays(GL::TRIANGLES, 0, 3);
        }
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.bind_vertex_array(None);
        Ok(())
    }

    pub fn free(self, gl: &GL) {
        for uniforms in self.uniforms {
            uniforms.free(gl);
        }
        if let Some(half) = self.half {
            half.free(gl);
        }
        gl.delete_vertex_array(Some(&self.vao));
    }
}
