//! Walk mode (真实模式): a simple first-person character with gravity and
//! collision against the level geometry (baked terrain + static opaque
//! models), instead of the free-fly camera.
//!
//! Collision: world-space triangles bucketed in a uniform XZ grid; rays only
//! test the triangles of the cells they cross. The character is a vertical
//! capsule approximated by rays: down-rays for the ground (steps up to
//! `STEP`), forward rays at knee and chest height for walls (slide along the
//! wall), an up-ray for ceilings.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

const CELL: f32 = 4.0;
const RADIUS: f32 = 0.35;
const HEIGHT: f32 = 1.6;
const EYE: f32 = 1.5;
const STEP: f32 = 0.5;
const GRAVITY: f32 = 20.0;
const WALK: f32 = 5.0;
const RUN: f32 = 9.0;
const JUMP: f32 = 7.0;
/// Ground steeper than this (normal.y) cannot be stood on.
const MAX_SLOPE_NY: f32 = 0.6;

#[derive(Default)]
pub struct CollisionWorld {
    tris: Vec<[Vec3; 3]>,
    grid: HashMap<(i32, i32), Vec<u32>>,
}

fn cell(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl CollisionWorld {
    pub fn clear(&mut self) {
        self.tris.clear();
        self.grid.clear();
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    fn add(&mut self, t: [Vec3; 3]) {
        let n = (t[1] - t[0]).cross(t[2] - t[0]);
        if n.length_squared() < 1e-10 {
            return;
        }
        let i = self.tris.len() as u32;
        let lo = t[0].min(t[1]).min(t[2]);
        let hi = t[0].max(t[1]).max(t[2]);
        // Huge triangles (sky domes, sea planes) would fill thousands of cells.
        if (hi.x - lo.x) > 2000.0 || (hi.z - lo.z) > 2000.0 {
            return;
        }
        self.tris.push(t);
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.z)..=cell(hi.z) {
                self.grid.entry((x, z)).or_default().push(i);
            }
        }
    }

    /// Baked terrain: 36-byte vertices, position = 3 × f32 at offset 0.
    pub fn add_terrain(&mut self, vertices: &[u8], indices: &[u32]) {
        let pos = |i: u32| {
            let o = i as usize * 36;
            let f = |k: usize| f32::from_le_bytes(vertices[o + k * 4..o + k * 4 + 4].try_into().unwrap());
            Vec3::new(f(0), f(1), f(2))
        };
        let n = vertices.len() / 36;
        for t in indices.chunks_exact(3) {
            if t.iter().any(|&i| i as usize >= n) {
                continue;
            }
            self.add([pos(t[0]), pos(t[1]), pos(t[2])]);
        }
    }

    /// A mesh instance: 16-byte position stream (3 × f32 + colour).
    pub fn add_mesh(&mut self, positions: &[u8], indices: &[u32], model: &Mat4) {
        let n = positions.len() / 16;
        let pos = |i: u32| {
            let o = i as usize * 16;
            let f = |k: usize| f32::from_le_bytes(positions[o + k * 4..o + k * 4 + 4].try_into().unwrap());
            model.transform_point3(Vec3::new(f(0), f(1), f(2)))
        };
        for t in indices.chunks_exact(3) {
            if t.iter().any(|&i| i as usize >= n) {
                continue;
            }
            self.add([pos(t[0]), pos(t[1]), pos(t[2])]);
        }
    }

    /// Nearest hit of the segment `o → o + d` (distance along d, 0..1 of its
    /// length) with the triangle normal facing the ray origin side.
    pub fn raycast(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        let end = o + d;
        let lo = o.min(end);
        let hi = o.max(end);
        let mut best: Option<(f32, Vec3)> = None;
        let mut seen = std::collections::HashSet::new();
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.z)..=cell(hi.z) {
                let Some(list) = self.grid.get(&(x, z)) else { continue };
                for &i in list {
                    if !seen.insert(i) {
                        continue;
                    }
                    let [a, b, c] = self.tris[i as usize];
                    // Möller–Trumbore, both faces.
                    let e1 = b - a;
                    let e2 = c - a;
                    let p = d.cross(e2);
                    let det = e1.dot(p);
                    if det.abs() < 1e-9 {
                        continue;
                    }
                    let inv = 1.0 / det;
                    let s = o - a;
                    let u = s.dot(p) * inv;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = s.cross(e1);
                    let v = d.dot(q) * inv;
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let t = e2.dot(q) * inv;
                    if (0.0..=1.0).contains(&t) && best.map_or(true, |(bt, _)| t < bt) {
                        let mut n = e1.cross(e2).normalize();
                        if n.dot(d) > 0.0 {
                            n = -n;
                        }
                        best = Some((t, n));
                    }
                }
            }
        }
        best
    }
}

/// The walking character (feet position, velocity).
pub struct Walker {
    pub feet: Vec3,
    vel: Vec3,
    grounded: bool,
}

impl Walker {
    pub fn new(eye: Vec3) -> Self {
        Self { feet: eye - Vec3::Y * EYE, vel: Vec3::ZERO, grounded: false }
    }

    /// Start on the ground under `eye` (or at `fallback` when nothing is below).
    pub fn spawn(world: &CollisionWorld, eye: Vec3, fallback: Option<Vec3>) -> Self {
        let ground = |p: Vec3| world.raycast(p + Vec3::Y * 2.0, Vec3::NEG_Y * 6000.0).map(|(t, _)| p + Vec3::Y * 2.0 - Vec3::Y * 6000.0 * t);
        let feet = ground(eye).or_else(|| fallback.and_then(ground)).or(fallback).unwrap_or(eye - Vec3::Y * EYE);
        Self { feet, vel: Vec3::ZERO, grounded: false }
    }

    pub fn eye(&self) -> Vec3 {
        self.feet + Vec3::Y * EYE
    }

    /// One physics step. `wish` = horizontal input direction (unit or zero).
    pub fn step(&mut self, world: &CollisionWorld, wish: Vec3, run: bool, jump: bool, dt: f32) {
        let dt = dt.min(0.05);
        let speed = if run { RUN } else { WALK };
        // Horizontal velocity follows input directly (responsive, like Sky).
        let target = wish * speed;
        let blend = if self.grounded { 1.0 } else { (dt * 4.0).min(1.0) };
        self.vel.x += (target.x - self.vel.x) * blend;
        self.vel.z += (target.z - self.vel.z) * blend;
        if jump && self.grounded {
            self.vel.y = JUMP;
            self.grounded = false;
        }
        self.vel.y = (self.vel.y - GRAVITY * dt).max(-50.0);

        // Horizontal move with wall sliding (two passes).
        let mut mv = Vec3::new(self.vel.x, 0.0, self.vel.z) * dt;
        for _ in 0..2 {
            let len = mv.length();
            if len < 1e-6 {
                break;
            }
            let dir = mv / len;
            let mut blocked: Option<Vec3> = None;
            for h in [STEP + 0.05, HEIGHT * 0.5, HEIGHT - 0.1] {
                let o = self.feet + Vec3::Y * h;
                if let Some((t, n)) = world.raycast(o, dir * (len + RADIUS)) {
                    // Only near-vertical surfaces block sideways motion.
                    if n.y.abs() < MAX_SLOPE_NY && t * (len + RADIUS) < len + RADIUS {
                        blocked = Some(Vec3::new(n.x, 0.0, n.z).normalize_or_zero());
                        break;
                    }
                }
            }
            match blocked {
                Some(n) => {
                    // Remove the component into the wall, keep sliding along it.
                    mv -= n * mv.dot(n);
                    let into = Vec3::new(self.vel.x, 0.0, self.vel.z).dot(n);
                    if into < 0.0 {
                        self.vel.x -= n.x * into;
                        self.vel.z -= n.z * into;
                    }
                }
                None => {
                    self.feet += mv;
                    break;
                }
            }
        }

        // Vertical: ceiling, then ground (snap up steps, land on floors).
        let dy = self.vel.y * dt;
        if dy > 0.0 {
            if let Some((t, _)) = world.raycast(self.feet + Vec3::Y * HEIGHT, Vec3::Y * dy) {
                self.feet.y += dy * t;
                self.vel.y = 0.0;
            } else {
                self.feet.y += dy;
            }
            self.grounded = false;
        } else {
            let reach = STEP - dy + 0.05;
            match world.raycast(self.feet + Vec3::Y * STEP, Vec3::NEG_Y * reach) {
                Some((t, n)) if n.y >= MAX_SLOPE_NY => {
                    self.feet.y = self.feet.y + STEP - t * reach;
                    self.vel.y = 0.0;
                    self.grounded = true;
                }
                Some((t, n)) => {
                    // Too steep: slide down the slope.
                    let ground = self.feet.y + STEP - t * reach;
                    self.feet.y = self.feet.y.max(ground) + dy * 0.2;
                    self.feet += Vec3::new(n.x, 0.0, n.z) * dt * 4.0;
                    self.grounded = false;
                }
                None => {
                    self.feet.y += dy;
                    self.grounded = false;
                }
            }
        }
        // Safety net: fell out of the world.
        if self.feet.y < -2000.0 {
            self.vel = Vec3::ZERO;
        }
    }
}
