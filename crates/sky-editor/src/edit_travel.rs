//! Walking triggers for user-authored portals and checkpoints.
use glam::{Quat, Vec3};
use sky_assets::{AssetIndex, LevelEntry};
use sky_core::scene_edits::{PropKind, PropNode};

use crate::{dom, placement::{transform, Placement}, travel::Pose};

#[derive(Default)]
pub struct TravelState {
    // Give the walker a real movement update before it can enter another gate.
    settling: bool,
}

pub enum Travel {
    SameMap(Pose),
    CrossMap { level: LevelEntry, checkpoint: Option<u32> },
}

pub fn tick(
    state: &mut TravelState,
    placement: &Placement,
    index: &AssetIndex,
    current: &LevelEntry,
    before: Vec3,
    after: Vec3,
    walking: bool,
    native_spawn: Option<Pose>,
) -> Option<Travel> {
    if !walking || before == after || !before.is_finite() || !after.is_finite() {
        return None;
    }
    let settling = std::mem::take(&mut state.settling);
    let mut hits = placement.nodes().iter().filter_map(|node| {
        if node.kind == PropKind::Portal && (settling || node.destination_dir.is_none()) {
            return None;
        }
        crossing(node, before, after).map(|t| (t, node))
    }).collect::<Vec<_>>();
    hits.sort_unstable_by(|(a, node_a), (b, node_b)| {
        a.total_cmp(b)
            .then_with(|| (node_a.kind == PropKind::Portal).cmp(&(node_b.kind == PropKind::Portal)))
            .then_with(|| node_a.id.cmp(&node_b.id))
    });

    let mut crossed_checkpoint = None;
    for (_, node) in hits {
        if node.kind == PropKind::Checkpoint {
            crossed_checkpoint = Some(node.id);
            continue;
        }
        let default_pose = || crossed_checkpoint
            .and_then(|id| checkpoint_pose(placement.nodes(), id))
            .or_else(|| arrival(placement, None))
            .or(native_spawn);
        if let Some(travel) = portal_travel(index, current, placement.nodes(), node, default_pose) {
            save_checkpoint(placement, crossed_checkpoint);
            state.settling = matches!(travel, Travel::SameMap(_));
            return Some(travel);
        }
    }
    save_checkpoint(placement, crossed_checkpoint);
    None
}

pub(crate) fn portal_travel(
    index: &AssetIndex,
    current: &LevelEntry,
    nodes: &[PropNode],
    portal: &PropNode,
    default_pose: impl FnOnce() -> Option<Pose>,
) -> Option<Travel> {
    let dir = portal.destination_dir.as_deref()?;
    let checkpoint = portal.destination_node_id;
    if dir == current.dir {
        let pose = match checkpoint {
            Some(id) => checkpoint_pose(nodes, id),
            None => default_pose(),
        }?;
        Some(Travel::SameMap(pose))
    } else {
        let level = index.levels.iter().find(|level| level.dir == dir && level.objects.is_some())?;
        Some(Travel::CrossMap { level: level.clone(), checkpoint })
    }
}

fn checkpoint_key(placement: &Placement) -> String {
    format!("sky.lastCheckpoint.{}", placement.scene_key())
}

fn save_checkpoint(placement: &Placement, checkpoint: Option<u32>) {
    if let Some(id) = checkpoint {
        dom::local_set(&checkpoint_key(placement), &id.to_string());
    }
}

/// An explicit ID only resolves a checkpoint node with that ID.
pub fn arrival(placement: &Placement, checkpoint: Option<u32>) -> Option<Pose> {
    let id = checkpoint.or_else(|| dom::local_get(&checkpoint_key(placement))?.parse().ok())?;
    checkpoint_pose(placement.nodes(), id)
}

fn checkpoint_pose(nodes: &[PropNode], id: u32) -> Option<Pose> {
    let node = nodes.iter().find(|n| n.id == id && n.kind == PropKind::Checkpoint)?;
    let [x, y, z] = node.rotation;
    Some((node.position, Quat::from_euler(glam::EulerRot::XYZ, x, y, z).to_array()))
}

fn crossing(node: &PropNode, before: Vec3, after: Vec3) -> Option<f32> {
    let (lo, hi) = match node.kind {
        // shortcut: box around the rendered octagon, use opening planes if corner hits matter
        PropKind::Portal => (Vec3::new(-0.48, 0.0, -0.10), Vec3::new(0.48, 1.36, 0.10)),
        PropKind::Checkpoint => (Vec3::new(-0.40, 0.0, -0.40), Vec3::new(0.40, 0.95, 0.40)),
        _ => return None,
    };
    let inverse = transform(node).inverse();
    let starts = [0.10, 0.65, 1.20].map(|height| inverse.transform_point3(before + Vec3::Y * height));
    let delta = inverse.transform_vector3(after - before);
    // Reject the whole body if any sample already touches the trigger at the start.
    if !delta.is_finite() || starts.iter().any(|p| {
        !p.is_finite() || (p.cmpge(lo).all() && p.cmple(hi).all())
    }) {
        return None;
    }
    starts.into_iter().filter_map(|start| box_entry(start, delta, lo, hi)).min_by(f32::total_cmp)
}

fn box_entry(start: Vec3, delta: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    let (mut entry, mut exit) = (0.0_f32, 1.0_f32);
    for axis in 0..3 {
        if delta[axis] == 0.0 {
            if start[axis] < lo[axis] || start[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let a = (lo[axis] - start[axis]) / delta[axis];
        let b = (hi[axis] - start[axis]) / delta[axis];
        entry = entry.max(a.min(b));
        exit = exit.min(a.max(b));
        if entry > exit {
            return None;
        }
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swept_portal_respects_transform_and_start_inside() {
        let mut portal = PropNode::new(PropKind::Portal, [2.0, 0.0, 3.0]);
        portal.rotation[1] = std::f32::consts::FRAC_PI_2;
        portal.scale = [2.0, 1.0, 2.0];
        let before = Vec3::new(-2.0, 0.0, 3.8);
        let after = Vec3::new(6.0, 0.0, 3.8);
        assert!((crossing(&portal, before, after).unwrap() - 0.475).abs() < 1e-5);
        assert!(crossing(&portal, before + Vec3::Z, after + Vec3::Z).is_none());
        assert!(crossing(&portal, before.lerp(after, 0.5), after).is_none());
    }

    #[test]
    fn swept_checkpoint_ignores_high_passes_and_unrelated_nodes() {
        let checkpoint = PropNode::new(PropKind::Checkpoint, [0.0; 3]);
        let a = Vec3::NEG_Z * 2.0;
        let b = Vec3::Z * 2.0;
        assert_eq!(crossing(&checkpoint, a, b), Some(0.4));
        assert!(crossing(&checkpoint, a + Vec3::Y, b + Vec3::Y).is_none());
        assert!(crossing(&PropNode::new(PropKind::Block, [0.0; 3]), a, b).is_none());
    }

    fn level(dir: &str) -> LevelEntry {
        LevelEntry { name: "Home".into(), region: "home".into(), dir: dir.into(),
            objects: Some("Objects.bin".into()), baked: None, resources: None, bytes: 0 }
    }

    #[test]
    fn exact_dir_selects_copy_and_forwards_checkpoint_id() {
        let current = level("old/Home");
        let index = AssetIndex { levels: vec![current.clone(), level("new/Home")], ..Default::default() };
        let mut portal = PropNode::new(PropKind::Portal, [0.0; 3]);
        portal.destination_dir = Some("new/Home".into());
        portal.destination_node_id = Some(3);
        assert!(matches!(portal_travel(&index, &current, &[], &portal, || None),
            Some(Travel::CrossMap { level, checkpoint: Some(3) }) if level.dir == "new/Home"));
        for invalid in ["Home", "new/home"] {
            portal.destination_dir = Some(invalid.into());
            assert!(portal_travel(&index, &current, &[], &portal, || None).is_none());
        }
    }

    #[test]
    fn latch_survives_flight_and_stationary_frames() {
        let mut state = TravelState { settling: true };
        let placement = Placement::default();
        let index = AssetIndex::default();
        let current = level("old/Home");
        assert!(tick(&mut state, &placement, &index, &current, Vec3::ZERO, Vec3::Z, false, None).is_none());
        assert!(tick(&mut state, &placement, &index, &current, Vec3::ZERO, Vec3::ZERO, true, None).is_none());
        assert!(state.settling);
        assert!(tick(&mut state, &placement, &index, &current, Vec3::ZERO, Vec3::Z, true, None).is_none());
        assert!(!state.settling);
    }

    #[test]
    fn same_map_uses_exact_checkpoint_or_default_when_omitted() {
        let current = level("old/Home");
        let index = AssetIndex::default();
        let mut portal = PropNode::new(PropKind::Portal, [0.0; 3]);
        portal.id = 1;
        portal.destination_dir = Some(current.dir.clone());
        let mut checkpoint = PropNode::new(PropKind::Checkpoint, [2.0, 3.0, 4.0]);
        checkpoint.id = 2;
        checkpoint.rotation[1] = 1.0;
        let nodes = [portal.clone(), checkpoint];
        let fallback = || Some(([9.0; 3], Quat::IDENTITY.to_array()));
        assert!(matches!(portal_travel(&index, &current, &nodes, &portal, fallback),
            Some(Travel::SameMap((p, _))) if p == [9.0; 3]));
        portal.destination_node_id = Some(2);
        assert!(matches!(portal_travel(&index, &current, &nodes, &portal, fallback),
            Some(Travel::SameMap((p, q))) if p == [2.0, 3.0, 4.0] && q == Quat::from_rotation_y(1.0).to_array()));
        for invalid in [1, 3] {
            portal.destination_node_id = Some(invalid);
            assert!(portal_travel(&index, &current, &nodes, &portal, fallback).is_none());
        }
    }
}
