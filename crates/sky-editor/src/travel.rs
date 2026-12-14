//! Geometry and destination resolution for editor portal traversal.
use glam::{Mat4, Vec3};
use sky_assets::{AssetIndex, LevelEntry};
use sky_render::payload::MapMarker;

pub type Pose = ([f32; 3], [f32; 4]);

/// The actual level directory distinguishes imported and installed copies.
pub fn destination<'a>(index: &'a AssetIndex, source: &LevelEntry, authored: &str, override_dir: &str) -> Option<&'a LevelEntry> {
    let name = if override_dir.is_empty() { authored } else { override_dir };
    let target = index.level(name, source.is_legacy())?;
    (target.dir != source.dir && target.objects.is_some()).then_some(target)
}

/// Prefer a uniquely matching return link, optionally disambiguated by linkName.
/// Its placement marker belongs to the destination level's coordinate space.
pub fn arrival(markers: &[MapMarker], from: &str, link_name: &str) -> Option<Pose> {
    let reverse = || markers.iter().filter(|marker| marker.label.eq_ignore_ascii_case(from) && marker.link.is_some());
    if !link_name.is_empty() {
        let mut named = reverse().filter(|marker| marker.link.as_ref().unwrap().name.eq_ignore_ascii_case(link_name));
        if let Some(first) = named.next().filter(|_| named.next().is_none()) {
            return first.link.as_ref()?.arrival;
        }
    }
    let mut poses = reverse().filter_map(|marker| marker.link.as_ref()?.arrival);
    poses.next().filter(|_| poses.next().is_none())
}

/// Swept body samples against the authored box or the rendered XY opening.
/// Start-inside movement is ignored, including when landing at a return gate.
pub fn crossing(marker: &MapMarker, before: Vec3, after: Vec3, overridden: bool, walking: bool) -> Option<f32> {
    let link = marker.link.as_ref()?;
    if (!link.enabled && !overridden) || before == after || !before.is_finite() || !after.is_finite() { return None; }
    let volume = link.transform.map(|m| Mat4::from_cols_array(&m));
    let visual = link.id.starts_with("Portal/");
    let volume = if visual {
        let mut m = volume?;
        // The rendered quad does not depend on the authored third column.
        let normal = m.x_axis.truncate().cross(m.y_axis.truncate()).try_normalize()?;
        m.z_axis = normal.extend(0.0);
        m
    } else {
        volume.filter(|m| m.determinant().abs() > 1e-8).unwrap_or_else(|| {
            Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::IDENTITY, Vec3::from(marker.pos))
        })
    };
    let inverse = volume.inverse();
    // Test feet, center, and head against the opening, independent of camera shake.
    let heights: &[f32] = if walking { &[0.15, 0.8, 1.45] } else { &[0.0] };
    heights.iter().copied().filter_map(|height| {
        let a = inverse.transform_point3(before + Vec3::Y * height);
        let b = inverse.transform_point3(after + Vec3::Y * height);
        if !a.is_finite() || !b.is_finite() { return None; }
        if visual {
            if a.z == 0.0 || a.z * b.z > 0.0 { return None; }
            let t = a.z / (a.z - b.z);
            (a.lerp(b, t).truncate().abs().max_element() <= 0.5).then_some(t)
        } else {
            box_entry(a, b)
        }
    }).min_by(f32::total_cmp)
}

fn box_entry(a: Vec3, b: Vec3) -> Option<f32> {
    if a.abs().max_element() <= 0.5 { return None; }
    let (mut enter, mut exit) = (0.0_f32, 1.0_f32);
    for axis in 0..3 {
        let delta = b[axis] - a[axis];
        if delta.abs() <= f32::EPSILON {
            if a[axis].abs() > 0.5 { return None; }
            continue;
        }
        let lo = (-0.5 - a[axis]) / delta;
        let hi = (0.5 - a[axis]) / delta;
        enter = enter.max(lo.min(hi));
        exit = exit.min(lo.max(hi));
        if enter > exit { return None; }
    }
    Some(enter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_render::payload::PortalLink;

    fn marker(id: &str, m: Mat4) -> MapMarker {
        MapMarker { kind: 1, pos: m.w_axis.truncate().to_array(), label: "Home".into(),
            link: Some(PortalLink { id: id.into(), name: String::new(), enabled: true,
                transform: Some(m.to_cols_array()), arrival: None }) }
    }

    #[test]
    fn swept_rotated_surface_uses_opening_and_skips_disabled_links() {
        let m = Mat4::from_scale_rotation_translation(Vec3::new(4.0, 4.0, 0.0),
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::new(5.0, 1.5, 0.0));
        let mut link = marker("Portal/Gate", m);
        let a = Vec3::new(3.0, 0.0, 0.0);
        let b = Vec3::new(7.0, 0.0, 0.0);
        assert!((crossing(&link, a, b, false, true).unwrap() - 0.5).abs() < 1e-5);
        assert!(crossing(&link, b, a, false, true).is_some());
        assert!(crossing(&link, a + Vec3::Z * 3.0, b + Vec3::Z * 3.0, false, true).is_none());
        link.link.as_mut().unwrap().enabled = false;
        assert!(crossing(&link, a, b, false, true).is_none());
        assert!(crossing(&link, a, b, true, true).is_some());
    }

    #[test]
    fn swept_box_detects_crossings_without_triggering_when_already_inside() {
        let link = marker("LevelLink/Foo", Mat4::from_scale(Vec3::splat(4.0)));
        assert_eq!(crossing(&link, Vec3::NEG_Z * 3.0, Vec3::Z * 3.0, false, true), Some(1.0 / 6.0));
        assert!(crossing(&link, Vec3::ZERO, Vec3::Z * 3.0, false, true).is_none());
        assert!(crossing(&link, Vec3::new(3.0, 0.0, -3.0), Vec3::new(3.0, 0.0, 3.0), false, true).is_none());
    }

    #[test]
    fn exact_directory_override_and_era_default() {
        let level = |name: &str, region: &str, dir: &str| LevelEntry { name: name.into(), region: region.into(),
            dir: dir.into(), objects: Some("Objects.bin".into()), baked: None, resources: None, bytes: 0 };
        let source = level("Home", "zlegacy", "old/Home");
        let index = AssetIndex { levels: vec![source.clone(), level("Dawn", "dawn", "new/Dawn"),
            level("Dawn", "zlegacy", "old/Dawn")], ..Default::default() };
        assert_eq!(destination(&index, &source, "dawn", "").unwrap().dir, "old/Dawn");
        assert_eq!(destination(&index, &source, "dawn", "new/Dawn").unwrap().dir, "new/Dawn");
        assert!(destination(&index, &source, "Home", "").is_none());
        assert!(destination(&index, &source, "Dawn", "missing").is_none());
    }

    #[test]
    fn arrival_requires_a_unique_return_placement() {
        let mut a = marker("LevelLink/A", Mat4::IDENTITY);
        let mut b = marker("LevelLink/B", Mat4::IDENTITY);
        let pose = ([1.0, 2.0, 3.0], glam::Quat::IDENTITY.to_array());
        let other = ([4.0, 5.0, 6.0], glam::Quat::IDENTITY.to_array());
        a.link.as_mut().unwrap().name = "A".into();
        a.link.as_mut().unwrap().arrival = Some(pose);
        b.link.as_mut().unwrap().arrival = Some(other);
        assert_eq!(arrival(&[a.clone(), b.clone()], "home", "a"), Some(pose));
        assert!(arrival(&[a, b], "Home", "").is_none());
    }
}
