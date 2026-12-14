//! Butterflies (SpawnMotes / Mote): spawning, bounded wander steering and the
//! official MoteAnim program.
//!
//! 移植自 县小威（XianXiaoWei）的 Sky_Map_Editor_0318
//! <https://github.com/XianXiaoWei/Sky_Map_Editor_0318>（逆向对象为 macOS 版）：
//! src/core/spawn-motes-runtime.ts（SpawnMotes.Update 0x100480a30）、
//! mote-wander-runtime.ts（Mote 区域游走 0x10062eb90）、creature-steering-runtime.ts
//! （SteeringBehaviors Begin / Seek / End）、creature-force-runtime.ts（Wander 0x10062d010）、
//! mote-stream.ts（运动积分、朝向、扑翼相位、远近尺寸）。原代码遵循作者《禁止商用版权许可》，
//! 见 `licenses/Sky_Map_Editor_0318-LICENSE.md`。
//!
//! 本文件的修改（GUQI，2026-12）：TypeScript → Rust，去掉模拟原生内存的地址读写；
//! 用实例化绘制代替逐顶点展开；编辑器里用相机代替光崽计算远近尺寸；
//! 碰撞由编辑器碰撞世界提供；颜色按 PC 版实例数据取白色（不读模型顶点字节）。携带、任务、轨道尾事件、灯塔照明仍未接入（与原项目一致）。

use std::f32::consts::TAU;

use glam::{Mat3, Vec3, Vec4};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlVertexArrayObject};

use crate::{
    camera::Camera,
    gl,
    official::{fill_frame, Environment, GlProgram, ProgramUniforms},
    payload::{MoteData, MoteSpawner},
};

pub const SHADER: &str = "MoteAnim";
const MAX_MOTES: usize = 256;
/// Instance: userdata0 (pos), rotX, rotY, userdata2 (scale, brightness, phase, 1).
const INSTANCE: usize = 52;

struct Spawner {
    data: MoteSpawner,
    active: bool,
    timer: f64,
    count: u32,
}

struct Mote {
    spawner: usize,
    pos: Vec3,
    /// Rows: x, y, z axes of the motion basis.
    basis: Mat3,
    vel: Vec3,
    radius: f32,
    /// Steering state.
    wander: Vec3,
    target: Vec3,
    inside: bool,
    counter: i32,
    individuality: [f32; 2],
    phase: f32,
    wing_speed: f32,
    scale: f32,
    unlit: f32,
}

/// Classic lattice noise with the n² term (individuality seeds).
fn lattice(x: i32) -> i32 {
    x.wrapping_mul(x).wrapping_mul(0x3d73).wrapping_add(0xc0ae5).wrapping_mul(x).wrapping_add(0x5208dd0d) & 0x7fff_ffff
}

fn individuality(seed: i32) -> [f32; 2] {
    [1.0 - lattice((seed << 13) ^ seed) as f32 * 2f32.powi(-30),
        1.0 - lattice(seed.wrapping_mul(0x22eb2000) ^ seed.wrapping_mul(0x11759)) as f32 * 2f32.powi(-30)]
}

/// Marker-style OBB: axes (with half extents) and centre.
fn obb_contains(obb: &[f32; 16], p: Vec3, inset: f32) -> bool {
    let c = Vec3::new(obb[12], obb[13], obb[14]);
    (0..3).all(|i| {
        let axis = Vec3::new(obb[i * 4], obb[i * 4 + 1], obb[i * 4 + 2]);
        let extent = axis.length();
        let unit = if extent > 1e-5 { axis / extent } else { axis };
        unit.dot(p - c).abs() <= extent - inset
    })
}

pub struct Motes {
    spawners: Vec<Spawner>,
    motes: Vec<Mote>,
    seed: u32,
    wander_counter: i32,
    // GL
    vao: WebGlVertexArrayObject,
    mesh: WebGlBuffer,
    index: WebGlBuffer,
    instances: WebGlBuffer,
    index_count: i32,
    uniforms: Option<ProgramUniforms>,
    bound: bool,
}

impl Motes {
    pub fn new(gl: &GL, data: &MoteData) -> Option<Self> {
        if data.spawners.is_empty() || data.indices.is_empty() { return None; }
        let mut mesh = Vec::with_capacity(data.positions.len() * 24);
        for (i, p) in data.positions.iter().enumerate() {
            for v in p { mesh.extend(v.to_le_bytes()); }
            mesh.extend(data.colors.get(i).copied().unwrap_or([255; 4]));
            for v in data.uvs.get(i).copied().unwrap_or([0.0; 2]) { mesh.extend(v.to_le_bytes()); }
        }
        let indices: Vec<u8> = data.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        let mesh = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &mesh);
        let index = gl::buffer_u8(gl, GL::ELEMENT_ARRAY_BUFFER, &indices);
        gl.bind_vertex_array(None);
        let instances = gl.create_buffer()?;
        Some(Self {
            spawners: data.spawners.iter().map(|s| Spawner { data: s.clone(), active: s.auto_start, timer: 0.0, count: 0 }).collect(),
            motes: Vec::new(),
            seed: 0x6275_7474,
            wander_counter: 0,
            vao, mesh, index, instances,
            index_count: data.indices.len() as i32,
            uniforms: None,
            bound: false,
        })
    }

    pub fn count(&self) -> usize { self.motes.len() }

    /// Debug: (position, velocity, scale) of every mote.
    pub fn debug(&self) -> Vec<([f32; 3], [f32; 3], f32)> {
        self.motes.iter().map(|m| (m.pos.to_array(), m.vel.to_array(), m.scale)).collect()
    }

    fn random(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        self.seed >> 1
    }
    fn unit(&mut self) -> f32 { self.random() as f32 * 2f32.powi(-31) }

    /// SpawnMotes.Update: scheduled emission inside the event's box.
    fn emit(&mut self, dt: f32) {
        for index in 0..self.spawners.len() {
            if !self.spawners[index].active { continue; }
            let (number, duration, speed, transform) = {
                let s = &mut self.spawners[index];
                s.timer += f64::from(dt);
                (s.data.number, s.data.duration, s.data.speed, s.data.transform)
            };
            let s = &self.spawners[index];
            let budget = if number == 0 { 0 } else if number == 1 { 1 } else {
                let steps = (number - 1) as f64;
                let now = (s.timer / f64::from(duration) * steps) as f32;
                let before = ((s.timer - f64::from(dt)) / f64::from(duration) * steps) as f32;
                let b = now.ceil() - before.ceil();
                if b.is_finite() { b.max(0.0) as u32 } else { 0 }
            };
            let col = |i: usize| Vec3::new(transform[i * 4], transform[i * 4 + 1], transform[i * 4 + 2]);
            let center = col(3);
            let direction = col(1).normalize_or_zero();
            let mut emitted = 0;
            while budget > 0 && self.spawners[index].count < number && emitted < budget {
                let mut position = center;
                for axis in [col(0), col(1), col(2)] {
                    let r = self.unit();
                    position += axis * 0.5 * (r + r - 1.0);
                }
                position -= direction * direction.dot(position - center);
                let sr = self.unit();
                let magnitude = (sr * 1.1 + (1.0 - sr) * 0.8) * speed;
                let angle = self.unit() * TAU;
                let velocity = (Vec3::new(angle.cos(), 0.0, angle.sin()) * 0.2 + direction) * magnitude;
                self.spawn(index, position, velocity);
                self.spawners[index].count += 1;
                emitted += 1;
            }
            if self.spawners[index].count >= number { self.spawners[index].active = false; }
        }
    }

    fn spawn(&mut self, spawner: usize, pos: Vec3, vel: Vec3) {
        if self.motes.len() >= MAX_MOTES { return; }
        let seed = self.motes.len() as i32 + 1;
        let phase = self.unit() * TAU;
        let wing_speed = 8.0 + self.unit() * 3.0;
        let counter = self.wander_counter % 5;
        self.wander_counter = self.wander_counter.wrapping_add(1);
        self.motes.push(Mote {
            spawner, pos, vel,
            basis: Mat3::IDENTITY,
            radius: self.spawners[spawner].data.radius.max(0.001),
            wander: Vec3::Z,
            target: Vec3::ZERO,
            inside: false,
            counter,
            individuality: individuality(seed),
            phase, wing_speed,
            scale: 0.08,
            unlit: 0.0,
        });
    }

    /// Raw Wander: jittered persistent direction projected ahead of the motion basis.
    fn wander_force(&mut self, i: usize, radius: f32, distance: f32, jitter: f32, vertical: f32, speed: f32) -> Vec3 {
        let mut rnd = || { let n = self.unit(); n + (n - 1.0) };
        let offset = Vec3::new(rnd(), rnd() * vertical, rnd());
        let m = &mut self.motes[i];
        m.wander = (m.wander + offset * jitter).normalize_or(m.wander);
        let local = Vec3::new(0.0, 0.0, -distance) + m.wander * radius;
        let world = m.pos + m.basis.row(0) * local.x + m.basis.row(1) * local.y + m.basis.row(2) * local.z;
        (world - m.pos).normalize_or_zero() * speed - m.vel
    }

    fn seek_force(m: &Mote, target: Vec3, speed: f32) -> Vec3 {
        let d = target - m.pos;
        let len = d.length();
        let dir = if len > 0.001 { d / len } else { d };
        dir * speed - m.vel
    }

    fn store_target(&mut self, i: usize, region: &[f32; 16]) {
        let mut t = Vec3::new(region[12], region[13], region[14]);
        for a in 0..3 {
            let r = self.unit();
            t += Vec3::new(region[a * 4], region[a * 4 + 1], region[a * 4 + 2]) * (r + r - 1.0);
        }
        self.motes[i].target = t;
    }

    /// One frame. `collide(start, delta) -> Option<(t, normal)>`; `viewer` stands in for the avatar.
    pub fn step(&mut self, dt: f32, viewer: Vec3, collide: &mut dyn FnMut(Vec3, Vec3) -> Option<(f32, Vec3)>) {
        if !(dt > 0.0) { return; }
        let dt = dt.min(0.266);
        self.emit(dt);
        for i in 0..self.motes.len() {
            let s = &self.spawners[self.motes[i].spawner].data;
            let (sadness, use_light, region) = (s.sadness.clamp(0.0, 1.0), s.use_light_house, s.region);
            let variation = |n: f32| (1.0 - n.clamp(0.0, 1.0)) * 0.95 + n.clamp(0.0, 1.0) * 1.1;
            let sad = (1.0 - sadness) + sadness * 0.3;
            let m = &self.motes[i];
            let lit = false;
            let max_speed = if lit || m.unlit >= 20.0 { 8.0 } else { 2.0 } * variation(m.individuality[1]) * sad;
            let max_force = 8.0 * variation(m.individuality[0]) * sad;
            // Steering: Begin → (region wander + seek | wander) → End.
            let mut accum = Vec3::ZERO;
            if let Some(region) = region {
                if !obb_contains(&region, self.motes[i].target, 0.0) { self.store_target(i, &region); }
                let previous = self.motes[i].inside;
                let counter = self.motes[i].counter;
                self.motes[i].counter -= 1;
                if counter <= 0 {
                    self.motes[i].counter = 4;
                    let m = &mut self.motes[i];
                    m.inside = obb_contains(&region, m.pos, m.radius);
                    if !previous && m.inside {
                        let mut d = Vec3::new(region[12], region[13], region[14]) - m.pos;
                        let n = d.length();
                        if n > 1.0 { d /= n; }
                        // Into the motion basis (rows are its axes).
                        m.wander = Vec3::new(m.basis.row(0).dot(d), m.basis.row(1).dot(d), m.basis.row(2).dot(d)).normalize_or(m.wander);
                    }
                }
                if self.motes[i].inside {
                    let radius = self.motes[i].radius;
                    accum += self.wander_force(i, 1.0, 1.0 + radius, 2.0, 1.0, max_speed) * (0.5 * 0.35);
                    let m = &self.motes[i];
                    accum += Self::seek_force(m, m.target, max_speed) * (0.5 * 0.65);
                    if (m.target - m.pos).length_squared() < 1.0 { self.store_target(i, &region); }
                } else {
                    let m = &self.motes[i];
                    accum += Self::seek_force(m, m.target, max_speed) * 0.5;
                }
            } else {
                let radius = self.motes[i].radius;
                accum += self.wander_force(i, 1.0, 1.0 + radius, 2.0, 1.0, max_speed) * 0.5;
            }
            let len = accum.length();
            let accel = accum * (max_force / len.max(0.0001)).min(1.0);
            let m = &mut self.motes[i];
            let mut vel = m.vel + accel * dt;
            let speed = vel.length();
            if speed > max_speed { vel *= max_speed / speed; }
            // Heading kept within 25°..165° of world up.
            let length = vel.length();
            if length > 1e-5 {
                let polar = (vel.y / length).clamp(-1.0, 1.0).acos();
                if !(0.436_332_3..=2.879_793_4).contains(&polar) {
                    let p = polar.clamp(0.436_332_3, 2.879_793_4);
                    let az = vel.x.atan2(vel.z);
                    vel = Vec3::new(az.sin() * p.sin(), p.cos(), az.cos() * p.sin()) * length;
                }
            }
            let before = m.pos;
            let travel = vel.length() * dt;
            if travel > 1e-5 {
                let reach = travel + (m.radius * 0.15).max(0.02);
                if let Some((_, normal)) = collide(before, vel.normalize() * reach) {
                    let d = vel.dot(normal);
                    if d < 0.0 { vel -= normal * d; }
                }
            }
            let next = before + vel * dt;
            if next.is_finite() && vel.is_finite() {
                m.pos = next;
                m.vel = vel;
            }
            let z = -vel.normalize_or_zero();
            if z.length_squared() > 1e-6 {
                let x = Vec3::Y.cross(z).normalize_or(Vec3::X);
                let y = z.cross(x).normalize_or(Vec3::Y);
                m.basis = Mat3::from_cols(x, y, z).transpose();
            }
            m.phase = (m.phase + dt * m.wing_speed) % TAU;
            // Near the viewer stays small, far away grows (0.08 → 0.32).
            let blend = (((before - viewer).length_squared() - 819.2) * 2f32.powi(-14)).clamp(0.0, 1.0);
            m.scale = (1.0 - blend) * 0.08 + blend * 0.32;
            if use_light { m.unlit = if lit { 0.0 } else { m.unlit + dt }; }
        }
    }

    pub fn draw(&mut self, gl: &GL, program: &GlProgram, cam: &Camera, env: &Environment, time: f32, size: (f32, f32)) -> u32 {
        if self.motes.is_empty() { return 0; }
        let mut data = Vec::with_capacity(self.motes.len() * INSTANCE);
        for m in &self.motes {
            let rows = [m.basis.row(0), m.basis.row(1)];
            for v in [m.pos, rows[0], rows[1]] { for c in v.to_array() { data.extend(c.to_le_bytes()); } }
            for c in Vec4::new(m.scale, 1.0, m.phase, 1.0).to_array() { data.extend(c.to_le_bytes()); }
        }
        if self.uniforms.is_none() {
            self.uniforms = ProgramUniforms::new(gl, program).ok();
        }
        let Some(uniforms) = self.uniforms.as_mut() else { return 0 };
        crate::gl::use_program(gl, Some(&program.program));
        program.bind_render_options(gl);
        uniforms.bind(gl, |kind, block| if kind == "PerFrameUniforms" { fill_frame(block, cam, env, time, size.0, size.1) });
        gl.bind_vertex_array(Some(&self.vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.instances));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, &data, GL::STREAM_DRAW);
        if !self.bound {
            for (_, name, loc) in &program.attribs {
                let (buffer, size, ty, norm, stride, offset, divisor) = match name.as_str() {
                    "a_position" => (&self.mesh, 3, GL::FLOAT, false, 24, 0, 0),
                    "a_uv0" => (&self.mesh, 2, GL::FLOAT, false, 24, 16, 0),
                    "a_userdata0" => (&self.instances, 3, GL::FLOAT, false, INSTANCE as i32, 0, 1),
                    "a_rotX" => (&self.instances, 3, GL::FLOAT, false, INSTANCE as i32, 12, 1),
                    "a_rotY" => (&self.instances, 3, GL::FLOAT, false, INSTANCE as i32, 24, 1),
                    "a_userdata2" => (&self.instances, 4, GL::FLOAT, false, INSTANCE as i32, 36, 1),
                    _ => continue,
                };
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                gl::attr(gl, *loc, size, ty, norm, stride, offset);
                gl.vertex_attrib_divisor(*loc, divisor);
            }
            gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&self.index));
            self.bound = true;
        }
        // Sky.exe sub_140F2CC40 fills a_color per instance from the mote's colour
        // table, initialised to Color::White (sub_140F321E0); the mesh's own
        // position-stream bytes are not a colour.
        if let Some((_, _, loc)) = program.attribs.iter().find(|(_, n, _)| n == "a_color") {
            gl.disable_vertex_attrib_array(*loc);
            gl.vertex_attrib4f(*loc, 1.0, 1.0, 1.0, 1.0);
        }
        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        gl.color_mask(true, true, true, false);
        gl.draw_elements_instanced_with_i32(GL::TRIANGLES, self.index_count, GL::UNSIGNED_INT, 0, self.motes.len() as i32);
        gl.color_mask(true, true, true, true);
        gl.bind_vertex_array(None);
        1
    }

    pub fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        for b in [&self.mesh, &self.index, &self.instances] { gl.delete_buffer(Some(b)); }
        if let Some(u) = self.uniforms { u.free(gl); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obb_contains_respects_inset() {
        let mut obb = [0.0; 16];
        obb[0] = 2.0; obb[5] = 1.0; obb[10] = 1.0;
        assert!(obb_contains(&obb, Vec3::new(1.5, 0.0, 0.0), 0.0));
        assert!(!obb_contains(&obb, Vec3::new(1.5, 0.0, 0.0), 1.0));
    }
}
