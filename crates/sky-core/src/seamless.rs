//! Seamless in-level portals shared by the editor preview and the game export.
//!
//! The game side is `OnRegion` (entry box, `onEnter`) → `AvatarSetPos` with
//! `relMarker`: Sky moves the avatar by `exit · inverse(entry)` and transforms its
//! facing the same way, while `killMomentum = 0` leaves velocity untouched
//! (AvatarSetPos::Update, as reversed in Sky_Map_Editor_0318 avatar-set-pos.ts).
//! Velocity is *not* rotated, so both ends share the lower-id portal's rotation and
//! size: the relative transform is then a pure translation and position, facing
//! and speed all carry through unchanged.

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::scene_edits::{PropKind, PropNode};

/// Extra clearance beyond the destination box so the arrival does not retrigger it.
const CLEARANCE: f32 = 0.1;

/// One direction of a linked pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hop {
    pub from: u32,
    pub to: u32,
    /// Trigger box: position, XYZ Euler rotation, full size (Marker pos / quat / scale).
    pub entry_pos: Vec3,
    pub rotation: Quat,
    pub size: Vec3,
    /// `AvatarSetPos.marker`: destination frame (same rotation and size as the entry).
    pub exit_pos: Vec3,
}

impl Hop {
    /// Box matrix as the game builds it from Marker pos / quat / scale (local half-extent 0.5).
    pub fn entry_matrix(&self) -> Mat4 { Mat4::from_scale_rotation_translation(self.size, self.rotation, self.entry_pos) }
    pub fn exit_matrix(&self) -> Mat4 { Mat4::from_scale_rotation_translation(self.size, self.rotation, self.exit_pos) }
    /// World-space displacement applied by the hop.
    pub fn delta(&self) -> Vec3 { self.exit_pos - self.entry_pos }
    /// Point-in-box test against the entry Marker (OnRegion uses a 0.01 tolerance).
    pub fn contains(&self, p: Vec3) -> bool {
        let local = self.rotation.inverse() * (p - self.entry_pos);
        (0..3).all(|i| local[i].abs() <= self.size[i] * 0.5 + 0.01)
    }
}

fn rotation(node: &PropNode) -> Quat {
    let [x, y, z] = node.rotation;
    Quat::from_euler(EulerRot::XYZ, x, y, z)
}

/// Both directions of every mutually linked pair of seamless portals.
/// Walking through the lower-id portal along its +Z exits the partner along +Z;
/// walking through the partner along −Z returns.
pub fn hops(nodes: &[PropNode]) -> Vec<Hop> {
    let find = |id: u32| nodes.iter().find(|n| n.id == id && n.kind == PropKind::SeamlessPortal);
    let mut out = Vec::new();
    for a in nodes.iter().filter(|n| n.kind == PropKind::SeamlessPortal) {
        let Some(b) = a.link.and_then(find) else { continue };
        if b.link != Some(a.id) || a.id > b.id { continue; }
        let rotation = rotation(a);
        let size = Vec3::from_array(a.scale);
        let normal = rotation * Vec3::Z;
        let depth = size.z + CLEARANCE;
        let (pa, pb) = (Vec3::from_array(a.position), Vec3::from_array(b.position));
        out.push(Hop { from: a.id, to: b.id, entry_pos: pa, rotation, size, exit_pos: pb + normal * depth });
        out.push(Hop { from: b.id, to: a.id, entry_pos: pb, rotation, size, exit_pos: pa - normal * depth });
    }
    out
}

/// Pair a newly placed portal with the most recent unlinked one; the newcomer takes its rotation and size.
pub fn pair_new(nodes: &mut [PropNode], new_id: u32) {
    let Some(partner) = nodes.iter().rev()
        .find(|n| n.kind == PropKind::SeamlessPortal && n.id != new_id && n.link.is_none())
        .map(|n| (n.id, n.rotation, n.scale)) else { return };
    for n in nodes.iter_mut() {
        if n.id == partner.0 { n.link = Some(new_id); }
        if n.id == new_id { n.link = Some(partner.0); n.rotation = partner.1; n.scale = partner.2; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn portal(id: u32, pos: [f32; 3], link: u32) -> PropNode {
        let mut n = PropNode::new(PropKind::SeamlessPortal, pos);
        n.id = id;
        n.scale = [3.0, 4.0, 0.5];
        n.link = Some(link);
        n
    }

    #[test]
    fn hop_is_a_pure_translation_that_clears_the_partner_box() {
        let nodes = [portal(1, [0.0, 0.0, 0.0], 2), portal(2, [100.0, 5.0, 0.0], 1)];
        let h = hops(&nodes);
        assert_eq!(h.len(), 2);
        let ab = h.iter().find(|h| h.from == 1).unwrap();
        let ba = h.iter().find(|h| h.from == 2).unwrap();
        // Relative transform has no rotation or scale.
        let rel = ab.exit_matrix() * ab.entry_matrix().inverse();
        assert!((rel.transform_vector3(Vec3::X) - Vec3::X).length() < 1e-5);
        // Every point of A's box lands outside B's box, and vice versa.
        for z in [-0.25f32, 0.0, 0.25] {
            let p = Vec3::new(0.5, 1.0, z);
            assert!(ab.contains(p));
            assert!(!ba.contains(p + ab.delta()));
            let q = Vec3::new(100.5, 6.0, z);
            assert!(ba.contains(q));
            assert!(!ab.contains(q + ba.delta()));
        }
    }

    #[test]
    fn unlinked_or_one_sided_portals_do_not_hop() {
        let mut lone = portal(1, [0.0; 3], 2);
        lone.link = None;
        assert!(hops(&[lone, portal(2, [5.0, 0.0, 0.0], 3)]).is_empty());
    }
}
