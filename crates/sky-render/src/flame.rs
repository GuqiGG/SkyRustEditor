//! Preview candle billboards shaded by the installed `Flame` program.

use glam::Vec3;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, Environment, GlProgram, ProgramUniforms};

pub const SHADER: &str = "Flame";

// Preview tuning. The shader expects two pairs of linear RGB colors, core then edge.
const PALETTE: [f32; 16] = [
    0.82, 0.40, 0.12, 0.0,
    0.92, 0.16, 0.024, 0.0,
    2.4, 0.12, 0.025, 0.0,
    2.9, 0.06, 0.012, 0.0,
];
const UVS: [[f32; 2]; 6] = [[0., 0.], [1., 0.], [1., 1.], [0., 0.], [1., 1.], [0., 1.]];
type Vertex = [f32; 9];

fn quad(base: Vec3, right: Vec3, up: Vec3, color: [f32; 4]) -> [Vertex; 6] {
    UVS.map(|[u, v]| {
        // Official Flame.vert places its local origin at v = 0.09.
        let p = base + right * (u - 0.5) + up * (v - 0.09);
        [p.x, p.y, p.z, u, v, color[0], color[1], color[2], color[3]]
    })
}

pub struct FlameRenderer {
    vao: WebGlVertexArrayObject,
    vbo: WebGlBuffer,
    uniforms: Option<(WebGlProgram, ProgramUniforms)>,
    order: Vec<(usize, f32)>,
    vertices: Vec<Vertex>,
}

impl FlameRenderer {
    pub fn new(gl: &GL) -> Result<Self, String> {
        let vao = gl.create_vertex_array().ok_or("Flame VAO allocation failed")?;
        let Some(vbo) = gl.create_buffer() else {
            gl.delete_vertex_array(Some(&vao));
            return Err("Flame vertex buffer allocation failed".into());
        };
        Ok(Self { vao, vbo, uniforms: None, order: Vec::new(), vertices: Vec::new() })
    }

    /// Draw into the current alpha pass with depth testing on and writes off.
    /// Each placement is [wick x, wick y, wick z, size multiplier, candle marker].
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gl: &GL,
        program: &GlProgram,
        cam: &Camera,
        time: f32,
        env: &Environment,
        width: f32,
        height: f32,
        placements: &[[f32; 5]],
        alpha_layer: bool,
    ) -> Option<(u32, u64)> {
        if placements.is_empty() || width <= 0.0 || height <= 0.0 {
            return None;
        }

        // Use the actual view axes so the card faces the camera even during camera roll.
        let basis = cam.view().transpose();
        let (right, up, back) = (basis.x_axis.truncate(), basis.y_axis.truncate(), basis.z_axis.truncate());
        self.order.clear();
        for (i, &[x, y, z, scale, _]) in placements.iter().enumerate() {
            let p = Vec3::new(x, y, z);
            if p.is_finite() && scale.is_finite() && scale > 0.0 {
                self.order.push((i, p.dot(back)));
            }
        }
        self.order.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        self.vertices.clear();
        for &(i, _) in &self.order {
            let [x, y, z, scale, candle] = placements[i];
            let base = Vec3::new(x, y, z);
            let phase = (i as u32).wrapping_mul(0x9e3779b9) as f32 / u32::MAX as f32;
            // a_color packs gain, noise scale, palette index as a byte, and phase.
            if candle > 0.0 {
                let scale = scale.clamp(0.65, 1.3);
                self.vertices.extend(quad(base + Vec3::Y * (0.021 * scale),
                    right * (0.13 * scale), up * (0.30 * scale), [0.56, 0.0, 0.0, phase]));
                // Keep the small red point steady. Flame.frag uses phase * 100 + time * 3.
                // Offset slightly toward the camera so the candle top does not bury it.
                let ember = base + Vec3::Y * (0.012 * scale) + back * (0.015 * scale);
                self.vertices.extend(quad(ember, right * (0.092 * scale), up * (0.12 * scale),
                    [0.70, 0.0, 1.0 / 255.0, -time * 0.03]));
            } else {
                self.vertices.extend(quad(base + up * (0.045 * scale),
                    right * (0.24 * scale), up * (0.50 * scale), [1.0, 0.0, 0.0, phase]));
            }
        }
        let count = i32::try_from(self.vertices.len()).ok()?;
        if count == 0 {
            return None;
        }

        if self.uniforms.as_ref().is_none_or(|(p, _)| p != &program.program) {
            let uniforms = ProgramUniforms::new(gl, program).ok()?;
            if let Some((_, old)) = self.uniforms.replace((program.program.clone(), uniforms)) {
                old.free(gl);
            }
        }
        let (_, uniforms) = self.uniforms.as_mut()?;
        crate::gl::use_program(&gl, Some(&program.program));
        uniforms.bind(gl, |kind, block| match kind {
            "PerFrameUniforms" => fill_frame(block, cam, env, time, width, height),
            "PerObjectUniforms" => block.set("u_flameColors", &PALETTE),
            _ => {}
        });

        gl.bind_vertex_array(Some(&self.vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.vbo));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(&self.vertices), GL::STREAM_DRAW);
        const STRIDE: i32 = std::mem::size_of::<Vertex>() as i32;
        for (_, name, loc) in &program.attribs {
            match name.as_str() {
                "a_position" => gl::attr(gl, *loc, 3, GL::FLOAT, false, STRIDE, 0),
                "a_uv0" => gl::attr(gl, *loc, 2, GL::FLOAT, false, STRIDE, 12),
                "a_color" => gl::attr(gl, *loc, 4, GL::FLOAT, false, STRIDE, 20),
                _ => {}
            }
        }
        debug_assert!(count % 6 == 0);
        // The color is premultiplied, but the distance output is not. Blend
        // them separately so transparent pixels never write fog distance.
        if alpha_layer {
            gl.draw_buffers(&js_sys::Array::of1(&GL::COLOR_ATTACHMENT0.into()));
        }
        gl.blend_func(GL::ONE, GL::ONE_MINUS_SRC_ALPHA);
        gl.draw_arrays(GL::TRIANGLES, 0, count);
        if alpha_layer {
            gl.draw_buffers(&js_sys::Array::of2(&GL::NONE.into(), &GL::COLOR_ATTACHMENT1.into()));
            gl.blend_func_separate(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA, GL::ONE, GL::ONE_MINUS_SRC_ALPHA);
            gl.draw_arrays(GL::TRIANGLES, 0, count);
            gl.draw_buffers(&js_sys::Array::of2(&GL::COLOR_ATTACHMENT0.into(), &GL::COLOR_ATTACHMENT1.into()));
        } else {
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        }
        gl.bind_vertex_array(None);
        let draws = if alpha_layer { 2 } else { 1 };
        Some((draws, (count / 3) as u64 * u64::from(draws)))
    }

    pub fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.vbo));
        if let Some((_, uniforms)) = self.uniforms {
            uniforms.free(gl);
        }
    }
}
