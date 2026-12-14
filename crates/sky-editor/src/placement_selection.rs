use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target { Node(u32), Original(OriginalTarget) }
impl Target {
    pub(super) fn animation(self) -> Option<sky_core::scene_edits::AnimationTarget> {
        use sky_core::scene_edits::AnimationTarget;
        match self {
            Self::Node(id) => Some(AnimationTarget::Node(id)),
            Self::Original(OriginalTarget::Instance(index)) => Some(AnimationTarget::OriginalInstance(index)),
            _ => None,
        }
    }
}

pub(super) struct Marquee { pointer: i32, start: Vec2, moved: bool }

fn corners(lo: Vec3, hi: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|i| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z }))
}

fn contained(lo: Vec3, hi: Vec3, min: Vec2, max: Vec2, mut project: impl FnMut(Vec3) -> Option<Vec2>) -> bool {
    lo.is_finite() && hi.is_finite() && lo.cmple(hi).all() && corners(lo, hi).into_iter().all(|corner| {
        project(corner).is_some_and(|p| p.is_finite() && p.cmpge(min).all() && p.cmple(max).all())
    })
}

fn transformed_bounds(matrix: Mat4, lo: Vec3, hi: Vec3) -> Option<(Vec3, Vec3)> {
    if !matrix.is_finite() || !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() { return None; }
    Some(corners(lo, hi).map(|p| matrix.transform_point3(p)).into_iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(lo, hi), p| (lo.min(p), hi.max(p))))
}

pub(super) fn node(a: &App, target: Target) -> Option<PropNode> {
    match target {
        Target::Node(id) => a.placement.edits.as_ref()?.node(id).cloned(),
        Target::Original(target) => original_node(a, target),
    }
}

pub(super) fn targets(p: &Placement) -> impl Iterator<Item = Target> + '_ {
    p.multi.iter().copied().chain(p.selected.map(Target::Node)).chain(p.selected_original.map(Target::Original))
}

pub(super) fn select_targets(a: &mut App, mut selection: Vec<Target>) {
    a.placement.selected = None;
    a.placement.selected_original = None;
    if selection.len() == 1 {
        match selection.pop().unwrap() {
            Target::Node(id) => a.placement.selected = Some(id),
            Target::Original(target) => a.placement.selected_original = Some(target),
        }
    }
    a.placement.multi = selection;
    sync_highlight(a);
    workspace(a);
}

pub(super) fn sync_highlight(a: &mut App) {
    let selected = match a.placement.selected_original { Some(OriginalTarget::Instance(i)) => Some(i), _ => None };
    a.selected_object = selected.and_then(|i| a.level.as_ref()?.instances.get(i as usize).map(|instance| instance.object));
    if let Some(level) = a.level.as_mut() { a.renderer.set_selected(&a.gl, level, selected); }
}

pub(super) fn delete(a: &mut App) {
    if !editable(a) || a.placement.stroke.is_some() { return; }
    cancel(a);
    let Some(mut next) = a.placement.edits.clone() else { return };
    let selected: Vec<_> = targets(&a.placement).collect();
    if selected.is_empty() { return; }
    for target in selected {
        let changed = match target {
            Target::Node(id) => next.remove_node(id).is_some(),
            Target::Original(target) => {
                if let OriginalTarget::Instance(index) = target {
                    next.remove_animation(sky_core::scene_edits::AnimationTarget::OriginalInstance(index));
                }
                original_node(a, target).is_some_and(|n| next.upsert_original(original_record(target, &n, true)).is_some())
            }
        };
        if !changed { set_text("edit-status", "无法删除整个选集"); return; }
    }
    if apply(a, next, true) { select_targets(a, Vec::new()); }
}

fn authored_bounds(a: &App, node: &PropNode, rendered_asset: Option<&crate::edit_assets::AssetInstance>) -> Option<(Vec3, Vec3)> {
    match node.kind {
        PropKind::Asset => {
            let asset = rendered_asset?;
            let key = &a.edit_catalog.get(&asset.key)?.key;
            let (lo, hi) = if key.starts_with("imported/") { a.imported_assets.bounds(key)? }
                else { a.edit_assets.mesh_bounds(key)? };
            transformed_bounds(asset.transform, lo, hi)
        }
        PropKind::Ground => {
            let copy = terrain_copy(node)?;
            let terrain = &a.payload.as_ref()?.terrain;
            let (lo, hi) = terrain_copy_triangles(terrain, &copy).flatten().fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(lo, hi), p| (lo.min(p), hi.max(p)));
            lo.is_finite().then_some((lo, hi))
        }
        PropKind::Cloud => {
            let (lo, hi) = sky_render::clouds::authored_cloud_local_bounds();
            transformed_bounds(transform(node), lo, hi)
        }
        kind => {
            let kind = primitive_kind(kind)?;
            let (lo, hi) = sky_render::edit_primitives::local_bounds(kind)?;
            transformed_bounds(transform(node), lo, hi)
        }
    }
}

fn authored(a: &App) -> impl Iterator<Item = (Target, (Vec3, Vec3))> + '_ {
    let mut assets = a.placement.assets.iter();
    a.placement.nodes().iter().filter_map(move |node| {
        let asset = if node.kind == PropKind::Asset && node.asset_key.as_ref().is_some_and(|key| !key.is_empty())
            && node.source_instance.as_ref().is_none_or(|source| a.placement.edits.as_ref().is_some_and(|edits| source.library == edits.library && source.level == edits.level))
        { assets.next() } else { None };
        Some((Target::Node(node.id), authored_bounds(a, node, asset)?))
    })
}

fn pointer(e: &web_sys::PointerEvent) -> Vec2 { Vec2::new(e.client_x() as f32, e.client_y() as f32) }

pub(super) fn begin_box(a: &mut App, e: &web_sys::PointerEvent) -> bool {
    if !editable(a) || !a.placement.editing || a.placement.tool != Tool::Select || a.cam.looking || e.pointer_type() == "touch" || animation::placing_point(&a.placement.animation) { return false; }
    a.placement.marquee = Some(Marquee { pointer: e.pointer_id(), start: pointer(e), moved: false });
    true
}

fn hide_box() {
    if let Some(el) = document().get_element_by_id("edit-selection-box") { let _ = el.set_attribute("hidden", ""); }
}

pub(super) fn clear_box(a: &mut App) {
    if let Some(box_) = a.placement.marquee.take() {
        let _ = by_id("canvas").release_pointer_capture(box_.pointer);
    }
    hide_box();
}

pub(super) fn move_box(a: &mut App, e: &web_sys::PointerEvent) -> bool {
    let Some(box_) = a.placement.marquee.as_mut().filter(|b| b.pointer == e.pointer_id()) else { return false };
    let point = pointer(e);
    box_.moved |= (point - box_.start).length_squared() >= 25.0;
    if box_.moved {
        let lo = point.min(box_.start);
        let size = point.max(box_.start) - lo;
        let el = by_id("edit-selection-box");
        let _ = el.remove_attribute("hidden");
        let _ = el.set_attribute("style", &format!("left:{}px;top:{}px;width:{}px;height:{}px", lo.x, lo.y, size.x, size.y));
    }
    true
}

pub(super) fn finish_box(a: &mut App, e: &web_sys::PointerEvent) -> bool {
    if !a.placement.marquee.as_ref().is_some_and(|b| b.pointer == e.pointer_id()) { return false; }
    let box_ = a.placement.marquee.take().unwrap();
    hide_box();
    let point = pointer(e);
    if !box_.moved && (point - box_.start).length_squared() < 25.0 { return false; }
    let canvas = by_id("canvas");
    let rect = canvas.get_bounding_client_rect();
    let origin = Vec2::new(rect.x() as f32, rect.y() as f32);
    let size = Vec2::new(canvas.client_width() as f32, canvas.client_height() as f32);
    let min = (point.min(box_.start) - origin).max(Vec2::ZERO);
    let max = (point.max(box_.start) - origin).min(size);
    let cam = a.cam.cam;
    let included = |(lo, hi)| contained(lo, hi, min, max, |p| {
        let depth = (p - cam.position).dot(cam.forward());
        (depth >= cam.near && depth <= cam.far).then(|| screen(&cam, p, size)).flatten()
    });
    let mut selection: Vec<_> = authored(a).filter_map(|(target, bounds)| included(bounds).then_some(target)).collect();
    if let Some(level) = &a.level {
        let filter = a.renderer.batch_filter(level);
        for batch in level.batches.iter().filter(|batch| filter.visible(batch)) {
            for &index in &batch.instances {
                if level.instance_visible(index) && level.instance_world_bounds(index).is_some_and(&included) {
                    selection.push(Target::Original(OriginalTarget::Instance(index)));
                }
            }
        }
    }
    if let Some(payload) = &a.payload {
        let edited = a.placement.source_terrain(&payload.terrain);
        for (index, chunk) in edited.as_deref().unwrap_or(&payload.terrain).chunks.iter().enumerate() {
            if !chunk.extra && chunk.index_count > 0 && included((Vec3::from_array(chunk.min), Vec3::from_array(chunk.max))) {
                selection.push(Target::Original(OriginalTarget::TerrainChunk(index as u32)));
            }
        }
    }
    select_targets(a, selection);
    true
}

pub(super) struct TransformPreview {
    entries: Vec<(Target, PropNode)>,
    keyed: Vec<(Target, sky_core::scene_edits::ObjectKeyframe)>,
    pub(super) nodes: std::collections::HashMap<u32, PropNode>,
    native: Vec<(u32, [f32; 16])>,
    native_restore: Vec<(u32, [f32; 16])>,
    animated: Vec<(Target, Mat4)>,
    terrain: bool,
    pub(super) pivot: Vec3,
    pub(super) current_pivot: Vec3,
    mode: TransformMode,
    axis: Option<usize>,
    pub(super) pointer: Option<i32>,
    start: Vec2,
    center: Vec2,
    pixels_per_unit: [Vec2; 3],
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    units_per_pixel: f32,
    ring: [Vec2; 2],
    last_angle: f32,
    angle: f32,
    last: Vec2,
}

fn is_terrain(target: Target, node: &PropNode) -> bool {
    node.kind == PropKind::Ground || matches!(target, Target::Original(OriginalTarget::TerrainChunk(_)))
}

pub(super) fn terrain_selected(a: &App) -> bool {
    targets(&a.placement).any(|target| match target {
        Target::Node(id) => a.placement.edits.as_ref().and_then(|edits| edits.node(id)).is_some_and(|node| node.kind == PropKind::Ground),
        Target::Original(t) => matches!(t, OriginalTarget::TerrainChunk(_)),
    })
}

pub(super) fn anchor(a: &App) -> Option<PropNode> {
    if let Some(preview) = &a.placement.transform_preview {
        return Some(PropNode::new(PropKind::Block, (preview.current_pivot - Vec3::Y * 0.5).to_array()));
    }
    if a.placement.multi.is_empty() { return selected_transform(a); }
    let pivot = pivot(a.placement.multi.iter().filter_map(|&target| node(a, target)) .map(|n| Vec3::from_array(n.position)))?;
    Some(PropNode::new(PropKind::Block, (pivot - Vec3::Y * 0.5).to_array()))
}

fn pivot(points: impl Iterator<Item = Vec3>) -> Option<Vec3> {
    let (sum, count) = points.fold((Vec3::ZERO, 0), |(sum, count), p| (sum + p, count + 1));
    (count > 0).then(|| sum / count as f32)
}

fn constrain_scalar(amount: f32, step: f32, snap: bool) -> f32 {
    if snap { (amount / step).round() * step } else { amount }
}

fn rotate(node: &mut PropNode, pivot: Vec3, delta: Quat) {
    node.position = (pivot + delta * (Vec3::from_array(node.position) - pivot)).to_array();
    let before = Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]);
    let (x, y, z) = (delta * before).to_euler(EulerRot::XYZ);
    node.rotation = [x, y, z];
}

fn scale(node: &mut PropNode, pivot: Vec3, ratio: f32, axis: Option<usize>) {
    let factors = axis.map_or(Vec3::splat(ratio), |i| Vec3::ONE + AXES[i] * (ratio - 1.0));
    node.position = (pivot + (Vec3::from_array(node.position) - pivot) * factors).to_array();
    node.scale = (Vec3::from_array(node.scale) * factors).clamp(Vec3::splat(0.001), Vec3::splat(1000.0)).to_array();
}

pub(super) fn start(a: &mut App, mode: TransformMode, axis: Option<usize>, e: Option<&web_sys::PointerEvent>) -> bool {
    if !editable(a) || !a.placement.editing || a.cam.looking || targets(&a.placement).next().is_none() { return false; }
    if mode == TransformMode::Rotate && terrain_selected(a) { set_text("edit-status", "地形不支持旋转 · 可移动或等比缩放"); return true; }
    cancel(a);
    a.placement.drag = None;
    set_transform_mode(a, mode);
    a.cam.clear_keys();
    let mut entries: Vec<_> = targets(&a.placement).filter_map(|target| Some((target, node(a, target)?))).collect();
    let keyed: Vec<_> = entries.iter_mut().filter_map(|(target, node)| {
        let key = animation::editable_key(a, target.animation()?)?;
        animation::apply_key_pose(node, key);
        Some((*target, key))
    }).collect();
    if !keyed.is_empty() { animation::pause_for_transform(a); }
    let Some(pivot) = pivot(entries.iter().map(|(_, n)| Vec3::from_array(n.position))) else { return false };
    let canvas = by_id("canvas");
    let rect = canvas.get_bounding_client_rect();
    let shift = Vec2::new(rect.x() as f32, rect.y() as f32);
    let size = Vec2::new(canvas.client_width() as f32, canvas.client_height() as f32);
    let cam = a.cam.cam;
    let Some(center) = screen(&cam, pivot, size) else { set_text("edit-status", "选集中心不在相机前方"); return true; };
    let center = center + shift;
    let start = e.map(pointer).or(a.placement.cursor).unwrap_or(center);
    let depth = (pivot - cam.position).dot(cam.forward());
    let units_per_pixel = 2.0 * depth * (cam.fov_y * 0.5).tan() / size.y.max(1.0);
    let unit = depth.max(0.1) * 0.04;
    let pixels_per_unit = AXES.map(|v| screen(&cam, pivot + unit * v, size).map_or(Vec2::ZERO, |tip| (tip + shift - center) / unit));
    let ring = axis.map_or([Vec2::X, Vec2::Y], |i| ring_basis(pixels_per_unit, i));
    if e.is_some() && mode == TransformMode::Rotate && ring[0].perp_dot(ring[1]).abs() < 80.0 { return true; }
    let last_angle = if e.is_some() && mode == TransformMode::Rotate { ring_angle(start - center, ring) } else { 0.0 };
    let native_restore = entries.iter().filter_map(|(target, _)| {
        let Target::Original(OriginalTarget::Instance(index)) = *target else { return None };
        Some((index, a.level.as_ref()?.instances.get(index as usize)?.transform))
    }).collect();
    let animated = if mode == TransformMode::Move { entries.iter().filter_map(|(target, _)| {
        if keyed.iter().any(|(keyed_target, _)| keyed_target == target) { return None; }
        Some((*target, animation::preview_pose(a, target.animation()?)?))
    }).collect() } else { Vec::new() };
    let terrain = entries.iter().any(|(target, _)| matches!(target, Target::Original(OriginalTarget::TerrainChunk(_))));
    a.placement.transform_preview = Some(TransformPreview { entries, nodes: Default::default(), native: Vec::new(), native_restore, animated, keyed, terrain, pivot, current_pivot: pivot, mode, axis, pointer: e.map(web_sys::PointerEvent::pointer_id), start, center, pixels_per_unit, right: cam.right(), up: cam.right().cross(cam.forward()), forward: cam.forward(), units_per_pixel, ring, last_angle, angle: 0.0, last: start });
    if e.is_none() { set_text("edit-status", "移动鼠标 · X/Y/Z 约束轴 · 左键/Enter 确认 · 右键/Esc 取消"); }
    true
}

fn transformed(preview: &TransformPreview, target: Target, baseline: &PropNode, point: Vec2, snap: bool) -> PropNode {
    let mut node = baseline.clone();
    let delta = point - preview.start;
    let axis = preview.axis;
    let axis_pixels = axis.map(|i| preview.pixels_per_unit[i]);
    let (right, up) = (preview.right, preview.up);
    let world = (delta.x * right - delta.y * up) * preview.units_per_pixel;
    let terrain = is_terrain(target, baseline);
    match preview.mode {
        TransformMode::Move => {
            let offset = match (axis, axis_pixels) {
                (Some(i), Some(pixels)) if pixels.length_squared() >= 0.01 => {
                    AXES[i] * constrain_scalar(delta.dot(pixels) / pixels.length_squared(), 0.25, snap)
                }
                (Some(i), _) => AXES[i] * constrain_scalar(-delta.y * preview.units_per_pixel, 0.25, snap),
                _ => if snap { (world * 4.0).round() / 4.0 } else { world },
            };
            node.position = (Vec3::from_array(baseline.position) + offset).to_array();
        }
        TransformMode::Rotate if !terrain => {
            let angle = if preview.pointer.is_some() { preview.angle } else {
                let from = preview.start - preview.center;
                let to = point - preview.center;
                let min = 8.0_f32.powi(2);
                if axis.is_none() && from.length_squared() >= min && to.length_squared() >= min {
                    from.perp_dot(to).atan2(from.dot(to))
                } else { (delta.x - delta.y) * 0.012 }
            };
            let angle = constrain_scalar(angle, std::f32::consts::PI / 12.0, snap);
            if angle != 0.0 { rotate(&mut node, preview.pivot, Quat::from_axis_angle(axis.map_or(preview.forward, |i| AXES[i]), angle)); }
        }
        TransformMode::Scale => {
            let motion = axis_pixels.and_then(Vec2::try_normalize).map_or(delta.x - delta.y, |dir| delta.dot(dir));
            let ratio = if axis.is_none() && (preview.start - preview.center).length() >= 24.0 {
                (point - preview.center).length() / (preview.start - preview.center).length()
            } else { 1.0 + motion / 64.0 };
            let ratio = constrain_scalar(ratio, 0.1, snap).clamp(0.01, 100.0);
            if ratio != 1.0 { scale(&mut node, preview.pivot, ratio, if terrain { None } else { axis }); }
        }
        _ => {}
    }
    node
}

fn update_preview(a: &mut App, point: Vec2, snap: bool) {
    let Some(preview) = a.placement.transform_preview.as_mut() else { return };
    preview.last = point;
    if preview.mode == TransformMode::Rotate && preview.pointer.is_some() {
        let angle = ring_angle(point - preview.center, preview.ring);
        preview.angle += (angle - preview.last_angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        preview.last_angle = angle;
    }
    preview.nodes.clear();
    preview.native.clear();
    let mut terrain = if preview.terrain { a.placement.edits.clone() } else { None };
    let mut pivot_sum = Vec3::ZERO;
    for (target, baseline) in &preview.entries {
        let node = transformed(preview, *target, baseline, point, snap);
        pivot_sum += Vec3::from_array(node.position);
        match *target {
            Target::Node(id) => { preview.nodes.insert(id, node); }
            Target::Original(target @ OriginalTarget::Instance(index)) => {
                if let Some(source) = a.payload.as_ref().and_then(|p| p.instances.get(index as usize)) {
                    let matrix = if preview.keyed.iter().any(|(t, _)| *t == Target::Original(target)) {
                        animation::key_preview(&node, Mat4::from_cols_array(&source.transform).determinant() < 0.0)
                    } else {
                        preview.animated.iter().find(|(t, _)| *t == Target::Original(target)).map_or_else(
                            || sky_render::source_edits::source_instance_transform(&source.transform, &original_record(target, &node, false)),
                            |(_, matrix)| Mat4::from_translation(Vec3::from_array(node.position) - Vec3::from_array(baseline.position)) * *matrix)
                    };
                    preview.native.push((index, matrix.to_cols_array()));
                }
            }
            Target::Original(target) => {
                if let Some(edits) = &mut terrain { let _ = store_transform(edits, 0, Some(target), node, None); }
            }
        }
    }
    preview.current_pivot = pivot_sum / preview.entries.len() as f32;
    a.placement.refresh();
    if let Some(preview) = &a.placement.transform_preview {
        let nodes = a.placement.edits.as_ref().map_or(&[][..], SceneEdits::nodes).iter()
            .filter(|node| node.kind == PropKind::Asset && node.asset_key.as_ref().is_some_and(|key| !key.is_empty()));
        for (node, asset) in nodes.zip(&mut a.placement.assets) {
            if let Some(pose) = preview.nodes.get(&node.id).filter(|_| preview.keyed.iter().any(|(target, _)| *target == Target::Node(node.id))) {
                asset.transform = animation::key_preview(pose, crate::clipboard::transform(node).determinant() < 0.0);
            } else if let Some((_, matrix)) = preview.animated.iter().find(|(target, _)| *target == Target::Node(node.id)) {
                if let Some(moved) = preview.nodes.get(&node.id) {
                    asset.transform = Mat4::from_translation(Vec3::from_array(moved.position) - Vec3::from_array(node.position)) * *matrix;
                }
            }
        }
    }
    render_native(a);
    animation::draw_path(a);
    if let (Some(edits), Some(payload)) = (terrain, &a.payload) {
        let effective = sky_render::source_edits::edit_source_terrain(&payload.terrain, edits.terrain_stamps(), edits.original_edits());
        if let Some(level) = a.level.as_mut() { level.set_source_terrain(&a.gl, &effective); }
        if let Some(terrain) = &mut a.official_terrain { terrain.set_source_terrain(&a.gl, &effective); }
        a.placement.terrain_preview = true;
    }
}

pub(super) fn animation_offset(p: &Placement, target: sky_core::scene_edits::AnimationTarget) -> Vec3 {
    use sky_core::scene_edits::AnimationTarget;
    let Some(preview) = p.transform_preview.as_ref().filter(|preview| preview.mode == TransformMode::Move) else { return Vec3::ZERO; };
    preview.entries.iter().find_map(|(selected, _)| {
        let matches = match (*selected, target) {
            (Target::Node(a), AnimationTarget::Node(b)) => a == b,
            (Target::Original(OriginalTarget::Instance(a)), AnimationTarget::OriginalInstance(b)) => a == b,
            _ => false,
        };
        matches.then(|| preview.current_pivot - preview.pivot)
    }).unwrap_or(Vec3::ZERO)
}

pub(super) fn render_native(a: &mut App) {
    if let (Some(preview), Some(level)) = (&a.placement.transform_preview, &mut a.level) {
        level.set_editor_motion(&a.gl, &preview.native);
    }
}

pub(super) fn move_pointer(a: &mut App, e: &web_sys::PointerEvent) {
    let point = pointer(e);
    a.placement.cursor = Some(point);
    if a.placement.transform_preview.as_ref().is_some_and(|p| p.pointer.is_none_or(|id| id == e.pointer_id())) {
        update_preview(a, point, e.shift_key());
    }
}

pub(super) fn constrain(a: &mut App, axis: usize, snap: bool) {
    let Some(preview) = a.placement.transform_preview.as_mut().filter(|p| p.pointer.is_none()) else { return };
    preview.axis = (preview.axis != Some(axis)).then_some(axis);
    let point = preview.last;
    update_preview(a, point, snap);
}

pub(super) fn cancel(a: &mut App) -> bool {
    clear_box(a);
    let Some(preview) = a.placement.transform_preview.take() else { return false };
    if let Some(level) = a.level.as_mut() { level.set_editor_motion(&a.gl, &preview.native_restore); }
    if preview.terrain { clear_stroke_preview(a); }
    a.placement.refresh();
    true
}

pub(super) fn finish(a: &mut App, snap: bool) {
    let Some(preview) = a.placement.transform_preview.take() else { return };
    let mut valid = false;
    if let Some(mut next) = a.placement.edits.clone() {
        let mut changed = false;
        valid = preview.entries.iter().all(|(target, baseline)| {
            let node = transformed(&preview, *target, baseline, preview.last, snap);
            if &node == baseline { return true; }
            changed = true;
            if let Some((_, key)) = preview.keyed.iter().find(|(t, _)| t == target) {
                return animation::store_key(&mut next, target.animation().unwrap(), *key, &node).is_some();
            }
            let offset = (preview.mode == TransformMode::Move)
                .then(|| Vec3::from_array(node.position) - Vec3::from_array(baseline.position));
            match *target {
                Target::Node(id) => store_transform(&mut next, id, None, node, offset),
                Target::Original(target) => store_transform(&mut next, 0, Some(target), node, offset),
            }.is_some()
        });
        if valid && changed && apply(a, next, true) {
            if let Some(level) = a.level.as_mut() {
                let unchanged: Vec<_> = preview.native_restore.iter().copied().filter(|(index, _)| !a.placement.original_edits().iter().any(|edit| edit.target == OriginalTarget::Instance(*index))).collect();
                level.set_editor_motion(&a.gl, &unchanged);
            }
            return;
        }
    }
    if let Some(level) = a.level.as_mut() { level.set_editor_motion(&a.gl, &preview.native_restore); }
    if preview.terrain { clear_stroke_preview(a); }
    a.placement.refresh();
    if !valid { set_text("edit-status", "选集变换超出范围，未保存"); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_rotation_and_scale_use_common_pivot_without_touching_other_nodes() {
        let mut first = PropNode::new(PropKind::Block, [1.0, 2.0, 0.0]);
        let mut second = PropNode::new(PropKind::Block, [3.0, 2.0, 0.0]);
        let mut other = PropNode::new(PropKind::Block, [5.0, 2.0, 7.0]);
        let unchanged = other.clone();
        let center = pivot([&first, &second].into_iter().map(|n| Vec3::from_array(n.position))).unwrap();
        assert_eq!(center, Vec3::new(2.0, 2.0, 0.0));
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        for (index, node) in [&mut first, &mut second, &mut other].into_iter().enumerate() {
            if index >= 2 { break; }
            rotate(node, center, rotation);
            scale(node, center, 2.0, Some(1));
        }
        assert!(Vec3::from_array(first.position).abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-5));
        assert!(Vec3::from_array(second.position).abs_diff_eq(Vec3::new(2.0, 4.0, 0.0), 1e-5));
        assert_eq!(first.scale, [1.0, 2.0, 1.0]);
        assert_eq!(other, unchanged);
    }

    #[test]
    fn marquee_requires_every_world_corner_and_valid_projection() {
        let (lo, hi) = (Vec3::splat(-1.0), Vec3::ONE);
        let project = |p: Vec3| Some(p.truncate() * (1.0 + p.z * 0.2));
        assert!(contained(lo, hi, Vec2::splat(-1.3), Vec2::splat(1.3), project));
        assert!(!contained(lo, hi, Vec2::splat(-1.1), Vec2::splat(1.1), project));
        assert!(!contained(lo, hi, Vec2::splat(-2.0), Vec2::splat(2.0), |p| (p.z >= 0.0).then_some(p.truncate())));
    }
}
