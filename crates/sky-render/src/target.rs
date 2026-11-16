//! Offscreen scene targets and the editor's final blit.
//!
//! The scene renders in Vulkan orientation (row 0 = top), exactly as the
//! official shaders expect, into an RGBA16F target. The official
//! `Tonemap_rec709_sRGB` pass then reads that HDR texture and writes an RGBA8
//! LDR texture whose values are already sRGB-encoded. The final step copies
//! the LDR texture onto the canvas with a vertical flip and no arithmetic —
//! encoding twice would be wrong.
//!
//! If the official tonemap program cannot be built, `present` falls back to
//! the old clamp + sRGB present so the viewport still shows something; the UI
//! labels that state.

use web_sys::{WebGl2RenderingContext as GL, WebGlFramebuffer, WebGlProgram, WebGlTexture, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::gl;

const PRESENT_VS: &str = r#"#version 300 es
precision highp float;
out vec2 v_uv;
void main() {
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  v_uv = vec2(p.x, 1.0 - p.y);  // flip: scene row 0 is the top of the image
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}"#;

/// Copy of an already-sRGB-encoded image. No tone mapping, no encoding.
const BLIT_FS: &str = r#"#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_scene;
out vec4 o_color;
void main() { o_color = vec4(texture(u_scene, v_uv).rgb, 1.0); }"#;

/// Fallback only: used when the official tonemap is unavailable.
const CLAMP_FS: &str = r#"#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_scene;
uniform float u_exposure;
out vec4 o_color;
void main() {
  vec3 c = clamp(texture(u_scene, v_uv).rgb * u_exposure, 0.0, 1.0);
  o_color = vec4(mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)), 1.0);
}"#;

pub struct SceneTarget {
    pub fbo: WebGlFramebuffer,
    pub color: WebGlTexture,
    /// DEPTH_COMPONENT32F texture holding the engine's reversed-Z depth;
    /// sampled by the official cloud passes as `u_opaqueDepth`.
    pub depth: WebGlTexture,
    /// Target the official tonemap writes into.
    pub ldr_fbo: WebGlFramebuffer,
    pub ldr: WebGlTexture,
    pub width: i32,
    pub height: i32,
    blit: WebGlProgram,
    clamp: WebGlProgram,
    u_scene_blit: Option<WebGlUniformLocation>,
    u_scene_clamp: Option<WebGlUniformLocation>,
    u_exposure: Option<WebGlUniformLocation>,
    vao: WebGlVertexArrayObject,
    pub hdr: bool,
}

impl SceneTarget {
    pub fn new(gl: &GL) -> Result<SceneTarget, String> {
        let hdr = gl.get_extension("EXT_color_buffer_float").ok().flatten().is_some();
        let blit = gl::program(gl, PRESENT_VS, BLIT_FS)?;
        let clamp = gl::program(gl, PRESENT_VS, CLAMP_FS)?;
        let t = SceneTarget {
            fbo: gl.create_framebuffer().ok_or("framebuffer")?,
            color: gl.create_texture().ok_or("texture")?,
            depth: gl.create_texture().ok_or("depth texture")?,
            ldr_fbo: gl.create_framebuffer().ok_or("framebuffer")?,
            ldr: gl.create_texture().ok_or("texture")?,
            width: 0,
            height: 0,
            u_scene_blit: gl.get_uniform_location(&blit, "u_scene"),
            u_scene_clamp: gl.get_uniform_location(&clamp, "u_scene"),
            u_exposure: gl.get_uniform_location(&clamp, "u_exposure"),
            blit,
            clamp,
            vao: gl::vao(gl),
            hdr,
        };
        Ok(t)
    }

    pub fn resize(&mut self, gl: &GL, w: i32, h: i32) {
        if w == self.width && h == self.height {
            return;
        }
        self.width = w;
        self.height = h;

        gl.bind_texture(GL::TEXTURE_2D, Some(&self.color));
        let (ifmt, ty) = if self.hdr { (GL::RGBA16F, GL::HALF_FLOAT) } else { (GL::RGBA8, GL::UNSIGNED_BYTE) };
        let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, ifmt as i32, w, h, 0, GL::RGBA, ty, None);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
        gl.bind_texture(GL::TEXTURE_2D, Some(&self.depth));
        let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, GL::DEPTH_COMPONENT32F as i32, w, h, 0, GL::DEPTH_COMPONENT, GL::FLOAT, None);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&self.fbo));
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0, GL::TEXTURE_2D, Some(&self.color), 0);
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::DEPTH_ATTACHMENT, GL::TEXTURE_2D, Some(&self.depth), 0);

        gl.bind_texture(GL::TEXTURE_2D, Some(&self.ldr));
        let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(GL::TEXTURE_2D, 0, GL::RGBA8 as i32, w, h, 0, GL::RGBA, GL::UNSIGNED_BYTE, None);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&self.ldr_fbo));
        gl.framebuffer_texture_2d(GL::FRAMEBUFFER, GL::COLOR_ATTACHMENT0, GL::TEXTURE_2D, Some(&self.ldr), 0);
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
    }

    pub fn bind(&self, gl: &GL) {
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&self.fbo));
        gl.viewport(0, 0, self.width, self.height);
    }

    /// Bind the LDR target so the official tonemap pass can write into it.
    pub fn bind_ldr(&self, gl: &GL) {
        gl.bind_framebuffer(GL::FRAMEBUFFER, Some(&self.ldr_fbo));
        gl.viewport(0, 0, self.width, self.height);
    }

    /// Copy the finished image onto the canvas.
    ///
    /// `tonemapped` selects the LDR texture, whose contents the official
    /// `Tonemap_rec709_sRGB` already encoded; otherwise the HDR texture is
    /// clamped and encoded here as a fallback.
    pub fn present(&self, gl: &GL, exposure: f32, tonemapped: bool) {
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
        gl.viewport(0, 0, self.width, self.height);
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::BLEND);
        gl.active_texture(GL::TEXTURE0);
        if tonemapped {
            gl.use_program(Some(&self.blit));
            gl.bind_texture(GL::TEXTURE_2D, Some(&self.ldr));
            gl.uniform1i(self.u_scene_blit.as_ref(), 0);
        } else {
            gl.use_program(Some(&self.clamp));
            gl.bind_texture(GL::TEXTURE_2D, Some(&self.color));
            gl.uniform1i(self.u_scene_clamp.as_ref(), 0);
            gl.uniform1f(self.u_exposure.as_ref(), exposure);
        }
        gl.bind_vertex_array(Some(&self.vao));
        gl.draw_arrays(GL::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
    }
}
