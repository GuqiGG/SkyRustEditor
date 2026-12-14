//! Shoreline foam (TGCL `OceanFoamLine`) with the official `OceanFoamLine`
//! program. Mesh construction ported from Sky.exe sub_140DE0970 (index grid)
//! and sub_140DE12B0 (vertex update):
//! - rows along the rail: segments = max(1, ⌊rail length · samplesPerUnit⌋),
//!   t = row / segments; columns = min(shoreSubdivisions, 16) + 3
//! - dir = normalize(−tangent.z, 0, tangent.x)
//! - vertex 0 (sea side): P − dir·width (y = 0 when snapToGeometry),
//!   colour (0, 0, 0, fadeEdges ? 0 : 1), uv (t, 0)
//! - vertex 1 (shoreline): P, colour (0, 0, 0, 1), uv (t, 0.5)
//! - vertices 2… (inland, i = 1…n): P + (i/n)·width·dir,
//!   alpha = 1 + (i/n)·(a0 − 1), uv (t, 0.5 + 0.5·i/n)
//! The engine snaps the inland points onto geometry with a ray from 5 m above,
//! 20 m long (sub_140048840); the editor keeps them at the shoreline height.
//! Material (constants in Sky.exe): u_texture = image "FoamLine",
//! u_alphaFade 0.9, u_scatter 0.5, u_selfLit (1, 0.14),
//! u_zFightOffsetMin 0.02 / Max 0.25 / DistanceScale 12.5·1e-4.

use glam::Vec3;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, Environment, GlProgram, ProgramUniforms};
use crate::payload::FoamLineData;

pub const SHADER: &str = "OceanFoamLine";
pub const IMAGE: &str = "FoamLine";
const STRIDE: i32 = 48;

pub struct FoamLines {
    vao: Option<WebGlVertexArrayObject>,
    vbo: WebGlBuffer,
    ibo: WebGlBuffer,
    count: i32,
    uniforms: Option<ProgramUniforms>,
}

/// Catmull-Rom position along the rail at arc-length fraction `t` (0..1).
fn rail_samples(points: &[[f32; 3]], looped: bool) -> Vec<Vec3> {
    let p: Vec<Vec3> = points.iter().map(|v| Vec3::from(*v)).collect();
    let n = p.len() as isize;
    let at = |i: isize| p[if looped { i.rem_euclid(n) } else { i.clamp(0, n - 1) } as usize];
    let mut out = vec![p[0]];
    for i in 0..if looped { n } else { n - 1 } {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for s in 1..=16 {
            let t = s as f32 / 16.0;
            out.push(b + t * 0.5 * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a))));
        }
    }
    out
}

fn build(lines: &[FoamLineData]) -> (Vec<u8>, Vec<u32>) {
    let mut verts: Vec<u8> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    let push = |verts: &mut Vec<u8>, p: Vec3, c: [f32; 4], uv: [f32; 2]| {
        for f in [p.x, p.y, p.z, 0.0, 1.0, 0.0, c[0], c[1], c[2], c[3], uv[0], uv[1]] {
            verts.extend_from_slice(&f.to_le_bytes());
        }
    };
    for l in lines {
        if l.points.len() < 2 {
            continue;
        }
        let poly = rail_samples(&l.points, l.looped);
        let mut cum = vec![0.0f32];
        for w in poly.windows(2) {
            cum.push(cum.last().unwrap() + (w[1] - w[0]).length());
        }
        let len = *cum.last().unwrap();
        if len <= 1e-4 {
            continue;
        }
        let segs = ((len * l.samples_per_unit) as i64).max(1) as usize;
        let cols = (l.shore_subdivisions.clamp(0, 16) + 3) as usize;
        let inner = cols - 2;
        let a0 = if l.fade_edges { 0.0 } else { 1.0 };
        let base = (verts.len() / STRIDE as usize) as u32;
        let sample = |d: f32| -> (Vec3, Vec3) {
            let k = cum.partition_point(|&c| c < d).clamp(1, poly.len() - 1);
            let f = ((d - cum[k - 1]) / (cum[k] - cum[k - 1]).max(1e-6)).clamp(0.0, 1.0);
            (poly[k - 1].lerp(poly[k], f), (poly[k] - poly[k - 1]).normalize_or_zero())
        };
        for row in 0..=segs {
            let t = row as f32 / segs as f32;
            let (p, tan) = sample(t * len);
            let dir = Vec3::new(-tan.z, 0.0, tan.x).normalize_or_zero();
            let mut outer = p - dir * l.width;
            if l.snap_to_geometry {
                outer.y = 0.0;
            }
            push(&mut verts, outer, [0.0, 0.0, 0.0, a0], [t, 0.0]);
            push(&mut verts, p, [0.0, 0.0, 0.0, 1.0], [t, 0.5]);
            for i in 1..=inner {
                let ti = i as f32 / inner as f32;
                push(&mut verts, p + dir * (ti * l.width), [0.0, 0.0, 0.0, 1.0 + ti * (a0 - 1.0)], [t, 0.5 + 0.5 * ti]);
            }
        }
        // Index grid as in sub_140DE0970: two triangles per cell.
        let c = cols as u32;
        for r in 0..segs as u32 {
            for k in 0..c - 1 {
                let (a, b) = (base + r * c + k, base + (r + 1) * c + k);
                idx.extend_from_slice(&[a, a + 1, b + 1, a, b + 1, b]);
            }
        }
    }
    (verts, idx)
}

impl FoamLines {
    pub fn build(gl: &GL, lines: &[FoamLineData]) -> Option<FoamLines> {
        let (v, i) = build(lines);
        if i.is_empty() {
            return None;
        }
        Some(FoamLines {
            vao: None,
            vbo: gl::buffer_u8(gl, GL::ARRAY_BUFFER, &v),
            ibo: gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &i),
            count: i.len() as i32,
            uniforms: None,
        })
    }

    /// Draw into the currently bound (blended-layer) framebuffer.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, gl: &GL, program: &GlProgram, env: &Environment, cam: &Camera, time: f32, size: (f32, f32), texture: &WebGlTexture, black: &WebGlTexture) -> Option<(u32, u64)> {
        if self.vao.is_none() {
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.vbo));
            for (_, name, loc) in &program.attribs {
                match name.as_str() {
                    "a_position" => gl::attr(gl, *loc, 3, GL::FLOAT, false, STRIDE, 0),
                    "a_normal" => gl::attr(gl, *loc, 3, GL::FLOAT, false, STRIDE, 12),
                    "a_color" => gl::attr(gl, *loc, 4, GL::FLOAT, false, STRIDE, 24),
                    "a_uv0" | "a_uv" => gl::attr(gl, *loc, 2, GL::FLOAT, false, STRIDE, 40),
                    _ => {}
                }
            }
            gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&self.ibo));
            self.vao = Some(vao);
        }
        if self.uniforms.is_none() {
            self.uniforms = ProgramUniforms::new(gl, program).ok();
        }
        let u = self.uniforms.as_mut()?;
        crate::gl::use_program(&gl, Some(&program.program));
        gl.bind_vertex_array(self.vao.as_ref());
        let viewport = [size.0, size.1, size.0.recip(), size.1.recip()];
        u.bind(gl, |kind, block| match kind {
            "PerFrameUniforms" => fill_frame(block, cam, env, time, size.0, size.1),
            "PerPassUniforms" => block.set("u_viewportSize", &viewport),
            "PerObjectUniforms" => {
                block.bytes.fill(0);
                block.set("u_model", &glam::Mat4::IDENTITY.to_cols_array());
                block.set("u_zFightOffsetMin", &[0.02]);
                block.set("u_zFightOffsetMax", &[0.25]);
                block.set("u_zFightDistanceScale", &[12.5 * 1e-4]);
                block.set_material_param("u_selfLit", &[1.0, 0.14, 0.0, 0.0]);
                block.set("u_lumGlowAdapt", &[0.0]);
                block.set("u_alphaFade", &[0.9]);
                block.set("u_scatter", &[0.5]);
            }
            _ => {}
        });
        for (name, unit) in &program.samplers {
            gl.active_texture(GL::TEXTURE0 + unit);
            gl.bind_texture(GL::TEXTURE_2D, Some(if name == "u_texture" { texture } else { black }));
        }
        gl.disable(GL::CULL_FACE);
        gl.draw_elements_with_i32(GL::TRIANGLES, self.count, GL::UNSIGNED_INT, 0);
        gl.bind_vertex_array(None);
        Some((1, (self.count / 3) as u64))
    }

    pub fn free(self, gl: &GL) {
        if let Some(v) = self.vao {
            gl.delete_vertex_array(Some(&v));
        }
        gl.delete_buffer(Some(&self.vbo));
        gl.delete_buffer(Some(&self.ibo));
        if let Some(u) = self.uniforms {
            u.free(gl);
        }
    }
}
