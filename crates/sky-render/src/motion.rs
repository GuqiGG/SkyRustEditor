use glam::{EulerRot, Mat3, Mat4, Vec3};
use sky_formats::level::BinMotion;

pub(crate) enum Motion {
    Rotate { pivot: Vec3, basis: Mat3, rate: Vec3 },
    Rail {
        origin: Vec3,
        samples: Vec<(f32, Vec3)>,
        speed: f32,
        looping: bool,
        orient: bool,
        inverse_basis: Option<Mat3>,
        start: f32,
        axes: [bool; 3],
    },
}

impl Motion {
    pub(crate) fn new(source: &BinMotion) -> Option<Self> {
        match source {
            BinMotion::Rotate { anchor, degrees_per_second } => {
                let anchor = Mat4::from_cols_array(anchor);
                let basis = Mat3::from_cols(
                    anchor.x_axis.truncate().normalize_or_zero(),
                    anchor.y_axis.truncate().normalize_or_zero(),
                    anchor.z_axis.truncate().normalize_or_zero(),
                );
                (basis.determinant().abs() > 1e-4).then_some(Self::Rotate {
                    pivot: anchor.w_axis.truncate(),
                    basis,
                    rate: Vec3::from(*degrees_per_second) * std::f32::consts::PI / 180.0,
                })
            }
            BinMotion::Rail { anchor, points, looping, orient, closest_start, start_offset, axes, speed, use_speed } => {
                let anchor = Mat4::from_cols_array(anchor);
                let origin = anchor.w_axis.truncate();
                let basis = Mat3::from_cols(
                    anchor.x_axis.truncate().normalize_or_zero(),
                    anchor.y_axis.truncate().normalize_or_zero(),
                    anchor.z_axis.truncate().normalize_or_zero(),
                );
                let inverse_basis = (*orient && basis.determinant().abs() > 1e-4).then(|| basis.inverse());
                let points: Vec<_> = points.iter().copied().map(Vec3::from).collect();
                let count = points.len() as isize;
                if count < 2 {
                    return None;
                }
                let point = |i: isize| points[if *looping { i.rem_euclid(count) } else { i.clamp(0, count - 1) } as usize];
                let mut samples = vec![(0.0, points[0])];
                let mut length = 0.0;
                let mut last = points[0];
                let mut start = 0.0;
                let mut closest = origin.distance_squared(last);
                for i in 0..if *looping { count } else { count - 1 } {
                    let (a, b, c, d) = (point(i - 1), point(i), point(i + 1), point(i + 2));
                    for step in 1..=16 {
                        let t = step as f32 / 16.0;
                        let p = b + t * 0.5 * (c - a + t * (2.0*a - 5.0*b + 4.0*c - d + t * (3.0*(b-c) + d-a)));
                        let delta = p - last;
                        let distance = delta.length();
                        if distance <= 1e-5 {
                            continue;
                        }
                        let u = ((origin - last).dot(delta) / distance.powi(2)).clamp(0.0, 1.0);
                        let candidate = origin.distance_squared(last + u * delta);
                        if *closest_start && candidate < closest {
                            closest = candidate;
                            start = length + u * distance;
                        }
                        length += distance;
                        samples.push((length, p));
                        last = p;
                    }
                }
                (length.is_finite() && length > 1e-4).then_some(Self::Rail {
                    origin, samples, looping: *looping, orient: *orient, inverse_basis, axes: *axes,
                    speed: if *use_speed { *speed } else { length / *speed },
                    start: start + length * *start_offset,
                })
            }
        }
    }

    pub(crate) fn apply(&self, model: Mat4, time: f32) -> Mat4 {
        match self {
            Self::Rotate { pivot, basis, rate } => {
                let angle = *rate * time;
                let rotation = Mat3::from_euler(EulerRot::YXZ, angle.y, angle.x, angle.z);
                Mat4::from_translation(*pivot) * Mat4::from_mat3(*basis * rotation * basis.inverse())
                    * Mat4::from_translation(-*pivot) * model
            }
            Self::Rail { origin, samples, speed, looping, orient, inverse_basis, start, axes } => {
                let length = samples.last().unwrap().0;
                let distance = start + speed * time;
                let distance = if *looping { distance.rem_euclid(length) } else { distance.clamp(0.0, length) };
                let i = samples.partition_point(|(s, _)| *s < distance).clamp(1, samples.len() - 1);
                let (s0, p0) = samples[i - 1];
                let (s1, p1) = samples[i];
                let destination = p0.lerp(p1, (distance - s0) / (s1 - s0));
                let offset = destination - *origin;
                let translate = Vec3::from(std::array::from_fn::<_, 3, _>(|axis| if axes[axis] { offset[axis] } else { 0.0 }));
                if let (true, Some(inverse_basis)) = (*orient, inverse_basis) {
                    let forward = (p1 - p0).normalize() * speed.signum();
                    let right = Vec3::Y.cross(forward).try_normalize().unwrap_or(Vec3::X);
                    let up = forward.cross(right).normalize();
                    return Mat4::from_translation(*origin + translate)
                        // Sky models face −Z (e.g. CharBirdDawnAnim: M_head at −Z of
                        // M_chest), so the travel direction maps to local −Z: the
                        // rail frame turned 180° about Y (no mirroring).
                        * Mat4::from_mat3(Mat3::from_cols(-right, up, -forward) * *inverse_basis)
                        * Mat4::from_translation(-*origin) * model;
                }
                Mat4::from_translation(translate) * model
            }
        }
    }
}
