//! Transient cursor geometry. It never enters the scene edit document.

use std::f32::consts::TAU;

use glam::{Mat4, Vec2, Vec3};
use sky_core::scene_edits::TerrainStamp;
use sky_render::{camera::Camera, edit_primitives::PrimitiveInstance, gl};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::{edit_assets::AssetInstance, walk::CollisionWorld};

pub(crate) enum Ghost {
    Asset(AssetInstance),
    Primitive(PrimitiveInstance),
    Brush {
        center: Vec3,
        radius: f32,
        surface: bool,
        stamp: Option<TerrainStamp>,
        cloud: Option<PrimitiveInstance>,
        ground: Option<sky_core::scene_edits::ClayStamp>,
    },
}

const VS: &str = r#"#version 300 es
layout(location=0) in vec3 a_position;
uniform mat4 u_vp;
void main() { gl_Position = u_vp * vec4(a_position, 1.0); }
"#;
const FS: &str = r#"#version 300 es
precision highp float;
uniform vec4 u_ghostFootprintColor;
out vec4 o_color;
void main() { o_color = u_ghostFootprintColor; }
"#;

#[derive(PartialEq)]
struct BrushShape {
    center: Vec3,
    radius: f32,
    surface: bool,
    stamp: Option<TerrainStamp>,
    collision_version: (u32, u32),
}

pub(crate) struct Footprint {
    program: WebGlProgram,
    vao: WebGlVertexArrayObject,
    buffer: WebGlBuffer,
    vp: WebGlUniformLocation,
    color: WebGlUniformLocation,
    vertices: Vec<[f32; 3]>,
    shape: Option<BrushShape>,
    rim: i32,
}

impl Footprint {
    pub(crate) fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, VS, FS)?;
        let vp = gl::uniform(gl, &program, "u_vp").ok_or("missing footprint projection")?;
        let color = gl::uniform(gl, &program, "u_ghostFootprintColor").ok_or("missing footprint color")?;
        let vao = gl::vao(gl);
        let buffer = gl.create_buffer().ok_or("create footprint buffer")?;
        gl.bind_vertex_array(Some(&vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&buffer));
        gl::attr(gl, 0, 3, GL::FLOAT, false, 12, 0);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        Ok(Self { program, vao, buffer, vp, color, vertices: Vec::new(), shape: None, rim: 0 })
    }

    fn rebuild(&mut self, collision: &CollisionWorld, shape: &BrushShape) {
        let BrushShape { center, radius, surface, stamp, .. } = shape;
        let center = *center;
        let radius = *radius;
        let stamp = stamp.as_ref().filter(|s| s.is_valid());
        let point = |offset: Vec2| {
            let mut p = center + Vec3::new(offset.x, 0.0, offset.y);
            if *surface && offset != Vec2::ZERO {
                let start = p + Vec3::Y * (radius + 1.0);
                let down = Vec3::NEG_Y * (radius * 2.0 + 3.0);
                let hit = if stamp.is_some() { collision.terrain_hit(start, down) } else { collision.raycast(start, down) };
                p.y = (start + down * hit?.0).y;
            }
            p.y += 0.045;
            Some(p)
        };
        const STEPS: usize = 32;
        let ring = |r: f32| -> [Option<Vec3>; STEPS] {
            std::array::from_fn(|i| {
                let (sin, cos) = (i as f32 / STEPS as f32 * TAU).sin_cos();
                point(Vec2::new(cos, sin) * r)
            })
        };
        let edge = ring(radius);
        let inner = ring(radius * 0.945);
        self.vertices.clear();
        for i in 0..STEPS {
            let j = (i + 1) % STEPS;
            if let (Some(a), Some(b), Some(c), Some(d)) = (edge[i], edge[j], inner[i], inner[j]) {
                self.vertices.extend([a, b, c, b, d, c].map(|p| p.to_array()));
            }
        }
        self.rim = self.vertices.len() as i32;
        if let Some(stamp) = stamp {
            // Depressions tint their current surface so the unchanged terrain cannot hide them.
            let raised = |p: Vec3| {
                let offset = Vec2::new(p.x - stamp.center[0], p.z - stamp.center[2]);
                let delta = stamp_delta(stamp, offset, p.y - 0.045);
                p + Vec3::Y * delta.max(0.0)
            };
            let pivot = raised(center + Vec3::Y * 0.045);
            let middle = ring(radius * 0.5);
            for i in 0..STEPS {
                let j = (i + 1) % STEPS;
                if let (Some(a), Some(b)) = (middle[i], middle[j]) {
                    let (a, b) = (raised(a), raised(b));
                    self.vertices.extend([pivot, a, b].map(|p| p.to_array()));
                    if let (Some(c), Some(d)) = (edge[i], edge[j]) {
                        self.vertices.extend([a, c, b, b, c, d].map(|p| p.to_array()));
                    }
                }
            }
        }
    }

    pub(crate) fn draw(&mut self, gl: &GL, cam: &Camera, collision: &CollisionWorld, collision_version: (u32, u32), ghost: &Ghost) {
        let Ghost::Brush { center, radius, surface, stamp, .. } = ghost else { return };
        let shape = BrushShape { center: *center, radius: *radius, surface: *surface, stamp: stamp.clone(), collision_version };
        if self.shape.as_ref() != Some(&shape) {
            self.rebuild(collision, &shape);
            self.shape = Some(shape);
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.buffer));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(&self.vertices), GL::DYNAMIC_DRAW);
            gl.bind_buffer(GL::ARRAY_BUFFER, None);
        }
        if self.vertices.is_empty() { return; }
        let vp = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * cam.view_proj_reverse_gl();
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(false);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        gl.color_mask(true, true, true, false);
        sky_render::gl::use_program(&gl, Some(&self.program));
        gl.uniform_matrix4fv_with_f32_array(Some(&self.vp), false, &vp.to_cols_array());
        gl.bind_vertex_array(Some(&self.vao));
        let rim = self.rim;
        let fill = self.vertices.len() as i32 - rim;
        if fill > 0 {
            gl.uniform4f(Some(&self.color), 0.05, 0.42, 1.0, 0.30);
            gl.draw_arrays(GL::TRIANGLES, rim, fill);
        }
        if rim > 0 {
            gl.uniform4f(Some(&self.color), 0.08, 0.54, 1.0, 0.72);
            gl.draw_arrays(GL::TRIANGLES, 0, rim);
        }
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
    }
}

// Keep the sampled hover surface on the same falloff as terrain replay.
fn stamp_delta(stamp: &TerrainStamp, offset: Vec2, surface_y: f32) -> f32 {
    let falloff = (1.0 - offset.length_squared() / stamp.radius.powi(2)).max(0.0);
    if stamp.flatten == 0.0 {
        (stamp.height + Vec2::from_array(stamp.slope).dot(offset)) * falloff * falloff
    } else {
        (stamp.center[1] - surface_y) * (falloff * falloff * stamp.flatten)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_rim_stays_at_original_height_and_interior_uses_stamp_plane() {
        let stamp = TerrainStamp { smooth: 0.0,  center: [0.0; 3], radius: 4.0, height: -2.0, slope: [1.0, 0.0], flatten: 0.0 };
        assert_eq!(stamp_delta(&stamp, Vec2::ZERO, 0.0), -2.0);
        assert_eq!(stamp_delta(&stamp, Vec2::new(-2.0, 0.0), 0.0), -2.25);
        assert_eq!(stamp_delta(&stamp, Vec2::new(4.0, 0.0), 0.0), 0.0);
    }

    #[test]
    fn flatten_footprint_blends_from_sampled_surface_to_target() {
        let stamp = TerrainStamp { smooth: 0.0,  center: [0.0, 6.0, 0.0], radius: 4.0, height: 0.0, slope: [0.0; 2], flatten: 0.5 };
        assert_eq!(stamp_delta(&stamp, Vec2::ZERO, 2.0), 2.0);
        assert_eq!(stamp_delta(&stamp, Vec2::new(2.0, 0.0), 10.0), -1.125);
        assert_eq!(stamp_delta(&stamp, Vec2::new(4.0, 0.0), 2.0), 0.0);
    }
}
