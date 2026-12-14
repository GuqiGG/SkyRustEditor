//! Read-only original region overlay. No editing/export and no canvas listeners.
use std::{cell::RefCell, collections::HashMap};
use glam::{Mat4, Vec2, Vec3};
use sky_render::{camera::Camera, payload::{RegionData, RegionShape}};
use wasm_bindgen::JsCast;
use crate::{app::App, dom::{self, by_id, document, on, set_text}};

const PAGE: usize = 32;
const DRAW_LIMIT: usize = 48;
const MIN_SPACING: f32 = 25.0;
const EDGES: [(usize, usize); 12] = [(0,1),(0,2),(0,4),(1,3),(1,5),(2,3),(2,6),(3,7),(4,5),(4,6),(5,7),(6,7)];
#[derive(Default)]
struct State {
    wired: bool,
    generation: Option<u32>,
    payload: usize,
    instances: HashMap<u32, u32>,
    selected: Option<(u32, u32)>,
    page: usize,
    list_key: Option<()>,
    hits: Vec<Hit>,
    flags: [bool; 3],
    query: String,
    filtered: Vec<usize>,
    filter_dirty: bool,
    badges: Vec<Badge>,
    outlined: bool,
}
struct Badge {
    element: web_sys::Element,
    icon: web_sys::Element,
    record: Option<(usize, bool)>,
    center: Vec2,
}
struct Hit { key: (u32, u32), center: Vec2, edges: Vec<(Vec2, Vec2)> }
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

fn flags() -> [bool; 3] {
    ["region-portals", "region-triggers", "region-collision"].map(|id| {
        document().get_element_by_id(id).map(|e| e.unchecked_into::<web_sys::HtmlInputElement>().checked()).unwrap_or(false)
    })
}
fn allowed(r: &RegionData, flags: [bool; 3]) -> bool {
    match r.category.as_str() { "portal" => flags[0], "trigger" => flags[1], "collision" => flags[2], _ => false }
}
fn wire() {
    STATE.with(|cell| {
        let mut s = cell.borrow_mut(); if s.wired { return };
        if document().get_element_by_id("region-overlay-tools").is_none() { return }
        s.wired = true;
    });
    // The root owns canvas priority. This module only listens to its own panel.
    for id in ["region-portals", "region-triggers", "region-collision", "region-search"] {
        if let Some(e) = document().get_element_by_id(id) {
            on(&e, "input", |_: web_sys::Event| STATE.with(|s| { let mut s = s.borrow_mut(); s.page = 0; s.list_key = None; s.hits.clear(); s.filter_dirty = true; }));
        }
    }
    for (id, direction) in [("region-prev", -1i32), ("region-next", 1)] {
        if let Some(e) = document().get_element_by_id(id) {
            on(&e, "click", move |_: web_sys::MouseEvent| STATE.with(|s| { let mut s = s.borrow_mut();
                s.page = if direction < 0 { s.page.saturating_sub(1) } else { s.page + 1 }; s.list_key = None;
            }));
        }
    }
    if let Some(list) = document().get_element_by_id("region-list") {
        on(&list, "click", |event: web_sys::MouseEvent| {
            let Some(el) = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
            let Ok(Some(row)) = el.closest("[data-region]") else { return };
            let Some(key) = row.get_attribute("data-region").and_then(|v| parse_key(&v)) else { return };
            STATE.with(|s| { let mut s = s.borrow_mut(); s.selected = Some(key); s.list_key = None; });
            let app = crate::app::app(); let mut a = app.borrow_mut();
            crate::placement::clear_selection(&mut a); details(&a, key);
        });
    }
    if let Some(e) = document().get_element_by_id("region-focus") {
        on(&e, "click", |_: web_sys::MouseEvent| {
            let selected = STATE.with(|s| s.borrow().selected);
            let Some(key) = selected else { return };
            let app = crate::app::app(); let mut a = app.borrow_mut(); focus(&mut a, key);
        });
    }
}
fn parse_key(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.split_once(':')?; Some((a.parse().ok()?, b.parse().ok()?))
}
fn matching(a: &App, key: (u32, u32)) -> Option<&RegionData> {
    a.payload.as_ref()?.regions.iter().find(|r| (r.object, r.geometry_object) == key)
}
fn geometry(a: &App, r: &RegionData, outline: bool) -> Option<(Vec3, Option<[Vec3; 8]>)> {
    match r.shape {
        RegionShape::Point { position } => {
            let p = Vec3::from(position);
            p.is_finite().then_some((p, None))
        }
        RegionShape::Box { transform } => {
            let m = Mat4::from_cols_array(&transform);
            m.is_finite().then(|| (m.w_axis.truncate(), outline.then(|| {
                corners(Vec3::splat(-0.5), Vec3::splat(0.5)).map(|p| m.transform_point3(p))
            })))
        }
        RegionShape::MeshBounds { object } => {
            let index = STATE.with(|s| s.borrow().instances.get(&object).copied())?;
            let level = a.level.as_ref()?;
            if !level.instance_visible(index) { return None }
            let (lo, hi) = level.instance_world_bounds(index)?;
            (lo.is_finite() && hi.is_finite()).then(|| ((lo + hi) * 0.5, outline.then(|| corners(lo, hi))))
        }
    }
}
fn corners(lo: Vec3, hi: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|i| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z }))
}
fn project(matrix: Mat4, p: Vec3, size: Vec2, origin: Vec2) -> Option<Vec2> {
    let clip = matrix * p.extend(1.0);
    if !clip.is_finite() || clip.w <= 0.0 { return None }
    let n = clip.truncate() / clip.w;
    if n.z < -1.0 || n.z > 1.0 { return None }
    Some(origin + Vec2::new((n.x + 1.0) * size.x * 0.5, (1.0 - n.y) * size.y * 0.5))
}
fn details(a: &App, key: (u32, u32)) {
    let Some(r) = matching(a, key) else { return };
    let _ = by_id("region-detail").remove_attribute("hidden");
    set_text("region-detail", &format!("原版只读\nID #{} · 几何 #{}\n类型 {}\n名称 {}\n目标 {}\n启用 {}\n{}",
        r.object, r.geometry_object, r.ty, r.name, if r.target.is_empty() { "未声明" } else { &r.target },
        match r.enabled { Some(true) => "是（原始值）", Some(false) => "否（原始值）", None => "未声明" }, r.note));
    let _ = by_id("region-focus").remove_attribute("hidden");
}
fn focus(a: &mut App, key: (u32, u32)) {
    let Some(r) = matching(a, key) else { return };
    let Some((center, points)) = geometry(a, r, true) else { return };
    let (lo, hi) = points.map_or((center - Vec3::ONE, center + Vec3::ONE), |points| {
        points.into_iter().fold((center, center), |(lo, hi), p| (lo.min(p), hi.max(p)))
    });
    if a.walker.is_some() { return; }
    a.cam.fly_to_bounds(lo, hi);
}

/// Reuse a bounded pool of markers and project them using the displayed camera.
pub fn tick(a: &App, cam: &Camera, canvas: &web_sys::HtmlCanvasElement) {
    if !STATE.with(|s| s.borrow().wired) { wire(); }
    let Some(payload) = a.payload.as_ref() else {
        STATE.with(|s| hide_draw(&mut s.borrow_mut()));
        return;
    };
    let ptr = std::rc::Rc::as_ptr(payload) as usize;
    let (visible, selected) = STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.generation != Some(a.generation) || s.payload != ptr {
            s.generation = Some(a.generation);
            s.payload = ptr;
            s.selected = None;
            s.page = 0;
            s.list_key = None;
            s.filter_dirty = true;
            s.instances = a.level.as_ref().map(|level| level.instances.iter().enumerate()
                .map(|(i, v)| (v.object, i as u32)).collect()).unwrap_or_default();
            for badge in &mut s.badges { badge.record = None; }
        }
        if s.filter_dirty {
            s.filter_dirty = false;
            s.flags = flags();
            s.query = dom::input("region-search").value().trim().to_lowercase();
            s.filtered = payload.regions.iter().enumerate().filter_map(|(i, r)| {
                (allowed(r, s.flags) && (s.query.is_empty() ||
                    format!("{} {} {} {}", r.object, r.ty, r.name, r.target).to_lowercase().contains(&s.query))).then_some(i)
            }).collect();
            if s.selected.is_some_and(|key| !s.filtered.iter().any(|&i| region_key(&payload.regions[i]) == key)) {
                s.selected = None;
            }
        }
        if s.list_key.is_none() { update_list(a, &mut s); }
        (!s.filtered.is_empty(), s.selected)
    });
    if !visible || by_id("screen-editor").class_list().contains("ui-hidden") {
        STATE.with(|s| hide_draw(&mut s.borrow_mut()));
        return;
    }
    let rect = canvas.get_bounding_client_rect();
    let size = Vec2::new(rect.width() as f32, rect.height() as f32);
    let origin = Vec2::new(rect.left() as f32, rect.top() as f32);
    let matrix = cam.view_proj_gl();
    let mut candidates = STATE.with(|cell| cell.borrow().filtered.iter().filter_map(|&i| {
        let r = &payload.regions[i];
        let (center, _) = geometry(a, r, false)?;
        let p = project(matrix, center, size, origin)?;
        if (p - origin).cmplt(Vec2::ZERO).any() || (p - origin).cmpgt(size).any() { return None; }
        Some((i, Some(region_key(r)) == selected, center.distance_squared(cam.position), p))
    }).collect::<Vec<_>>());
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)).then(a.0.cmp(&b.0)));
    let mut hits: Vec<Hit> = Vec::with_capacity(DRAW_LIMIT);
    let mut outline = String::new();
    STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        for (index, selected, _, center) in candidates {
            if hits.iter().any(|hit| hit.center.distance_squared(center) < MIN_SPACING * MIN_SPACING) { continue; }
            let r = &payload.regions[index];
            let key = region_key(r);
            let slot = hits.len();
            if slot == s.badges.len() { s.badges.push(new_badge()); }
            update_badge(&mut s.badges[slot], r, index, selected, center);
            hits.push(Hit { key, center, edges: Vec::new() });
            if hits.len() == DRAW_LIMIT { break; }
        }
        for badge in &mut s.badges[hits.len()..] { hide_badge(badge); }
    });
    if let Some(hit) = hits.first_mut().filter(|h| Some(h.key) == selected) {
        if let Some((_, Some(corners))) = matching(a, hit.key).and_then(|r| geometry(a, r, true)) {
            let points = corners.map(|p| project(matrix, p, size, origin));
            for (i, j) in EDGES {
                if let (Some(from), Some(to)) = (points[i], points[j]) {
                    use std::fmt::Write;
                    let _ = write!(outline, "M{:.1},{:.1}L{:.1},{:.1}", from.x, from.y, to.x, to.y);
                    hit.edges.push((from, to));
                }
            }
        }
    }
    STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if !outline.is_empty() || s.outlined {
            let _ = by_id("region-outline").set_attribute("d", &outline);
            s.outlined = !outline.is_empty();
        }
        s.hits = hits;
    });
}

fn region_key(r: &RegionData) -> (u32, u32) { (r.object, r.geometry_object) }

fn update_list(a: &App, s: &mut State) {
    let Some(payload) = &a.payload else { return };
    s.page = s.page.min(s.filtered.len().saturating_sub(1) / PAGE);
    s.list_key = Some(());
    let list = by_id("region-list");
    list.set_inner_html("");
    for &i in s.filtered.iter().skip(s.page * PAGE).take(PAGE) {
        let r = &payload.regions[i];
        let button = dom::el("button", "region-row");
        let _ = button.set_attribute("type", "button");
        let _ = button.set_attribute("data-region", &format!("{}:{}", r.object, r.geometry_object));
        let _ = button.set_attribute("aria-pressed", if s.selected == Some(region_key(r)) { "true" } else { "false" });
        button.set_text_content(Some(if r.target.is_empty() { if r.name.is_empty() { &r.ty } else { &r.name } } else { &r.target }));
        let _ = list.append_child(&button);
    }
    let pages = s.filtered.len().div_ceil(PAGE).max(1);
    set_text("region-count", &format!("{} 条 · 第 {}/{} 页", s.filtered.len(), s.page + 1, pages));
    for (id, disabled) in [("region-prev", s.page == 0), ("region-next", s.page + 1 == pages)] {
        let _ = by_id(id).toggle_attribute_with_force("disabled", disabled);
    }
    if s.selected.is_none() {
        for id in ["region-detail", "region-focus"] { let _ = by_id(id).set_attribute("hidden", ""); }
    }
}

fn new_badge() -> Badge {
    let document = document();
    let create = |tag| document.create_element_ns(Some("http://www.w3.org/2000/svg"), tag).unwrap();
    let element = create("g");
    let circle = create("circle");
    let icon = create("use");
    let _ = circle.set_attribute("r", "10");
    let _ = element.set_attribute("class", "region-badge");
    let _ = element.append_child(&circle);
    let _ = element.append_child(&icon);
    let _ = by_id("region-badges").append_child(&element);
    Badge { element, icon, record: None, center: Vec2::splat(f32::NAN) }
}

fn update_badge(badge: &mut Badge, r: &RegionData, index: usize, selected: bool, center: Vec2) {
    if badge.record != Some((index, selected)) {
        badge.record = Some((index, selected));
        let _ = badge.element.remove_attribute("display");
        let _ = badge.element.set_attribute("data-region", &format!("{}:{}", r.object, r.geometry_object));
        let _ = badge.element.set_attribute("data-category", &r.category);
        let _ = badge.element.toggle_attribute_with_force("data-selected", selected);
        let _ = badge.icon.set_attribute("href", &format!("#region-icon-{}", r.category));
    }
    let center = (center * 4.0).round() * 0.25;
    if badge.center != center {
        badge.center = center;
        let _ = badge.element.set_attribute("transform", &format!("translate({},{})", center.x, center.y));
    }
}

fn hide_badge(badge: &mut Badge) {
    if badge.record.take().is_some() || !badge.element.has_attribute("display") {
        let _ = badge.element.set_attribute("display", "none");
        let _ = badge.element.remove_attribute("data-region");
    }
}

fn hide_draw(s: &mut State) {
    if s.badges.iter().all(|badge| badge.record.is_none()) && !s.outlined { return; }
    s.hits.clear();
    for badge in &mut s.badges { hide_badge(badge); }
    if s.outlined {
        let _ = by_id("region-outline").remove_attribute("d");
        s.outlined = false;
    }
}
/// Client coordinates, called ONLY after gizmo/animation/portal handlers decline.
/// Explicit pick switch; only badges and visible wire edges hit, never huge box interiors.
pub fn pick(a: &mut App, client_x: f32, client_y: f32) -> bool {
    if !document().get_element_by_id("region-pick").is_some_and(|e| e.unchecked_into::<web_sys::HtmlInputElement>().checked()) { return false }
    let flags = flags(); if !flags.into_iter().any(|v| v) { return false }
    let p = Vec2::new(client_x, client_y);
    let key = STATE.with(|cell| cell.borrow().hits.iter().filter_map(|hit| {
        let r = matching(a, hit.key)?; if !allowed(r, flags) { return None }
        let distance = hit.edges.iter().map(|&(a,b)| segment_distance(p,a,b)).fold(p.distance(hit.center), f32::min);
        (distance <= 9.0).then_some((hit.key, distance))
    }).min_by(|a,b| a.1.total_cmp(&b.1)).map(|h| h.0));
    let Some(key) = key else { return false };
    STATE.with(|s| { let mut s = s.borrow_mut(); s.selected = Some(key); s.list_key = None; });
    crate::placement::clear_selection(a);
    details(a, key); true
}
fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let d = b - a; let t = if d.length_squared() < 1e-8 { 0.0 } else { ((p-a).dot(d)/d.length_squared()).clamp(0.0,1.0) };
    p.distance(a+d*t)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn projection_rejects_behind_camera_and_aligns_center() {
        let cam = Camera { position: Vec3::ZERO, pitch: 0.0, aspect: 2.0, ..Camera::default() };
        assert_eq!(project(cam.view_proj_gl(), Vec3::new(0.0,0.0,-10.0), Vec2::new(400.0,200.0), Vec2::new(10.0,20.0)), Some(Vec2::new(210.0,120.0)));
        assert!(project(cam.view_proj_gl(), Vec3::Z, Vec2::ONE, Vec2::ZERO).is_none());
    }
    #[test] fn picking_is_edge_bounded_and_ids_are_strict() {
        assert_eq!(segment_distance(Vec2::new(2.0,1.0), Vec2::ZERO, Vec2::X), 2.0_f32.sqrt());
        assert_eq!(parse_key("12:30"), Some((12,30))); assert_eq!(parse_key("12:30:4"), None);
        assert!(corners(Vec3::ZERO,Vec3::ONE).contains(&Vec3::ONE));
    }
}
