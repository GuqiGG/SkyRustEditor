//! In-memory editor clipboard. Never sends scene data to the OS clipboard.
use std::{cell::RefCell, rc::Rc};
use glam::{EulerRot, Mat4, Quat, Vec3};
use sky_core::scene_edits::{AnimationTarget, ObjectAnimation, PropNode, SceneEdits};

#[derive(Clone)]
struct Entry {
    library: String,
    level: String,
    node: PropNode,
    animation: Option<ObjectAnimation>,
}

#[derive(Clone)]
pub struct Clipboard(Rc<RefCell<Option<Entry>>>);
thread_local! { static SHARED: Rc<RefCell<Option<Entry>>> = Rc::default(); }
impl Default for Clipboard {
    fn default() -> Self { Self(SHARED.with(Rc::clone)) }
}
impl Clipboard {
    pub fn copy(&self, scene: &SceneEdits, node: PropNode, animation: Option<ObjectAnimation>) {
        *self.0.borrow_mut() = Some(Entry { library: scene.library.clone(), level: scene.level.clone(), node, animation });
    }

    pub fn paste(&self, scene: &mut SceneEdits) -> Result<u32, &'static str> {
        let entry = self.0.borrow();
        let entry = entry.as_ref().ok_or("请先选择对象并按 Ctrl+C")?;
        if entry.library != scene.library { return Err("不能跨资源库粘贴组件"); }
        if entry.level != scene.level && (entry.node.source_instance.is_some() || entry.node.terrain_chunk.is_some()) {
            return Err("原版对象副本只能粘贴到来源地图");
        }
        // Stage the complete operation so failed animation validation cannot leave a node behind.
        let mut next = scene.clone();
        let id = next.add_node(entry.node.clone()).ok_or("节点数量已达上限或复制数据无效")?;
        if let Some(mut animation) = entry.animation.clone() {
            animation.target = AnimationTarget::Node(id);
            next.upsert_animation(animation).ok_or("无法完整粘贴组件动画")?;
        }
        *scene = next;
        Ok(id)
    }
}

/// Moving an animated object moves its whole world-space track, preserving every key's pose and timing.
pub fn translate_animation(track: &mut ObjectAnimation, offset: Vec3) {
    for point in &mut track.points { *point = (Vec3::from_array(*point) + offset).to_array(); }
    for key in &mut track.keyframes { key.position = (Vec3::from_array(key.position) + offset).to_array(); }
}

/// Source copies edit a delta around the original pivot, retaining its full matrix.
pub fn transform(node: &PropNode) -> Mat4 {
    let rotation = Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]);
    let matrix = Mat4::from_scale_rotation_translation(Vec3::from_array(node.scale), rotation, Vec3::from_array(node.position));
    node.source_instance.as_ref().map_or(matrix, |source| {
        let original = Mat4::from_cols_array(&source.transform);
        matrix * Mat4::from_translation(-original.w_axis.truncate()) * original
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_core::scene_edits::{PropKind, SourceInstance};
    fn clipboard() -> Clipboard { Clipboard(Rc::default()) }
    #[test]
    fn full_authored_clone_keeps_properties() {
        let mut scene = SceneEdits::new("library".into(), "map".into());
        let mut node = PropNode::new(PropKind::Portal, [1.0, 2.0, 3.0]);
        node.rotation = [0.1, 0.2, 0.3]; node.scale = [2.0, 3.0, 4.0];
        node.destination_dir = Some("Dawn/Data/Levels/Dawn".into()); node.destination_node_id = Some(8);
        let source_id = scene.add_node(node).unwrap();
        let clipboard = clipboard();
        let source = scene.node(source_id).unwrap().clone();
        clipboard.copy(&scene, source.clone(), None);
        let id = clipboard.paste(&mut scene).unwrap();
        let mut expected = source; expected.id = id;
        assert_eq!(scene.node(id), Some(&expected));
        assert_eq!(scene.nodes().len(), 2);
    }
    #[test]
    fn asset_clone_retargets_animation() {
        let mut scene = SceneEdits::new("library".into(), "map".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some("initial/data/meshes/bin/test.mesh".into());
        node.rotation = [0.1, 0.2, 0.3]; node.scale = [2.0, 3.0, 4.0];
        let first = sky_core::scene_edits::ObjectKeyframe { time: 0.0, position: node.position, rotation: node.rotation, scale: node.scale };
        let source_id = scene.add_node(node).unwrap();
        let animation = ObjectAnimation { target: AnimationTarget::Node(source_id), points: vec![],
            keyframes: vec![first, sky_core::scene_edits::ObjectKeyframe { time: 2.0, rotation: [0.3, 0.2, 0.1], scale: [4.0, 3.0, 2.0], ..first }],
            duration: 2.0, looping: true, orient: false, enabled: true };
        assert!(scene.upsert_animation(animation.clone()).is_some());
        let clipboard = clipboard();
        let source = scene.node(source_id).unwrap().clone();
        clipboard.copy(&scene, source.clone(), Some(animation.clone()));
        let id = clipboard.paste(&mut scene).unwrap();
        let mut expected = source; expected.id = id;
        assert_eq!(scene.node(id), Some(&expected));
        let mut expected_track = animation.clone(); expected_track.target = AnimationTarget::Node(id);
        assert_eq!(scene.animation(expected_track.target), Some(&expected_track));
        assert_eq!(scene.animation(animation.target), Some(&animation));
    }
    #[test]
    fn moving_clone_offsets_full_tracks_without_changing_source_or_key_poses() {
        let mut scene = SceneEdits::new("library".into(), "map".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some("test.mesh".into());
        let mut source = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 4.0), Quat::IDENTITY, Vec3::from_array(node.position));
        source.y_axis += source.x_axis * 0.25;
        node.source_instance = Some(SourceInstance { library: "library".into(), level: "map".into(), index: 3,
            object_name: "Object".into(), resource: "Test".into(), transform: source.to_cols_array() });
        let id = scene.add_node(node.clone()).unwrap();
        let first = sky_core::scene_edits::ObjectKeyframe { time: 0.0, position: node.position, rotation: [0.1, 0.2, 0.3], scale: [2.0, 3.0, 4.0] };
        let track = ObjectAnimation { target: AnimationTarget::Node(id), points: vec![],
            keyframes: vec![first, sky_core::scene_edits::ObjectKeyframe { time: 2.0, position: [4.0, 5.0, 6.0], ..first }],
            duration: 2.0, looping: true, orient: false, enabled: true };
        let offset = Vec3::new(2.0, -1.0, 3.0);
        let mut moved = track.clone(); translate_animation(&mut moved, offset);
        assert!(moved.is_valid());
        for (before, after) in track.keyframes.iter().zip(&moved.keyframes) {
            assert_eq!(after.position, (Vec3::from_array(before.position) + offset).to_array());
            assert_eq!(sky_core::scene_edits::ObjectKeyframe { position: before.position, ..*after }, *before);
        }
        node.position = (Vec3::from_array(node.position) + offset).to_array();
        assert!(transform(&node).abs_diff_eq(Mat4::from_translation(offset) * source, 1e-5));
        assert_eq!(node.source_instance.unwrap().transform, source.to_cols_array());
        let mut rail = ObjectAnimation { points: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]], keyframes: vec![], ..track };
        translate_animation(&mut rail, offset);
        assert_eq!(rail.points, vec![[3.0, 1.0, 6.0], [6.0, 4.0, 9.0]]);
        assert!(rail.is_valid());
    }
    #[test]
    fn source_clone_rejects_cross_map_and_retains_mirrored_matrix() {
        let scene = SceneEdits::new("library".into(), "map".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        let original = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 4.0), Quat::IDENTITY, Vec3::new(1.0, 2.0, 3.0));
        node.asset_key = Some("initial/data/meshes/bin/test.mesh".into());
        node.source_instance = Some(SourceInstance { library: scene.library.clone(), level: scene.level.clone(), index: 3, object_name: "Object".into(), resource: "Test".into(), transform: original.to_cols_array() });
        assert_eq!(transform(&node), original);
        let clipboard = clipboard(); clipboard.copy(&scene, node, None);
        let mut other = SceneEdits::new("library".into(), "other".into());
        assert!(clipboard.paste(&mut other).is_err()); assert!(other.nodes().is_empty());
    }
}
