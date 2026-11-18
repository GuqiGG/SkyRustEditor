//! Bind automatic TGCL movement controllers to their renderable descendants.

use std::collections::{HashMap, HashSet};

use crate::level::{BinMotion, MeshInstance};
use crate::tgcl::{ObjView, Tgcl, Value};

fn refs(object: ObjView<'_>, field: &str) -> Vec<u32> {
    match object.get(field) {
        Some(Value::Ref(index)) => vec![*index],
        Some(Value::Refs(indices)) => indices.clone(),
        _ => Vec::new(),
    }
}

fn targets(object: ObjView<'_>, field: &str) -> Vec<u32> {
    let mut pending = refs(object, field);
    pending.reverse();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    while let Some(index) = pending.pop() {
        let Some(target) = object.tgcl.view(index) else { continue };
        if !seen.insert(index) {
            continue;
        }
        if target.type_name() == "Clump" {
            pending.extend(refs(target, "data").into_iter().rev());
        } else {
            result.push(index);
        }
    }
    result
}

fn position(object: ObjView<'_>) -> Option<[f32; 3]> {
    object
        .floats::<16>("transform")
        .map(|m| [m[12], m[13], m[14]])
        .or_else(|| object.floats("pos"))
        .filter(|p| p.iter().all(|v| v.is_finite()))
}

fn anchor(object: ObjView<'_>) -> Option<[f32; 16]> {
    if let Some(transform) = object.floats::<16>("transform") {
        return transform.iter().all(|v| v.is_finite()).then_some(transform);
    }
    let [x, y, z] = position(object)?;
    let [qx, qy, qz, qw] = object.floats("quat").unwrap_or([0.0, 0.0, 0.0, 1.0]);
    Some([
        1.0 - 2.0 * (qy*qy + qz*qz), 2.0 * (qx*qy + qz*qw), 2.0 * (qx*qz - qy*qw), 0.0,
        2.0 * (qx*qy - qz*qw), 1.0 - 2.0 * (qx*qx + qz*qz), 2.0 * (qy*qz + qx*qw), 0.0,
        2.0 * (qx*qz + qy*qw), 2.0 * (qy*qz - qx*qw), 1.0 - 2.0 * (qx*qx + qy*qy), 0.0,
        x, y, z, 1.0,
    ])
}

pub fn bind(t: &Tgcl, instances: &mut [MeshInstance]) {
    let by_object: HashMap<_, _> = instances.iter().enumerate().map(|(i, v)| (v.object, i)).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for parent in t.objects_of("Parent").filter(|p| {
        p.bool("enabled").unwrap_or(true) && p.bool("relative").unwrap_or(true)
            && p.bool("parentPos").unwrap_or(true) && p.bool("parentRot").unwrap_or(true)
            && !p.bool("useJoints").unwrap_or(false) && !p.bool("useAvatar").unwrap_or(false)
    }) {
        let descendants = targets(parent, "children");
        for index in targets(parent, "parent") {
            children.entry(index).or_default().extend(&descendants);
        }
    }
    for kind in ["RotateObject", "MoveObjectAlongRail"] {
        for driver in t.objects_of(kind).filter(|o| {
            o.bool("enabled").unwrap_or(true) && o.bool("autoStart").unwrap_or(false)
        }) {
            let motion = if kind == "RotateObject" {
                if driver.bool("useRotRange").unwrap_or(false) || driver.bool("shake").unwrap_or(false) {
                    continue;
                }
                let multiplier = driver.f32("rateMult").unwrap_or(1.0);
                let rate = ["x", "y", "z"].map(|axis| driver.f32(axis).unwrap_or(0.0) * multiplier);
                if !rate.iter().all(|v| v.is_finite()) || rate == [0.0; 3] {
                    continue;
                }
                BinMotion::Rotate { anchor: [0.0; 16], degrees_per_second: rate }
            } else {
                let Some(rail) = targets(driver, "rail").into_iter().filter_map(|i| t.view(i))
                    .find(|r| r.type_name() == "Rail" && r.bool("enabled").unwrap_or(true)) else { continue };
                let points: Vec<_> = targets(rail, "dataPoints").into_iter().filter_map(|i| t.view(i))
                    .filter_map(position).collect();
                let use_speed = driver.bool("useSpeed").unwrap_or(true);
                let speed = driver.f32(if use_speed { "speed" } else { "time" }).unwrap_or(0.0);
                if points.len() < 2 || !speed.is_finite() || speed == 0.0 || (!use_speed && speed < 0.0) {
                    continue;
                }
                BinMotion::Rail {
                    anchor: [0.0; 16], points, use_speed, speed,
                    looping: rail.bool("looped").unwrap_or(false) || driver.bool("wrapToBegining").unwrap_or(false),
                    orient: driver.bool("orientationUpdate").unwrap_or(false),
                    closest_start: driver.bool("startOnClosestPoint").unwrap_or(false),
                    start_offset: driver.f32("startOffset").filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0),
                    axes: ["setXPos", "setYPos", "setZPos"].map(|axis| driver.bool(axis).unwrap_or(true)),
                }
            };
            let mut seen = HashSet::new();
            for root in targets(driver, "objects") {
                let Some(base) = t.view(root).and_then(anchor) else { continue };
                let mut motion = motion.clone();
                match &mut motion {
                    BinMotion::Rotate { anchor, .. } | BinMotion::Rail { anchor, .. } => *anchor = base,
                }
                let mut pending = vec![root];
                while let Some(index) = pending.pop() {
                    if !seen.insert(index) {
                        continue;
                    }
                    if let Some(&slot) = by_object.get(&index) {
                        instances[slot].motion.push(motion.clone());
                    }
                    pending.extend(children.get(&index).into_iter().flatten().copied());
                }
            }
        }
    }
}

/// Points of a `Rail` object (its `dataPoints`, Clumps expanded) and whether it loops.
pub fn rail_points(t: &Tgcl, rail: u32) -> Option<(Vec<[f32; 3]>, bool)> {
    let r = t.view(rail)?;
    if r.type_name() != "Rail" {
        return None;
    }
    let pts: Vec<[f32; 3]> = targets(r, "dataPoints").into_iter().filter_map(|i| t.view(i)).filter_map(position).collect();
    Some((pts, r.bool("looped").unwrap_or(false)))
}
