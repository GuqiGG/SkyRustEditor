//! Fly camera (Y-up). Input handling lives in the editor; this is pure math.

use glam::{Mat4, Quat, Vec3, Vec4};

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub position: Vec3,
    /// Radians; 0 looks down −Z, positive turns right.
    pub yaw: f32,
    /// Radians; positive looks up.
    pub pitch: f32,
    /// Radians; bank about the view direction (positive tilts the horizon
    /// clockwise on screen, i.e. the camera rolls right).
    pub roll: f32,
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
    pub aspect: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { position: Vec3::new(0.0, 50.0, 100.0), yaw: 0.0, pitch: -0.2, roll: 0.0, fov_y: 60f32.to_radians(), near: 0.25, far: 8000.0, aspect: 16.0 / 9.0 }
    }
}

impl Camera {
    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, -cy * cp)
    }
    pub fn right(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        Vec3::new(cy, 0.0, sy)
    }
    pub fn up(&self) -> Vec3 {
        self.right().cross(self.forward())
    }
    pub fn view(&self) -> Mat4 {
        let f = self.forward();
        let up = if self.roll == 0.0 { Vec3::Y } else { Quat::from_axis_angle(f, self.roll) * Vec3::Y };
        Mat4::look_to_rh(self.position, f, up)
    }
    /// OpenGL clip space (−1..1 depth) for the editor's own passes.
    pub fn proj_gl(&self) -> Mat4 {
        Mat4::perspective_rh_gl(self.fov_y, self.aspect, self.near, self.far)
    }
    pub fn view_proj_gl(&self) -> Mat4 {
        self.proj_gl() * self.view()
    }
    /// The engine's projection: reversed Z with an infinite far plane in
    /// Vulkan clip space (depth 1 at `near`, 0 at infinity). Official cloud
    /// shaders linearise depth as `zNear / depth`, so the scene must use it.
    pub fn proj_vulkan_reverse(&self) -> Mat4 {
        Mat4::perspective_infinite_reverse_rh(self.fov_y, self.aspect, self.near)
    }
    /// The same projection expressed in GL clip space (z' = 2z − w), so the
    /// depth buffer stores exactly the engine's depth values.
    pub fn view_proj_reverse_gl(&self) -> Mat4 {
        let p = self.proj_vulkan_reverse();
        let t = Mat4::from_cols(Vec4::new(1.0, 0.0, 0.0, 0.0), Vec4::new(0.0, 1.0, 0.0, 0.0), Vec4::new(0.0, 0.0, 2.0, 0.0), Vec4::new(0.0, 0.0, -1.0, 1.0));
        t * p * self.view()
    }
    /// World-space ray through a point in normalised device coords (−1..1, y up).
    pub fn ray(&self, ndc_x: f32, ndc_y: f32) -> Vec3 {
        let inv = self.view_proj_gl().inverse();
        let a = inv * Vec4::new(ndc_x, ndc_y, -1.0, 1.0);
        let b = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        ((b.truncate() / b.w) - (a.truncate() / a.w)).normalize()
    }
    pub fn look_at(&mut self, target: Vec3) {
        let d = (target - self.position).normalize_or_zero();
        if d == Vec3::ZERO {
            return;
        }
        self.pitch = d.y.clamp(-1.0, 1.0).asin();
        self.yaw = d.x.atan2(-d.z);
    }
}

const BODYCAM_ZOOM_DEFAULT: f32 = 1.5;

/// Walk-camera motion layered over a collision-controlled eye position.
#[derive(Debug, Default)]
pub struct BodycamMotion {
    pending_yaw: f32,
    pending_pitch: f32,
    turn_roll: f32,
    gait_speed: f32,
    gait_phase: f32,
    run_variation_phase: f32,
    zoom_enabled: bool,
    zoom_trim: f32,
    zoom_amount: f32,
}

impl BodycamMotion {
    /// Queue the signed changes in yaw and pitch, in radians.
    pub fn queue_look(&mut self, yaw_delta: f32, pitch_delta: f32) {
        self.pending_yaw += yaw_delta;
        self.pending_pitch += pitch_delta;
    }

    /// Advance the view heading before using it for movement. Reduced motion
    /// applies aim immediately and clears the transient turn bank.
    pub fn update_look(&mut self, camera: &mut Camera, dt: f32, reduced_motion: bool) {
        const PITCH_LIMIT: f32 = 1.55;
        const ANGLE_EPS: f32 = 0.0001;
        const MAX_TURN_ROLL: f32 = 24.0_f32.to_radians();
        let dt = dt.clamp(0.0, 0.05);
        self.pending_pitch =
            (camera.pitch + self.pending_pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT) - camera.pitch;
        if reduced_motion {
            camera.yaw += std::mem::take(&mut self.pending_yaw);
            camera.pitch += std::mem::take(&mut self.pending_pitch);
            self.turn_roll = 0.0;
            return;
        }
        if dt == 0.0 {
            return;
        }

        const LOOK_RATE: f32 = 20.0;
        let yaw_rate = self.pending_yaw * LOOK_RATE;
        let look_blend = 1.0 - (-LOOK_RATE * dt).exp();
        let advance = |pending: &mut f32| {
            let delta = if pending.abs() < ANGLE_EPS { *pending } else { *pending * look_blend };
            *pending -= delta;
            delta
        };
        camera.yaw += advance(&mut self.pending_yaw);
        camera.pitch += advance(&mut self.pending_pitch);

        let target_roll = (yaw_rate * 0.20).clamp(-MAX_TURN_ROLL, MAX_TURN_ROLL);
        self.turn_roll += (target_roll - self.turn_roll) * (1.0 - (-14.0 * dt).exp());
    }

    pub fn toggle_zoom(&mut self) {
        self.zoom_enabled = !self.zoom_enabled;
    }

    /// Fine-tune the zoom preset in normalized wheel steps (positive zooms in).
    pub fn adjust_zoom(&mut self, steps: f32) {
        if self.zoom_enabled && steps.is_finite() {
            self.zoom_trim = (self.zoom_trim + steps.clamp(-4.0, 4.0) * 0.05)
                .clamp(1.15 - BODYCAM_ZOOM_DEFAULT, 2.5 - BODYCAM_ZOOM_DEFAULT);
        }
    }

    pub fn update_zoom(&mut self, dt: f32, reduced_motion: bool) {
        let target = if self.zoom_enabled { BODYCAM_ZOOM_DEFAULT + self.zoom_trim - 1.0 } else { 0.0 };
        let remaining = target - self.zoom_amount;
        if reduced_motion || remaining.abs() < 0.001 {
            self.zoom_amount = target;
        } else {
            self.zoom_amount += remaining * (1.0 - (-18.0 * dt.clamp(0.0, 0.05)).exp());
        }
    }

    /// Apply the displayed magnification to a copy of the base or timeline camera.
    pub fn zoomed(&self, mut base: Camera) -> Camera {
        if self.zoom_amount != 0.0 {
            base.fov_y = 2.0 * ((base.fov_y * 0.5).tan() / (1.0 + self.zoom_amount)).atan();
        }
        base
    }

    /// Compose the rendered pose. Pass zero speed when airborne or blocked,
    /// otherwise pass actual horizontal speed in world units per second.
    pub fn pose(&mut self, mut base: Camera, ground_speed: f32, dt: f32, reduced_motion: bool) -> Camera {
        if reduced_motion {
            self.gait_speed = 0.0;
            self.gait_phase = 0.0;
            self.run_variation_phase = 0.0;
            return base;
        }

        let dt = dt.clamp(0.0, 0.05);
        let target_speed = (ground_speed / 9.0).clamp(0.0, 1.0);
        self.gait_speed += (target_speed - self.gait_speed) * (1.0 - (-12.0 * dt).exp());
        // Blend the faster, uneven rhythm in above normal walking speed (5 units/s).
        let run = ((self.gait_speed * 9.0 - 5.0) / 4.0).clamp(0.0, 1.0);
        let variation = self.run_variation_phase.sin() * run;
        if self.gait_speed < 0.001 && target_speed == 0.0 {
            self.gait_speed = 0.0;
            self.gait_phase = 0.0;
            self.run_variation_phase = 0.0;
        } else {
            use std::f32::consts::TAU;
            let stride_rate = 0.4 + 1.05 * self.gait_speed + 0.20 * run + 0.08 * variation;
            self.gait_phase = (self.gait_phase + TAU * stride_rate * dt).rem_euclid(TAU);
            self.run_variation_phase = (self.run_variation_phase + TAU * 0.63 * dt).rem_euclid(TAU);
        }

        // Sway once per stride and bob vertically on each footfall.
        let sway = self.gait_phase.sin() * self.gait_speed;
        let step = (2.0 * self.gait_phase).cos() * self.gait_speed * (1.0 + 0.06 * variation);
        base.position += base.right() * (0.11 * sway) - Vec3::Y * (0.18 * step);
        base.pitch = (base.pitch + 0.05 * step).clamp(-1.55, 1.55);
        base.roll += self.turn_roll + 5.0_f32.to_radians() * sway;
        base
    }
}

/// Six planes (xyz normal, w distance) of a view-projection matrix, GL convention.
pub fn frustum_planes(vp: &Mat4) -> [Vec4; 6] {
    let r0 = vp.row(0);
    let r1 = vp.row(1);
    let r2 = vp.row(2);
    let r3 = vp.row(3);
    let mut p = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 + r2, r3 - r2];
    for pl in &mut p {
        let n = pl.truncate().length();
        if n > 0.0 {
            *pl /= n;
        }
    }
    p
}

pub fn aabb_visible(planes: &[Vec4; 6], min: Vec3, max: Vec3) -> bool {
    planes.iter().all(|pl| {
        let n = pl.truncate();
        let p = Vec3::new(if n.x >= 0.0 { max.x } else { min.x }, if n.y >= 0.0 { max.y } else { min.y }, if n.z >= 0.0 { max.z } else { min.z });
        n.dot(p) + pl.w >= 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    #[test]
    fn bodycam_turn_eases_and_banks_in_both_directions() {
        for direction in [-1.0_f32, 1.0] {
            let mut motion = BodycamMotion::default();
            let mut camera = Camera::default();
            motion.queue_look(direction, 4.0);
            motion.update_look(&mut camera, DT, false);
            assert!((0.0..1.0).contains(&(camera.yaw * direction)));
            let mut max_bank = 0.0_f32;
            for _ in 0..60 {
                motion.update_look(&mut camera, DT, false);
                let pose = motion.pose(camera, 0.0, DT, false);
                max_bank = max_bank.max(pose.roll * direction);
            }
            assert!((15.0..=24.0).contains(&max_bank.to_degrees()));
            assert!((camera.yaw - direction).abs() < 0.0001);
            assert!((camera.pitch - 1.55).abs() < 0.0001);
            assert!(motion.pose(camera, 0.0, DT, false).roll.abs() < 0.001);
        }
    }

    #[test]
    fn bodycam_gait_is_stronger_when_running_and_settles_after_stopping() {
        let camera = Camera::default();
        let mut walk = BodycamMotion::default();
        let mut run = BodycamMotion::default();
        let peak_height = |motion: &mut BodycamMotion, speed| {
            (0..120)
                .map(|_| (motion.pose(camera, speed, DT, false).position.y - camera.position.y).abs())
                .fold(0.0_f32, f32::max)
        };
        let walk_peak = peak_height(&mut walk, 5.0);
        let run_peak = peak_height(&mut run, 9.0);
        assert!(walk_peak > 0.08 && run_peak > 1.5 * walk_peak);
        assert_ne!(run.pose(camera, 0.0, DT, false).position, camera.position);
        for _ in 0..60 {
            run.pose(camera, 0.0, DT, false);
        }
        let stopped = run.pose(camera, 0.0, DT, false);
        assert_eq!(stopped.position, camera.position);
        assert_eq!(stopped.pitch, camera.pitch);
        assert_eq!(stopped.roll, camera.roll);
    }

    #[test]
    fn bodycam_running_cadence_is_faster_and_varies_slightly() {
        let camera = Camera::default();
        for (speed, base_rate) in [(5.0, 0.4 + 1.05 * 5.0 / 9.0), (9.0, 1.45)] {
            let mut motion = BodycamMotion::default();
            for _ in 0..120 {
                motion.pose(camera, speed, DT, false);
            }
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for _ in 0..120 {
                let previous = motion.gait_phase;
                motion.pose(camera, speed, DT, false);
                let tau = std::f32::consts::TAU;
                let rate = (motion.gait_phase - previous).rem_euclid(tau) / (tau * DT);
                min = min.min(rate);
                max = max.max(rate);
            }
            if speed == 5.0 {
                assert!((min - base_rate).abs() < 0.001 && max - min < 0.001);
            } else {
                assert!(min > base_rate && max < base_rate + 0.3);
                assert!((0.1..0.2).contains(&(max - min)));
            }
        }
    }

    #[test]
    fn bodycam_zoom_eases_reversibly_and_capture_keeps_displayed_zoom() {
        let base = Camera::default();
        let mut motion = BodycamMotion::default();
        motion.toggle_zoom();
        motion.update_zoom(DT, false);
        let displayed = motion.zoomed(base).fov_y;
        let preset = 2.0 * ((base.fov_y * 0.5).tan() / BODYCAM_ZOOM_DEFAULT).atan();
        assert!((preset..base.fov_y).contains(&displayed));

        motion.toggle_zoom();
        // Reading the pose without a live update is what capture does. It also
        // applies the held magnification to new, independently keyed FOV values.
        assert_eq!(motion.zoomed(base).fov_y, displayed);
        let next = Camera { fov_y: 0.8, ..base };
        let ratio = |camera: Camera| (camera.fov_y * 0.5).tan() / (motion.zoomed(camera).fov_y * 0.5).tan();
        assert!((ratio(next) - ratio(base)).abs() < 0.0001);

        motion.update_zoom(DT, false);
        assert!((displayed..base.fov_y).contains(&motion.zoomed(base).fov_y));
        for _ in 0..60 {
            motion.update_zoom(DT, false);
        }
        assert_eq!(motion.zoomed(base).fov_y, base.fov_y);
    }

    #[test]
    fn bodycam_wheel_trims_and_clamps_zoom_with_reduced_motion() {
        let base = Camera::default();
        let mut motion = BodycamMotion::default();
        motion.adjust_zoom(1.0);
        motion.toggle_zoom();
        motion.update_zoom(0.0, true);
        assert_eq!(motion.zoom_amount, BODYCAM_ZOOM_DEFAULT - 1.0);
        let preset = motion.zoomed(base).fov_y;
        motion.adjust_zoom(1.0);
        motion.update_zoom(0.0, true);
        let trimmed = motion.zoomed(base).fov_y;
        assert!(trimmed < preset && preset - trimmed < 2.0_f32.to_radians());
        for _ in 0..10 {
            motion.adjust_zoom(f32::MAX);
        }
        motion.update_zoom(0.0, true);
        assert_eq!(motion.zoom_amount, 1.5);
        for _ in 0..10 {
            motion.adjust_zoom(-f32::MAX);
        }
        motion.adjust_zoom(f32::NAN);
        motion.update_zoom(0.0, true);
        assert!((motion.zoom_amount - 0.15).abs() < 0.0001);
        let widest_zoom = motion.zoomed(base).fov_y;
        motion.toggle_zoom();
        motion.update_zoom(0.0, true);
        assert_eq!(motion.zoomed(base).fov_y, base.fov_y);
        motion.toggle_zoom();
        motion.update_zoom(0.0, true);
        assert_eq!(motion.zoomed(base).fov_y, widest_zoom);
    }

    #[test]
    fn bodycam_reduced_motion_flushes_aim_and_clears_offsets() {
        let mut motion = BodycamMotion::default();
        let mut camera = Camera { roll: 0.1, ..Camera::default() };
        motion.queue_look(0.5, 0.2);
        motion.update_look(&mut camera, DT, false);
        let active = motion.pose(camera, 9.0, DT, false);
        assert_ne!(active.position, camera.position);
        assert_ne!(active.roll, camera.roll);

        motion.update_look(&mut camera, DT, true);
        let reduced = motion.pose(camera, 9.0, DT, true);
        assert!((reduced.yaw - 0.5).abs() < 0.0001);
        assert!(reduced.pitch.abs() < 0.0001);
        assert_eq!(reduced.position, camera.position);
        assert_eq!(reduced.roll, camera.roll);

        motion.update_look(&mut camera, DT, false);
        let idle = motion.pose(camera, 0.0, DT, false);
        assert_eq!(idle.yaw, reduced.yaw);
        assert_eq!(idle.position, reduced.position);
        assert_eq!(idle.pitch, reduced.pitch);
        assert_eq!(idle.roll, reduced.roll);
    }
}
