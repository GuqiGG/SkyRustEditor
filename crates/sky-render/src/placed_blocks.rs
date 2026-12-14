//! Original unit blocks for the editor's placement preview.

use glam::{Mat4, Vec3};
use web_sys::{
    WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

use crate::{camera::Camera, gl};

use sky_core::scene_edits::{BLOCK_INDICES as INDICES, BLOCK_VERTICES as VERTICES};

const VS: &str = r#"#version 300 es
layout(location = 0) in vec3 a_corner;
layout(location = 1) in vec3 a_origin;
uniform mat4 u_vp;
out vec3 v_corner;
void main() {
    v_corner = a_corner;
    gl_Position = u_vp * vec4(a_corner + a_origin, 1.0);
}
"#;

const FS: &str = r#"#version 300 es
precision highp float;
in vec3 v_corner;
out vec4 out_color;
void main() {
    vec3 face = abs(normalize(cross(dFdx(v_corner), dFdy(v_corner))));
    float shade = dot(face, vec3(0.65, 1.0, 0.82));
    out_color = vec4(vec3(0.14, 0.56, 0.42) * shade, 0.0);
}
"#;

pub struct PlacedBlocks {
    program: WebGlProgram,
    vp: WebGlUniformLocation,
    vao: WebGlVertexArrayObject,
    instances: WebGlBuffer,
}

impl PlacedBlocks {
    pub fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, VS, FS)?;
        let vp = gl::uniform(gl, &program, "u_vp").ok_or("missing block projection uniform")?;
        let instances = gl.create_buffer().ok_or("create block instance buffer")?;
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        gl::buffer_u8(gl, GL::ARRAY_BUFFER, bytemuck::cast_slice(&VERTICES));
        gl::attr(gl, 0, 3, GL::FLOAT, false, 0, 0);
        gl::buffer_u16(gl, GL::ELEMENT_ARRAY_BUFFER, &INDICES);
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&instances));
        gl::attr(gl, 1, 3, GL::FLOAT, false, 0, 0);
        gl.vertex_attrib_divisor(1, 1);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        Ok(Self { program, vp, vao, instances })
    }

    /// Draw editor-world bottom-center positions into the bound opaque scene target.
    /// Returns (draw calls, triangles).
    pub fn draw(&self, gl: &GL, cam: &Camera, positions: &[[f32; 3]]) -> (u32, u64) {
        if positions.is_empty() {
            return (0, 0);
        }
        let vp = scene_projection(cam).to_cols_array();
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.color_mask(true, true, true, false);
        crate::gl::use_program(&gl, Some(&self.program));
        gl.uniform_matrix4fv_with_f32_array(Some(&self.vp), false, &vp);
        gl.bind_vertex_array(Some(&self.vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.instances));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(positions), GL::STREAM_DRAW);
        gl.draw_elements_instanced_with_i32(GL::TRIANGLES, INDICES.len() as i32, GL::UNSIGNED_SHORT, 0, positions.len() as i32);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        (1, (INDICES.len() / 3) as u64 * positions.len() as u64)
    }
}

fn scene_projection(cam: &Camera) -> Mat4 {
    // Match the preview's Vulkan image orientation.
    Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * cam.view_proj_reverse_gl()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_has_unit_faces_about_its_base() {
        let center = Vec3::new(0.0, 0.5, 0.0);
        for corner in VERTICES {
            assert_eq!((Vec3::from_array(corner) - center).abs(), Vec3::splat(0.5));
        }
        for tri in INDICES.chunks_exact(3) {
            let a = Vec3::from_array(VERTICES[tri[0] as usize]);
            let b = Vec3::from_array(VERTICES[tri[1] as usize]);
            let c = Vec3::from_array(VERTICES[tri[2] as usize]);
            let normal = (b - a).cross(c - a);
            assert_eq!(normal.length_squared(), 1.0);
            assert_eq!(normal.dot((a + b + c) / 3.0 - center), 0.5);
        }
    }

    #[test]
    fn projection_preserves_world_x_and_uses_reverse_z() {
        let cam = Camera { position: Vec3::ZERO, pitch: 0.0, ..Camera::default() };
        let vp = scene_projection(&cam);
        let near = vp.project_point3(Vec3::new(0.1, 0.1, -cam.near));
        let far = vp.project_point3(Vec3::new(0.1, 0.1, -100.0));
        assert!(near.x > 0.0 && near.y < 0.0);
        assert!((near.z - 1.0).abs() < 1e-6 && far.z < near.z);
    }
}
