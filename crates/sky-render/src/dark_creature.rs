//! DarkCreature (krill): load, rail patrol, alert / chase / attack / return,
//! eye look smoothing and the ground spotlight.
//!
//! 移植自 县小威（XianXiaoWei）的 Sky_Map_Editor_0318
//! <https://github.com/XianXiaoWei/Sky_Map_Editor_0318>（逆向对象为 macOS 版 DarkCreature）：
//! dark-creature-{load,rail,state,motion,appear,combat,look,spotlight,detect}-runtime.ts、
//! creature-motion-runtime.ts（Motion.Seek）、creature-motion-rail-runtime.ts（Motion.FollowRail）、
//! rail.ts / rail-arc.ts（Catmull-Rom 轨道、最近点、弧长表）。常量取自其 docs/*-native.json。
//! 原代码遵循作者《禁止商用版权许可》，见 `licenses/Sky_Map_Editor_0318-LICENSE.md`。
//!
//! 本文件的修改（GUQI，2026-12）：TypeScript → Rust，原生内存偏移改为具名字段；
//! 材质与眼球模型按 PC 版 Sky.exe sub_1413ECA00 核对（Mesh + AvatarMaskBasicTex /
//! AttribSimpleGlow / UpNormal，眼球 SpUnitBall + UnlitColor）。
//! 编辑器适配：骨骼取模型静止姿态；没有事件链，载入即唤醒（与原项目预览一致）；
//! 光崽用“真实模式”的相机代替；音效、粒子、命中效果、CloudDrop 环境色未接入；
//! 警觉状态的转头用警觉瞬间的朝向加正弦摆动代替。

use glam::{Mat3, Mat4, Quat, Vec3, Vec4};

use crate::payload::{DarkCreatureData, RailData};

// dark-creature-motion-native.json / combat / spotlight / detect / lifecycle.
const APPEAR_HEIGHT: f32 = 7.5;
const SPEED_SMOOTH: f32 = -0.40269;
const FADE_DURATION: f32 = 3.0;
const TAU: f32 = 6.283185;
const RETURN_DURATION: f32 = 0.333;
const CHASE_WAVE: f32 = 20.0;
const CHASE_SMOOTH: f32 = -1.017047;
const CHASE_DURATION: f32 = 5.0;
const ATTACK_DURATION: f32 = 2.5;
const ATTACK_SPEED_LOW: f32 = 25.0;
const ATTACK_SPEED_HIGH: f32 = 12.5;
const RADIUS_RANGE: f32 = 10.0;
const RADIUS_LOCKED: f32 = 2.5;
const RAY_LENGTH: f32 = 25.0;
const GROUND_SMOOTH: f32 = -0.965366;
const LOOK_SMOOTH: f32 = -3.160817; // 0xc04a4ad1
const SPOT_PHASE: f32 = 0.174533; // 0x3e32b8c3, 10°
const NEAR_SQ: f32 = 16.0;
const TIP_NEAR_SQ: f32 = 9.0;
const OFFSET_NEAR_SQ: f32 = 225.0;
const AVATAR_BIAS: f32 = -0.0625;
const HIT_DISTANCE_SQ: f32 = 6.25;

/// Patrol / attack / idle palette, Color.Pow(2.2) of the literal colours (alpha kept).
fn palette(c: [f32; 4]) -> Vec4 { Vec4::new(c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2), c[3]) }
fn patrol_color() -> Vec4 { palette([0.7, 1.0, 0.8, 1.0]) }
fn attack_color() -> Vec4 { palette([1.0, 0.1, 0.02, 1.0]) }
const IDLE: Vec4 = Vec4::new(0.0, 0.0, 0.0, 1.0);

/// Catmull-Rom rail through Marker positions (rail.ts).
pub struct Rail {
    pts: Vec<Vec3>,
    looped: bool,
    length: f32,
}

impl Rail {
    fn new(data: &RailData) -> Option<Self> {
        if data.points.len() < 2 { return None; }
        let mut rail = Self { pts: data.points.iter().map(|p| Vec3::from_array(*p)).collect(), looped: data.looped, length: 0.0 };
        // OnLevelLoad: arc table of n×16 entries, 32 subdivisions each.
        let steps = rail.pts.len() * 16 * 32;
        let mut prev = rail.position(0.0);
        for i in 1..=steps {
            let p = rail.position(i as f32 / steps as f32);
            rail.length += (p - prev).length();
            prev = p;
        }
        (rail.length > 0.0 && rail.length.is_finite()).then_some(rail)
    }

    fn segment(&self, t: f32) -> (f32, [usize; 4]) {
        let n = self.pts.len();
        let mut t = t;
        if self.looped { t %= 1.0; if t < 0.0 { t += 1.0; } } else { t = t.clamp(0.0, 1.0); }
        let segments = if self.looped { n } else { n - 1 };
        let scaled = t * segments as f32;
        let mut i = (scaled as usize).min(n - 1);
        if !self.looped && i == n - 1 { i = n - 2; }
        let p0 = if self.looped { if i == 0 { n - 1 } else { i - 1 } } else { i.saturating_sub(1) };
        let p2 = if self.looped { if i == n - 1 { 0 } else { i + 1 } } else { i + 1 };
        let p3 = if self.looped { if i + 2 == n { 0 } else { (p2 + 1) % n } } else { (i + 2).min(n - 1) };
        (scaled - i as f32, [p0, i, p2, p3])
    }

    pub fn position(&self, t: f32) -> Vec3 {
        let (t, [i0, i1, i2, i3]) = self.segment(t);
        let (p0, p1, p2, p3) = (self.pts[i0], self.pts[i1], self.pts[i2], self.pts[i3]);
        let a = p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3;
        let b = p3 + p1 * 3.0 - p0 - p2 * 3.0;
        let d = p2 - p0;
        (p1 * 2.0 + (d + (a + b * t) * t) * t) * 0.5
    }

    fn tangent(&self, t: f32) -> Vec3 {
        let (t, [i0, i1, i2, i3]) = self.segment(t);
        let (p0, p1, p2, p3) = (self.pts[i0], self.pts[i1], self.pts[i2], self.pts[i3]);
        let a = p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3;
        let b = p3 + p1 * 3.0 - p0 - p2 * 3.0;
        (p2 - p0 + (a * 2.0 + b * (3.0 * t)) * t) * 0.5
    }

    /// Rail.GetNearestTime: nearest polyline segment, 16 spline samples, one Newton step.
    pub fn nearest(&self, eye: Vec3) -> f32 {
        let n = self.pts.len();
        let segments = n - 1 + usize::from(self.looped);
        let seg_dist = |a: Vec3, b: Vec3| {
            let s = b - a; let d = eye - a; let proj = s.dot(d);
            if proj <= 0.0 { return d.length_squared(); }
            let len = s.length_squared();
            if proj >= len { return (eye - b).length_squared(); }
            d.length_squared() - proj * proj / len
        };
        let (mut index, mut min) = (0, 1e9f32);
        for i in 0..segments {
            let d = seg_dist(self.pts[i], self.pts[(i + 1) % n]);
            if min >= d { min = d; index = i; }
        }
        let start = self.pts[index];
        let dir = self.pts[(index + 1) % n] - start;
        let proj = (dir.dot(eye - start) / dir.length_squared()).clamp(0.0, 1.0);
        if !proj.is_finite() { return 0.0; }
        if !self.looped && index == 0 && proj <= 0.0 { return 0.0; }
        if !self.looped && index == n - 2 && proj >= 1.0 { return 1.0; }
        let guess = (proj + index as f32) / segments as f32;
        let radius = 0.25 / segments as f32;
        let lower = guess - radius;
        let width = 2.0 * radius;
        let fract = |x: f32| x - x.floor();
        let (mut best, mut best_sq, mut best_delta) = (0.0, 1e9f32, Vec3::ZERO);
        for i in 0..16 {
            let raw = (i as f32 + 0.5) * width * 0.0625 + lower;
            let delta = eye - self.position(fract(raw));
            if delta.length_squared() < best_sq { best = raw; best_sq = delta.length_squared(); best_delta = delta; }
        }
        let old = fract(best);
        let tangent = self.tangent(old);
        let sq = tangent.length_squared();
        if sq > 0.0 {
            let len = sq.sqrt();
            best = fract(best + best_delta.dot(tangent) / len / len / segments as f32);
            if (eye - self.position(best)).length_squared() > best_sq { best = old; }
        }
        best
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State { Patrol = 0, Chase = 1, Attack = 2, Return = 3, Alert = 4 }

/// Everything one frame of the scene needs to draw a creature.
pub struct Frame {
    pub body: Mat4,
    pub eye: Mat4,
    pub eye_color: [f32; 4],
    /// Ground spotlight centre and radius.
    pub spot: Vec3,
    pub spot_radius: f32,
}

pub struct DarkCreature {
    pub object: u32,
    patrol: Rail,
    cooldown_rail: Rail,
    can_back: bool,
    cooldown_time: f32,
    wait_time: f32,
    bones: [Vec3; 5],
    // Motion (+0x60 position, +0xa0 velocity, +0xb4 speed, +0xc0 force).
    pos: Vec3,
    vel: Vec3,
    force: Vec3,
    speed: f32,
    speed_target: f32,
    basis: Mat3,
    sizes: Vec3,
    spawn: Vec3,
    height0: f32,
    // Flags and timers.
    awake: bool,
    appeared: bool,
    in_cooldown: bool,
    forward: bool,
    rail_time: f32,
    pub state: State,
    target_kind: u8,
    alert: bool,
    detect_enabled: bool,
    target: Vec3,
    t_chase: f32,
    t_return: f32,
    t_cooldown: f32,
    t_alert: f32,
    t_patrol: f32,
    attack_start: Vec3,
    attack_dest: Vec3,
    t_attack: f32,
    hit: bool,
    look: Quat,
    alert_look: Quat,
    spot: Vec3,
    spot_delta: Vec3,
    spot_radius: f32,
    time: f32,
    pub hits: u32,
}

/// Motion.Seek: weight × (dir × speed) − velocity.
fn seek(pos: Vec3, vel: Vec3, speed: f32, target: Vec3, weight: f32) -> Vec3 {
    let d = target - pos;
    let len = d.length();
    let dir = if len > 1e-5 { d / len } else { d };
    dir * speed * weight - vel
}

impl DarkCreature {
    pub fn new(d: &DarkCreatureData) -> Option<Self> {
        let m = Mat4::from_cols_array(&d.transform);
        let axes = [m.x_axis.truncate(), m.y_axis.truncate(), m.z_axis.truncate()];
        let sizes = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length()) * 1.5;
        let basis = if sizes.min_element() > 1e-4 {
            Mat3::from_cols(axes[0] / sizes.x * 1.5, axes[1] / sizes.y * 1.5, axes[2] / sizes.z * 1.5)
        } else { Mat3::IDENTITY };
        let pos = m.w_axis.truncate();
        let mut c = Self {
            object: d.object,
            patrol: Rail::new(&d.patrol)?,
            cooldown_rail: Rail::new(&d.cooldown)?,
            can_back: d.can_move_backwards,
            cooldown_time: d.cooldown_time,
            wait_time: d.wait_before_eye_open,
            bones: d.bones.map(Vec3::from_array),
            pos, vel: Vec3::ZERO, force: Vec3::ZERO, speed: 4.0, speed_target: 4.0,
            basis, sizes, spawn: pos, height0: pos.y,
            // No event chain in the editor: wake immediately (Rest ones rise first).
            awake: true,
            appeared: !d.start_in_rest,
            in_cooldown: false, forward: true, rail_time: 0.0,
            state: State::Patrol, target_kind: 0, alert: false, detect_enabled: false,
            target: Vec3::ZERO,
            t_chase: 0.0, t_return: 0.0, t_cooldown: 0.0, t_alert: 0.0, t_patrol: 0.0,
            attack_start: Vec3::ZERO, attack_dest: Vec3::ZERO, t_attack: 0.0, hit: false,
            look: Quat::IDENTITY, alert_look: Quat::IDENTITY,
            spot: pos, spot_delta: Vec3::ZERO, spot_radius: RADIUS_RANGE,
            time: 0.0, hits: 0,
        };
        c.switch_rail(false);
        Some(c)
    }

    /// Debug: position, state, rail time, spotlight.
    pub fn debug(&self) -> String {
        format!("#{} pos {:?} state {:?} rail {:.3} spot {:?} r {:.1}", self.object, self.pos.to_array(), self.state, self.rail_time, self.spot.to_array(), self.spot_radius)
    }

    fn rail(&self) -> &Rail { if self.in_cooldown { &self.cooldown_rail } else { &self.patrol } }

    /// Rail switch 0x10026d0f0: nearest time on the new rail, direction from heading.
    fn switch_rail(&mut self, cooldown: bool) {
        self.in_cooldown = cooldown;
        if cooldown { self.t_cooldown = 0.0; } else { self.t_patrol = 0.0; }
        let probe = self.pos + self.vel;
        let time = self.rail().nearest(probe) % 1.0;
        self.rail_time = time;
        if !self.can_back { self.forward = true; return; }
        let dir = |p: Vec3, sub: bool| { let v = if sub { p - self.pos } else { p }; let l = v.length(); if l > 1e-5 { v / l } else { v } };
        let f = dir(self.rail().position(time + 0.1), true);
        let b = dir(self.rail().position(time - 0.1), true);
        let h = dir(self.vel, false);
        self.forward = f.dot(h) > b.dot(h);
    }

    fn model(&self) -> Mat4 {
        let s = self.sizes * 0.125;
        Mat4::from_cols((self.basis.x_axis * s.x).extend(0.0), (self.basis.y_axis * s.y).extend(0.0),
            (self.basis.z_axis * s.z).extend(0.0), self.pos.extend(1.0))
    }

    fn bone(&self, model: &Mat4, i: usize) -> Vec3 { model.transform_point3(self.bones[i]) }

    fn reset_to_patrol(&mut self) {
        self.alert = false;
        self.t_chase = 0.0;
        self.t_return = 0.0;
        self.speed_target = 4.0;
        self.state = State::Patrol;
    }

    /// Detection 0x10026d410 (avatar only): near anchors, else spotlight cone; occlusion raises alert.
    fn detect(&mut self, model: &Mat4, avatar: Option<Vec3>, blocked: &mut dyn FnMut(Vec3, Vec3) -> bool) -> u8 {
        let Some(position) = avatar else { return 0 };
        let origin = self.bone(model, 4);
        let raise = Vec3::new(0.0, 15.0, 0.0);
        let (left, right, tip) = (self.bone(model, 1), self.bone(model, 2), self.bone(model, 3));
        let adjust = |n: f32| n + AVATAR_BIAS;
        let near = [(origin, NEAR_SQ), (left, NEAR_SQ), (right, NEAR_SQ), (tip, TIP_NEAR_SQ), (origin + raise, OFFSET_NEAR_SQ), (tip + raise, OFFSET_NEAR_SQ)]
            .iter().any(|(p, limit)| *limit >= adjust((position - *p).length_squared()));
        if !near {
            let metric = adjust((position - self.spot).length_squared());
            if !(self.spot_radius * self.spot_radius >= metric) {
                let toward = self.spot - origin;
                let tl = toward.length();
                let delta = position - origin;
                let len = delta.length();
                if 1e-4 > tl { return 0; }
                if len >= 1e-4 {
                    let cosine = self.spot_radius.atan2(tl).cos();
                    let dot = delta.dot(toward);
                    if !(tl > dot / tl) || !(dot / len / tl > cosine) { return 0; }
                }
            }
        }
        if blocked(origin, position - origin) {
            if self.target_kind == 1 { self.alert = true; }
            return 0;
        }
        self.alert = false;
        1
    }

    /// One frame: Alert, then Update (motion, look, spotlight).
    /// `ray(origin, delta) -> Option<t>` along the segment; `avatar` is the local player, if any.
    pub fn step(&mut self, dt: f32, avatar: Option<Vec3>, ray: &mut dyn FnMut(Vec3, Vec3) -> Option<f32>) -> Frame {
        let dt = dt.clamp(0.0001, 0.266);
        self.time += dt;
        let model = self.model();
        // --- Alert (0x10026d2a0) ---
        if self.awake && self.appeared {
            if self.in_cooldown {
                self.t_cooldown += dt;
                if self.t_cooldown > self.cooldown_time { self.switch_rail(false); }
            }
            if self.state != State::Attack {
                let previous = self.alert;
                let mut blocked = |o: Vec3, d: Vec3| ray(o, d).is_some();
                let result = if !self.in_cooldown && self.detect_enabled && self.state != State::Return {
                    self.detect(&model, avatar, &mut blocked)
                } else { 0 };
                self.target_kind = result;
                if !previous && self.alert {
                    self.t_alert = 10.0;
                    self.alert_look = self.look;
                    self.t_chase = 0.0;
                    self.speed_target = 0.0;
                    self.vel *= 0.1;
                    self.state = State::Alert;
                }
            }
        }
        // --- Motion phase ---
        self.force = Vec3::ZERO;
        self.detect_enabled = false;
        let mut color = IDLE;
        if self.target_kind == 1 { if let Some(a) = avatar { self.target = a; } }
        if !self.awake {
            self.force += seek(self.pos, self.vel, self.speed, self.spawn, 1.0);
            self.appeared = false;
        } else if !self.appeared {
            // Appear 0x100270010: rise 7.5 m, then join the patrol rail.
            if self.pos.y - self.height0 > APPEAR_HEIGHT {
                self.switch_rail(false);
                self.appeared = true;
            } else {
                self.force += seek(self.pos, self.vel, self.speed, self.pos + Vec3::Y, 1.0);
            }
        } else {
            let transition = |c: &mut Self| if c.target_kind != 0 { c.speed_target = 0.1; c.state = State::Chase; };
            match self.state {
                State::Alert => {
                    self.t_alert -= dt;
                    if self.t_alert <= 0.0 {
                        self.alert = false; self.t_chase = 0.0; self.t_return = 0.0; self.speed_target = 4.0; self.state = State::Patrol;
                    }
                    color = patrol_color();
                    self.detect_enabled = true;
                    transition(self);
                }
                State::Patrol => {
                    if !self.in_cooldown {
                        if self.wait_time > self.t_patrol {
                            self.t_patrol += dt;
                            let remaining = self.wait_time - self.t_patrol;
                            if FADE_DURATION > remaining {
                                let ratio = (remaining / FADE_DURATION).clamp(0.0, 1.0);
                                let wave = ((ratio * 5.0 * TAU).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                                let p = patrol_color();
                                color = p + (color - p) * wave;
                            }
                        } else {
                            color = patrol_color();
                            self.detect_enabled = true;
                        }
                    }
                    // Motion.FollowRail 0x10062e300.
                    let rail = self.rail();
                    let mut step = self.speed / rail.length * dt;
                    if !self.forward { step = -step; }
                    let mut next = step + self.rail_time;
                    next = if rail.looped { next % 1.0 } else { next.clamp(0.0, 1.0) };
                    let target = rail.position(next);
                    let diff = target - self.pos;
                    if diff.length_squared() > 0.0 {
                        self.rail_time = next;
                        let len = diff.length();
                        let dir = if len > 1e-5 { diff / len } else { diff };
                        self.force += dir * self.speed - self.vel;
                    }
                    transition(self);
                }
                State::Return => {
                    self.force += seek(self.pos, self.vel, self.speed, self.pos + self.vel, 1.0);
                    self.t_return += dt;
                    if self.t_return > RETURN_DURATION {
                        self.switch_rail(true);
                        self.reset_to_patrol();
                    }
                }
                State::Attack => {
                    self.attack(dt, avatar);
                    color = attack_color();
                    self.detect_enabled = true;
                }
                State::Chase => {
                    if self.target_kind == 1 && avatar.is_none() { self.target_kind = 0; }
                    self.chase(dt, &model);
                    let ratio = (self.t_chase / 5.0).clamp(0.0, 1.0);
                    let wave = ((ratio * ratio * CHASE_WAVE * TAU).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                    let a = attack_color();
                    color = a + (IDLE - a) * wave;
                    self.detect_enabled = true;
                }
            }
        }
        // Integration.
        let smoothing = (1.0 - (dt * SPEED_SMOOTH).exp()).clamp(0.0, 1.0);
        self.speed = smoothing * self.speed_target + (1.0 - smoothing) * self.speed;
        let mut vel = self.force * dt + self.vel;
        let len = vel.length();
        vel *= (self.speed / len.max(1e-4)).min(1.0);
        self.vel = vel;
        self.pos += vel * dt;
        if vel.length_squared() > 0.5 {
            let z = -vel.normalize();
            let mut up = Vec3::Y;
            if (-z).dot(up).abs() > 0.999 { up = Vec3::NEG_Z; }
            let x = up.cross(z).normalize_or(Vec3::X);
            let y = z.cross(x).normalize_or(Vec3::Y);
            self.basis = Mat3::from_cols(x, y, z);
        }
        let body = self.model();
        // --- Look (0x10026e7da) ---
        let head = self.bone(&body, 4);
        let target = if self.state == State::Alert {
            self.alert_look * Quat::from_rotation_y(((self.time).sin() * 30.0).to_radians() * 0.5)
        } else {
            let d = if self.state == State::Chase { self.target - head } else { self.vel };
            let d = d.normalize_or(Vec3::Z);
            let mut up = Vec3::Y;
            if (-d).dot(up).abs() > 0.999 { up = Vec3::NEG_Z; }
            let side = up.cross(d).normalize_or(Vec3::X);
            let vertical = d.cross(side).normalize_or(Vec3::Y);
            Quat::from_mat3(&Mat3::from_cols(side, vertical, d))
        };
        let weight = 1.0 - (dt * LOOK_SMOOTH).exp();
        self.look = self.look.slerp(target, weight).normalize();
        let s = self.sizes * 0.4;
        let eye = Mat4::from_cols((body.x_axis.truncate().normalize_or_zero() * s.x).extend(0.0),
            (body.y_axis.truncate().normalize_or_zero() * s.y).extend(0.0),
            (body.z_axis.truncate().normalize_or_zero() * s.z).extend(0.0), head.extend(1.0));
        // --- Spotlight (0x10026eda3) ---
        let (side, fwd) = if self.state == State::Chase {
            let d = (self.target - head).normalize_or(Vec3::Z);
            let forward = -d;
            let mut up = Vec3::Y;
            if d.dot(up).abs() > 0.999 { up = Vec3::NEG_Z; }
            (up.cross(forward).normalize_or(Vec3::X), forward)
        } else {
            let q = self.look * Quat::from_rotation_x(SPOT_PHASE + std::f32::consts::PI);
            (q * Vec3::X, q * Vec3::Z)
        };
        let dir = -fwd;
        let (sin, cos) = self.time.sin_cos();
        let offset_side = side * sin * 5.0;
        let old = self.spot;
        match self.target_kind {
            0 => {
                let hit = ray(head, dir * RAY_LENGTH).map(|t| head + dir * RAY_LENGTH * t);
                let point = hit.unwrap_or(fwd * -25.0 + head + offset_side - fwd * cos * 5.0);
                let desired = offset_side + dir * cos * 5.0 + point;
                let w = (1.0 - (dt * GROUND_SMOOTH).exp()).clamp(0.0, 1.0);
                self.spot = desired * w + self.spot * (1.0 - w);
            }
            _ => { if let Some(a) = avatar { self.spot = a; } }
        }
        self.spot_delta = self.spot - old;
        let progress = (self.t_chase / 5.0).clamp(0.0, 1.0);
        self.spot_radius = progress * RADIUS_LOCKED + (1.0 - progress) * RADIUS_RANGE;
        Frame { body, eye, eye_color: color.to_array(), spot: self.spot, spot_radius: self.spot_radius }
    }

    /// Chase 0x1002703d0: hover toward the spotlight, then commit to an attack.
    fn chase(&mut self, dt: f32, model: &Mat4) {
        if self.target_kind == 0 { self.reset_to_patrol(); return; }
        let head = self.bone(model, 4);
        let mut d = self.spot - head;
        d.y = 0.0;
        let d = d.normalize_or_zero();
        let target = d * 0.25 + self.pos + Vec3::Y;
        self.force += seek(self.pos, self.vel, self.speed, target, 1.0);
        let w = (1.0 - (dt * CHASE_SMOOTH).exp()).clamp(0.0, 1.0);
        self.vel.x *= 1.0 - w;
        self.vel.z *= 1.0 - w;
        self.t_chase += dt;
        if self.t_chase > CHASE_DURATION {
            self.attack_start = self.pos;
            self.t_attack = 0.0;
            self.hit = false;
            self.speed = 25.0;
            self.speed_target = 25.0;
            self.state = State::Attack;
        }
    }

    /// Attack 0x100270960: dive at the predicted spot, overshoot upward after the hit.
    fn attack(&mut self, dt: f32, avatar: Option<Vec3>) {
        let force = if self.hit {
            let mut d = self.attack_dest - self.attack_start;
            d.y = 0.0;
            let d = d.normalize_or_zero();
            let target = self.attack_dest + d * 100.0 + Vec3::new(0.0, 50.0, 0.0);
            let phase = self.t_attack / ATTACK_DURATION - 0.5;
            let w = (phase + phase).clamp(0.0, 1.0);
            self.speed_target = w * ATTACK_SPEED_HIGH + (1.0 - w) * ATTACK_SPEED_LOW;
            seek(self.pos, self.vel, self.speed, target, 1.0) * self.speed_target
        } else {
            self.attack_dest = self.spot + self.spot_delta * (25.0 * dt) - Vec3::new(0.0, 0.5, 0.0);
            seek(self.pos, self.vel, self.speed, self.attack_dest, 1.0) * 25.0
        };
        self.force += force;
        let vel = self.force * dt + self.vel;
        let next = vel * (self.speed / vel.length().max(1e-4)).min(1.0) * dt + self.pos;
        if ATTACK_DURATION > (self.attack_dest - next).length_squared() && !self.hit {
            if avatar.is_some_and(|a| HIT_DISTANCE_SQ > (a - self.attack_dest).length_squared()) { self.hits += 1; }
            self.hit = true;
        }
        self.t_attack += dt;
        if self.t_attack > ATTACK_DURATION {
            self.speed_target = 12.5;
            self.state = State::Return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> RailData {
        RailData { points: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 0.0, 10.0], [0.0, 0.0, 10.0]], looped: true }
    }

    #[test]
    fn rail_passes_through_control_points_and_finds_nearest() {
        let r = Rail::new(&square()).unwrap();
        assert!((r.position(0.25) - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-4);
        let t = r.nearest(Vec3::new(10.0, 3.0, 0.0));
        assert!((t - 0.25).abs() < 0.01, "{t}");
        assert!(r.length > 30.0 && r.length < 45.0);
    }

    #[test]
    fn creature_patrols_without_a_player() {
        let data = DarkCreatureData {
            object: 1, transform: Mat4::from_scale(Vec3::splat(2.0)).to_cols_array(),
            start_in_rest: false, can_move_backwards: false, cooldown_time: 5.0, wait_before_eye_open: 1.0,
            patrol: square(), cooldown: square(), bones: [[0.0; 3]; 5],
        };
        let mut c = DarkCreature::new(&data).unwrap();
        let start = c.pos;
        for _ in 0..300 { c.step(1.0 / 60.0, None, &mut |_, _| None); }
        assert_eq!(c.state, State::Patrol);
        assert!((c.pos - start).length() > 1.0);
        assert!(c.pos.is_finite());
    }
}
