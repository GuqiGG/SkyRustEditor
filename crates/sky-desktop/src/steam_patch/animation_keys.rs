//! Native TRS tracks: a zero-duration initial pose followed by finish-event segments.
use super::{defaults, field_index, pod, put_value, unique_name, write_object};
use anyhow::{anyhow, bail, Result};
use glam::{EulerRot, Mat4, Quat, Vec3};
use sky_core::scene_edits::ObjectAnimation;
use sky_formats::tgcl::{FieldKind, Tgcl, Value};
use std::collections::HashSet;

/// Reject shear rather than silently replacing it with a TRS approximation.
fn mirrored_target(current: &Tgcl, target: u32) -> Result<bool> {
    let object = current.view(target).ok_or_else(|| anyhow!("missing animation target #{target}"))?;
    let values = object.floats::<16>("transform").ok_or_else(|| anyhow!("animation target has no native transform"))?;
    let matrix = Mat4::from_cols_array(&values);
    let axes = [matrix.x_axis.truncate(), matrix.y_axis.truncate(), matrix.z_axis.truncate()];
    if !matrix.is_finite() || axes.iter().any(|axis| axis.length() < 1e-6) {
        bail!("animation target has a non-finite or singular transform");
    }
    let [x, y, z] = axes.map(Vec3::normalize);
    if x.dot(y).abs().max(x.dot(z).abs()).max(y.dot(z).abs()) > 1e-4
        || matrix.x_axis.w.abs().max(matrix.y_axis.w.abs()).max(matrix.z_axis.w.abs()) > 1e-5
        || (matrix.w_axis.w - 1.0).abs() > 1e-5
    {
        bail!("animation target has shear or a non-affine transform; native TRS export cannot preserve it");
    }
    Ok(matrix.determinant() < 0.0)
}

pub(super) fn build_track(current: &Tgcl, track: &ObjectAnimation, track_index: usize, target: u32,
    first_ordinal: usize, names: &mut HashSet<String>, out: &mut Vec<u8>) -> Result<usize> {
    if track.keyframes.is_empty() || !track.is_valid() { bail!("invalid native TRS keyframe track"); }
    let mirrored = mirrored_target(current, target)?;
    let types = &current.types;
    let find = |name: &str| -> Result<(u32, Vec<Value>)> {
        let ty = current.type_index(name).ok_or_else(|| anyhow!("missing native TRS schema {name}"))?;
        let template = current.objects.iter().find(|o| o.ty == ty)
            .ok_or_else(|| anyhow!("missing native TRS template {name}"))?;
        let mut values = defaults(types, ty, types, template)?;
        // Never inherit cinematic behavior, sounds, extra turns, progress links, or event references.
        for (field, value) in types[ty as usize].fields.iter().zip(&mut values) {
            match field.kind {
                FieldKind::Pod(size) => *value = Value::Pod(vec![0; size as usize]),
                FieldKind::Str => *value = Value::Str(String::new()),
                _ => {},
            }
        }
        Ok((ty, values))
    };
    let (marker_ty, marker_default) = find("Marker")?;
    let (driver_ty, driver_default) = find("TransformObject")?;
    let (clump_ty, clump_default) = find("Clump")?;
    let marker_def = &types[marker_ty as usize];
    let driver_def = &types[driver_ty as usize];
    let clump_def = &types[clump_ty as usize];
    for field in ["autoStart", "time", "target", "objects", "finishEvents", "transformPos", "transformRot", "transformScale", "smooth", "completeAtEnd"] {
        field_index(driver_def, field)?;
    }
    let n = track.keyframes.len();
    // Markers, shared target set, segment controllers, and one completion set per segment.
    let count = n.checked_mul(3).and_then(|n| n.checked_add(1)).ok_or_else(|| anyhow!("TRS object count overflow"))?;
    let id = |offset: usize| -> Result<u32> { Ok(u32::try_from(first_ordinal.checked_add(offset).ok_or_else(|| anyhow!("TRS object count overflow"))?)?) };
    id(count)?;
    let target_set = id(n)?;
    let driver_start = n + 1;
    let events_start = driver_start + n;
    let mut data = Vec::new();
    for (i, key) in track.keyframes.iter().enumerate() {
        let mut values = marker_default.clone();
        let [x, y, z] = key.rotation;
        let q = Quat::from_euler(EulerRot::XYZ, x, y, z).normalize();
        let [sx, sy, sz] = key.scale;
        put_value(marker_def, &mut values, "enabled", Value::Pod(vec![1]))?;
        put_value(marker_def, &mut values, "scale", pod([if mirrored { -sx } else { sx }, sy, sz, 0.0]))?;
        put_value(marker_def, &mut values, "quat", pod(q.to_array()))?;
        put_value(marker_def, &mut values, "pos", pod([key.position[0], key.position[1], key.position[2], 0.0]))?;
        write_object(types, marker_ty, &unique_name(names, track_index, id(i)? as usize, "Marker"), &values, &mut data)?;
    }
    let mut clump = clump_default.clone();
    put_value(clump_def, &mut clump, "data", Value::Refs(vec![target]))?;
    write_object(types, clump_ty, &unique_name(names, track_index, target_set as usize, "Targets"), &clump, &mut data)?;
    for (i, key) in track.keyframes.iter().enumerate() {
        let mut values = driver_default.clone();
        for field in ["transformPos", "transformRot", "transformScale", "completeAtEnd"] {
            put_value(driver_def, &mut values, field, Value::Pod(vec![1]))?;
        }
        put_value(driver_def, &mut values, "autoStart", Value::Pod(vec![u8::from(i == 0)]))?;
        put_value(driver_def, &mut values, "time", pod([if i == 0 { 0.0 } else { key.time - track.keyframes[i - 1].time }]))?;
        put_value(driver_def, &mut values, "target", Value::Ref(id(i)?))?;
        put_value(driver_def, &mut values, "objects", Value::Ref(target_set))?;
        put_value(driver_def, &mut values, "finishEvents", Value::Ref(id(events_start + i)?))?;
        if let Some(index) = driver_def.fields.iter().position(|f| f.name == "enabled") {
            put_value(driver_def, &mut values, "enabled", match driver_def.fields[index].kind {
                FieldKind::Pod(1) => Value::Pod(vec![1]), _ => bail!("unsupported TransformObject.enabled schema"),
            })?;
        }
        write_object(types, driver_ty, &unique_name(names, track_index, id(driver_start + i)? as usize, "TransformObject"), &values, &mut data)?;
    }
    for i in 0..n {
        let next = if i + 1 < n { vec![id(driver_start + i + 1)?] }
            else if track.looping { vec![id(driver_start)?] } else { Vec::new() };
        let mut values = clump_default.clone();
        put_value(clump_def, &mut values, "data", Value::Refs(next))?;
        write_object(types, clump_ty, &unique_name(names, track_index, id(events_start + i)? as usize, "Finish"), &values, &mut data)?;
    }
    out.extend(data);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_core::scene_edits::{AnimationTarget, ObjectKeyframe};

    #[test]
    fn installed_fixture_roundtrips_uneven_trs_segments_without_rewriting_old_records() {
        let assets = std::env::var_os("SKY_STEAM_ASSETS").map(std::path::PathBuf::from)
            .unwrap_or_else(|| r"D:\Steam\steamapps\common\Sky Children of the Light\data\assets".into());
        let path = assets.join("initial/Data/Levels/CandleSpace/Objects.level.bin");
        if !path.is_file() { eprintln!("installed CandleSpace fixture unavailable"); return; }
        let original = std::fs::read(path).unwrap();
        let current = Tgcl::parse(&original).unwrap();
        let target = current.objects_of("LevelMesh").find(|o| mirrored_target(&current, o.index).is_ok()).unwrap().index;
        let key = |time, position, rotation, scale| ObjectKeyframe { time, position, rotation, scale };
        let track = ObjectAnimation { target: AnimationTarget::OriginalInstance(0), points: vec![],
            keyframes: vec![key(0.0, [1.0,2.0,3.0], [0.1,0.2,0.3], [1.0,2.0,3.0]),
                key(0.7, [4.0,5.0,6.0], [0.4,-0.2,0.8], [2.0,3.0,4.0]),
                key(3.0, [7.0,8.0,9.0], [-0.1,0.5,0.7], [4.0,2.0,1.0])],
            duration: 3.0, looping: true, orient: false, enabled: true };
        let first = current.objects.len();
        let mut extra = Vec::new();
        let mut names = current.objects.iter().map(|o| o.name.clone()).collect();
        let count = build_track(&current, &track, 0, target, first, &mut names, &mut extra).unwrap();
        assert_eq!(count, 10);
        let mut bytes = original.clone();
        bytes.extend_from_slice(&extra);
        super::super::put_word(&mut bytes, 16, (first + count) as u32).unwrap();
        let size = bytes.len() as u32;
        super::super::put_word(&mut bytes, 40, size).unwrap();
        super::super::update_ref_count(&mut bytes).unwrap();
        let parsed = Tgcl::parse(&bytes).unwrap();
        let data_offset = super::super::word(&original, 36).unwrap() as usize;
        assert_eq!(&bytes[data_offset..original.len()], &original[data_offset..]);
        let mirrored = mirrored_target(&current, target).unwrap();
        for (i, frame) in track.keyframes.iter().enumerate() {
            let marker = parsed.view((first + i) as u32).unwrap();
            assert_eq!(marker.type_name(), "Marker");
            assert_eq!(marker.floats::<4>("pos"), Some([frame.position[0], frame.position[1], frame.position[2], 0.0]));
            assert_eq!(marker.floats::<4>("scale"), Some([if mirrored { -frame.scale[0] } else { frame.scale[0] }, frame.scale[1], frame.scale[2], 0.0]));
            let [x,y,z] = frame.rotation;
            assert_eq!(marker.floats::<4>("quat"), Some(Quat::from_euler(EulerRot::XYZ,x,y,z).normalize().to_array()));
            let driver = parsed.view((first + 4 + i) as u32).unwrap();
            assert_eq!(driver.type_name(), "TransformObject");
            assert!(matches!(driver.get("target"), Some(Value::Ref(id)) if *id == (first+i) as u32));
            assert!(matches!(driver.get("objects"), Some(Value::Ref(id)) if *id == (first+3) as u32));
            assert_eq!(driver.bool("autoStart"), Some(i==0));
            assert_eq!(driver.floats::<1>("time"), Some([if i==0 {0.0} else {frame.time-track.keyframes[i-1].time}]));
            for flag in ["transformPos", "transformRot", "transformScale"] { assert_eq!(driver.bool(flag), Some(true)); }
            assert_eq!(driver.bool("smooth"), Some(false));
            assert!(matches!(driver.get("finishEvents"), Some(Value::Ref(id)) if *id == (first+7+i) as u32));
            let finish = parsed.view((first+7+i) as u32).unwrap();
            assert!(matches!(finish.get("data"), Some(Value::Refs(ids)) if ids.as_slice() == [(first+4+(i+1)%3) as u32]));
        }
        assert!(matches!(parsed.view((first+3) as u32).unwrap().get("data"), Some(Value::Refs(ids)) if ids.as_slice() == [target]));
    }
}
