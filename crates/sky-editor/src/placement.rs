use std::rc::Rc;

use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use sky_core::scene_edits::{OriginalEdit, OriginalTarget, PropKind, PropNode};
use sky_render::{camera::Camera, edit_primitives::{PrimitiveInstance, PrimitiveKind}};
use sky_core::scene_edits::{ClayShape, ClayStamp, SceneEdits, TerrainCopy, TerrainStamp};
use sky_render::{payload::TerrainData, terrain_edits::{terrain_copy_triangles, TerrainClayCache, TerrainClayMesh}};
use web_sys::{HtmlButtonElement, MouseEvent, Storage};
use wasm_bindgen::JsCast;

use crate::{app::{app, App}, dom::*};

#[path = "placement_animation.rs"]
mod animation;
#[path = "placement_selection.rs"]
pub(crate) mod selection;
#[path = "material_properties.rs"]
mod material_properties;
#[path = "placement_portal.rs"]
mod portal_controls;
#[path = "placement_light.rs"]
mod light_controls;

#[derive(Default)]
pub struct Placement {
    key: String,
    saved: Option<String>,
    edits: Option<SceneEdits>,
    positions: Vec<[f32; 3]>,
    error: Option<&'static str>,
    editing: bool,
    tool: Tool,
    category: String,
    asset_page: usize,
    brush_key: Option<String>,
    selected: Option<u32>,
    selected_original: Option<OriginalTarget>,
    multi: Vec<selection::Target>,
    marquee: Option<selection::Marquee>,
    transform_preview: Option<selection::TransformPreview>,
    cursor: Option<Vec2>,
    clipboard: crate::clipboard::Clipboard,
    undo: Vec<SceneEdits>,
    stroke: Option<BrushStroke>,
    terrain_preview: bool,
    clay_preview: bool,
    clay_mesh: Option<TerrainClayMesh>,
    transform_mode: TransformMode,
    drag: Option<Drag>,
    pub(crate) hover: Option<Vec2>,
    pub(crate) collision_revision: u32,
    primitives: Vec<PrimitiveInstance>,
    assets: Vec<crate::edit_assets::AssetInstance>,
    terrain_copies: Vec<TerrainCopy>,
    clay_cache: TerrainClayCache,
    source_terrain_cache: Option<Rc<TerrainData>>,
    animation: animation::State,

}

#[derive(Clone, Copy, PartialEq, Default)]
enum Tool { #[default] Select, Place, Brush, Erase }

#[derive(Clone, Copy, PartialEq, Default)]
enum TransformMode { #[default] Move, Rotate, Scale }

struct BrushStroke {
    edits: SceneEdits,
    last: Option<Vec3>,
    anchor: Option<Vec3>,
    moving: Option<(usize, TerrainStamp)>,
    clay_mode: Option<bool>,
    clay_surface: bool,
    preview_at: f64,
}

struct Drag {
    id: u32,
    original: Option<OriginalTarget>,
    axis: usize,
    origin: Vec3,
    screen_axis: Vec2,
    start: Vec2,
    target: Vec3,
    mode: TransformMode,
    pointer: Option<i32>,
    baseline: PropNode,
    center: Vec2,
    ring_basis: [Vec2; 2],
    angle: f32,
    last_angle: f32,
}

pub(crate) fn tick_animation(a: &mut App, time: f32) {
    if a.placement.transform_preview.is_some() { selection::render_native(a); }
    else { animation::tick(a, time); }
}

pub(crate) fn selection_pointer_down(a: &mut App, e: &web_sys::PointerEvent) -> bool {
    if a.placement.transform_preview.as_ref().is_some_and(|t| t.pointer.is_none()) {
        match e.button() {
            0 => selection::finish(a, e.shift_key()),
            2 => { selection::cancel(a); }
            _ => return false,
        }
        return true;
    }
    if e.button() == 2 { selection::clear_box(a); }
    false
}

pub(crate) fn clear_selection(a: &mut App) {
    selection::cancel(a);
    selection::select_targets(a, Vec::new());
}

pub(crate) fn begin_box(a: &mut App, e: &web_sys::PointerEvent) -> bool { selection::begin_box(a, e) }
pub(crate) fn move_box(a: &mut App, e: &web_sys::PointerEvent) -> bool { selection::move_box(a, e) }
pub(crate) fn finish_box(a: &mut App, e: &web_sys::PointerEvent) -> bool { selection::finish_box(a, e) }

pub fn transform(node: &PropNode) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::from_array(node.scale),
        Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]),
        Vec3::from_array(node.position))
}

fn primitive_kind(kind: PropKind) -> Option<PrimitiveKind> {
    Some(match kind {
        PropKind::Block => PrimitiveKind::Block,
        PropKind::Ground => return None,
        PropKind::Cloud => PrimitiveKind::Cloud,
        PropKind::Grass => PrimitiveKind::Grass,
        PropKind::Flower => PrimitiveKind::Flower,
        PropKind::Portal => PrimitiveKind::Portal,
        PropKind::Checkpoint => PrimitiveKind::Checkpoint,
        PropKind::Asset => return None,
        PropKind::Barrier => PrimitiveKind::Barrier,
        PropKind::Light => PrimitiveKind::Light,
        PropKind::SeamlessPortal => PrimitiveKind::SeamlessPortal,
    })
}

fn storage() -> Option<Storage> {
    window().local_storage().ok().flatten()
}

impl Placement {
    pub fn player_snapshot(library: &str, level: &str) -> Option<Self> {
        let json = js_sys::Reflect::get(&window(), &"skyPlayerScene".into()).ok()?.as_string()?;
        if json.len() > DOCUMENT_LIMIT { return None; }
        let edits = serde_json::from_str::<SceneEdits>(&json).ok()?;
        if !edits.matches(library, &level.to_ascii_lowercase()) { return None; }
        let mut state = Self { edits: Some(edits), ..Self::default() };
        state.refresh();
        Some(state)
    }

    pub fn load(library: &str, level: &str, project: Option<&str>) -> Self {
        let level = level.to_ascii_lowercase();
        let key = format!("sky.sceneEdits.{library}:{level}");
        let key = match project { Some(id) => format!("sky.project.{id}.{key}"), None => key };
        let mut state = Self { key, ..Self::default() };
        let Some(saved) = storage().and_then(|s| s.get_item(&state.key).ok()) else {
            state.error = Some("无法读取本地节点存档");
            return state;
        };
        state.edits = match saved.as_deref() {
            None => Some(SceneEdits::new(library.into(), level)),
            Some(json) if json.len() <= DOCUMENT_LIMIT => serde_json::from_str::<SceneEdits>(json).ok()
                .filter(|edits| edits.matches(library, &level)),
            _ => None,
        };
        if state.edits.is_some() {
            state.refresh();
        } else {
            state.error = Some("节点存档格式无效或版本不兼容，已保留原存档");
        }
        state.saved = saved;
        state
    }

    fn commit(&mut self, edits: SceneEdits, collision: &mut crate::walk::CollisionWorld, terrain: Option<&TerrainData>) -> Result<(), &'static str> {
        let disk = storage().ok_or("无法访问本地节点存档")?;
        if disk.get_item(&self.key).map_err(|_| "无法读取本地节点存档")? != self.saved {
            return Err("存档已在其他窗口修改，请刷新后重试");
        }
        let json = serde_json::to_string(&edits).map_err(|_| "无法编码节点存档")?;
        if json.len() > DOCUMENT_LIMIT { return Err("节点存档过大"); }
        disk.set_item(&self.key, &json).map_err(|_| "保存失败，请检查本地存储空间")?;
        let nodes_changed = collision_nodes_changed(self.nodes(), edits.nodes());
        let surface_changed = nodes_changed || self.terrain_stamps() != edits.terrain_stamps()
            || self.clay_stamps() != edits.clay_stamps() || self.original_edits() != edits.original_edits();
        self.saved = Some(json);
        self.set_committed_edits(edits);
        if surface_changed { self.collision_revision = self.collision_revision.wrapping_add(1); }
        self.refresh();
        if nodes_changed { self.rebuild_collision(collision, terrain); }
        Ok(())
    }

    fn source_terrain_changed(&self, next: &SceneEdits) -> bool {
        self.terrain_stamps() != next.terrain_stamps()
            || source_edits_changed(self.original_edits(), next.original_edits(), true)
    }

    fn set_committed_edits(&mut self, edits: SceneEdits) {
        if self.source_terrain_changed(&edits) { self.source_terrain_cache = None; }
        self.edits = Some(edits);
    }

    pub(crate) fn source_terrain(&mut self, source: &TerrainData) -> Option<Rc<TerrainData>> {
        if self.source_terrain_cache.is_none() && (!self.terrain_stamps().is_empty()
            || self.original_edits().iter().any(|edit| matches!(edit.target, OriginalTarget::TerrainChunk(_))))
        {
            self.source_terrain_cache = Some(Rc::new(sky_render::source_edits::edit_source_terrain(
                source, self.terrain_stamps(), self.original_edits(),
            )));
        }
        self.source_terrain_cache.clone()
    }

    fn refresh(&mut self) {
        let Some(edits) = self.stroke.as_ref().map(|s| &s.edits).or(self.edits.as_ref()) else { return };
        self.positions.clear();
        self.primitives.clear();
        self.assets.clear();
        self.terrain_copies.clear();
        for node in edits.nodes() {
            let preview = self.drag.as_ref().filter(|d| d.id == node.id).map(drag_node);
            let node = self.transform_preview.as_ref().and_then(|p| p.nodes.get(&node.id)).or(preview.as_ref()).unwrap_or(node);
            let kind = match node.kind {
                PropKind::Block => {
                    if node.scale == [1.0; 3] && node.rotation == [0.0; 3] { self.positions.push(node.position); }
                    else { self.primitives.push(PrimitiveInstance { kind: PrimitiveKind::Block, transform: transform(node) }); }
                    continue;
                }
                PropKind::Asset => {
                    if let Some(mut asset) = crate::edit_assets::AssetInstance::from_node(node) {
                        if let Some(source) = &node.source_instance {
                            if source.library != edits.library || source.level != edits.level { continue; }
                            asset.key = crate::edit_assets::source_key(source.index, &source.object_name, &source.resource, &asset.key);
                        }
                        self.assets.push(asset);
                    }
                    continue;
                }
                PropKind::Ground => {
                    self.terrain_copies.extend(terrain_copy(node));
                    continue;
                }
                kind => primitive_kind(kind).unwrap(),
            };
            self.primitives.push(PrimitiveInstance { kind, transform: transform(node) });
        }
    }

    pub fn scene_edits(&self) -> Option<&SceneEdits> { self.edits.as_ref() }

    pub fn nodes(&self) -> &[PropNode] {
        self.edits.as_ref().map_or(&[], SceneEdits::nodes)
    }

    pub fn terrain_stamps(&self) -> &[TerrainStamp] {
        self.edits.as_ref().map_or(&[], SceneEdits::terrain_stamps)
    }

    fn clay_stamps(&self) -> &[ClayStamp] {
        self.edits.as_ref().map_or(&[], SceneEdits::clay_stamps)
    }

    pub fn original_edits(&self) -> &[OriginalEdit] {
        self.edits.as_ref().map_or(&[], SceneEdits::original_edits)
    }

    pub fn scene_key(&self) -> &str { &self.key }
    pub fn assets(&self) -> &[crate::edit_assets::AssetInstance] { &self.assets }
    pub fn primitives(&self) -> &[PrimitiveInstance] { &self.primitives }
    pub fn editing(&self) -> bool { self.editing }
    pub fn terrain_copies(&self) -> &[TerrainCopy] { &self.terrain_copies }
    pub fn rebuild_collision(&self, collision: &mut crate::walk::CollisionWorld, terrain: Option<&TerrainData>) {
        collision.set_blocks(self.positions());
        for node in self.nodes().iter().filter(|n| n.kind == PropKind::Barrier || n.kind == PropKind::Block && (n.scale != [1.0; 3] || n.rotation != [0.0; 3])) {
            collision.add_edit_block(transform(node));
        }
        if let Some(terrain) = terrain {
            for copy in self.nodes().iter().filter_map(terrain_copy) {
                collision.add_terrain_copy(terrain_copy_triangles(terrain, &copy));
            }
        }
    }

    /// Authored point lights for the renderer; empty when there are none so stale lights clear.
    pub fn lights(&self) -> Vec<sky_render::light_tiles::EditorLight> {
        self.nodes().iter().filter(|n| n.kind == PropKind::Light).filter_map(|n| {
            let light = n.light?;
            Some(sky_render::light_tiles::EditorLight { position: n.position, color: light.color, intensity: light.intensity, radius: light.radius })
        }).collect()
    }

    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }
}

// Only these authored nodes contribute to the block/copy collision layer.
fn collision_nodes_changed(before: &[PropNode], after: &[PropNode]) -> bool {
    let collidable = |node: &&PropNode| matches!(node.kind, PropKind::Block | PropKind::Ground | PropKind::Barrier);
    !before.iter().filter(collidable).eq(after.iter().filter(collidable))
}

fn editable(a: &App) -> bool {
    a.level.is_some() && a.load.finished.is_some() && a.walker.is_none()
        && a.placed_blocks.is_some() && a.placement.edits.is_some()
}

pub fn wire() {
    wire_workspace();
}

fn ground_hit(world: &crate::walk::CollisionWorld, origin: Vec3, ray: Vec3) -> Option<Vec3> {
    if !origin.is_finite() || !ray.is_finite() || ray.y >= 0.0 || origin.abs().max_element() > 1_000_000.0 {
        return None;
    }
    // The collision grid scans the ray's XZ bounds, so keep editing local.
    let segment = ray * 200.0;
    let (t, normal) = world.raycast(origin, segment)?;
    (t > 0.0 && normal.y >= crate::walk::MAX_SLOPE_NY).then_some(origin + segment * t)
}

pub fn click(a: &mut App, ray: Vec3, client_x: f32, client_y: f32) -> bool {
    a.placement.editing && workspace_click(a, ray, client_x, client_y)
}

fn chosen(a: &App) -> Option<(PropKind, Option<String>)> {
    let key = select("edit-asset").value();
    if let Some(key) = key.strip_prefix("asset:") {
        return a.edit_catalog.get(key).map(|_| (PropKind::Asset, Some(key.into())));
    }
    BUILTINS.iter().find(|item| item.0 == key).map(|item| (item.3, None))
}

fn workspace_click(a: &mut App, ray: Vec3, client_x: f32, client_y: f32) -> bool {
    if !editable(a) || a.cam.looking { return true; }
    if animation::place_point(a, ray) { return true; }
    let origin = a.cam.cam.position;
    match a.placement.tool {
        Tool::Select => {
            if crate::region_overlay::pick(a, client_x, client_y) { return true; }
            let authored = a.placement.nodes().iter().filter_map(|node| {
                let delta = node_center(node) - origin;
                let depth = delta.dot(ray);
                let radius = (Vec3::from_array(node.scale).max_element() * 0.55).clamp(0.25, 32.0);
                (depth > 0.0 && (delta - depth * ray).length_squared() <= radius * radius).then_some((depth, None, Some(node.id)))
            }).min_by(|a,b| a.0.total_cmp(&b.0));
            let model = a.level.as_ref().and_then(|level| level.pick_hit(origin, ray, &a.renderer.batch_filter(level)))
                .filter(|(index, _)| !a.placement.original_edits().iter().any(|e| e.target == OriginalTarget::Instance(*index) && e.deleted))
                .map(|(index, depth)| (depth, Some(OriginalTarget::Instance(index)), None));
            let terrain = a.payload.as_ref().and_then(|payload| {
                let edited = a.placement.source_terrain(&payload.terrain);
                sky_render::source_edits::pick_source_terrain(edited.as_deref().unwrap_or(&payload.terrain), origin, ray)
            }).map(|(chunk, depth)| (depth, Some(OriginalTarget::TerrainChunk(chunk)), None));
            let hit = [authored, model, terrain].into_iter().flatten().min_by(|a,b| a.0.total_cmp(&b.0));
            let target = hit.and_then(|(_, original, authored)| original.map(selection::Target::Original).or(authored.map(selection::Target::Node)));
            selection::select_targets(a, target.into_iter().collect());
            return true;
        }
        Tool::Place => {
            let Some((kind, key)) = chosen(a) else { set_text("edit-status", "请选择资产"); return true };
            let Some(node) = place_node(a, ray, kind, key) else {
                set_text("edit-status", "请对准 200 米内的平缓表面");
                return true;
            };
            let Some(mut next) = a.placement.edits.clone() else { return true };
            let Some(id) = next.add_node(node) else { set_text("edit-status", "无法添加节点，已达上限或数据无效"); return true };
            if kind == PropKind::SeamlessPortal { pair_seamless(&mut next, id); }
            if apply(a, next, true) { selection::select_targets(a, vec![selection::Target::Node(id)]); }
        }
        Tool::Brush | Tool::Erase => {}
    }
    true
}

/// Link a new seamless portal to the latest unpaired one; it takes that portal's rotation and size.
fn pair_seamless(next: &mut SceneEdits, id: u32) {
    let partner = next.nodes().iter().rev()
        .find(|n| n.kind == PropKind::SeamlessPortal && n.id != id && n.link.is_none())
        .map(|n| (n.id, n.rotation, n.scale));
    match partner {
        Some((other, rotation, scale)) => {
            next.mutate_node(other, |n| n.link = Some(id));
            next.mutate_node(id, |n| { n.link = Some(other); n.rotation = rotation; n.scale = scale; });
            set_text("edit-status", &format!("无缝传送门 #{other} ↔ #{id} 已配对：按放置 #{other} 时的镜头朝向穿过它会从 #{id} 出来，反向穿过 #{id} 回到 #{other}"));
        }
        None => set_text("edit-status", &format!("已放置无缝传送门 #{id}，再放一个作为出口即可自动配对")),
    }
}

fn brush_kind(kind: PropKind) -> bool {
    matches!(kind, PropKind::Cloud | PropKind::Ground | PropKind::Grass | PropKind::Flower)
}

fn paint_hit(a: &App, ray: Vec3, sky: bool) -> Option<Vec3> {
    let hit = ground_hit(&a.collision, a.cam.cam.position, ray);
    if sky { return Some(hit.map_or(a.cam.cam.position + ray * 24.0, |p| p + Vec3::Y * 7.0)); }
    hit
}

fn place_node(a: &App, ray: Vec3, kind: PropKind, key: Option<String>) -> Option<PropNode> {
    let at = paint_hit(a, ray, kind == PropKind::Cloud)?;
    let mut node = PropNode::new(kind, at.to_array());
    node.asset_key = key;
    if kind == PropKind::Portal { node.rotation[1] = a.cam.cam.yaw; }
    if kind == PropKind::Barrier { node.rotation[1] = a.cam.cam.yaw; node.scale = [4.0, 3.0, 0.25]; }
    // Seamless portal: a 3 × 4 m doorway, 0.5 m deep trigger box, centred at half height.
    if kind == PropKind::SeamlessPortal { node.rotation[1] = a.cam.cam.yaw; node.scale = [3.0, 4.0, 0.5]; node.position[1] += 2.0; }
    if kind == PropKind::Light { node.position[1] += 1.5; }
    Some(node)
}

fn selected_brush(a: &App) -> PropKind {
    a.placement.brush_key.as_deref()
        .and_then(|key| BUILTINS.iter().find(|item| item.0 == key).map(|item| item.3))
        .or_else(|| chosen(a).map(|item| item.0).filter(|kind| brush_kind(*kind)))
        .unwrap_or(PropKind::Grass)
}

fn brush_radius(kind: PropKind, erase: bool) -> f32 {
    if kind == PropKind::Ground && !erase {
        slider("edit-ground-radius", 1.0, 0.25, 30.0)
    } else {
        slider("edit-radius", 4.0, 1.0, 30.0)
    }
}

fn ground_height() -> f32 { slider("edit-ground-height", 0.25, 0.1, 8.0) }

fn terrain_stamp(center: Vec3, radius: f32) -> TerrainStamp {
    let mode = select("edit-terrain-mode").value();
    TerrainStamp {
        center: center.to_array(), radius,
        height: match mode.as_str() { "lower" => -ground_height(), "flatten" | "smooth" | "move" => 0.0, _ => ground_height() },
        slope: [0.0; 2],
        flatten: if mode == "flatten" { slider("edit-strength", 0.2, 0.025, 1.0) } else { 0.0 },
        smooth: if mode == "smooth" { slider("edit-strength", 0.2, 0.025, 1.0) } else { 0.0 },
    }
}

fn terrain_pick(stamps: &[TerrainStamp], point: Vec3) -> Option<(usize, TerrainStamp)> {
    stamps.iter().copied().enumerate().rev().filter_map(|(i, stamp)| {
        let delta = Vec3::from_array(stamp.center) - point;
        let score = delta.x.hypot(delta.z) / stamp.radius;
        (score < 1.0).then_some((score, i, stamp))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, i, stamp)| (i, stamp))
}

fn terrain_copy(node: &PropNode) -> Option<TerrainCopy> {
    Some(TerrainCopy { chunk: node.terrain_chunk?, position: node.position, scale: node.scale[0] })
}

fn clay_hit(a: &App, ray: Vec3, subtract: bool) -> Option<Vec3> {
    let origin = a.cam.cam.position;
    let delta = ray * 200.0;
    let hit = if subtract { a.collision.clay_hit(origin, delta) }
        else { a.collision.terrain_hit(origin, delta) };
    hit.map(|(t, _)| origin + delta * t)
}

fn new_ground_center(a: &App, ray: Vec3) -> Vec3 {
    let cam = &a.cam.cam;
    let depth = slider("edit-ground-distance", 12.0, 2.0, 80.0);
    cam.position + ray * (depth / ray.dot(cam.forward()).max(0.05))
}

fn brush_hit(a: &App, ray: Vec3, kind: PropKind, erase: bool, radius: f32) -> Option<(Vec3, bool)> {
    let origin = a.cam.cam.position;
    let segment = ray * 200.0;
    let terrain_hit = || a.collision.terrain_hit(origin, segment).map(|(t, _)| (origin + segment * t, true));
    if erase {
        let nodes = a.placement.stroke.as_ref().map_or(a.placement.nodes(), |s| s.edits.nodes());
        nodes.iter().filter(|n| brush_kind(n.kind)).filter_map(|n| {
            let delta = Vec3::from_array(n.position) - origin;
            let depth = delta.dot(ray);
            (depth > 0.0 && depth < 200.0 && (delta - ray * depth).length() <= radius).then_some(depth)
        }).min_by(f32::total_cmp).map(|d| (origin + ray * d, false))
          .or_else(terrain_hit).or_else(|| ground_hit(&a.collision, origin, ray).map(|p| (p, true)))
    } else if kind == PropKind::Ground {
        terrain_hit()
    } else {
        paint_hit(a, ray, kind == PropKind::Cloud).map(|p| (p, kind != PropKind::Cloud))
    }
}

pub(crate) fn hover_ghost(a: &App, ray: Vec3) -> Option<crate::edit_ghost::Ghost> {
    use crate::edit_ghost::Ghost;
    if !editable(a) || a.cam.looking || a.placement.drag.is_some() || a.placement.stroke.is_some() { return None; }
    if !a.placement.editing { return None; }
    match a.placement.tool {
        Tool::Select => None,
        Tool::Place => {
            let (kind, key) = chosen(a)?;
            let node = place_node(a, ray, kind, key)?;
            if let Some(asset) = crate::edit_assets::AssetInstance::from_node(&node) {
                Some(Ghost::Asset(asset))
            } else {
                Some(Ghost::Primitive(PrimitiveInstance { kind: primitive_kind(kind)?, transform: transform(&node) }))
            }
        }
        Tool::Brush | Tool::Erase => {
            let erase = a.placement.tool == Tool::Erase;
            let kind = selected_brush(a);
            let radius = brush_radius(kind, erase);
            let mode = select("edit-terrain-mode").value();
            if !erase && kind == PropKind::Ground && matches!(mode.as_str(), "add" | "carve") {
                a.official_terrain.as_ref()?;
                let surface = clay_hit(a, ray, mode == "carve");
                let center = match surface {
                    Some(hit) => hit,
                    None if mode == "add" => new_ground_center(a, ray),
                    None => return None,
                };
                let ground = (mode == "add" && a.official_terrain.as_ref().is_some_and(|t| t.has_grass_brush(&a.programs, &a.terrain_textures)))
                    .then(|| ground_clay_stamp(center, radius, ground_height(), false));
                return Some(Ghost::Brush { center, radius, surface: surface.is_some(), stamp: None, cloud: None, ground });
            }
            let (center, surface) = brush_hit(a, ray, kind, erase, radius)?;
            if !erase && kind == PropKind::Ground && select("edit-terrain-mode").value() == "move" {
                let (_, picked) = terrain_pick(a.placement.terrain_stamps(), center)?;
                let at = Vec3::from_array(picked.center);
                let ray = Vec3::NEG_Y * 200.0;
                let start = Vec3::new(at.x, center.y + 100.0, at.z);
                let y = a.collision.terrain_hit(start, ray).map_or(center.y, |(t, _)| start.y + ray.y * t);
                return Some(Ghost::Brush { center: Vec3::new(at.x, y, at.z), radius: picked.radius, surface: true, stamp: None, cloud: None, ground: None });
            }
            let stamp = (!erase && kind == PropKind::Ground).then(|| terrain_stamp(center, radius));
            let cloud = (!erase && kind == PropKind::Cloud).then(|| PrimitiveInstance {
                kind: PrimitiveKind::Cloud,
                transform: Mat4::from_scale_rotation_translation(Vec3::new(radius * 2.0, radius, radius * 2.0), Quat::IDENTITY, center),
            });
            Some(Ghost::Brush { center, radius, surface, stamp, cloud, ground: None })
        }
    }
}

fn slider(id: &str, default: f32, lo: f32, hi: f32) -> f32 {
    let value = input(id).value_as_number() as f32;
    if value.is_finite() { value.clamp(lo, hi) } else { default }
}

pub(crate) fn grass_stamp(center: Vec3, radius: f32, strength: f32) -> ClayStamp {
    let height = (radius * (0.12 + strength * 0.26)).max(0.1);
    clay_stamp(center, radius, height, false)
}

fn clay_stamp(center: Vec3, radius: f32, height: f32, subtract: bool) -> ClayStamp {
    ClayStamp { center: center.to_array(), radius, height, subtract, grass: !subtract, shape: ClayShape::Round }
}

fn ground_clay_stamp(center: Vec3, radius: f32, height: f32, subtract: bool) -> ClayStamp {
    let shape = if subtract { ClayShape::Round } else { match select("edit-ground-shape").value().as_str() {
        "plateau" => ClayShape::Plateau,
        "ridge" => ClayShape::Ridge,
        "dune" => ClayShape::Dune,
        _ => ClayShape::Round,
    } };
    ClayStamp { shape, ..clay_stamp(center, radius, height, subtract) }
}

pub fn begin_stroke(a: &mut App, ray: Vec3) -> bool {
    if !a.placement.editing || !matches!(a.placement.tool, Tool::Brush | Tool::Erase) { return false; }
    if !editable(a) || a.cam.looking || a.placement.stroke.is_some() { return true; }
    if let Some(edits) = a.placement.edits.clone() {
        let kind = selected_brush(a);
        let mut stroke = BrushStroke { edits, last: None, anchor: None, moving: None, clay_mode: None, clay_surface: false, preview_at: f64::NEG_INFINITY };
        if a.placement.tool == Tool::Brush && kind == PropKind::Ground && select("edit-terrain-mode").value() == "move" {
            let Some((center, _)) = brush_hit(a, ray, kind, false, brush_radius(kind, false)) else { return true; };
            let Some(picked) = terrain_pick(stroke.edits.terrain_stamps(), center) else {
                set_text("edit-status", "请对准已刷过的地形笔触");
                return true;
            };
            stroke.anchor = Some(center);
            stroke.moving = Some(picked);
            set_text("edit-status", &format!("已选中地形笔触 #{} · 拖动移动", picked.0 + 1));
        }
        let mode = select("edit-terrain-mode").value();
        if a.placement.tool == Tool::Brush && kind == PropKind::Ground && matches!(mode.as_str(), "add" | "carve") {
            if a.official_terrain.is_none() || a.renderer.terrain_view != 0 {
                set_text("edit-status", "请启用当前地图的原版地形显示");
                return true;
            }
            let subtract = mode == "carve";
            if !subtract && (!a.official_terrain.as_ref().is_some_and(|t| t.has_grass_brush(&a.programs, &a.terrain_textures))
                || !a.payload.as_ref().is_some_and(|p| sky_render::terrain_edits::grass_sample_position(&p.terrain).is_some())) {
                set_text("edit-status", "当前地图没有可用的原版草地材质");
                return true;
            }
            stroke.clay_mode = Some(subtract);
            stroke.clay_surface = clay_hit(a, ray, subtract).is_some();
            if subtract && !stroke.clay_surface {
                set_text("edit-status", "请对准新增的粘土地形");
                return true;
            }
        }
        a.placement.stroke = Some(stroke);
        stroke_move(a, ray);
    }
    true
}

pub fn stroke_move(a: &mut App, ray: Vec3) {
    if a.placement.stroke.is_none() { return; }
    let erase = a.placement.tool == Tool::Erase;
    let kind = selected_brush(a);
    let radius = brush_radius(kind, erase);
    let density = slider("edit-density", 4.0, 1.0, 32.0);
    let cloud = kind == PropKind::Cloud && !erase;
    let active = a.placement.stroke.as_ref().unwrap();
    let clay = active.clay_mode;
    let clay_height = clay.map(|_| ground_height());
    let sculpt = kind == PropKind::Ground && !erase && clay.is_none();
    let anchor = active.anchor;
    let hit = if let Some(subtract) = clay {
        if active.clay_surface { clay_hit(a, ray, subtract) }
        else { Some(new_ground_center(a, ray)) }
    } else if cloud && anchor.is_some() {
        // Keep the stroke at its starting depth so the horizon cannot split the cloud trail.
        let origin = a.cam.cam.position;
        let forward = a.cam.cam.forward();
        let depth = (anchor.unwrap() - origin).dot(forward) / ray.dot(forward);
        (depth.is_finite() && depth > 0.0).then(|| origin + ray * depth)
    } else {
        brush_hit(a, ray, kind, erase, radius).map(|hit| hit.0)
    };
    let stroke = a.placement.stroke.as_mut().unwrap();
    let Some(center) = hit else {
        stroke.last = None;
        return;
    };
    let anchor = *stroke.anchor.get_or_insert(center);
    let terrain_changed = if let Some((index, original)) = stroke.moving {
        let mut moved = original;
        let offset = center - anchor;
        // Move the brush footprint along the surface without sampling its own preview.
        moved.center = (Vec3::from_array(original.center) + Vec3::new(offset.x, 0.0, offset.z)).to_array();
        let changed = stroke.edits.terrain_stamps()[index] != moved;
        changed && stroke.edits.replace_terrain_stamp(index, moved).is_some()
    } else {
        let spacing = if clay.is_some() { radius * 0.45 } else if cloud || sculpt { radius * 0.65 } else if matches!(kind, PropKind::Grass | PropKind::Flower) { radius * 1.2 } else { (radius * 1.6 / density.sqrt()).max(0.2) };
        let last = stroke.last.unwrap_or(center);
        let delta = center - last;
        let distance = if sculpt { delta.x.hypot(delta.z) } else { delta.length() };
        let steps = if stroke.last.is_none() { 1 } else { (distance / spacing).floor() as usize };
        if steps == 0 { return; }
        // Start a fresh segment after a large jump between separate surfaces.
        let bridge = steps <= 32 && distance <= 60.0 && stroke.last.is_some();
        let samples = if bridge { steps } else { 1 };
        let mut terrain_changed = false;
        for step in 1..=samples {
            let p = if bridge { last + delta * (step as f32 * spacing / distance) } else { center };
            let p = if sculpt && step as f32 * spacing + 0.01 < distance && bridge {
                let start = p + Vec3::Y * (radius + 2.0);
                let down = Vec3::NEG_Y * (radius * 2.0 + 4.0);
                let Some((t, _)) = a.collision.terrain_hit(start, down) else { continue; };
                start + down * t
            } else { p };
            if let Some((subtract, height)) = clay.zip(clay_height) {
                let stamp = ground_clay_stamp(p, radius, height, subtract);
                if stroke.edits.add_clay_stamp(stamp).is_none() {
                    set_text("edit-status", "粘土笔触参数无效");
                    break;
                }
                terrain_changed = true;
            } else {
                terrain_changed |= paint_dab(&mut stroke.edits, &a.collision, p, anchor.y, radius, density, kind, erase);
            }
        }
        stroke.last = Some(if bridge { last + delta * (steps as f32 * spacing / distance) } else { center });
        terrain_changed
    };
    if terrain_changed && clay.is_some() && js_sys::Date::now() - stroke.preview_at >= 90.0 {
        stroke.preview_at = js_sys::Date::now();
        a.placement.clay_preview = true;
        preview_clay(a);
    } else if terrain_changed && clay.is_none() && js_sys::Date::now() - stroke.preview_at >= 55.0 {
        stroke.preview_at = js_sys::Date::now();
        a.placement.terrain_preview = true;
        update_terrain(a, true);
    }
    if !sculpt && clay.is_none() { a.placement.refresh(); }
}

fn paint_dab(next: &mut SceneEdits, collision: &crate::walk::CollisionWorld, center: Vec3, target_y: f32, radius: f32, density: f32, kind: PropKind, erase: bool) -> bool {
    if erase {
        let ids: Vec<_> = next.nodes().iter().filter(|n| brush_kind(n.kind) && Vec3::from_array(n.position).distance(center) <= radius).map(|n| n.id).collect();
        for id in ids { next.remove_node(id); }
        let count = next.terrain_stamps().len();
        next.erase_terrain_stamps(center.to_array(), radius);
        return count != next.terrain_stamps().len();
    }
    if kind == PropKind::Ground {
        let mut stamp = terrain_stamp(center, radius);
        if stamp.flatten > 0.0 { stamp.center[1] = target_y; }
        return next.add_terrain_stamp(stamp).is_some();
    }
    let cloud = kind == PropKind::Cloud;
    // Grass / flowers: one native FlowerPatch ellipsoid covering the brush circle.
    // FlowerBarn only seeds where a terrain triangle's centroid lies inside the
    // patch, so tiny per-blade patches grow almost nothing in game.
    let plant = matches!(kind, PropKind::Grass | PropKind::Flower);
    let samples = if cloud || plant { 1 } else { density.round() as usize };
    let phase = js_sys::Math::random() as f32 * std::f32::consts::TAU;
    for i in 0..samples {
        let r = radius * (i as f32 / samples as f32).sqrt();
        let angle = i as f32 * 2.3999631 + phase;
        let mut p = center + Vec3::new(angle.cos() * r, 0.0, angle.sin() * r);
        if !cloud && i > 0 {
            let start = p + Vec3::Y * (radius + 1.0);
            let d = Vec3::NEG_Y * (radius * 2.0 + 3.0);
            let Some((t, n)) = collision.raycast(start, d) else { continue; };
            if n.y < crate::walk::MAX_SLOPE_NY { continue; }
            p = start + d * t;
        }
        let mut node = PropNode::new(kind, p.to_array());
        if cloud {
            node.scale = [radius * 2.0, radius, radius * 2.0];
        } else if plant {
            node.scale = [radius * 2.0; 3];
        } else {
            node.rotation[1] = angle.rem_euclid(std::f32::consts::TAU);
            node.scale = [0.75 + (angle.cos() + 1.0) * 0.22; 3];
        }
        if next.add_node(node).is_none() { set_text("edit-status", "已达到节点上限"); break; }
    }
    false
}

pub fn finish_stroke(a: &mut App) {
    if let Some(stroke) = a.placement.stroke.take() {
        let next = stroke.edits;
        if a.placement.edits.as_ref().is_some_and(|old| old != &next) && apply(a, next, true) { return; }
        clear_stroke_preview(a);
        a.placement.refresh();
    }
}

fn clear_stroke_preview(a: &mut App) {
    if std::mem::take(&mut a.placement.terrain_preview) { update_terrain(a, false); }
    if std::mem::take(&mut a.placement.clay_preview) { upload_clay(a); }
}

fn node_center(node: &PropNode) -> Vec3 {
    let height = match node.kind { PropKind::Portal => 1.15, PropKind::Ground | PropKind::Grass | PropKind::Flower => 0.0, _ => 0.5 };
    transform(node).transform_point3(Vec3::Y * height)
}

fn screen(cam: &Camera, p: Vec3, size: Vec2) -> Option<Vec2> {
    if (p - cam.position).dot(cam.forward()) <= 0.05 { return None; }
    let q = cam.view_proj_gl().project_point3(p);
    Some(Vec2::new(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5) * size)
}

fn svg(id: &str) -> web_sys::Element { document().get_element_by_id(id).unwrap() }
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const LINES: [&str; 3] = ["gizmo-x", "gizmo-y", "gizmo-z"];
const RINGS: [&str; 3] = ["gizmo-ring-x", "gizmo-ring-y", "gizmo-ring-z"];
const MODES: [(TransformMode, &str, &str); 3] = [
    (TransformMode::Move, "move", "移动 · 拖动箭头 · Shift 吸附 0.25 · Esc 取消"),
    (TransformMode::Rotate, "rotate", "旋转 · 拖动旋转环 · Shift 吸附 15° · Esc 取消"),
    (TransformMode::Scale, "scale", "缩放 · 拖动方块 · Shift 吸附 0.1 倍 · Esc 取消"),
];

fn axes(cam: &Camera, node: &PropNode, mode: TransformMode, size: Vec2) -> Option<(Vec2, [Vec2; 3])> {
    let p = node_center(node);
    let origin = screen(cam, p, size)?;
    let unit = ((p - cam.position).dot(cam.forward()) * 0.12).max(0.02);
    let orientation = if mode == TransformMode::Scale { Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]) } else { Quat::IDENTITY };
    Some((origin, AXES.map(|axis| screen(cam, p + orientation * axis * unit, size).map_or(Vec2::ZERO, |tip| (tip - origin) / unit))))
}

fn ring_basis(directions: [Vec2; 3], axis: usize) -> [Vec2; 2] {
    let u = directions[(axis + 1) % 3];
    let v = directions[(axis + 2) % 3];
    let scale = 64.0 / u.length().max(v.length()).max(0.01);
    [u * scale, v * scale]
}

fn ring_angle(point: Vec2, basis: [Vec2; 2]) -> f32 {
    let [u, v] = basis;
    let determinant = u.perp_dot(v);
    (u.perp_dot(point) / determinant).atan2(point.perp_dot(v) / determinant)
}

fn set_transform_mode(a: &mut App, mode: TransformMode) {
    if mode == TransformMode::Rotate && selection::terrain_selected(a) {
        set_text("edit-status", "地形不支持旋转 · 可移动或等比缩放");
        return;
    }
    // A mode change cancels its preview instead of committing an unfinished drag.
    if a.placement.drag.take().is_some() { a.placement.refresh(); }
    a.placement.transform_mode = mode;
    for (item, name, hint) in MODES {
        let _ = by_id(&format!("edit-mode-{name}")).set_attribute("aria-pressed", if item == mode { "true" } else { "false" });
        if item == mode { set_text("edit-status", hint); }
    }
    change_tool(a, Tool::Select);
}

pub fn update_gizmo(a: &App, cam: &Camera, width: f32, height: f32) {
    let p = &a.placement;
    if !p.editing { return; }
    let gizmo = svg("edit-gizmo");
    let node = selection::anchor(a);
    let terrain = selection::terrain_selected(a);
    if terrain { let _ = by_id("edit-mode-rotate").set_attribute("disabled", ""); }
    else { let _ = by_id("edit-mode-rotate").remove_attribute("disabled"); }
    let projection = node.filter(|_| p.tool == Tool::Select && !a.cam.looking).and_then(|n| {
        let preview = p.drag.as_ref().map(drag_node);
        axes(cam, preview.as_ref().unwrap_or(&n), p.transform_mode, Vec2::new(width, height))
    });
    if let Some((origin, directions)) = projection.filter(|(o, _)| o.x > 0.0 && o.y > 0.0 && o.x < width && o.y < height) {
        let _ = gizmo.remove_attribute("hidden");
        let mode = MODES.iter().find(|(mode, _, _)| *mode == p.transform_mode).unwrap().1;
        let _ = gizmo.set_attribute("data-mode", mode);
        let _ = gizmo.set_attribute("data-dragging", if p.drag.is_some() { "true" } else { "false" });
        for (axis, id) in LINES.into_iter().enumerate() {
            let line = svg(id);
            let direction = directions[axis].normalize_or_zero();
            let tip = origin + direction * 64.0;
            for (key, value) in [("x1", origin.x), ("y1", origin.y), ("x2", tip.x), ("y2", tip.y)] {
                let _ = line.set_attribute(key, &value.to_string());
            }
            let _ = line.set_attribute("marker-end", if p.transform_mode == TransformMode::Scale { "url(#edit-gizmo-square)" } else { "url(#edit-gizmo-tip)" });
            let _ = line.set_attribute("visibility", if direction == Vec2::ZERO { "hidden" } else { "visible" });
            if p.transform_mode != TransformMode::Rotate { continue; }
            let basis = ring_basis(directions, axis);
            let ring = svg(RINGS[axis]);
            let points = (0..=64).map(|step| {
                let angle = step as f32 / 64.0 * std::f32::consts::TAU;
                let point = origin + basis[0] * angle.cos() + basis[1] * angle.sin();
                format!("{}{},{}", if step == 0 { "M" } else { "L" }, point.x, point.y)
            }).collect::<Vec<_>>().join(" ");
            let _ = ring.set_attribute("d", &(points + " Z"));
            let _ = ring.set_attribute("visibility", if basis[0].perp_dot(basis[1]).abs() < 80.0 || terrain { "hidden" } else { "visible" });
        }
    } else { let _ = gizmo.set_attribute("hidden", ""); }
}

fn drag_node(drag: &Drag) -> PropNode {
    let mut node = drag.baseline.clone();
    let amount = (drag.target - drag.origin)[drag.axis];
    if amount == 0.0 { return node; }
    let terrain = drag.original.is_some_and(|target| matches!(target, OriginalTarget::TerrainChunk(_))) || node.terrain_chunk.is_some();
    if terrain && matches!(drag.mode, TransformMode::Rotate) { return node; }
    match drag.mode {
        TransformMode::Move => node.position[drag.axis] += amount,
        TransformMode::Rotate => {
            let before = Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]);
            let (x, y, z) = (Quat::from_axis_angle(AXES[drag.axis], amount) * before).to_euler(EulerRot::XYZ);
            node.rotation = [x, y, z].map(|angle| angle.rem_euclid(std::f32::consts::TAU));
        }
        TransformMode::Scale => node.scale[drag.axis] = (node.scale[drag.axis] * amount.exp()).clamp(0.001, 100.0),
    }
    if terrain && matches!(drag.mode, TransformMode::Scale) { node.scale = [node.scale[drag.axis]; 3]; }
    node
}

#[cfg(test)]
mod gizmo_tests {
    use super::*;

    #[test]
    fn projected_rotation_ring_preserves_angles() {
        let basis = [Vec2::new(60.0, 12.0), Vec2::new(9.0, -32.0)];
        for angle in [-2.5_f32, -1.0, 0.0, 0.7, 2.8] {
            let point = basis[0] * angle.cos() + basis[1] * angle.sin();
            assert!((ring_angle(point, basis) - angle).abs() < 0.0001);
        }
    }

    #[test]
    fn drag_uses_immutable_baseline_and_terrain_remains_uniform() {
        let baseline = PropNode::new(PropKind::Block, [2.0, 3.0, 4.0]);
        let mut drag = Drag { id: baseline.id, original: None, axis: 0, origin: Vec3::from_array(baseline.position), screen_axis: Vec2::X, start: Vec2::ZERO, target: Vec3::new(2.75, 3.0, 4.0), mode: TransformMode::Move, pointer: None, baseline: baseline.clone(), center: Vec2::ZERO, ring_basis: [Vec2::X, Vec2::Y], angle: 0.0, last_angle: 0.0 };
        assert_eq!(drag_node(&drag).position, [2.75, 3.0, 4.0]);
        assert_eq!(drag_node(&drag), drag_node(&drag));
        assert_eq!(drag.baseline, baseline);
        drag.mode = TransformMode::Scale;
        drag.original = Some(OriginalTarget::TerrainChunk(0));
        drag.target = drag.origin + Vec3::X * 2.0_f32.ln();
        assert!(drag_node(&drag).scale.iter().all(|scale| (*scale - 2.0).abs() < 0.0001));
        drag.mode = TransformMode::Rotate;
        assert_eq!(drag_node(&drag), baseline);
        drag.original = None;
        drag.baseline.rotation = [0.4, 0.6, 0.8];
        drag.target = drag.origin + Vec3::X * 0.3;
        let next = drag_node(&drag);
        let actual = Quat::from_euler(EulerRot::XYZ, next.rotation[0], next.rotation[1], next.rotation[2]);
        let expected = Quat::from_rotation_x(0.3) * Quat::from_euler(EulerRot::XYZ, 0.4, 0.6, 0.8);
        assert!((actual * Vec3::Y - expected * Vec3::Y).length() < 0.0001);
    }
}

fn finish_drag(a: &mut App) {
    let Some(drag) = a.placement.drag.take() else { return };
    let node = drag_node(&drag);
    let Some(mut next) = a.placement.edits.clone() else { return };
    let offset = (drag.mode == TransformMode::Move)
        .then(|| Vec3::from_array(node.position) - Vec3::from_array(drag.baseline.position));
    if node != drag.baseline && store_transform(&mut next, drag.id, drag.original, node, offset).is_some() && apply(a, next, true) { return; }
    a.placement.refresh();
}

fn wire_gizmo() {
    for (mode, name, _) in MODES {
        on(&by_id(&format!("edit-mode-{name}")), "click", move |_: MouseEvent| {
            let state = app();
            let mut a = state.borrow_mut();
            if editable(&a) { set_transform_mode(&mut a, mode); }
        });
    }
    for (axis, id) in LINES.into_iter().enumerate().chain(RINGS.into_iter().enumerate()) {
        on(&svg(id), "pointerdown", move |e: web_sys::PointerEvent| {
            if e.button() != 0 { return; }
            e.prevent_default();
            e.stop_propagation();
            let state = app();
            let mut a = state.borrow_mut();
            if !editable(&a) || a.placement.drag.is_some() { return; }
            if selection_pointer_down(&mut a, &e) { return; }
            if !a.placement.multi.is_empty() || matches!(a.placement.selected_original, Some(OriginalTarget::TerrainChunk(_) | OriginalTarget::Instance(_)))
                || a.placement.selected.and_then(|id| animation::editable_key(&a, sky_core::scene_edits::AnimationTarget::Node(id))).is_some() {
                let mode = a.placement.transform_mode;
                if selection::start(&mut a, mode, Some(axis), Some(&e)) && a.placement.transform_preview.is_some() {
                    let _ = svg(id).set_pointer_capture(e.pointer_id());
                }
                return;
            }
            let Some(node) = selected_transform(&a) else { return };
            let canvas = by_id("canvas");
            let rect = canvas.get_bounding_client_rect();
            let Some((center, directions)) = axes(&a.cam.cam, &node, a.placement.transform_mode, Vec2::new(canvas.client_width() as f32, canvas.client_height() as f32)) else { return };
            let screen_axis = directions[axis];
            if screen_axis.length_squared() < 0.01 { return; }
            let basis = ring_basis(directions, axis);
            let mode = a.placement.transform_mode;
            if mode == TransformMode::Rotate && (basis[0].perp_dot(basis[1]).abs() < 80.0 || node.terrain_chunk.is_some() || a.placement.selected_original.is_some_and(|t| matches!(t, OriginalTarget::TerrainChunk(_)))) { return; }
            let origin = Vec3::from_array(node.position);
            let start = Vec2::new(e.client_x() as f32, e.client_y() as f32);
            let center = center + Vec2::new(rect.x() as f32, rect.y() as f32);
            let last_angle = if mode == TransformMode::Rotate { ring_angle(Vec2::new(e.client_x() as f32, e.client_y() as f32) - center, basis) } else { 0.0 };
            let _ = svg(id).set_pointer_capture(e.pointer_id());
            a.placement.drag = Some(Drag { id: node.id, original: a.placement.selected_original, axis, origin, screen_axis, start, target: origin, mode, pointer: Some(e.pointer_id()), baseline: node, center, ring_basis: basis, angle: 0.0, last_angle });
        });
    }
    let win: web_sys::EventTarget = window().into();
    on(&win, "pointermove", |e: web_sys::PointerEvent| {
        let state = app();
        let mut a = state.borrow_mut();
        if a.placement.editing { selection::move_pointer(&mut a, &e); }
        if let Some(d) = a.placement.drag.as_mut().filter(|d| d.pointer == Some(e.pointer_id())) {
            e.prevent_default();
            let point = Vec2::new(e.client_x() as f32, e.client_y() as f32);
            let delta = point - d.start;
            let amount = match d.mode {
                TransformMode::Move => {
                    let amount = delta.dot(d.screen_axis) / d.screen_axis.length_squared();
                    if e.shift_key() { (amount * 4.0).round() / 4.0 } else { amount }
                }
                TransformMode::Rotate => {
                    let angle = ring_angle(point - d.center, d.ring_basis);
                    d.angle += (angle - d.last_angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                    d.last_angle = angle;
                    let snap = std::f32::consts::PI / 12.0;
                    if e.shift_key() { (d.angle / snap).round() * snap } else { d.angle }
                }
                TransformMode::Scale => {
                    let ratio = (1.0 + delta.dot(d.screen_axis.normalize()) / 64.0).max(0.01);
                    if e.shift_key() { ((ratio * 10.0).round() / 10.0).max(0.1).ln() } else { ratio.ln() }
                }
            };
            d.target = d.origin + AXES[d.axis] * amount;
            a.placement.refresh();
        }
    });
    on(&win, "pointerup", |e: web_sys::PointerEvent| {
        let state = app();
        let mut a = state.borrow_mut();
        if a.placement.transform_preview.as_ref().is_some_and(|d| d.pointer == Some(e.pointer_id())) { selection::finish(&mut a, e.shift_key()); }
        if a.placement.drag.as_ref().is_some_and(|d| d.pointer == Some(e.pointer_id())) { finish_drag(&mut a); }
        if e.button() == 0 { finish_stroke(&mut a); }
    });
    for event in ["blur", "pointercancel"] {
        on(&win, event, |_: web_sys::Event| {
            let state = app();
            let mut a = state.borrow_mut();
            selection::cancel(&mut a);
            let drag = a.placement.drag.take().is_some();
            let stroke = a.placement.stroke.take().is_some();
            clear_stroke_preview(&mut a);
            if drag || stroke { a.placement.refresh(); }
        });
    }
}

pub fn key(a: &mut App, e: &web_sys::KeyboardEvent) -> bool {
    if !a.placement.editing || e.alt_key() || a.cam.looking { return false; }
    let code = e.code();
    if a.placement.transform_preview.is_some() {
        if (e.ctrl_key() || e.meta_key()) && code == "KeyZ" {
            selection::cancel(a);
            return true;
        }
        if !e.ctrl_key() && !e.meta_key() {
            match code.as_str() {
                "Escape" => { selection::cancel(a); }
                "Enter" => selection::finish(a, e.shift_key()),
                "KeyX" | "KeyY" | "KeyZ" if !e.repeat() => {
                    let axis = match code.as_str() { "KeyX" => 0, "KeyY" => 1, _ => 2 };
                    selection::constrain(a, axis, e.shift_key());
                }
                _ => {}
            }
        }
        return true;
    }
    if e.ctrl_key() || e.meta_key() {
        if code == "KeyZ" && !e.shift_key() { undo(a); return true; }
        if code == "KeyC" { copy_selected(a); return true; }
        if code == "KeyV" { if !e.repeat() { paste_copied(a); } return true; }
        return false;
    }
    match code.as_str() {
        "KeyG" | "KeyR" | "KeyS" if selection::targets(&a.placement).next().is_some() => {
            let mode = match code.as_str() { "KeyG" => TransformMode::Move, "KeyR" => TransformMode::Rotate, _ => TransformMode::Scale };
            if !e.repeat() { selection::start(a, mode, None, None); }
        }
        "KeyG" | "KeyR" => return true,
        "Digit1" => change_tool(a, Tool::Select),
        "Digit2" => change_tool(a, Tool::Place),
        "Digit3" => change_tool(a, Tool::Brush),
        "Digit4" => change_tool(a, Tool::Erase),
        "Delete" | "Backspace" => selection::delete(a),
        "Escape" => {
            let dragged = a.placement.drag.take().is_some();
            let brushed = a.placement.stroke.take().is_some();
            clear_stroke_preview(a);
            if dragged || brushed { a.placement.refresh(); }
            else { selection::clear_box(a); selection::select_targets(a, Vec::new()); change_tool(a, Tool::Select); }
        }
        _ => return false,
    }
    true
}

const DOCUMENT_LIMIT: usize = 2 * 1024 * 1024;
const BUILTINS: &[(&str, &str, &str, PropKind)] = &[
    ("block", "方块", "basic", PropKind::Block),
    ("portal", "可通行传送门", "portals", PropKind::Portal),
    ("seamless", "无缝传送门", "portals", PropKind::SeamlessPortal),
    ("checkpoint", "存档点", "basic", PropKind::Checkpoint),
    ("barrier", "空气墙", "basic", PropKind::Barrier),
    ("light", "点光源", "basic", PropKind::Light),
    ("cloud", "云朵", "brushes", PropKind::Cloud),
    ("ground", "地面", "brushes", PropKind::Ground),
    ("grass", "草", "brushes", PropKind::Grass),
    ("flower", "花", "brushes", PropKind::Flower),
];

fn select(id: &str) -> web_sys::HtmlSelectElement { by_id(id).unchecked_into() }
fn option(select: &web_sys::HtmlSelectElement, value: &str, label: &str) {
    let row = el_text("option", "", label);
    let _ = row.set_attribute("value", value);
    let _ = select.append_child(&row);
}

fn categories() -> [(&'static str, &'static str, Option<crate::edit_assets::AssetCategory>); 9] {
    use crate::edit_assets::AssetCategory::*;
    [("", "全部", None), ("furniture", "家具", Some(Furniture)),
     ("props", "组件", Some(Props)), ("scene", "场景", Some(Scene)),
     ("shrines", "神龛", Some(Shrines)), ("portals", "传送门", Some(Portals)),
     ("basic", "基础", None), ("vegetation", "植被", Some(Vegetation)), ("other", "其他", Some(Other))]
}

const TILE_PAGE: usize = 12;

fn tile(grid: &web_sys::HtmlElement, key: &str, title: &str, selected: bool) -> web_sys::HtmlImageElement {
    let button = el("button", "edit-tile");
    let _ = button.set_attribute("type", "button");
    let _ = button.set_attribute("data-tile", key);
    let _ = button.set_attribute("aria-pressed", if selected { "true" } else { "false" });
    let image: web_sys::HtmlImageElement = el("img", "edit-thumb").unchecked_into();
    image.set_alt("");
    let _ = button.append_child(&image);
    let _ = button.append_child(&el_text("span", "edit-tile-name", title));
    let _ = grid.append_child(&button);
    image
}

fn imported_thumbnail(img: &web_sys::HtmlImageElement) {
    img.set_src("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 80'%3E%3Cpath fill='%238ca3b8' d='M50 8 86 28v28L50 76 14 56V28z'/%3E%3Cpath fill='%23b8cad8' d='M50 8v34l36-14z'/%3E%3Cpath fill='%235b7085' d='M50 42v34L14 56V28z'/%3E%3C/svg%3E");
    let _ = img.set_attribute("data-preview", "ready");
}

fn sync_tiles(grid: &str, key: &str) {
    let grid = by_id(grid);
    let Ok(children) = grid.query_selector_all("button[data-tile]") else { return };
    for i in 0..children.length() {
        if let Some(button) = children.item(i).and_then(|node| node.dyn_into::<web_sys::Element>().ok()) {
            let selected = button.get_attribute("data-tile").as_deref() == Some(key);
            let _ = button.set_attribute("aria-pressed", if selected { "true" } else { "false" });
        }
    }
}

pub fn refresh_catalog(a: &App) {
    if !a.placement.editing() { return; }
    let category = a.placement.category.as_str();
    let query = input("edit-search").value().trim().to_lowercase();
    let rows = select("edit-asset");
    let before = rows.value();
    clear(&rows);
    for &(key, label, _, _) in BUILTINS { option(&rows, key, label); }
    if before.starts_with("asset:") && a.edit_catalog.get(&before[6..]).is_some() {
        option(&rows, &before, "");
    }
    rows.set_value(&before);
    if rows.selected_index() < 0 { rows.set_selected_index(0); }
    let builtins = BUILTINS.iter().filter(|(key, label, group, kind)| {
        !brush_kind(*kind) && (category.is_empty() || category == *group) && (key.contains(&query) || label.contains(&query))
    }).map(|(key, label, _, _)| ((*key).to_owned(), (*label).to_owned(), None));
    let group = categories().into_iter().find(|(code, _, _)| *code == category).and_then(|(_, _, group)| group);
    let assets = a.edit_catalog.search(&query, group).filter(|_| category.is_empty() || group.is_some())
        .map(|entry| (format!("asset:{}", entry.key), crate::edit_assets::display_name(&entry.path), Some(entry.path.as_str())));
    let mut entries = builtins.chain(assets);
    let grid = by_id("edit-asset-grid");
    clear(&grid);
    let first = a.placement.asset_page * TILE_PAGE;
    let page = entries.by_ref().skip(first).take(TILE_PAGE).collect::<Vec<_>>();
    let total = first + page.len() + entries.count();
    if page.is_empty() {
        let _ = grid.append_child(&el_text("p", "edit-grid-empty", "没有匹配的资产"));
    }
    let selected = rows.value();
    for (key, name, path) in page {
        let img = tile(&grid, &key, &name, selected == key);
        if let Some(path) = path {
            if let Some(parent) = img.parent_element() { let _ = parent.set_attribute("title", path); }
            if key.starts_with("asset:imported/") {
                imported_thumbnail(&img);
            } else {
                let binding = key.strip_prefix("asset:").and_then(|key| a.edit_catalog.get(key))
                    .and_then(|entry| entry.binding.clone());
                crate::edit_thumbnails::request(a.pool.clone(), path.to_owned(), img, binding);
            }
        } else {
            crate::edit_thumbnails::builtin(&key, &img);
        }
    }
    set_text("edit-page-label", &format!("{} / {}", a.placement.asset_page + 1, total.div_ceil(TILE_PAGE).max(1)));
    for (id, disabled) in [("edit-page-prev", first == 0), ("edit-page-next", first + TILE_PAGE >= total)] {
        by_id(id).unchecked_into::<HtmlButtonElement>().set_disabled(disabled);
    }
}


fn selected(p: &Placement) -> Option<&PropNode> { p.edits.as_ref()?.node(p.selected?) }

fn original_node(a: &App, target: OriginalTarget) -> Option<PropNode> {
    let edit = a.placement.original_edits().iter().find(|e| e.target == target);
    if edit.is_some_and(|e| e.deleted) { return None; }
    let mut node = match target {
        OriginalTarget::Instance(index) => {
            let instance = a.payload.as_ref()?.instances.get(index as usize)?;
            let (scale, rotation, position) = Mat4::from_cols_array(&instance.transform).to_scale_rotation_translation();
            let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
            let mut node = PropNode::new(PropKind::Asset, position.to_array());
            node.rotation = [x, y, z]; node.scale = scale.abs().max(Vec3::splat(0.001)).to_array();
            node
        }
        OriginalTarget::TerrainChunk(index) => PropNode::new(PropKind::Ground,
            sky_render::source_edits::source_terrain_anchor(&a.payload.as_ref()?.terrain, index)?.to_array()),
    };
    if let Some(edit) = edit { node.position = edit.position; node.rotation = edit.rotation; node.scale = edit.scale; }
    Some(node)
}

fn selected_transform(a: &App) -> Option<PropNode> {
    let target = selection::targets(&a.placement).next()?;
    if !a.placement.multi.is_empty() { return None; }
    let mut node = selection::node(a, target)?;
    if let Some(key) = target.animation().and_then(|target| animation::editable_key(a, target)) {
        animation::apply_key_pose(&mut node, key);
    }
    Some(node)
}

fn copy_selected(a: &mut App) {
    if !editable(a) || a.placement.drag.is_some() || a.placement.stroke.is_some() { return; }
    let result = (|| -> Result<_, &'static str> {
        let scene = a.placement.edits.as_ref().ok_or("当前地图尚未加载")?;
        if let Some(node) = selected(&a.placement) {
            return Ok((node.clone(), scene.animation(sky_core::scene_edits::AnimationTarget::Node(node.id)).cloned()));
        }
        let Some(OriginalTarget::Instance(index)) = a.placement.selected_original else { return Err("请选择一个新增组件或原版 LevelMesh"); };
        let payload = a.payload.as_ref().ok_or("当前地图尚未加载")?;
        let source = payload.instances.get(index as usize).ok_or("原版对象索引无效")?;
        let record = payload.objects.get(source.object as usize).filter(|record| record.ty == "LevelMesh" && record.name == source.name)
            .ok_or("仅支持原生 LevelMesh 完整复制，生成角色及其他对象暂不支持")?;
        if !source.motion.is_empty() { return Err("该原版对象含原生运动，暂不支持完整复制；未复制任何内容"); }
        let mesh = a.index.as_ref().and_then(|i| {
            a.level_entry.as_ref().and_then(|entry| i.mesh_path_in_context(&source.resource, &entry.dir))
                .or_else(|| i.mesh_path_for_level(&source.resource, a.level_entry.as_ref().is_some_and(|e| e.is_legacy())))
        })
            .ok_or("找不到原版对象的准确模型资源，已拒绝复制")?;
        let key = sky_core::path::key(mesh);
        if a.edit_catalog.get(&crate::edit_assets::source_key(index, &source.name, &source.resource, &key)).is_none() {
            return Err("原版材质尚未完整绑定，已拒绝复制");
        }
        let mut matrix = Mat4::from_cols_array(&source.transform);
        if let Some(edit) = scene.original_edits().iter().find(|e| e.target == OriginalTarget::Instance(index)) {
            if edit.deleted { return Err("不能复制已删除的原版对象"); }
            matrix = sky_render::source_edits::source_instance_transform(&source.transform, edit);
        }
        if !matrix.is_finite() || !matrix.determinant().is_finite() || matrix.determinant() == 0.0 {
            return Err("原版对象矩阵无效，已拒绝复制");
        }
        let mut node = PropNode::new(PropKind::Asset, matrix.w_axis.truncate().to_array());
        node.asset_key = Some(key);
        node.source_instance = Some(sky_core::scene_edits::SourceInstance {
            library: scene.library.clone(), level: scene.level.clone(), index,
            object_name: record.name.clone(), resource: source.resource.clone(), transform: matrix.to_cols_array(),
        });
        Ok((node, scene.animation(sky_core::scene_edits::AnimationTarget::OriginalInstance(index)).cloned()))
    })();
    match result {
        Ok((node, animation)) => {
            a.placement.clipboard.copy(a.placement.edits.as_ref().unwrap(), node, animation);
            set_text("edit-status", "已复制完整组件属性；Ctrl+V 在原位置创建副本");
        }
        Err(message) => { set_text("edit-status", message); feedback("error", message, false, None); }
    }
}

fn paste_copied(a: &mut App) {
    if !editable(a) || a.placement.drag.is_some() || a.placement.stroke.is_some() { return; }
    let Some(mut next) = a.placement.edits.clone() else { return };
    match a.placement.clipboard.paste(&mut next) {
        Ok(id) => {
            if let Some(source) = next.node(id).and_then(|node| node.source_instance.as_ref()) {
                let valid = a.payload.as_ref().and_then(|p| {
                    let instance = p.instances.get(source.index as usize)?;
                    let object = p.objects.get(instance.object as usize)?;
                    Some(object.ty == "LevelMesh" && object.name == source.object_name
                        && instance.name == source.object_name && instance.resource == source.resource)
                }) == Some(true);
                let bound = next.node(id).and_then(|node| node.asset_key.as_ref()).is_some_and(|key| {
                    a.edit_catalog.get(&crate::edit_assets::source_key(source.index, &source.object_name, &source.resource, key)).is_some()
                });
                if !valid || !bound {
                    let message = "原版来源对象或材质已更改，已拒绝粘贴";
                    set_text("edit-status", message); feedback("error", message, false, None); return;
                }
            }
            if apply(a, next, true) { selection::select_targets(a, vec![selection::Target::Node(id)]); }
        }
        Err(message) => { set_text("edit-status", message); feedback("error", message, false, None); }
    }
}

fn original_record(target: OriginalTarget, node: &PropNode, deleted: bool) -> OriginalEdit {
    OriginalEdit { target, position: node.position, rotation: node.rotation, scale: node.scale, deleted }
}

fn store_transform(next: &mut SceneEdits, id: u32, original: Option<OriginalTarget>, node: PropNode, offset: Option<Vec3>) -> Option<()> {
    use sky_core::scene_edits::AnimationTarget;
    let target = match original {
        Some(OriginalTarget::Instance(index)) => Some(AnimationTarget::OriginalInstance(index)),
        Some(_) => None,
        None => Some(AnimationTarget::Node(id)),
    };
    let track = offset.filter(|offset| *offset != Vec3::ZERO).and_then(|offset| {
        let mut track = next.animation(target?)?.clone();
        crate::clipboard::translate_animation(&mut track, offset);
        Some(track)
    });
    if track.as_ref().is_some_and(|track| !track.is_valid()) { return None; }
    match original { Some(target) => next.upsert_original(original_record(target, &node, false)),
        None => next.mutate_node(id, |n| *n = node) }?;
    if let Some(track) = track { next.upsert_animation(track)?; }
    Some(())
}
fn label(node: &PropNode) -> String {
    if node.kind == PropKind::Ground {
        return node.terrain_chunk.map_or_else(|| "旧地块（可删除）".into(), |chunk| format!("原版地形区块 {chunk}"));
    }
    if let Some(key) = &node.asset_key { return crate::edit_assets::display_name(key); }
    BUILTINS.iter().find(|item| item.3 == node.kind).map_or("模型", |item| item.1).to_owned()
}

fn transform_field(key: &str) -> Option<(&str, usize)> {
    let (property, axis) = key.split_once(':')?;
    let axis = axis.parse::<usize>().ok()?;
    (axis < 3 && matches!(property, "position" | "rotation" | "scale")).then_some((property, axis))
}

fn workspace(a: &App) {
    if !a.placement.editing() { return; }
    let p = &a.placement;
    let count = selection::targets(p).count();
    let count_el = by_id("edit-selection-count");
    let _ = count_el.set_attribute("data-count", &count.to_string());
    count_el.set_text_content(Some(&format!("已选中 {count} 个")));
    by_id("edit-delete").unchecked_into::<HtmlButtonElement>().set_disabled(count == 0);
    let tool = match p.tool { Tool::Select => "select", Tool::Place => "place", Tool::Brush => "brush", Tool::Erase => "erase" };
    for id in ["select", "place", "brush", "erase"] {
        let _ = by_id(&format!("edit-tool-{id}")).set_attribute("aria-pressed", if tool == id { "true" } else { "false" });
    }
    let brush = selected_brush(a);
    let is_ground = p.tool == Tool::Brush && brush == PropKind::Ground;
    let terrain_mode = select("edit-terrain-mode").value();
    let moving = terrain_mode == "move";
    let adding = is_ground && terrain_mode == "add";
    by_id("edit-terrain-options").set_hidden(!is_ground);
    by_id("edit-ground-distance-row").set_hidden(!adding);
    by_id("edit-ground-shape-row").set_hidden(!adding);
    let uses_strength = matches!(terrain_mode.as_str(), "flatten" | "smooth");
    by_id("edit-strength-row").set_hidden(!is_ground || !uses_strength);
    by_id("edit-ground-height-row").set_hidden(!is_ground || moving || uses_strength);
    by_id("edit-ground-radius-row").set_hidden(!is_ground || moving);
    by_id("edit-radius-row").set_hidden(is_ground);
    by_id("edit-density-row").set_hidden(true); // Plant density comes from the level's native FlowerPatch.
    set_text("edit-count", &p.nodes().len().to_string());
    let list = by_id("edit-node-list");
    clear(&list);
    for node in p.nodes().iter().rev() {
        let row = el_text("button", "", &format!("#{} {}", node.id, label(node)));
        let _ = row.set_attribute("data-node", &node.id.to_string());
        let _ = row.set_attribute("aria-pressed", if p.selected == Some(node.id) || p.multi.contains(&selection::Target::Node(node.id)) { "true" } else { "false" });
        let _ = list.append_child(&row);
    }
    let source = p.selected_original;
    let node = selected_transform(a);
    let selected_text = node.as_ref().map_or_else(|| { let el = by_id("edit-selected"); let _ = el.remove_attribute("data-source-kind"); let _ = el.remove_attribute("data-source-index"); if count > 1 { format!("已选中 {count} 个组件 · 统一变换或删除") } else { "未选中节点".into() } }, |n| {
        if let Some(target) = source {
            let (kind, index) = match target { OriginalTarget::Instance(i) => ("instance", i), OriginalTarget::TerrainChunk(i) => ("terrain_chunk", i) };
            let name = if kind == "instance" { format!("原版对象 #{index}") } else { format!("原版地形区块 #{index}") };
            let el = by_id("edit-selected"); let _ = el.set_attribute("data-source-kind", kind); let _ = el.set_attribute("data-source-index", &index.to_string());
            format!("{name} · {:.2}, {:.2}, {:.2}", n.position[0], n.position[1], n.position[2])
        } else { let el = by_id("edit-selected"); let _ = el.remove_attribute("data-source-kind"); let _ = el.remove_attribute("data-source-index"); format!("#{} {} · {:.2}, {:.2}, {:.2}", n.id, label(n), n.position[0], n.position[1], n.position[2]) }
    });
    let selected_el = by_id("edit-selected"); let _ = selected_el.set_attribute("data-testid", "edit-selected");
    set_text("edit-selected", &selected_text);
    transform_fields(node.as_ref(), source);
    let dest = input("edit-destination");
    dest.set_disabled(!node.as_ref().is_some_and(|n| n.kind == PropKind::Portal));
    let link = node.as_ref().and_then(|n| n.destination_dir.as_ref().map(|dir| n.destination_node_id.map_or_else(|| dir.clone(), |id| format!("{dir}#{id}")))).unwrap_or_default();
    dest.set_value(&link);
    by_id("edit-undo").unchecked_into::<HtmlButtonElement>().set_disabled(p.undo.is_empty());
    by_id("edit-reset").unchecked_into::<HtmlButtonElement>().set_disabled(p.nodes().is_empty() && p.terrain_stamps().is_empty() && p.clay_stamps().is_empty() && p.original_edits().is_empty() && p.edits.as_ref().is_none_or(|e| e.animations().is_empty()));
    portal_controls::workspace(a);
    light_controls::workspace(a);
    animation::workspace(a);
    material_properties::workspace(a);
}

fn transform_fields(node: Option<&PropNode>, source: Option<OriginalTarget>) {
    let fields = by_id("edit-transform");
    fields.set_hidden(node.is_none());
    by_id("edit-transform-empty").set_hidden(node.is_some());
    if let Some(node) = node {
        if let Ok(inputs) = fields.query_selector_all("input[data-transform]") {
            for i in 0..inputs.length() {
                let Some(field) = inputs.item(i).and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok()) else { continue };
                let key = field.get_attribute("data-transform");
                let Some((property, axis)) = key.as_deref().and_then(transform_field) else { continue };
                let value = match property {
                    "position" => node.position[axis],
                    "rotation" => node.rotation[axis].to_degrees(),
                    _ => node.scale[axis],
                };
                field.set_disabled(source.is_some_and(|target| matches!(target, OriginalTarget::TerrainChunk(_))) && property == "rotation");
                field.set_value_as_number(((value as f64) * 1000.0).round() / 1000.0);
            }
        }
    }
}

fn preview_clay(a: &mut App) {
    let Some(payload) = &a.payload else { return };
    let Some(stroke) = &a.placement.stroke else { return };
    let stamps = stroke.edits.clay_stamps().to_vec();
    let mesh = a.placement.clay_cache.build(&payload.terrain, &stamps);
    if let Some(terrain) = &mut a.official_terrain { terrain.set_terrain_clay(&a.gl, &mesh); }
}

pub(crate) fn upload_clay(a: &mut App) {
    if let Some(terrain) = &mut a.official_terrain {
        if let Some(mesh) = &a.placement.clay_mesh {
            terrain.set_terrain_clay(&a.gl, mesh);
        } else {
            terrain.set_terrain_clay(&a.gl, &TerrainClayMesh::default());
        }
    }
}

pub(crate) fn rebuild_clay(a: &mut App) {
    let stamps = a.placement.clay_stamps().to_vec();
    let mesh = a.payload.as_ref().filter(|_| !stamps.is_empty())
        .map(|p| a.placement.clay_cache.build(&p.terrain, &stamps));
    a.placement.clay_mesh = mesh;
    a.collision.set_clay(a.placement.clay_mesh.iter().flat_map(|mesh| mesh.triangles()));
    upload_clay(a);
}

fn update_terrain(a: &mut App, preview: bool) {
    let Some(p) = a.payload.as_ref() else { return };
    let t = &p.terrain;
    let edits = a.placement.stroke.as_ref().filter(|_| preview)
        .map_or(a.placement.edits.as_ref(), |stroke| Some(&stroke.edits));
    let stamps = edits.map_or(&[][..], SceneEdits::terrain_stamps);
    let originals = edits.map_or(&[][..], SceneEdits::original_edits);
    if preview {
        if originals.iter().any(|edit| matches!(edit.target, OriginalTarget::TerrainChunk(_))) {
            let effective = sky_render::source_edits::edit_source_terrain(t, stamps, originals);
            if let Some(level) = a.level.as_mut() { level.set_source_terrain(&a.gl, &effective); }
            if let Some(terrain) = &mut a.official_terrain { terrain.set_source_terrain(&a.gl, &effective); }
        } else {
            let vertices = sky_render::terrain_edits::deform_terrain(t, stamps);
            if let Some(level) = a.level.as_mut() { level.set_terrain_vertices(&a.gl, t, &vertices); }
            if let Some(terrain) = &a.official_terrain { terrain.set_terrain_vertices(&a.gl, t, &vertices); }
        }
    } else {
        let edited = a.placement.source_terrain(t);
        let effective = edited.as_deref().unwrap_or(t);
        if let Some(level) = a.level.as_mut() { level.set_source_terrain(&a.gl, effective); }
        if let Some(terrain) = &mut a.official_terrain { terrain.set_source_terrain(&a.gl, effective); }
        let idx: Vec<_> = effective.chunks.iter().filter(|c| !c.extra).flat_map(|c| {
            let start = c.index_start as usize;
            effective.indices.get(start..start + c.index_count as usize).unwrap_or_default().iter().copied()
        }).collect();
        a.collision.set_terrain(&effective.vertices, &idx);
        a.vegetation_key = None;
    }
}

fn feedback(kind: &str, message: &str, busy: bool, saved: Option<bool>) {
    let Ok(callback) = js_sys::Reflect::get(&window(), &"skyEditFeedback".into()) else { return };
    let Ok(callback) = callback.dyn_into::<js_sys::Function>() else { return };
    let payload = serde_json::json!({"kind":kind,"message":message,"busy":busy,"saved":saved});
    if let Ok(value) = js_sys::JSON::parse(&payload.to_string()) { let _ = callback.call1(&window(), &value); }
}

fn source_edits_changed(before: &[OriginalEdit], after: &[OriginalEdit], terrain: bool) -> bool {
    let matches_kind = |edit: &&OriginalEdit| matches!(edit.target, OriginalTarget::TerrainChunk(_)) == terrain;
    before.iter().filter(matches_kind).ne(after.iter().filter(matches_kind))
}

fn apply(a: &mut App, next: SceneEdits, remember: bool) -> bool {
    selection::cancel(a);
    a.placement.animation.invalidate();
    feedback("saving", "正在保存当前地图…", false, Some(false));
    let before = a.placement.edits.clone();
    let terrain_changed = a.placement.source_terrain_changed(&next);
    let clay_changed = a.placement.clay_stamps() != next.clay_stamps();
    let models_changed = source_edits_changed(a.placement.original_edits(), next.original_edits(), false);
    let result = a.placement.commit(next, &mut a.collision, a.payload.as_ref().map(|p| &p.terrain));
    if result.is_ok() && (terrain_changed || a.placement.terrain_preview) {
        a.placement.terrain_preview = false;
        update_terrain(a, false);
    }
    if result.is_ok() && models_changed {
        let edits: Vec<_> = a.placement.original_edits().iter().filter_map(|edit| {
            let OriginalTarget::Instance(index) = edit.target else { return None };
            let source = a.payload.as_ref()?.instances.get(index as usize)?;
            let matrix = sky_render::source_edits::source_instance_transform(&source.transform, edit);
            Some((index, matrix.to_cols_array(), edit.deleted))
        }).collect();
        if let Some(level) = a.level.as_mut() {
            level.set_source_instance_edits(&a.gl, &edits);
            a.collision.clear_source_overrides();
            for (index, _, _) in edits {
                if level.source_instance_overridden(index) {
                    a.collision.add_source_override(index, level.source_collision_triangles(index, false));
                }
            }
        }
    }
    if result.is_ok() {
        if let Some(edits) = a.placement.edits.as_ref() { a.edit_catalog.sync_imported(edits); }
        let preview = std::mem::take(&mut a.placement.clay_preview);
        if clay_changed { rebuild_clay(a); }
        else if preview { upload_clay(a); }
    }
    if result.is_ok() && remember {
        if let Some(before) = before { remember_undo(&mut a.placement, before); }
    }
    workspace(a);
    set_text("edit-status", result.err().unwrap_or("已保存到当前项目"));
    match result {
        Ok(()) => feedback("saved", "已保存到当前项目", false, Some(true)),
        Err(message) => feedback("error", message, false, Some(false)),
    }
    result.is_ok()
}

fn remember_undo(p: &mut Placement, snapshot: SceneEdits) {
    if p.undo.len() >= 24 { p.undo.remove(0); }
    p.undo.push(snapshot);
}

fn undo(a: &mut App) {
    if selection::cancel(a) { return; }
    if a.placement.stroke.take().is_some() {
        clear_stroke_preview(a);
        a.placement.refresh();
        return;
    }
    let Some(mut before) = a.placement.undo.pop() else { return };
    let Some(current) = &a.placement.edits else { return };
    if before.preserve_allocator(current).is_none() { return; }
    if !apply(a, before.clone(), false) {
        a.placement.undo.push(before);
        workspace(a);
        return;
    }
    let retained = selection::targets(&a.placement).filter(|&target| selection::node(a, target).is_some()).collect();
    selection::select_targets(a, retained);
}

fn change_tool(a: &mut App, tool: Tool) {
    selection::cancel(a);
    finish_stroke(a);
    a.placement.tool = tool;
    workspace(a);
}

fn set_edit_mode(a: &mut App, editing: bool) {
    selection::cancel(a);
    a.placement.cursor = None;
    finish_stroke(a);
    a.placement.drag = None;
    a.placement.editing = editing;
    a.cam.clear_keys();
    if editing && a.walker.take().is_some() {
        a.cam.reset_bodycam();
        let _ = by_id("btn-walk").set_attribute("aria-pressed", "false");
    }
    let _ = document().body().unwrap().class_list().toggle_with_force("scene-editing", editing);
    let regions = by_id("region-overlay-tools");
    let host = by_id(if editing { "edit-region-tools" } else { "viewport-top-tools" });
    if regions.parent_element().as_ref() != Some(&host) {
        let _ = host.append_child(&regions);
    }
    let _ = by_id("edit-toggle").set_attribute("aria-pressed", if editing { "true" } else { "false" });
    if editing {
        crate::app::scan_edit_materials(a);
        refresh_catalog(a);
        sync_tiles("edit-brush-grid", a.placement.brush_key.as_deref().unwrap_or("grass"));
        workspace(a);
        let hide_steam = steam_ipc(a).is_none();
        for id in ["edit-steam-export", "edit-steam-apply", "edit-steam-restore"] { by_id(id).set_hidden(hide_steam); }
        set_text("edit-status", a.placement.error.unwrap_or(""));
        let saved = by_id("edit-save-state");
        saved.set_text_content(Some(a.placement.error.unwrap_or(if a.placement.saved.is_some() { "当前地图已保存到项目" } else { "编辑后自动保存到项目" })));
        let _ = saved.set_attribute("data-state", if a.placement.error.is_some() { "error" } else { "saved" });
    }
}

pub fn reload_workspace(a: &mut App, editing: bool) { set_edit_mode(a, editing); }

pub fn import_model(a: &mut App, model: sky_core::imported_model::ImportedModel) -> Result<String, String> {
    if !editable(a) { return Err("请先加载地图再导入模型".into()); }
    let name = model.name.clone();
    let mut next = a.placement.edits.clone().ok_or_else(|| "当前地图尚未加载".to_owned())?;
    let key = next.add_imported_model(model).ok_or_else(|| "模型资源无效或超过项目容量".to_owned())?;
    let mut node = PropNode::new(PropKind::Asset, (a.cam.cam.position + a.cam.cam.forward() * 8.0).to_array());
    node.asset_key = Some(key.clone());
    let id = next.add_node(node).ok_or_else(|| "无法添加模型节点，已达上限".to_owned())?;
    let json = serde_json::to_string(&next).map_err(|_| "无法编码场景文档".to_owned())?;
    if json.len() > DOCUMENT_LIMIT { return Err("模型及其原始贴图超过场景文档 2 MiB 限额，未修改项目".into()); }
    if !apply(a, next, true) { return Err("保存模型失败，请检查项目存储空间".into()); }
    if let Some(edits) = a.placement.edits.as_ref() { a.edit_catalog.sync_imported(edits); }
    if !a.placement.editing { set_edit_mode(a, true); }
    selection::select_targets(a, vec![selection::Target::Node(id)]);
    refresh_catalog(a);
    set_text("edit-status", &format!("已导入 {name} · 可用 G / R / S 变换或从资产库继续放置"));
    Ok(key)
}

fn wire_workspace() {
    portal_controls::wire();
    light_controls::wire();
    on(&by_id("edit-toggle"), "click", |_: MouseEvent| {
        let state = app();
        let mut a = state.borrow_mut();
        let editing = !a.placement.editing();
        set_edit_mode(&mut a, editing);
    });
    let groups = by_id("edit-categories");
    clear(&groups);
    for (id, label, _) in categories() {
        let btn = el_text("button", "", label);
        let _ = btn.set_attribute("data-category", id);
        let _ = btn.set_attribute("aria-pressed", if id.is_empty() { "true" } else { "false" });
        let _ = groups.append_child(&btn);
    }
    on(&groups, "click", |e: MouseEvent| {
        let Some(target) = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
        let Some(id) = target.get_attribute("data-category") else { return };
        let state = app();
        let mut a = state.borrow_mut();
        a.placement.category = id;
        a.placement.asset_page = 0;
        if let Ok(btns) = by_id("edit-categories").query_selector_all("button") {
            for i in 0..btns.length() {
                let btn: web_sys::Element = btns.item(i).unwrap().unchecked_into();
                let active = btn.get_attribute("data-category").as_deref() == Some(&a.placement.category);
                let _ = btn.set_attribute("aria-pressed", if active { "true" } else { "false" });
            }
        }
        refresh_catalog(&a);
    });
    on(&input("edit-search"), "input", |_: web_sys::Event| {
        let state = app();
        let mut a = state.borrow_mut();
        a.placement.asset_page = 0;
        refresh_catalog(&a);
    });
    for (id, delta) in [("edit-page-prev", -1), ("edit-page-next", 1)] {
        on(&by_id(id), "click", move |_: MouseEvent| {
            let state = app();
            let mut a = state.borrow_mut();
            a.placement.asset_page = a.placement.asset_page.saturating_add_signed(delta);
            refresh_catalog(&a);
        });
    }
    for key in ["grass", "flower"] {
        let img = by_id(&format!("edit-preview-{key}")).unchecked_into();
        crate::edit_thumbnails::builtin(key, &img);
    }
    for (id, tool) in [("edit-asset-grid", Tool::Place), ("edit-brush-grid", Tool::Brush)] {
        on(&by_id(id), "click", move |event: MouseEvent| {
            let Some(key) = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|element| element.closest("button[data-tile]").ok().flatten())
                .and_then(|button| button.get_attribute("data-tile")) else { return };
            let state = app();
            let mut a = state.borrow_mut();
            if tool == Tool::Brush {
                a.placement.brush_key = Some(key.clone());
            } else {
                let picker = select("edit-asset");
                picker.set_value(&key);
                if picker.selected_index() < 0 { option(&picker, &key, ""); picker.set_value(&key); }
            }
            sync_tiles(id, &key);
            change_tool(&mut a, tool);
            set_text("edit-status", if tool == Tool::Brush { "在视口拖动刷绘" } else { "点击视口放置" });
        });
    }
    for (id, tool) in [("select", Tool::Select), ("place", Tool::Place), ("brush", Tool::Brush), ("erase", Tool::Erase)] {
        on(&by_id(&format!("edit-tool-{id}")), "click", move |_: MouseEvent| change_tool(&mut app().borrow_mut(), tool));
    }
    on(&select("edit-terrain-mode"), "change", |_: web_sys::Event| {
        let state = app();
        let mut a = state.borrow_mut();
        finish_stroke(&mut a);
        a.placement.collision_revision = a.placement.collision_revision.wrapping_add(1);
        workspace(&a);
        let mode = select("edit-terrain-mode").value();
        set_text("edit-status", match mode.as_str() {
            "add" => "按住左键铺土，沿地表拖动或通过放置距离在空中起笔",
            "carve" => "对准新增粘土，按住左键拖动挖除",
            "move" => "对准已刷过的地形，按住左键拖动",
            "smooth" => "对准地表拖刷，柔化起伏和尖角",
            _ => "按住左键拖动刷地形",
        });
    });
    for id in ["radius", "density", "strength", "ground-radius", "ground-height", "ground-distance"] {
        let slider = format!("edit-{id}");
        let output = format!("edit-{id}-value");
        set_text(&output, &input(&slider).value());
        on(&input(&slider), "input", move |_: web_sys::Event| set_text(&output, &input(&slider).value()));
    }
    on(&by_id("edit-node-list"), "click", |e: MouseEvent| {
        let state = app();
        let mut a = state.borrow_mut();
        let target = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.get_attribute("data-node")).and_then(|id| id.parse().ok());
        change_tool(&mut a, Tool::Select);
        selection::select_targets(&mut a, target.map(selection::Target::Node).into_iter().collect());
    });
    on(&by_id("edit-delete"), "click", |_: MouseEvent| selection::delete(&mut app().borrow_mut()));
    on(&by_id("edit-undo"), "click", |_: MouseEvent| undo(&mut app().borrow_mut()));
    on(&by_id("edit-reset"), "click", |_: MouseEvent| {
        let state = app();
        let mut a = state.borrow_mut();
        if !editable(&a) || (a.placement.nodes().is_empty() && a.placement.terrain_stamps().is_empty() && a.placement.clay_stamps().is_empty() && a.placement.original_edits().is_empty() && a.placement.edits.as_ref().is_none_or(|e| e.animations().is_empty())) { return; }
        if !window().confirm_with_message("清除当前项目在这张地图上的全部编辑并还原原版对象与地形？关闭地图前可用 Ctrl+Z 恢复。").unwrap_or(false) { return; }
        let Some(current) = &a.placement.edits else { return };
        let mut next = SceneEdits::new(current.library.clone(), current.level.clone());
        let _ = next.preserve_allocator(current);
        selection::cancel(&mut a);
        a.placement.stroke = None;
        a.placement.drag = None;
        if apply(&mut a, next, true) {
            selection::select_targets(&mut a, Vec::new());
            set_text("edit-status", "已还原到当前资源库的地图 · Ctrl+Z 可恢复");
        } else {
            clear_stroke_preview(&mut a);
            a.placement.refresh();
        }
    });
    on(&by_id("edit-transform"), "change", |event: web_sys::Event| {
        let Some(field) = event.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else { return };
        let key = field.get_attribute("data-transform").unwrap_or_default();
        let Some((property, axis)) = transform_field(&key) else { return };
        let value = field.value_as_number() as f32;
        let state = app();
        let mut a = state.borrow_mut();
        let Some(mut node) = selected_transform(&a) else { return };
        let Some(mut next) = a.placement.edits.clone() else { return };
        let before = Vec3::from_array(node.position);
        match property {
            "position" => node.position[axis] = value,
            "rotation" if node.terrain_chunk.is_some() => {},
            "rotation" => node.rotation[axis] = value.to_radians(),
            _ if node.terrain_chunk.is_some() => node.scale = [value; 3],
            _ => node.scale[axis] = value,
        }
        let id = a.placement.selected.unwrap_or(0);
        let original = a.placement.selected_original;
        if !value.is_finite() || !field.check_validity() {
            workspace(&a);
            set_text("edit-status", "变换数值超出范围");
            return;
        }
        let target = original.map_or(selection::Target::Node(id), selection::Target::Original).animation();
        let key = target.and_then(|target| Some((target, animation::editable_key(&a, target)?)));
        let result = if let Some((target, key)) = key {
            animation::pause_for_transform(&mut a);
            animation::store_key(&mut next, target, key, &node)
        } else {
            let offset = (property == "position").then(|| Vec3::from_array(node.position) - before);
            store_transform(&mut next, id, original, node, offset)
        };
        if result.is_some() && a.placement.edits.as_ref() != Some(&next) { apply(&mut a, next, true); }
        else if result.is_none() {
            workspace(&a);
            set_text("edit-status", "变换或关键帧超出范围，未保存");
        }
    });
    on(&input("edit-destination"), "change", |_: web_sys::Event| {
        let state = app();
        let mut a = state.borrow_mut();
        let Some(id) = a.placement.selected else { return };
        let mut next = match a.placement.edits.clone() { Some(next) => next, None => return };
        let raw = input("edit-destination").value();
        let (dir, checkpoint) = raw.trim().split_once('#').map_or((raw.trim(), None), |(d, cp)| (d.trim(), Some(cp.trim())));
        let checkpoint = match checkpoint.map(str::parse::<u32>).transpose() {
            Ok(value) => value,
            Err(_) => { set_text("edit-status", "存档点 ID 必须为数字"); return; }
        };
        let dest = if dir.is_empty() && checkpoint.is_none() { None } else {
            let Some(entry) = a.index.as_ref().and_then(|idx| portal_controls::resolve_level(&idx.levels, dir)) else {
                set_text("edit-status", "找不到目标地图，请填写地图名或关卡目录"); return;
            };
            Some(entry.dir.clone())
        };
        if next.mutate_node(id, |node| { node.destination_dir = dest; node.destination_node_id = checkpoint; }).is_some() {
            apply(&mut a, next, true);
        } else { set_text("edit-status", "目的地无效"); }
    });
    on(&by_id("edit-export"), "click", |_: MouseEvent| export());
    on(&by_id("edit-steam-export"), "click", |_: MouseEvent| steam_action("export-steam-patch"));
    on(&by_id("edit-steam-apply"), "click", |_: MouseEvent| steam_action("apply-steam-patch"));
    on(&by_id("edit-steam-restore"), "click", |_: MouseEvent| steam_action("restore-steam-patch"));
    on(&by_id("edit-import"), "click", |_: MouseEvent| by_id("edit-import-file").click());
    on(&input("edit-import-file"), "change", |_: web_sys::Event| import());
    wire_gizmo();
    animation::wire();
}

fn steam_ipc(a: &App) -> Option<(wasm_bindgen::JsValue, js_sys::Function, &str)> {
    let level = a.level_entry.as_ref()?;
    let source = a.source.as_ref()?;
    let reflect = js_sys::Reflect::get;
    if level.is_legacy() || reflect(source, &"base".into()).ok()?.as_string()?.as_str() != "/__assets/" {
        return None;
    }
    let ipc = reflect(window().as_ref(), &"ipc".into()).ok()?;
    let post = reflect(&ipc, &"postMessage".into()).ok()?.dyn_into().ok()?;
    Some((ipc, post, &level.dir))
}

pub fn apk_export() {
    let state = app();
    let a = state.borrow();
    let Some(level) = a.level_entry.as_ref() else { return };
    if !level.is_legacy() { set_text("edit-status", "请先进入 APK 项目；Steam 项目使用应用到 Steam"); return; }
    let Some(edits) = a.placement.edits.as_ref() else { return };
    let Ok(scene) = serde_json::to_string(edits) else { return };
    if scene.len() > DOCUMENT_LIMIT { set_text("edit-status", "场景超过 2 MiB 导出限制"); return; }
    let reflect = js_sys::Reflect::get;
    let Some((ipc, post)) = reflect(window().as_ref(), &"ipc".into()).ok().and_then(|ipc| {
        reflect(&ipc, &"postMessage".into()).ok()?.dyn_into::<js_sys::Function>().ok().map(|post| (ipc, post))
    }) else { set_text("edit-status", "APK 写回需要桌面版"); return };
    let Some(source) = crate::dom::url_param("legacy").filter(|id| !id.is_empty()) else { set_text("edit-status", "APK 项目缺少原包来源，请从项目页重新进入"); return; };
    if post.call1(&ipc, &format!("export-apk-scene\n{source}\n{}\n{scene}", level.dir).into()).is_err() {
        set_text("edit-status", "无法调用 APK 导出");
    } else { set_text("edit-status", "请选择本项目原始 APK；已验证的新版会写回场景并本地对齐签名，旧版分包另行签名"); }
}

fn steam_action(action: &str) {
    let state = app();
    let a = state.borrow();
    let Some((ipc, post, dir)) = steam_ipc(&a) else { return };
    if dir.is_empty() || dir.len() > 256 || dir.contains('\n') {
        set_text("edit-status", "地图路径无效或超出长度限制");
        return;
    }
    if action == "restore-steam-patch" {
        post_steam(ipc, post, &format!("{action}\n{dir}"));
        return;
    }
    let Some(edits) = &a.placement.edits else { return };
    if action != "apply-steam-patch"
        && edits.nodes().is_empty()
        && edits.terrain_stamps().is_empty()
        && edits.clay_stamps().is_empty()
        && edits.original_edits().is_empty()
        && edits.animations().is_empty()
    {
        set_text("edit-status", "当前地图没有可导出的编辑");
        return;
    }
    let Ok(scene) = serde_json::to_string(edits) else { return };
    if scene.len() > DOCUMENT_LIMIT {
        set_text("edit-status", "场景存档超出导出限制");
        return;
    }
    post_steam(ipc, post, &format!("{action}\n{dir}\n{scene}"));
}

fn post_steam(ipc: wasm_bindgen::JsValue, post: js_sys::Function, message: &str) {
    let buttons = ["edit-steam-export", "edit-steam-apply", "edit-steam-restore"];
    for id in buttons { by_id(id).unchecked_into::<HtmlButtonElement>().set_disabled(true); }
    set_text("edit-status", "正在处理 Steam 地图补丁…");
    feedback("progress", "正在准备 Steam 地图补丁…", true, None);
    if post.call1(&ipc, &message.into()).is_err() {
        for id in buttons { by_id(id).unchecked_into::<HtmlButtonElement>().set_disabled(false); }
        set_text("edit-status", "无法调用 Steam 补丁功能");
        feedback("error", "无法调用 Steam 补丁功能", false, None);
    }
}

fn export() {
    let state = app();
    let a = state.borrow();
    let Some(edits) = &a.placement.edits else { return };
    let Ok(json) = serde_json::to_string_pretty(edits) else { return };
    let parts = js_sys::Array::of1(&json.into());
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    let link = el("a", "");
    let _ = link.set_attribute("href", &url);
    let _ = link.set_attribute("download", "sky-scene.json");
    link.click();
    let revoke = wasm_bindgen::closure::Closure::once_into_js(move || { let _ = web_sys::Url::revoke_object_url(&url); });
    let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 1000);
}

fn import() {
    let picker = input("edit-import-file");
    let Some(file) = picker.files().and_then(|files| files.item(0)) else { return };
    picker.set_value("");
    if file.size() > DOCUMENT_LIMIT as f64 { set_text("edit-status", "场景文件过大"); return; }
    let generation = app().borrow().generation;
    wasm_bindgen_futures::spawn_local(async move {
        let data = wasm_bindgen_futures::JsFuture::from(file.text()).await.ok().and_then(|v| v.as_string());
        let state = app();
        let mut a = state.borrow_mut();
        if a.generation != generation || !a.placement.editing() { return; }
        let Some(current) = &a.placement.edits else { return };
        let Some(mut next) = data.as_deref().and_then(|text| serde_json::from_str::<SceneEdits>(text).ok())
            .filter(|next| next.matches(&current.library, &current.level)) else {
            set_text("edit-status", "场景无效，或与当前地图和资源库不匹配"); return;
        };
        if !window().confirm_with_message("用导入文件替换这张地图的编辑节点？可以撤销。 ").unwrap_or(false) { return; }
        if next.preserve_allocator(current).is_some() {
            selection::cancel(&mut a);
            if apply(&mut a, next, true) { selection::select_targets(&mut a, Vec::new()); }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_moves_tracks_but_pose_edits_and_invalid_moves_preserve_them() {
        use sky_core::scene_edits::{AnimationTarget, ObjectAnimation};
        let mut scene = SceneEdits::new("library".into(), "level".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some("test.mesh".into());
        let id = scene.add_node(node).unwrap();
        let track = ObjectAnimation { target: AnimationTarget::Node(id), points: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            keyframes: vec![], duration: 2.0, looping: false, orient: true, enabled: true };
        scene.upsert_animation(track.clone()).unwrap();
        let mut moved = scene.node(id).unwrap().clone(); moved.position[0] += 2.0;
        store_transform(&mut scene, id, None, moved.clone(), Some(Vec3::X * 2.0)).unwrap();
        let translated = scene.animation(track.target).unwrap().clone();
        assert_eq!(translated.points, vec![[3.0, 2.0, 3.0], [6.0, 5.0, 6.0]]);
        moved.position[0] += 1.0;
        store_transform(&mut scene, id, None, moved.clone(), None).unwrap();
        assert_eq!(scene.animation(track.target), Some(&translated));
        let before = serde_json::to_string(&scene).unwrap();
        assert!(store_transform(&mut scene, id, None, moved, Some(Vec3::splat(1e7))).is_none());
        assert_eq!(serde_json::to_string(&scene).unwrap(), before);
        let target = OriginalTarget::Instance(7);
        let mut original = scene.node(id).unwrap().clone(); original.position = [10.0, 2.0, 3.0];
        scene.upsert_animation(ObjectAnimation { target: AnimationTarget::OriginalInstance(7), ..track }).unwrap();
        store_transform(&mut scene, 0, Some(target), original, Some(Vec3::X * 9.0)).unwrap();
        assert_eq!(scene.animation(AnimationTarget::OriginalInstance(7)).unwrap().points[0], [10.0, 2.0, 3.0]);
    }

    #[test]
    fn cloud_changes_preserve_collision_but_block_and_copy_changes_invalidate() {
        let block = PropNode::new(PropKind::Block, [0.0; 3]);
        let ground = PropNode::new(PropKind::Ground, [1.0; 3]);
        let before = vec![block.clone(), ground.clone()];
        let mut after = before.clone();
        after.push(PropNode::new(PropKind::Cloud, [2.0; 3]));
        assert!(!collision_nodes_changed(&before, &after));
        after[2].position[0] = 10.0;
        assert!(!collision_nodes_changed(&before, &after));
        after[0].position[0] = 1.0;
        assert!(collision_nodes_changed(&before, &after));
        after[0] = block;
        after[1].scale = [2.0; 3];
        assert!(collision_nodes_changed(&before, &after));
        assert!(collision_nodes_changed(&before, &before[..1]));
    }

    #[test]
    fn committed_terrain_survives_model_edits_and_rebuilds_on_chunk_edits() {
        let mut placement = Placement::default();
        let source = TerrainData::default();
        let mut next = SceneEdits::new("library".into(), "level".into());
        let model = OriginalEdit { target: OriginalTarget::Instance(0), position: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3], deleted: false };
        next.upsert_original(model).unwrap();
        assert!(!placement.source_terrain_changed(&next));
        placement.set_committed_edits(next.clone());
        assert!(placement.source_terrain(&source).is_none());

        let chunk = OriginalEdit { target: OriginalTarget::TerrainChunk(0), ..model };
        next.upsert_original(chunk).unwrap();
        assert!(placement.source_terrain_changed(&next));
        assert!(!source_edits_changed(placement.original_edits(), next.original_edits(), false));
        placement.set_committed_edits(next.clone());
        let cached = placement.source_terrain(&source).unwrap();

        next.upsert_original(OriginalEdit { deleted: true, ..model }).unwrap();
        assert!(!placement.source_terrain_changed(&next));
        assert!(source_edits_changed(placement.original_edits(), next.original_edits(), false));
        placement.set_committed_edits(next.clone());
        assert!(Rc::ptr_eq(&cached, &placement.source_terrain(&source).unwrap()));

        next.upsert_original(OriginalEdit { deleted: true, ..chunk }).unwrap();
        placement.set_committed_edits(next.clone());
        assert!(!Rc::ptr_eq(&cached, &placement.source_terrain(&source).unwrap()));
        next.remove_original(chunk.target).unwrap();
        placement.set_committed_edits(next);
        assert!(placement.source_terrain(&source).is_none());
    }

    #[test]
    fn ground_hit_rejects_sky_and_uses_world_space() {
        let mut world = crate::walk::CollisionWorld::default();
        let vertices = [[-2.0f32, 1.0, -2.0], [2.0, 1.0, -2.0], [0.0, 1.0, 2.0]];
        world.add_source_mesh(0, std::iter::once(vertices.map(Vec3::from_array)));
        assert_eq!(ground_hit(&world, Vec3::Y * 2.0, -Vec3::Y), Some(Vec3::Y));
        assert_eq!(ground_hit(&world, Vec3::ZERO, Vec3::Y), None);
    }
}
