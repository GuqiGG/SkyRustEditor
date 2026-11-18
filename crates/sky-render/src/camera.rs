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
