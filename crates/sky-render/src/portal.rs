//! Display installed Portal shaders on editor preview surfaces from level records.
use std::collections::HashMap;

use glam::{Mat4, Vec3};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::{camera::Camera, gl, official::{fill_frame, Environment, GlProgram, ProgramUniforms}, payload::PortalData};

pub const SHADER: &str = "Portal";
pub const IMAGES: [&str; 2] = ["noise2ch", "noiseblue3ch"];

pub struct Portals {
    vao: WebGlVertexArrayObject,
    vertices: WebGlBuffer,
    uniforms: ProgramUniforms,
}

impl Portals {
    pub fn new(gl: &GL, program: &GlProgram, records: &[PortalData]) -> Result<Self, String> {
        let uniforms = ProgramUniforms::new(gl, program)?;
        let mut vertices = Vec::<f32>::with_capacity(records.len() * 54);
        for portal in records {
            let model = Mat4::from_cols_array(&portal.transform);
            for [u, v] in [[0., 0.], [1., 0.], [1., 1.], [0., 0.], [1., 1.], [0., 1.]] {
                vertices.extend(model.transform_point3(Vec3::new(u - 0.5, 0.5 - v, 0.0)).to_array());
                vertices.extend([u, v]);
                vertices.extend(portal.uv);
            }
        }
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        let vertices = gl::buffer_u8(gl, GL::ARRAY_BUFFER, bytemuck::cast_slice(&vertices));
        for (_, name, loc) in &program.attribs {
            match name.as_str() {
                "a_position" => gl::attr(gl, *loc, 3, GL::FLOAT, false, 36, 0),
                "a_uv0" => gl::attr(gl, *loc, 2, GL::FLOAT, false, 36, 12),
                "a_color" => gl::attr(gl, *loc, 4, GL::FLOAT, false, 36, 20),
                _ => {}
            }
        }
        gl.bind_vertex_array(None);
        Ok(Self { vao, vertices, uniforms })
    }

    pub fn draw(&mut self, gl: &GL, program: &GlProgram, records: &[PortalData], show_progress: bool,
        cam: &Camera, env: &Environment, time: f32, size: (f32, f32), textures: &HashMap<String, WebGlTexture>,
        depth: &WebGlTexture, black: &WebGlTexture, white: &WebGlTexture) -> u32 {
        crate::gl::use_program(&gl, Some(&program.program));
        gl.bind_vertex_array(Some(&self.vao));
        let mut calls = 0;
        for (i, portal) in records.iter().enumerate() {
            if !portal.enabled && !show_progress { continue; }
            let image = textures.get(&portal.image).unwrap_or(white);
            self.uniforms.bind(gl, |kind, block| match kind {
                "PerFrameUniforms" => {
                    fill_frame(block, cam, env, time, size.0, size.1);
                    block.set("u_averageProbeColor", &[0.0, 0.0, 0.0, 1.0]);
                }
                "PerPassUniforms" => block.set("u_viewportSize", &[size.0, size.1, size.0.recip(), size.1.recip()]),
                "PerObjectUniforms" => {
                    block.set("u_uCenter", &[0.5]);
                    block.set("u_vCenter", &[0.5]);
                    block.set("u_colorCorrection", &[1.0]);
                    block.set("u_glowIntensity", &[portal.glow]);
                    block.set("u_lumScale", &[portal.brightness]);
                    block.set("u_HightlightStrength", &[portal.highlight]);
                    block.set("u_seed", &[portal.seed]);
                }
                _ => {}
            });
            for (name, unit) in &program.samplers {
                let tex = match name.as_str() {
                    "u_texture" => image,
                    "u_opaqueDepth" => depth,
                    "u_texNoise" => textures.get(IMAGES[0]).unwrap_or(black),
                    "u_texBlueNoise" => textures.get(IMAGES[1]).unwrap_or(black),
                    _ => black,
                };
                gl.active_texture(GL::TEXTURE0 + unit);
                gl.bind_texture(GL::TEXTURE_2D, Some(tex));
            }
            gl.draw_arrays(GL::TRIANGLES, i as i32 * 6, 6);
            calls += 1;
        }
        gl.bind_vertex_array(None);
        calls
    }

    pub fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.vertices));
        self.uniforms.free(gl);
    }
}
