//! Original low-poly shapes for editable scene objects.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Mat4, Vec3, vec3};
use web_sys::{
    WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

use crate::{camera::Camera, gl};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveKind {
    Block,
    Cloud,
    Ground,
    Grass,
    Flower,
    Portal,
    Checkpoint,
    /// Editor-only outline of an invisible collision wall.
    Barrier,
    /// Editor-only marker of a placed point light.
    Light,
    /// Seamless in-level portal: centred trigger box and its walk-through direction (+Z).
    SeamlessPortal,
}

const KINDS: [PrimitiveKind; 10] = [
    PrimitiveKind::Block,
    PrimitiveKind::Cloud,
    PrimitiveKind::Ground,
    PrimitiveKind::Grass,
    PrimitiveKind::Flower,
    PrimitiveKind::Portal,
    PrimitiveKind::Checkpoint,
    PrimitiveKind::Barrier,
    PrimitiveKind::Light,
    PrimitiveKind::SeamlessPortal,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrimitiveInstance {
    pub kind: PrimitiveKind,
    /// Local-to-world transform in editor world coordinates.
    pub transform: Mat4,
}

const VS: &str = r#"#version 300 es
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_color;
layout(location = 2) in mat4 a_transform;
uniform mat4 u_vp;
out vec3 v_world;
out vec3 v_color;
out vec2 v_local;
void main() {
    vec4 world = a_transform * vec4(a_position, 1.0);
    v_world = world.xyz;
    v_color = a_color;
    v_local = a_position.xy;
    gl_Position = u_vp * world;
}
"#;

const FS: &str = r#"#version 300 es
precision highp float;
in vec3 v_world;
in vec3 v_color;
in vec2 v_local;
out vec4 out_color;
uniform bool u_primitiveGhost;
uniform int u_portalMaterial;
void main() {
    if (u_portalMaterial == 2 && !u_primitiveGhost) {
        vec2 uv = (v_local - vec2(0.0, 0.68)) / vec2(0.48, 0.68);
        float radius = length(uv);
        float edge = smoothstep(0.42, 0.65, radius);
        float ribbon = 0.5 + 0.5 * cos(21.0 * (uv.y + 0.19 * sin(7.0 * uv.x)));
        vec3 mist = mix(vec3(0.18, 0.32, 0.95), vec3(0.53, 1.05, 1.25), edge * 0.8 + ribbon * 0.2);
        float opacity = mix(0.25, 0.73, edge) * (1.0 - smoothstep(0.66, 0.76, radius));
        out_color = vec4(mist, opacity);
        return;
    }
    // Two-sided flat lighting also works for mirrored and nonuniform scales.
    vec3 normal = normalize(cross(dFdx(v_world), dFdy(v_world)));
    float light = abs(dot(normal, normalize(vec3(-0.35, 0.85, 0.27))));
    float shade = 0.54 + 0.46 * light;
    vec3 material = v_color * shade;
    if (u_portalMaterial == 1) material += v_color * v_color.g * 0.55;
    out_color = u_primitiveGhost ? vec4(vec3(0.06, 0.47, 1.0) * shade, 0.36) : vec4(material, 0.0);
}
"#;

pub struct EditPrimitives {
    program: WebGlProgram,
    vp: WebGlUniformLocation,
    ghost: WebGlUniformLocation,
    portal_material: WebGlUniformLocation,
    aperture: (i32, i32),
    vao: WebGlVertexArrayObject,
    instances: WebGlBuffer,
    ranges: [(i32, i32); KINDS.len()],
    batches: [Vec<[f32; 16]>; KINDS.len()],
}

impl EditPrimitives {
    pub fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, VS, FS)?;
        let vp = gl::uniform(gl, &program, "u_vp").ok_or("missing primitive projection uniform")?;
        let ghost = gl::uniform(gl, &program, "u_primitiveGhost").ok_or("missing primitive ghost uniform")?;
        let portal_material = gl::uniform(gl, &program, "u_portalMaterial").ok_or("missing portal material uniform")?;
        let instances = gl.create_buffer().ok_or("create primitive instance buffer")?;
        let mut mesh = Mesh::default();
        let ranges = KINDS.map(|kind| {
            let start = mesh.0.len();
            mesh.append(kind);
            (start as i32, (mesh.0.len() - start) as i32)
        });

        let aperture_start = mesh.0.len();
        mesh.portal_aperture();
        let aperture = (aperture_start as i32, (mesh.0.len() - aperture_start) as i32);

        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        gl::buffer_u8(gl, GL::ARRAY_BUFFER, bytemuck::cast_slice(&mesh.0));
        gl::attr(gl, 0, 3, GL::FLOAT, false, 24, 0);
        gl::attr(gl, 1, 3, GL::FLOAT, false, 24, 12);
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&instances));
        gl::attr_mat4_instanced(gl, 2, 64, 0);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);

        Ok(Self {
            program,
            vp,
            ghost,
            portal_material,
            aperture,
            vao,
            instances,
            ranges,
            batches: Default::default(),
        })
    }

    /// Draw into the bound reverse-Z opaque scene target. Returns (draw calls, triangles).
    pub fn draw(&mut self, gl: &GL, cam: &Camera, instances: &[PrimitiveInstance]) -> (u32, u64) {
        self.draw_mode(gl, cam, instances, false)
    }

    pub fn draw_ghost(&mut self, gl: &GL, cam: &Camera, instance: &PrimitiveInstance) -> (u32, u64) {
        self.draw_mode(gl, cam, std::slice::from_ref(instance), true)
    }

    fn draw_mode(&mut self, gl: &GL, cam: &Camera, instances: &[PrimitiveInstance], ghost: bool) -> (u32, u64) {
        if instances.is_empty() {
            return (0, 0);
        }
        for batch in &mut self.batches {
            batch.clear();
        }
        for instance in instances {
            if instance.kind == PrimitiveKind::Cloud || (!ghost && matches!(instance.kind, PrimitiveKind::Grass | PrimitiveKind::Flower)) { continue; }
            self.batches[instance.kind as usize].push(instance.transform.to_cols_array());
        }

        // Match the preview's Vulkan image orientation and preserve scene alpha.
        let vp = (Mat4::from_scale(vec3(1.0, -1.0, 1.0)) * cam.view_proj_reverse_gl()).to_cols_array();
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(!ghost);
        if ghost {
            gl.enable(GL::BLEND);
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        } else {
            gl.disable(GL::BLEND);
        }
        gl.disable(GL::CULL_FACE);
        gl.color_mask(true, true, true, false);
        crate::gl::use_program(&gl, Some(&self.program));
        gl.uniform1i(Some(&self.ghost), i32::from(ghost));
        gl.uniform_matrix4fv_with_f32_array(Some(&self.vp), false, &vp);
        gl.bind_vertex_array(Some(&self.vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.instances));

        let (mut calls, mut triangles) = (0, 0);
        for (kind, (&(start, vertices), batch)) in KINDS.into_iter().zip(self.ranges.iter().zip(&self.batches)) {
            if batch.is_empty() {
                continue;
            }
            gl.uniform1i(Some(&self.portal_material), i32::from(kind == PrimitiveKind::Portal));
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(batch), GL::STREAM_DRAW);
            gl.draw_arrays_instanced(GL::TRIANGLES, start, vertices, batch.len() as i32);
            calls += 1;
            triangles += (vertices / 3) as u64 * batch.len() as u64;
        }
        let portals = &self.batches[PrimitiveKind::Portal as usize];
        if !ghost && !portals.is_empty() {
            let (start, vertices) = self.aperture;
            gl.uniform1i(Some(&self.portal_material), 2);
            gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(portals), GL::STREAM_DRAW);
            gl.enable(GL::BLEND);
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            gl.draw_arrays_instanced(GL::TRIANGLES, start, vertices, portals.len() as i32);
            calls += 1;
            triangles += (vertices / 3) as u64 * portals.len() as u64;
        }
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        if ghost || !portals.is_empty() {
            gl.depth_mask(true);
            gl.disable(GL::BLEND);
        }
        (calls, triangles)
    }
}

/// Unindexed triangles in local editor coordinates, with XYZ and RGB per vertex.
pub fn geometry(kind: PrimitiveKind) -> Vec<[f32; 6]> {
    let mut mesh = Mesh::default();
    mesh.append(kind);
    mesh.0
}

pub fn local_bounds(kind: PrimitiveKind) -> Option<(Vec3, Vec3)> {
    use std::sync::OnceLock;
    static BOUNDS: OnceLock<[Option<(Vec3, Vec3)>; KINDS.len()]> = OnceLock::new();
    BOUNDS.get_or_init(|| KINDS.map(|kind| {
        geometry(kind).into_iter().map(|p| Vec3::new(p[0], p[1], p[2]))
            .map(|p| (p, p)).reduce(|(lo, hi), (p, _)| (lo.min(p), hi.max(p)))
    }))[kind as usize]
}

#[derive(Default)]
struct Mesh(Vec<[f32; 6]>);

type Color = [f32; 3];
const STEM: Color = [0.10, 0.48, 0.22];

impl Mesh {
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3, [r, g, blue]: Color) {
        self.0.extend([a, b, c].map(|p| [p.x, p.y, p.z, r, g, blue]));
    }

    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, color: Color) {
        self.tri(a, b, c, color);
        self.tri(c, d, a, color);
    }

    fn append(&mut self, kind: PrimitiveKind) {
        match kind {
            PrimitiveKind::Block => {
                use sky_core::scene_edits::{BLOCK_INDICES, BLOCK_VERTICES};
                for tri in BLOCK_INDICES.chunks_exact(3) {
                    let p = |i: usize| Vec3::from_array(BLOCK_VERTICES[tri[i] as usize]);
                    self.tri(p(0), p(1), p(2), [0.61, 0.73, 0.87]);
                }
            }
            PrimitiveKind::Cloud => {}
            PrimitiveKind::Ground => {}
            PrimitiveKind::Grass => self.grass(),
            PrimitiveKind::Flower => self.flower(),
            PrimitiveKind::Portal => self.portal(),
            PrimitiveKind::Checkpoint => self.checkpoint(),
            PrimitiveKind::Barrier => self.barrier(),
            PrimitiveKind::SeamlessPortal => self.seamless(),
            PrimitiveKind::Light => self.ellipsoid(Vec3::ZERO, Vec3::splat(0.18), [1.0, 0.86, 0.35]),
        }
    }

    fn grass(&mut self) {
        for i in 0..7 {
            let dir = radial(i, 7);
            let right = Vec3::Y.cross(dir);
            let root = dir * 0.08;
            let bend = dir * 0.15 + Vec3::Y * (0.24 + 0.06 * (i % 3) as f32);
            let tip = dir * 0.35 + Vec3::Y * (0.43 + 0.10 * (i % 3) as f32);
            self.quad(root - right * 0.044, root + right * 0.044, bend + right * 0.033, bend - right * 0.033, STEM);
            self.tri(bend - right * 0.033, bend + right * 0.033, tip, [0.32, 0.79, 0.22]);
        }
    }

    fn flower(&mut self) {
        self.plate(6, 0.026, 0.0, 0.61, STEM, STEM);
        for i in [0, 3] {
            let dir = radial(i, 7);
            let root = Vec3::Y * (0.2 + 0.04 * i as f32);
            let side = Vec3::Y.cross(dir) * 0.05;
            let mid = root + dir * 0.14 + Vec3::Y * 0.09;
            self.quad(root, mid + side, root + dir * 0.24 + Vec3::Y * 0.17, mid - side, STEM);
        }
        let center = Vec3::Y * 0.61;
        for i in 0..5 {
            let petal = center + radial(i, 5) * 0.15;
            self.ellipsoid(petal, vec3(0.105, 0.052, 0.105), [0.98, 0.29, 0.53]);
        }
        self.ellipsoid(center + Vec3::Y * 0.027, vec3(0.077, 0.055, 0.077), [1.0, 0.79, 0.19]);
    }

    fn portal(&mut self) {
        const SIDES: usize = 8;
        let point = |i, scale, z| {
            let d = radial(i, SIDES);
            vec3(d.x * 0.48 * scale, 0.68 + d.z * 0.68 * scale, z)
        };
        for i in 0..SIDES {
            let j = i + 1;
            for z in [-0.075, 0.075] {
                self.quad(point(i, 1.0, z), point(j, 1.0, z), point(j, 0.79, z), point(i, 0.79, z), [0.40, 0.25, 0.91]);
                self.quad(point(i, 0.79, z), point(j, 0.79, z), point(j, 0.68, z * 0.6), point(i, 0.68, z * 0.6), [0.42, 0.90, 1.0]);
            }
            self.quad(point(i, 1.0, -0.075), point(j, 1.0, -0.075), point(j, 1.0, 0.075), point(i, 1.0, 0.075), [0.25, 0.17, 0.52]);
            self.quad(point(i, 0.68, -0.045), point(j, 0.68, -0.045), point(j, 0.68, 0.045), point(i, 0.68, 0.045), [0.31, 0.72, 0.93]);
        }
    }

    fn portal_aperture(&mut self) {
        const SIDES: usize = 32;
        let center = Vec3::Y * 0.68;
        let point = |i| {
            let d = radial(i, SIDES);
            center + vec3(d.x * 0.48, d.z * 0.68, 0.0) * 0.76
        };
        for i in 0..SIDES {
            self.tri(center, point(i), point(i + 1), [1.0; 3]);
        }
    }

    /// Unit block edges as thin bars so the wall reads as an outline, not a solid block.
    fn barrier(&mut self) {
        use sky_core::scene_edits::BLOCK_VERTICES;
        let (lo, hi) = BLOCK_VERTICES.iter().map(|v| Vec3::from_array(*v))
            .fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let t = 0.03;
        let color = [1.0, 0.55, 0.15];
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for corner in 0..4 {
                let (mut a, mut b) = (lo, hi);
                let pick = |bit: bool, i: usize| if bit { hi[i] - t } else { lo[i] };
                a[u] = pick(corner & 1 != 0, u);
                a[v] = pick(corner & 2 != 0, v);
                b[u] = a[u] + t;
                b[v] = a[v] + t;
                self.cuboid(a, b, color);
            }
        }
    }

    /// Centred unit box outline plus a floor arrow along +Z (the entry direction).
    fn seamless(&mut self) {
        let (lo, hi) = (Vec3::splat(-0.5), Vec3::splat(0.5));
        let t = 0.025;
        let color = [0.25, 0.85, 1.0];
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for corner in 0..4 {
                let (mut a, mut b) = (lo, hi);
                let pick = |bit: bool, i: usize| if bit { hi[i] - t } else { lo[i] };
                a[u] = pick(corner & 1 != 0, u);
                a[v] = pick(corner & 2 != 0, v);
                b[u] = a[u] + t;
                b[v] = a[v] + t;
                self.cuboid(a, b, color);
            }
        }
        let y = -0.49;
        let arrow = [0.35, 1.0, 0.85];
        self.tri(vec3(-0.18, y, -0.9), vec3(0.18, y, -0.9), vec3(0.18, y, 0.6), arrow);
        self.tri(vec3(-0.18, y, -0.9), vec3(0.18, y, 0.6), vec3(-0.18, y, 0.6), arrow);
        self.tri(vec3(-0.38, y, 0.6), vec3(0.38, y, 0.6), vec3(0.0, y, 1.6), arrow);
    }

    fn cuboid(&mut self, lo: Vec3, hi: Vec3, color: Color) {
        let p = |x: bool, y: bool, z: bool| vec3(if x { hi.x } else { lo.x }, if y { hi.y } else { lo.y }, if z { hi.z } else { lo.z });
        for (a, b, c, d) in [
            (p(false, false, false), p(true, false, false), p(true, true, false), p(false, true, false)),
            (p(false, false, true), p(false, true, true), p(true, true, true), p(true, false, true)),
            (p(false, false, false), p(false, true, false), p(false, true, true), p(false, false, true)),
            (p(true, false, false), p(true, false, true), p(true, true, true), p(true, true, false)),
            (p(false, false, false), p(false, false, true), p(true, false, true), p(true, false, false)),
            (p(false, true, false), p(true, true, false), p(true, true, true), p(false, true, true)),
        ] { self.quad(a, b, c, d, color); }
    }

    fn checkpoint(&mut self) {
        self.plate(6, 0.23, 0.0, 0.12, [0.87, 0.49, 0.16], [0.40, 0.24, 0.12]);
        self.plate(6, 0.067, 0.12, 0.43, [0.61, 0.33, 0.11], [0.50, 0.29, 0.11]);
        for i in 0..4 {
            let a = radial(i, 4) * 0.17 + Vec3::Y * 0.61;
            let b = radial(i + 1, 4) * 0.17 + Vec3::Y * 0.61;
            self.tri(Vec3::Y * 0.91, a, b, [1.0, 0.73, 0.22]);
            self.tri(Vec3::Y * 0.40, b, a, [0.91, 0.42, 0.12]);
        }
    }

    fn plate(&mut self, sides: usize, radius: f32, bottom: f32, top: f32, cap: Color, wall: Color) {
        let bottom = Vec3::Y * bottom;
        let top = Vec3::Y * top;
        for i in 0..sides {
            let a = radial(i, sides) * radius;
            let b = radial(i + 1, sides) * radius;
            self.tri(top, b + top, a + top, cap);
            self.tri(bottom, a + bottom, b + bottom, wall);
            self.quad(a + top, b + top, b + bottom, a + bottom, wall);
        }
    }

    fn ellipsoid(&mut self, center: Vec3, radii: Vec3, color: Color) {
        const SIDES: usize = 10;
        const LATITUDES: usize = 5;
        let point = |i, j| {
            let latitude = -FRAC_PI_2 + PI * j as f32 / LATITUDES as f32;
            let (height, radius) = latitude.sin_cos();
            center + (radial(i, SIDES) * radius + Vec3::Y * height) * radii
        };
        for i in 0..SIDES {
            self.tri(center - Vec3::Y * radii.y, point(i, 1), point(i + 1, 1), color);
            for j in 1..LATITUDES - 1 {
                self.quad(point(i, j), point(i, j + 1), point(i + 1, j + 1), point(i + 1, j), color);
            }
            self.tri(center + Vec3::Y * radii.y, point(i + 1, LATITUDES - 1), point(i, LATITUDES - 1), color);
        }
    }
}

fn radial(i: usize, sides: usize) -> Vec3 {
    let (z, x) = (TAU * (i % sides) as f32 / sides as f32).sin_cos();
    vec3(x, 0.0, z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_aperture_fits_inside_frame_bounds() {
        let mut mesh = Mesh::default();
        mesh.portal_aperture();
        let (lo, hi) = local_bounds(PrimitiveKind::Portal).unwrap();
        assert_eq!(mesh.0.len(), 32 * 3);
        for tri in mesh.0.chunks_exact(3) {
            let point = |i: usize| Vec3::from_slice(&tri[i][..3]);
            assert!((point(1) - point(0)).cross(point(2) - point(0)).length_squared() > 0.0);
            for i in 0..3 {
                let p = point(i);
                assert_eq!(p.z, 0.0);
                assert!(p.cmpgt(lo).all() && p.cmplt(hi).all());
            }
        }
    }

    #[test]
    fn all_batches_contain_nondegenerate_triangles() {
        for (index, kind) in KINDS.into_iter().enumerate() {
            assert_eq!(kind as usize, index);
            let mut mesh = Mesh::default();
            mesh.append(kind);
            if matches!(kind, PrimitiveKind::Cloud | PrimitiveKind::Ground) {
                assert!(mesh.0.is_empty());
                continue;
            }
            assert!(!mesh.0.is_empty());
            assert_eq!(mesh.0.len() % 3, 0);
            for tri in mesh.0.chunks_exact(3) {
                let v = |i: usize| vec3(tri[i][0], tri[i][1], tri[i][2]);
                assert!((v(1) - v(0)).cross(v(2) - v(0)).length_squared() > 0.0, "{kind:?}");
            }
        }
    }
}
