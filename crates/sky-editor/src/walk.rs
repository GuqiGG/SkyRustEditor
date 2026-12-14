//! Walk mode (真实模式): a simple first-person character with gravity and
//! collision against the baked terrain, static opaque models and placed nodes.
//!
//! Collision: world-space triangles bucketed in a uniform XZ grid; rays only
//! test the triangles of the cells they cross. The character is a vertical
//! capsule approximated by rays: down-rays for the ground (steps up to
//! `STEP`), forward rays at knee and chest height for walls (slide along the
//! wall), an up-ray for ceilings.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use sky_core::scene_edits::{BLOCK_INDICES, BLOCK_VERTICES};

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
pub(crate) const MAX_SLOPE_NY: f32 = 0.6;

#[derive(Default)]
pub struct CollisionWorld {
    level: TriangleGrid,
    source_owners: Vec<u32>,
    source_overrides: std::collections::HashSet<u32>,
    edited_level: TriangleGrid,
    terrain: TriangleGrid,
    clay: TriangleGrid,
    blocks: TriangleGrid,
}

#[derive(Default)]
struct TriangleGrid {
    tris: Vec<[Vec3; 3]>,
    grid: HashMap<(i32, i32), Vec<u32>>,
}

fn cell(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl CollisionWorld {
    pub fn clear(&mut self) {
        self.level.clear();
        self.source_owners.clear();
        self.source_overrides.clear();
        self.edited_level.clear();
        self.terrain.clear();
        self.clay.clear();
        self.blocks.clear();
    }

    pub fn triangle_count(&self) -> usize {
        let suppressed = self.source_owners.iter().filter(|id| self.source_overrides.contains(id)).count();
        self.level.tris.len() - suppressed + self.edited_level.tris.len() + self.terrain.tris.len() + self.clay.tris.len() + self.blocks.tris.len()
    }

    pub fn add_source_mesh(&mut self, index: u32, triangles: impl Iterator<Item = [Vec3; 3]>) {
        for triangle in triangles {
            if self.level.add(triangle) { self.source_owners.push(index); }
        }
    }

    pub fn clear_source_overrides(&mut self) {
        self.source_overrides.clear();
        self.edited_level.clear();
    }

    pub fn add_source_override(&mut self, index: u32, triangles: impl Iterator<Item = [Vec3; 3]>) {
        self.source_overrides.insert(index);
        for triangle in triangles { self.edited_level.add(triangle); }
    }

    pub fn set_blocks(&mut self, positions: &[[f32; 3]]) {
        self.blocks.clear();
        for &position in positions {
            let origin = Vec3::from_array(position);
            for tri in BLOCK_INDICES.chunks_exact(3) {
                let corner = |index: usize| origin + Vec3::from_array(BLOCK_VERTICES[tri[index] as usize]);
                self.blocks.add([corner(0), corner(1), corner(2)]);
            }
        }
    }

    pub fn add_edit_block(&mut self, transform: Mat4) {
        for tri in BLOCK_INDICES.chunks_exact(3) {
            let corner = |index: usize| transform.transform_point3(Vec3::from_array(BLOCK_VERTICES[tri[index] as usize]));
            self.blocks.add([corner(0), corner(1), corner(2)]);
        }
    }

    pub fn add_terrain_copy(&mut self, triangles: impl Iterator<Item = [Vec3; 3]>) {
        for triangle in triangles {
            self.blocks.add(triangle);
        }
    }

    pub fn set_terrain(&mut self, vertices: &[u8], indices: &[u32]) {
        self.terrain.clear();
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
            self.terrain.add([pos(t[0]), pos(t[1]), pos(t[2])]);
        }
    }

    /// Nearest hit of the segment `o → o + d` (distance along d, 0..1 of its
    /// length) with the triangle normal facing the ray origin side.
    pub fn raycast(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        let source = self.level.raycast_filtered(o, d, |i| {
            self.source_overrides.is_empty() || self.source_owners.get(i).is_none_or(|id| !self.source_overrides.contains(id))
        });
        source.into_iter().chain(
            [&self.edited_level, &self.terrain, &self.clay, &self.blocks].into_iter()
                .filter_map(|grid| grid.raycast(o, d)),
        )
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub fn terrain_hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        [self.terrain.raycast(o, d), self.clay_hit(o, d)].into_iter().flatten()
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub fn clay_hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        self.clay.raycast(o, d)
    }

    pub fn set_clay(&mut self, triangles: impl Iterator<Item = [Vec3; 3]>) {
        self.clay.clear();
        for triangle in triangles { self.clay.add(triangle); }
    }
}

impl TriangleGrid {
    fn clear(&mut self) {
        self.tris.clear();
        self.grid.clear();
    }

    fn add(&mut self, t: [Vec3; 3]) -> bool {
        let n = (t[1] - t[0]).cross(t[2] - t[0]);
        if n.length_squared() < 1e-10 {
            return false;
        }
        let i = self.tris.len() as u32;
        let lo = t[0].min(t[1]).min(t[2]);
        let hi = t[0].max(t[1]).max(t[2]);
        // Huge triangles (sky domes, sea planes) would fill thousands of cells.
        if (hi.x - lo.x) > 2000.0 || (hi.z - lo.z) > 2000.0 {
            return false;
        }
        self.tris.push(t);
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.z)..=cell(hi.z) {
                self.grid.entry((x, z)).or_default().push(i);
            }
        }
        true
    }

    fn raycast(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        self.raycast_filtered(o, d, |_| true)
    }

    fn raycast_filtered(&self, o: Vec3, d: Vec3, include: impl Fn(usize) -> bool) -> Option<(f32, Vec3)> {
        if self.tris.is_empty() {
            return None;
        }
        let end = o + d;
        let lo = o.min(end);
        let hi = o.max(end);
        let mut best: Option<(f32, Vec3)> = None;
        let mut seen = std::collections::HashSet::new();
        for x in cell(lo.x)..=cell(hi.x) {
            for z in cell(lo.z)..=cell(hi.z) {
                let Some(list) = self.grid.get(&(x, z)) else { continue };
                for &i in list {
                    if !seen.insert(i) || !include(i as usize) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_collision_follows_move_delete_and_undo() {
        let mut world = CollisionWorld::default();
        let floor = |x| [Vec3::new(x - 1.0, 0.0, -1.0), Vec3::new(x + 1.0, 0.0, -1.0), Vec3::new(x, 0.0, 1.0)];
        let hit = |world: &CollisionWorld, x| world.raycast(Vec3::new(x, 1.0, 0.0), -2.0 * Vec3::Y).is_some();
        world.add_source_mesh(1, [[Vec3::ZERO; 3], floor(0.0)].into_iter());
        world.add_source_mesh(2, std::iter::once(floor(8.0)));
        assert!(hit(&world, 0.0) && hit(&world, 8.0));

        world.add_source_override(1, std::iter::once(floor(16.0)));
        assert!(!hit(&world, 0.0) && hit(&world, 8.0) && hit(&world, 16.0));
        assert_eq!(world.triangle_count(), 2);

        world.clear_source_overrides();
        world.add_source_override(1, std::iter::empty());
        assert!(!hit(&world, 0.0) && hit(&world, 8.0) && !hit(&world, 16.0));
        assert_eq!(world.triangle_count(), 1);

        world.clear_source_overrides();
        assert!(hit(&world, 0.0) && hit(&world, 8.0) && !hit(&world, 16.0));
        assert_eq!(world.triangle_count(), 2);
    }

    #[test]
    fn elevated_ground_supports_landing_without_base_terrain() {
        let mut world = CollisionWorld::default();
        world.add_terrain_copy(std::iter::once([Vec3::new(-3.0, 8.0, -3.0), Vec3::new(3.0, 8.0, -3.0), Vec3::new(0.0, 8.0, 3.0)]));
        let mut walker = Walker::new(Vec3::new(1.0, EYE + 10.0, 0.25));
        for _ in 0..60 {
            walker.step(&world, Vec3::ZERO, false, false, 1.0 / 60.0);
        }
        assert!(walker.grounded() && (walker.feet.y - 8.0).abs() < 1e-5);
    }

    #[test]
    fn placed_block_stops_walk_and_supports_landing_until_removed() {
        let mut world = CollisionWorld::default();
        world.level.add([Vec3::new(-8.0, 0.0, -8.0), Vec3::new(8.0, 0.0, -8.0), Vec3::new(0.0, 0.0, 8.0)]);
        world.set_blocks(&[[0.0, 0.0, 0.0]]);
        let mut walker = Walker::spawn(&world, Vec3::new(-2.0, EYE, 0.0), None);
        for _ in 0..60 {
            walker.step(&world, Vec3::X, false, false, 1.0 / 60.0);
        }
        assert!((-1.0..=-0.8).contains(&walker.feet.x), "{:?}", walker.feet);
        let mut falling = Walker::new(Vec3::Y * (EYE + 2.0));
        for _ in 0..60 {
            falling.step(&world, Vec3::ZERO, false, false, 1.0 / 60.0);
        }
        assert!(falling.grounded() && (falling.feet.y - 1.0).abs() < 1e-5);
        world.set_blocks(&[]);
        for _ in 0..60 {
            falling.step(&world, Vec3::ZERO, false, false, 1.0 / 60.0);
        }
        assert!(falling.grounded() && falling.feet.y.abs() < 1e-5);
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

    pub fn grounded(&self) -> bool {
        self.grounded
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
