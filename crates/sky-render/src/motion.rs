use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use sky_core::scene_edits::ObjectKeyframe;
use sky_formats::level::BinMotion;

/// Sample validated, strictly ordered keys. The caller controls looping.
pub fn sample_object_keys(keys: &[ObjectKeyframe], time: f32) -> Option<(Vec3, Quat, Vec3)> {
    let first = keys.first()?;
    let last = keys.last()?;
    let rotation = |key: &ObjectKeyframe| {
        let [x, y, z] = key.rotation;
        Quat::from_euler(EulerRot::XYZ, x, y, z)
    };
    let i = keys.partition_point(|key| key.time < time);
    if i == 0 || i == keys.len() || keys[i].time == time {
        let key = keys.get(i).unwrap_or(last);
        return Some((key.position.into(), rotation(key), key.scale.into()));
    }
    let a = &keys[i - 1];
    let b = &keys[i];
    let t = (time.clamp(first.time, last.time) - a.time) / (b.time - a.time);
    Some((Vec3::from(a.position).lerp(b.position.into(), t), rotation(a).slerp(rotation(b), t),
          Vec3::from(a.scale).lerp(b.scale.into(), t)))
}

pub enum Motion {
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
    pub fn new(source: &BinMotion) -> Option<Self> {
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

    pub fn apply(&self, model: Mat4, time: f32) -> Mat4 {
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
                let k = (distance - s0) / (s1 - s0);
                let destination = p0.lerp(p1, k);
                let offset = destination - *origin;
                let translate = Vec3::from(std::array::from_fn::<_, 3, _>(|axis| if axes[axis] { offset[axis] } else { 0.0 }));
                if let (true, Some(inverse_basis)) = (*orient, inverse_basis) {
                    // Blend the tangents at adjacent spline samples so orientation
                    // advances every frame instead of jumping at sample boundaries.
                    let tangent = |j: usize| {
                        let last = samples.len() - 1;
                        let prev = if j == 0 && *looping { last - 1 } else { j.saturating_sub(1) };
                        let next = if j == last && *looping { 1 } else { (j + 1).min(last) };
                        let incoming = (samples[j].1 - samples[prev].1).normalize_or_zero();
                        let outgoing = (samples[next].1 - samples[j].1).normalize_or_zero();
                        (incoming + outgoing).normalize_or_zero()
                    };
                    let forward = tangent(i - 1).lerp(tangent(i), k).try_normalize()
                        .unwrap_or_else(|| (p1 - p0).normalize()) * speed.signum();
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

#[cfg(test)]
#[test]
fn transform_keys_hold_endpoints_and_interpolate_at_authored_times() {
    let a = ObjectKeyframe { time: 0.0, position: [0.0; 3], rotation: [0.0, 170f32.to_radians(), 0.0], scale: [1.0; 3] };
    let b = ObjectKeyframe { time: 2.0, position: [2.0, 0.0, 0.0], rotation: [0.0, -170f32.to_radians(), 0.0], scale: [1.0, 3.0, 1.0] };
    let c = ObjectKeyframe { time: 8.0, ..b };
    let keys = [a, b, c];
    let (position, rotation, scale) = sample_object_keys(&keys, 1.0).unwrap();
    assert_eq!(position, Vec3::X);
    assert_eq!(scale, Vec3::new(1.0, 2.0, 1.0));
    assert!((rotation * Vec3::Z).abs_diff_eq(-Vec3::Z, 1e-5));
    assert_eq!(sample_object_keys(&keys, -1.0), sample_object_keys(&keys, 0.0));
    assert_eq!(sample_object_keys(&keys, 2.0), sample_object_keys(&keys, 100.0));
}

#[cfg(test)]
#[test]
fn legacy_scene_stays_v5_until_trs_keys_are_saved_and_reloaded() {
    use sky_core::scene_edits::{AnimationTarget, SceneEdits};
    let v5 = r#"{"version":5,"library":"lib","level":"level","next_id":1,"nodes":[],"animations":[{"target":{"kind":"original_instance","index":0},"points":[[0,0,0],[1,0,0]],"duration":2,"looping":false,"orient":false,"enabled":true}]}"#;
    let mut scene: SceneEdits = serde_json::from_str(v5).unwrap();
    let target = AnimationTarget::OriginalInstance(0);
    let mut track = scene.animation(target).unwrap().clone();
    assert!(track.keyframes.is_empty());
    let saved = serde_json::to_value(&scene).unwrap();
    assert_eq!(saved["version"], 5);
    assert!(saved["animations"][0].get("keyframes").is_none());
    let start = ObjectKeyframe { time: 0.0, position: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3] };
    track.points.clear();
    track.keyframes = vec![start, ObjectKeyframe { time: 2.0, rotation: [0.1, 0.5, -0.1], scale: [1.0, 2.5, 3.0], ..start }];
    scene.upsert_animation(track.clone()).unwrap();
    let mut saved = serde_json::to_value(&scene).unwrap();
    assert_eq!(saved["version"], 6);
    let loaded: SceneEdits = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(loaded.animation(target), Some(&track));
    saved["version"] = 5.into();
    assert!(serde_json::from_value::<SceneEdits>(saved).is_err());
}

#[cfg(test)]
#[test]
fn rail_heading_is_continuous_at_sample_boundaries() {
    let rail = Motion::Rail {
        origin: Vec3::ZERO,
        samples: vec![(0.0, Vec3::ZERO), (1.0, Vec3::Z), (2.0, Vec3::Z + Vec3::X)],
        speed: 1.0,
        looping: false,
        orient: true,
        inverse_basis: Some(Mat3::IDENTITY),
        start: 0.0,
        axes: [true; 3],
    };
    let before = rail.apply(Mat4::IDENTITY, 0.999);
    let after = rail.apply(Mat4::IDENTITY, 1.001);
    assert!(before.z_axis.distance(after.z_axis) < 0.01);
}
