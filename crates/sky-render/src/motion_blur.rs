//! Real (accumulation) motion blur for camera moves.
//!
//! Not a post-process smear: the whole HDR scene is rendered several times
//! per displayed frame at camera poses and times spread across the shutter
//! interval, and the sub-frames are averaged here before bloom and the
//! official tonemap. Parallax, occlusion, clouds and animated objects all
//! blur exactly as a film camera would record them; the cost is one full
//! scene render per sub-frame.

use web_sys::{WebGl2RenderingContext as GL, WebGlProgram, WebGlTexture, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::clouds::Rt;
use crate::target::SceneTarget;

const VS: &str = r#"#version 300 es
void main() {
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}"#;

/// Same-size copy scaled by `u_weight`; texelFetch keeps orientation untouched.
const FS: &str = r#"#version 300 es
precision highp float;
uniform sampler2D u_src;
uniform float u_weight;
out vec4 o_color;
void main() { o_color = texelFetch(u_src, ivec2(gl_FragCoord.xy), 0) * u_weight; }"#;

pub struct Accum {
    program: WebGlProgram,
    u_src: Option<WebGlUniformLocation>,
    u_weight: Option<WebGlUniformLocation>,
    vao: WebGlVertexArrayObject,
    rt: Option<Rt>,
    size: (i32, i32),
}

impl Accum {
    pub fn new(gl: &GL) -> Result<Self, String> {
        let program = crate::gl::program(gl, VS, FS)?;
        Ok(Self {
            u_src: gl.get_uniform_location(&program, "u_src"),
            u_weight: gl.get_uniform_location(&program, "u_weight"),
            program,
            vao: crate::gl::vao(gl),
            rt: None,
            size: (0, 0),
        })
    }

    fn pass(&self, gl: &GL, src: &WebGlTexture, weight: f32) {
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::CULL_FACE);
        gl.depth_mask(false);
        gl.color_mask(true, true, true, true);
        crate::gl::use_program(&gl, Some(&self.program));
        gl.active_texture(GL::TEXTURE0);
        gl.bind_texture(GL::TEXTURE_2D, Some(src));
        gl.uniform1i(self.u_src.as_ref(), 0);
        gl.uniform1f(self.u_weight.as_ref(), weight);
        gl.bind_vertex_array(Some(&self.vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.enable(GL::DEPTH_TEST);
    }

    /// Add `weight` × the scene's current HDR colour; `first` clears the sum.
    pub fn add(&mut self, gl: &GL, scene: &SceneTarget, weight: f32, first: bool) -> Result<(), String> {
        let size = (scene.width, scene.height);
        if self.size != size || self.rt.is_none() {
            let rt = Rt::color(gl, size.0, size.1, GL::RGBA16F, GL::RGBA, false)?;
            if let Some(old) = self.rt.replace(rt) {
                old.free(gl);
            }
            self.size = size;
        }
        let rt = self.rt.as_ref().unwrap();
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&rt.fbo));
        gl.viewport(0, 0, size.0, size.1);
        if first {
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(GL::COLOR_BUFFER_BIT);
        }
        gl.enable(GL::BLEND);
        gl.blend_func(GL::ONE, GL::ONE);
        self.pass(gl, &scene.color, weight);
        Ok(())
    }

    /// Write the averaged image back into the scene colour target.
    pub fn resolve(&self, gl: &GL, scene: &SceneTarget) {
        if let Some(rt) = &self.rt {
            scene.bind(gl);
            gl.disable(GL::BLEND);
            self.pass(gl, &rt.tex, 1.0);
        }
    }

    pub fn free(self, gl: &GL) {
        if let Some(rt) = self.rt {
            rt.free(gl);
        }
        gl.delete_program(Some(&self.program));
        gl.delete_vertex_array(Some(&self.vao));
    }
}
