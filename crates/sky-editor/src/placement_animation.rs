//! Object animation authoring inside the scene workspace.
use super::*;
use sky_core::scene_edits::{AnimationTarget, ObjectAnimation, ObjectKeyframe, MAX_ANIMATION_KEYS};
use sky_formats::level::BinMotion;
use sky_render::motion::{sample_object_keys, Motion};

#[derive(Default)]
pub(super) struct State {
    opened: bool,
    adding: bool,
    playing: bool,
    time: f32,
    previous: Option<f32>,
    cache: Option<Vec<Cached>>,
    reset: Vec<AnimationTarget>,
    timeline_selection: std::cell::Cell<Option<(AnimationTarget, usize)>>,
}
struct Cached {
    target: AnimationTarget,
    base: Mat4,
    enabled: bool,
    motion: Option<Motion>,
    keys: Vec<ObjectKeyframe>,
    duration: f32,
    looping: bool,
}
impl Cached {
    fn sample(&self, time: f32, preview: bool, wrap: bool) -> Mat4 {
        if !preview || !self.enabled { return self.base; }
        let time = if wrap && self.looping { time.rem_euclid(self.duration) } else { time };
        if let Some((position, rotation, mut scale)) = sample_object_keys(&self.keys, time) {
            if self.base.determinant() < 0.0 { scale.x = -scale.x; }
            Mat4::from_scale_rotation_translation(scale, rotation, position)
        } else {
            self.motion.as_ref().map_or(self.base, |motion| motion.apply(self.base, time))
        }
    }
}
impl State {
    pub(super) fn invalidate(&mut self) {
        if let Some(cache) = self.cache.take() { self.reset.extend(cache.into_iter().map(|c| c.target)); }
    }
}
fn target(a: &App) -> Option<AnimationTarget> {
    match a.placement.selected_original {
        Some(OriginalTarget::Instance(index)) => {
            let payload = a.payload.as_ref()?;
            let instance = payload.instances.get(index as usize)?;
            (payload.objects.get(instance.object as usize)?.ty == "LevelMesh")
                .then_some(AnimationTarget::OriginalInstance(index))
        }
        Some(_) => None,
        None => selected(&a.placement).filter(|n| n.kind == PropKind::Asset).map(|n| AnimationTarget::Node(n.id)),
    }
}
fn base(a: &App, target: AnimationTarget) -> Option<Mat4> {
    match target {
        AnimationTarget::Node(id) => Some(crate::clipboard::transform(a.placement.edits.as_ref()?.node(id)?)),
        AnimationTarget::OriginalInstance(index) => {
            let source = a.payload.as_ref()?.instances.get(index as usize)?;
            let edit = a.placement.original_edits().iter().find(|e| e.target == OriginalTarget::Instance(index));
            if edit.is_some_and(|e| e.deleted) { return None; }
            Some(edit.map_or(Mat4::from_cols_array(&source.transform), |edit|
                sky_render::source_edits::source_instance_transform(&source.transform, edit)))
        }
    }
}
fn motion(track: &ObjectAnimation, base: Mat4) -> Option<Motion> {
    Motion::new(&BinMotion::Rail { anchor: base.to_cols_array(), points: track.points.clone(),
        looping: track.looping, orient: track.orient, closest_start: false, start_offset: 0.0,
        axes: [true; 3], speed: track.duration, use_speed: false })
}
fn current(a: &App) -> Option<&ObjectAnimation> { a.placement.edits.as_ref()?.animation(target(a)?) }

fn sync_timeline(a: &App) {
    let root = by_id("object-track");
    let state = &a.placement.animation;
    let track = (a.placement.editing && state.opened).then(|| current(a)).flatten()
        .filter(|track| !track.keyframes.is_empty());
    let json = track.map_or_else(|| "null".into(), |track| {
        let selection = state.timeline_selection.get().filter(|(target, index)| *target == track.target && *index < track.keyframes.len()).map(|(_, index)| index as i32).unwrap_or(-1);
        serde_json::json!({ "target": track.target, "keys": track.keyframes.iter().map(|key| key.time).collect::<Vec<_>>(),
            "dur": track.duration, "sel": selection, "loop": track.looping, "playing": state.playing }).to_string()
    });
    let _ = root.set_attribute("data-time", &state.time.to_string());
    if root.get_attribute("data-track").as_deref() != Some(json.as_str()) { let _ = root.set_attribute("data-track", &json); }
}

pub(super) fn workspace(a: &App) {
    let opened = a.placement.animation.opened && a.placement.editing;
    by_id("edit-animation-panel").set_hidden(!opened);
    let _ = by_id("edit-animation").set_attribute("aria-pressed", if opened { "true" } else { "false" });
    sync_timeline(a);
    if !opened { return; }
    let track = current(a);
    let keyed = track.is_some_and(|track| !track.keyframes.is_empty());
    let supported = target(a).is_some();
    by_id("animation-controls").set_hidden(track.is_none());
    by_id("animation-legacy-tools").set_hidden(keyed);
    for id in ["animation-new-keyframes", "animation-add"] {
        by_id(id).unchecked_into::<HtmlButtonElement>().set_disabled(!supported || track.is_some());
    }
    by_id("animation-import").unchecked_into::<HtmlButtonElement>().set_disabled(!matches!(target(a), Some(AnimationTarget::OriginalInstance(_))) || track.is_some());
    set_text("animation-help", if keyed { "在视口下方拖动时间轴或选择关键帧。用 G/R/S 或检查器直接保存当前时刻的姿态，按 I 插入当前姿态；P 播放，Delete 删除中间帧。首帧固定 0 秒，末帧随总时长。" }
        else if track.is_some() { "点选路径点可修改世界坐标；放置点后点击场景表面。预览为曲线近似，导出使用原版 Rail。" }
        else if supported { "新建关键帧以记录位移、旋转和缩放，或使用原版 Rail 路径。" }
        else { "请选择模型组件或原版 LevelMesh。" });
    if let Some(track) = track {
        input("animation-enabled").set_checked(track.enabled);
        if !keyed {
            let list = select("animation-points");
            let old = list.selected_index(); clear(&list);
            for (i, [x, y, z]) in track.points.iter().copied().enumerate() {
                option(&list, &i.to_string(), &format!("{} · {x:.2}, {y:.2}, {z:.2}", i + 1));
            }
            list.set_selected_index(old.max(0).min(track.points.len() as i32 - 1));
            input("animation-duration").set_value_as_number(track.duration as f64);
            input("animation-loop").set_checked(track.looping);
            input("animation-orient").set_checked(track.orient);
            input("animation-time").set_max(&track.duration.to_string());
            point_fields(a);
        }
    }
    set_text("animation-play", if a.placement.animation.playing { "暂停" } else { "播放" });
    set_text("animation-place", if a.placement.animation.adding { "取消放置点" } else { "场景放置点" });
}
fn selected_index() -> usize { select("animation-points").value().parse().unwrap_or(0) }

fn point_fields(a: &App) {
    if let Some(point) = current(a).and_then(|track| track.points.get(selected_index())) {
        for (axis, value) in ["x", "y", "z"].into_iter().zip(point) {
            input(&format!("animation-{axis}")).set_value_as_number(*value as f64);
        }
    }
}

fn seek(a: &mut App, target: AnimationTarget, index: Option<usize>, time: f32) {
    let state = &mut a.placement.animation;
    state.time = time;
    state.timeline_selection.set(index.map(|index| (target, index)));
    state.playing = false;
    sync_timeline(a);
    transform_fields(selected_transform(a).as_ref(), a.placement.selected_original);
}
fn save(a: &mut App, mut track: ObjectAnimation) -> bool {
    let Some(mut next) = a.placement.edits.clone() else { return false; };
    let keyed = !track.keyframes.is_empty();
    if keyed {
        track.points.clear();
        track.orient = false;
    }
    if next.animation(track.target) == Some(&track) { return true; }
    if next.upsert_animation(track).is_none() {
        workspace(a);
        set_text("edit-status", if keyed { "关键帧无效：时间必须严格递增且在时长内；缩放须在 0.001–1000。" }
            else { "路径无效：需要 2–256 个有限且非重合点，时长 0.1–86400 秒" });
        return false;
    }
    apply(a, next, true)
}
fn mutate(a: &mut App, change: impl FnOnce(&mut ObjectAnimation)) {
    let Some(mut track) = current(a).cloned() else { return; };
    change(&mut track); save(a, track);
}
fn world_key(matrix: Mat4, time: f32) -> Option<ObjectKeyframe> {
    let basis = [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|axis| axis.truncate().normalize_or_zero());
    if !matrix.is_finite() || matrix.determinant().abs() < 1e-12
        || [(0, 1), (0, 2), (1, 2)].into_iter().any(|(i, j)| basis[i].dot(basis[j]).abs() > 1e-4) {
        return None;
    }
    let (scale, rotation, position) = matrix.to_scale_rotation_translation();
    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
    Some(ObjectKeyframe { time, position: position.to_array(), rotation: [x, y, z], scale: scale.abs().to_array() })
}
fn capture(a: &App, target: AnimationTarget, time: f32) -> Option<ObjectKeyframe> {
    let key = base(a, target).and_then(|matrix| world_key(matrix, time));
    if key.is_none() { set_text("edit-status", "不能录制含剪切或退化矩阵的对象；可继续使用原版路径。"); }
    key
}
fn add(a: &mut App, keyed: bool) {
    let Some(target) = target(a) else { return; };
    if current(a).is_some() { return; }
    let Some(base) = base(a, target) else { return; };
    let p = base.w_axis.truncate();
    let duration = 5.0;
    let (points, keyframes) = if keyed {
        let Some(first) = capture(a, target, 0.0) else { return; };
        (vec![], vec![first, ObjectKeyframe { time: duration, ..first }])
    } else { (vec![p.to_array(), (p + Vec3::X * 3.0).to_array()], vec![]) };
    let track = ObjectAnimation { target, points, keyframes,
        duration, looping: false, orient: false, enabled: true };
    if save(a, track) {
        if keyed { seek(a, target, Some(0), 0.0); } else { select("animation-points").set_selected_index(0); point_fields(a); }
        set_text("edit-status", if keyed { "已新建首尾关键帧 · 在时间轴上选择关键帧或移动播放头，用 G/R/S 修改当前时刻。" }
            else { "已添加路径 · 修改路径点或在场景中放置新点" });
    }
}
fn record_key(a: &mut App, mut track: ObjectAnimation) {
    let time = a.placement.animation.time.clamp(0.0, track.duration);
    let near = track.keyframes.iter().enumerate().filter(|(_, key)| (key.time - time).abs() < 0.05)
        .min_by(|(_, a), (_, b)| (a.time - time).abs().total_cmp(&(b.time - time).abs()));
    let replace = near.map(|(index, _)| index);
    let index = replace.unwrap_or_else(|| track.keyframes.partition_point(|key| key.time < time));
    let time = near.map_or(time, |(_, key)| key.time);
    if replace.is_none() && track.keyframes.len() >= MAX_ANIMATION_KEYS {
        set_text("edit-status", "关键帧数量已达上限"); return;
    }
    let Some((position, rotation, scale)) = sample_object_keys(&track.keyframes, time) else { return; };
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let key = ObjectKeyframe { time, position: position.to_array(), rotation: [x, y, z], scale: scale.to_array() };
    if replace.is_some() { track.keyframes[index] = key; } else { track.keyframes.insert(index, key); }
    let (target, duration) = (track.target, track.duration);
    if save(a, track) { seek(a, target, Some(index), (time + 1.0).min(duration)); }
}

fn timeline_command(a: &mut App) {
    if !a.placement.editing || !a.placement.animation.opened || a.cam.looking || a.placement.transform_preview.is_some() || a.placement.drag.is_some() { return; }
    let Some(command) = by_id("object-track").get_attribute("data-command") else { return; };
    let Ok((target, action, index, time)) = serde_json::from_str::<(AnimationTarget, String, i32, f32)>(&command) else { return; };
    let Some(mut track) = current(a).cloned().filter(|track| track.target == target && !track.keyframes.is_empty()) else { return; };
    let index = index as usize;
    let movable = index > 0 && index < track.keyframes.len() - 1;
    match action.as_str() {
        "select" => if let Some(key) = track.keyframes.get(index) { seek(a, target, Some(index), key.time); },
        "seek" => seek(a, target, None, time.clamp(0.0, track.duration)),
        "record" => record_key(a, track),
        "move" if movable => {
            let lo = track.keyframes[index - 1].time;
            let hi = track.keyframes[index + 1].time;
            let gap = ((hi - lo) / 4.0).min(0.001);
            let time = time.clamp(lo + gap, hi - gap);
            if time > lo && time < hi { track.keyframes[index].time = time; }
            let time = track.keyframes[index].time;
            if save(a, track) { seek(a, target, Some(index), time); }
        }
        "delete" if movable => {
            track.keyframes.remove(index);
            let time = a.placement.animation.time;
            if save(a, track) { seek(a, target, None, time); }
        }
        "duration" if (0.1..=86400.0).contains(&time) => {
            let factor = time / track.duration;
            for key in &mut track.keyframes { key.time *= factor; }
            track.keyframes.last_mut().unwrap().time = time;
            track.duration = time;
            if save(a, track) { a.placement.animation.time = (a.placement.animation.time * factor).clamp(0.0, time); }
        }
        "loop" => { track.looping = !track.looping; save(a, track); }
        "play" => {
            let state = &mut a.placement.animation;
            state.playing = !state.playing;
            if state.playing && state.time >= track.duration { state.time = 0.0; }
            state.previous = None;
        }
        _ => {}
    }
    sync_timeline(a);
}
fn import_native(a: &mut App) {
    let Some(AnimationTarget::OriginalInstance(index)) = target(a) else { return; };
    let Some(instance) = a.payload.as_ref().and_then(|p| p.instances.get(index as usize)) else { return; };
    let [BinMotion::Rail { anchor, points, looping, orient, closest_start, start_offset, axes, speed, use_speed }] = instance.motion.as_slice() else {
        set_text("edit-status", "仅可导入单条原版轨道；旋转、叠加动画或剧情驱动尚不支持编辑"); return;
    };
    if *closest_start || *start_offset != 0.0 || *axes != [true; 3] {
        set_text("edit-status", "此轨道包含起始偏移或轴约束，暂不能无损导入"); return;
    }
    let Some(Motion::Rail { samples, .. }) = Motion::new(&instance.motion[0]) else { return; };
    let duration = if *use_speed { samples.last().map_or(0.0, |p| p.0) / speed.abs() } else { *speed };
    let _ = anchor;
    let track = ObjectAnimation { target: AnimationTarget::OriginalInstance(index), points: points.clone(), duration,
        keyframes: vec![], looping: *looping, orient: *orient, enabled: true };
    if save(a, track) { set_text("edit-status", "已导入原版路径 · Steam 导出时还会检查控制器是否与其他物体共用"); }
}
pub(super) fn place_point(a: &mut App, ray: Vec3) -> bool {
    if !a.placement.animation.opened || !a.placement.animation.adding { return false; }
    if !current(a).is_some_and(|track| track.keyframes.is_empty()) {
        a.placement.animation.adding = false;
        return false;
    }
    let Some(hit) = ground_hit(&a.collision, a.cam.cam.position, ray) else {
        set_text("edit-status", "请对准 200 米内的表面，也可直接编辑路径点 XYZ"); return true;
    };
    mutate(a, |track| track.points.push(hit.to_array()));
    a.placement.animation.adding = false; workspace(a); true
}

pub(super) fn wire() {
    let panel = by_id("edit-animation-panel");
    panel.set_inner_html(r#"<h3>物体动画</h3><p id="animation-help" class="muted"></p>
<div class="animation-actions"><button id="animation-new-keyframes" type="button">新建关键帧动画</button><button id="animation-add" type="button">添加路径</button><button id="animation-import" type="button">导入原版轨道</button></div>
<div id="animation-controls" hidden><label><input id="animation-enabled" type="checkbox" checked>启用</label><div id="animation-legacy-tools"><label>时长（秒）<input id="animation-duration" type="number" min="0.1" max="86400" step="any" value="5"></label>
<div class="animation-flags"><label><input id="animation-loop" type="checkbox">循环</label><label id="animation-orient-label"><input id="animation-orient" type="checkbox">沿路径转向</label></div>
<div class="animation-actions"><button id="animation-play" type="button">播放</button><button id="animation-stop" type="button">归零</button><output id="animation-clock">0.00 s</output></div>
<input id="animation-time" type="range" aria-label="动画时间轴" min="0" max="5" step="0.001" value="0">
<label><span id="animation-list-label">路径点</span><select id="animation-points" aria-labelledby="animation-list-label"></select></label>
<div class="animation-xyz"><label>X<input id="animation-x" type="number" step="any" min="-1000000" max="1000000"></label><label>Y<input id="animation-y" type="number" step="any" min="-1000000" max="1000000"></label><label>Z<input id="animation-z" type="number" step="any" min="-1000000" max="1000000"></label></div>
<div class="animation-actions"><button id="animation-insert" type="button">插入点</button><button id="animation-remove-point" type="button">删除点</button><button id="animation-place" type="button">场景放置点</button><button id="animation-camera" type="button">点移至镜头前</button></div></div>
<button id="animation-delete" type="button">移除此编辑轨道</button></div>"#);
    let style = el("style", "");
    style.set_text_content(Some("#edit-animation-panel [hidden]{display:none!important}#edit-animation-panel{border-top:1px solid #ffffff24;margin-top:12px;padding-top:10px}#edit-animation-panel h3{margin:0 0 8px;font-size:12px}#edit-animation-panel p{font-size:11px;line-height:1.5}#edit-animation-panel label{display:flex;gap:6px;align-items:center;font-size:11px;margin:6px 0}#edit-animation-panel input[type=number]{width:100%;min-width:0}#edit-animation-panel select{width:100%;min-width:0}.animation-actions,.animation-flags,.animation-xyz{display:flex;gap:5px;flex-wrap:wrap}.animation-actions button{font-size:10px;padding:5px 7px}.animation-xyz{flex-wrap:nowrap}.animation-xyz label{min-width:0;flex:1}#animation-time{width:100%;accent-color:#8ddbcc}#animation-clock{font-variant-numeric:tabular-nums;font-size:11px;padding:6px}#animation-path{position:absolute;inset:0;pointer-events:none;z-index:12;width:100%;height:100%;overflow:visible}"));
    let _ = panel.append_child(&style);
    let svg = document().create_element_ns(Some("http://www.w3.org/2000/svg"), "svg").unwrap();
    let _ = svg.set_attribute("id", "animation-path"); let _ = svg.set_attribute("aria-hidden", "true");
    if let Some(parent) = by_id("canvas").parent_element() { let _ = parent.append_child(&svg); }
    on(&svg, "pointerdown", |event: web_sys::PointerEvent| {
        if super::selection_pointer_down(&mut app().borrow_mut(), &event) { event.prevent_default(); event.stop_propagation(); return; }
        if event.button() != 0 { return; }
        let Some(index) = event.target().and_then(|target| target.dyn_into::<web_sys::Element>().ok())
            .and_then(|element| element.get_attribute("data-point")).and_then(|index| index.parse::<i32>().ok()) else { return; };
        event.prevent_default(); event.stop_propagation();
        let state = app(); let mut a = state.borrow_mut();
        let key = current(&a).and_then(|track| track.keyframes.get(index as usize).map(|key| (track.target, key.time)));
        if let Some((target, time)) = key { seek(&mut a, target, Some(index as usize), time); }
        else { select("animation-points").set_selected_index(index); point_fields(&a); }
    });
    on(&by_id("edit-animation"), "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        a.placement.animation.opened = !a.placement.animation.opened;
        a.placement.animation.adding = false;
        a.placement.animation.playing = false;
        a.placement.animation.previous = None;
        a.placement.animation.invalidate();
        if a.placement.animation.opened { change_tool(&mut a, Tool::Select); }
        workspace(&a);
    });
    on(&by_id("animation-new-keyframes"), "click", |_: MouseEvent| add(&mut app().borrow_mut(), true));
    on(&by_id("animation-add"), "click", |_: MouseEvent| add(&mut app().borrow_mut(), false));
    on(&by_id("animation-import"), "click", |_: MouseEvent| import_native(&mut app().borrow_mut()));
    on(&by_id("object-track"), "sky-object-timeline", |_: web_sys::Event| timeline_command(&mut app().borrow_mut()));
    on(&select("animation-points"), "change", |_: web_sys::Event| point_fields(&app().borrow()));
    on(&input("animation-duration"), "change", |_: web_sys::Event| {
        let value = input("animation-duration").value_as_number() as f32;
        let state = app(); let mut a = state.borrow_mut();
        let Some(mut track) = current(&a).cloned() else { return; };
        let factor = value / track.duration;
        track.duration = value;
        if save(&mut a, track) { a.placement.animation.time = (a.placement.animation.time * factor).clamp(0.0, value); }
    });
    for (id, flag) in [("animation-enabled", 0), ("animation-loop", 1), ("animation-orient", 2)] {
        on(&input(id), "change", move |_: web_sys::Event| {
            let value = input(id).checked();
            mutate(&mut app().borrow_mut(), |t| match flag { 0 => t.enabled = value, 1 => t.looping = value, _ => t.orient = value });
        });
    }
    for (i, id) in ["animation-x", "animation-y", "animation-z"].into_iter().enumerate() {
        on(&input(id), "change", move |_: web_sys::Event| {
            let index = selected_index();
            let value = input(id).value_as_number() as f32;
            mutate(&mut app().borrow_mut(), |track| if let Some(point) = track.points.get_mut(index) { point[i] = value; });
        });
    }
    on(&by_id("animation-insert"), "click", |_: MouseEvent| {
        let i = select("animation-points").value().parse::<usize>().unwrap_or(0);
        mutate(&mut app().borrow_mut(), |t| {
            if t.points.len() >= 256 { return; }
            let p = Vec3::from(t.points[i]);
            let point = t.points.get(i + 1).map_or(p + Vec3::X, |q| p.lerp(Vec3::from(*q), 0.5));
            t.points.insert(i + 1, point.to_array());
        });
    });
    on(&by_id("animation-remove-point"), "click", |_: MouseEvent| {
        let i = select("animation-points").value().parse::<usize>().unwrap_or(0);
        mutate(&mut app().borrow_mut(), |t| { if t.points.len() > 2 && i < t.points.len() { t.points.remove(i); } });
    });
    on(&by_id("animation-place"), "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        a.placement.animation.adding = !a.placement.animation.adding;
        a.placement.animation.playing = false; workspace(&a);
    });
    on(&by_id("animation-camera"), "click", |_: MouseEvent| {
        let i = select("animation-points").value().parse::<usize>().unwrap_or(0);
        let state = app(); let mut a = state.borrow_mut();
        let point = a.cam.cam.position + a.cam.cam.forward() * 5.0;
        mutate(&mut a, |t| if let Some(p) = t.points.get_mut(i) { *p = point.to_array(); });
    });
    on(&by_id("animation-play"), "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        let duration = current(&a).map_or(5.0, |t| t.duration);
        if a.placement.animation.time >= duration { a.placement.animation.time = 0.0; }
        a.placement.animation.playing = !a.placement.animation.playing;
        a.placement.animation.previous = None; workspace(&a);
    });
    on(&by_id("animation-stop"), "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        a.placement.animation.playing = false; a.placement.animation.time = 0.0;
        workspace(&a);
    });
    on(&input("animation-time"), "input", |_: web_sys::Event| {
        let state = app(); let mut a = state.borrow_mut();
        a.placement.animation.time = input("animation-time").value_as_number() as f32;
        a.placement.animation.playing = false;
        set_text("animation-play", "播放");
    });
    on(&by_id("animation-delete"), "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        let Some(target) = target(&a) else { return; };
        let Some(mut next) = a.placement.edits.clone() else { return; };
        next.remove_animation(target); apply(&mut a, next, true);
    });
}

pub(super) fn placing_point(state: &State) -> bool { state.opened && state.adding }
pub(super) fn editable_key(a: &App, target: AnimationTarget) -> Option<ObjectKeyframe> {
    if !a.placement.animation.opened || self::target(a) != Some(target) { return None; }
    let track = current(a).filter(|track| track.enabled)?;
    let time = a.placement.animation.time.clamp(0.0, track.duration);
    let (position, rotation, scale) = sample_object_keys(&track.keyframes, time)?;
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    Some(ObjectKeyframe { time, position: position.to_array(), rotation: [x, y, z], scale: scale.to_array() })
}

pub(super) fn apply_key_pose(node: &mut PropNode, key: ObjectKeyframe) {
    node.position = key.position;
    node.rotation = key.rotation;
    node.scale = key.scale;
}

pub(super) fn key_preview(node: &PropNode, mirrored: bool) -> Mat4 {
    let mut scale = Vec3::from_array(node.scale);
    if mirrored { scale.x = -scale.x; }
    Mat4::from_scale_rotation_translation(scale, Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]), Vec3::from_array(node.position))
}

pub(super) fn store_key(next: &mut SceneEdits, target: AnimationTarget, key: ObjectKeyframe, node: &PropNode) -> Option<()> {
    let mut track = next.animation(target)?.clone();
    let index = track.keyframes.partition_point(|k| k.time < key.time);
    let key = ObjectKeyframe { position: node.position, rotation: node.rotation, scale: node.scale, ..key };
    if let Some(existing) = track.keyframes.get_mut(index).filter(|k| k.time == key.time) { *existing = key; }
    else { track.keyframes.insert(index, key); }
    next.upsert_animation(track)?;
    Some(())
}

pub(super) fn pause_for_transform(a: &mut App) {
    a.placement.animation.playing = false;
    sync_timeline(a);
}

pub(super) fn preview_pose(a: &App, target: AnimationTarget) -> Option<Mat4> {
    let state = &a.placement.animation;
    let cached = state.cache.as_ref()?.iter().find(|cached| cached.target == target)?;
    Some(cached.sample(state.time, state.opened || !a.placement.editing, !state.opened))
}

pub(super) fn tick(a: &mut App, now: f32) {
    let reset = std::mem::take(&mut a.placement.animation.reset);
    let poses: Vec<_> = reset.into_iter().filter_map(|target| {
        let AnimationTarget::OriginalInstance(index) = target else { return None; };
        Some((index, base(a, target)?.to_cols_array()))
    }).collect();
    if let Some(level) = a.level.as_mut() { level.set_editor_motion(&a.gl, &poses); }
    let opened = a.placement.animation.opened && a.placement.editing;
    if a.placement.animation.cache.is_none() {
        let cached = a.placement.edits.as_ref().map(|edits| edits.animations().iter().filter_map(|track| {
            let base = base(a, track.target)?;
            Some(Cached { target: track.target, base, enabled: track.enabled,
                motion: track.keyframes.is_empty().then(|| motion(track, base)).flatten(),
                keys: track.keyframes.clone(), duration: track.duration, looping: track.looping })
        }).collect()).unwrap_or_default();
        a.placement.animation.cache = Some(cached);
    }
    if opened && a.placement.animation.playing {
        if let Some(last) = a.placement.animation.previous {
            a.placement.animation.time += (now - last).clamp(0.0, 0.1);
        }
        if let Some(track) = current(a) {
            let (duration, looping) = (track.duration, track.looping);
            if a.placement.animation.time >= duration {
                if looping { a.placement.animation.time %= duration; }
                else {
                    a.placement.animation.time = duration;
                    a.placement.animation.playing = false;
                    set_text("animation-play", "播放");
                    sync_timeline(a);
                }
            }
        }
    }
    a.placement.animation.previous = Some(now);
    let time = if opened { a.placement.animation.time } else if a.placement.editing { 0.0 } else { now };
    let preview_motion = opened || !a.placement.editing;
    let preview = |_| preview_motion;
    let cached = a.placement.animation.cache.as_ref().unwrap();
    let poses: Vec<_> = cached.iter().filter_map(|c| {
        let AnimationTarget::OriginalInstance(index) = c.target else { return None; };
        if a.placement.drag.as_ref().is_some_and(|drag| drag.original == Some(OriginalTarget::Instance(index))) { return None; }
        let matrix = c.sample(time, preview(c.target), !opened);
        Some((index, matrix.to_cols_array()))
    }).collect();
    if let Some(level) = a.level.as_mut() { level.set_editor_motion(&a.gl, &poses); }
    // Reuse static asset instances; update only the cached transforms, not their materials.
    let edits = a.placement.edits.as_ref();
    let nodes = edits.map_or(&[][..], SceneEdits::nodes).iter().filter(|n| n.kind == PropKind::Asset && n.asset_key.as_ref().is_some_and(|k| !k.is_empty()));
    for (node, instance) in nodes.zip(&mut a.placement.assets) {
        if a.placement.drag.as_ref().is_some_and(|drag| drag.id == node.id) { continue; }
        if let Some(cached) = cached.iter().find(|c| c.target == AnimationTarget::Node(node.id)) {
            instance.transform = cached.sample(time, preview(cached.target), !opened);
        }
    }
    if opened {
        if current(a).is_some_and(|track| !track.keyframes.is_empty()) {
            if a.placement.animation.playing { let _ = by_id("object-track").set_attribute("data-time", &time.to_string()); }
        } else {
            input("animation-time").set_value_as_number(time as f64);
            set_text("animation-clock", &format!("{time:.2} s"));
        }
    }
    draw_path(a);
}
pub(super) fn draw_path(a: &App) {
    let svg = document().get_element_by_id("animation-path").unwrap();
    if !a.placement.editing || !a.placement.animation.opened { svg.set_inner_html(""); return; }
    let Some(track) = current(a) else { svg.set_inner_html(""); return; };
    let Some(cached) = a.placement.animation.cache.as_ref().and_then(|cache| cache.iter().find(|c| c.target == track.target)) else { svg.set_inner_html(""); return; };
    let canvas = by_id("canvas"); let size = Vec2::new(canvas.client_width() as f32, canvas.client_height() as f32);
    let offset = selection::animation_offset(&a.placement, track.target);
    let positions: Vec<_> = if track.keyframes.is_empty() {
        let Some(motion) = &cached.motion else { svg.set_inner_html(""); return; };
        (0..=96).map(|i| motion.apply(cached.base, track.duration * i as f32 / 96.0).w_axis.truncate()).collect()
    } else { track.keyframes.iter().map(|key| Vec3::from(key.position)).collect() };
    let mut path = String::new(); let mut connected = false;
    for position in positions {
        if let Some(p) = screen(&a.cam.cam, position + offset, size) {
            path.push_str(&format!("{}{:.1},{:.1} ", if connected { "L" } else { "M" }, p.x, p.y)); connected = true;
        } else { connected = false; }
    }
    let mut markup = format!("<path d=\"{path}\" fill=\"none\" stroke=\"#8de4d0\" stroke-width=\"2\" stroke-dasharray=\"5 4\"/>");
    let selected = if track.keyframes.is_empty() { Some(selected_index()) } else {
        a.placement.animation.timeline_selection.get().filter(|(target, _)| *target == track.target).map(|(_, index)| index)
    };
    let points = track.keyframes.iter().map(|key| key.position).chain(track.points.iter().copied().filter(|_| track.keyframes.is_empty()));
    for (i, point) in points.enumerate() {
        if let Some(p) = screen(&a.cam.cam, Vec3::from(point) + offset, size) {
            markup.push_str(&format!("<circle data-point=\"{i}\" style=\"pointer-events:all;cursor:pointer\" cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#102e36\" stroke=\"#8de4d0\" stroke-width=\"2\"/><text x=\"{}\" y=\"{}\" fill=\"white\" font-size=\"11\">{}</text>",p.x,p.y,if Some(i)==selected {6}else{4},p.x+8.0,p.y-8.0,i+1));
        }
    }
    svg.set_inner_html(&markup);
}

#[cfg(test)]
#[test]
fn records_world_trs_without_dropping_mirrors_or_accepting_shear() {
    let base = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 4.0),
        Quat::from_euler(EulerRot::XYZ, 0.2, 0.5, -0.1), Vec3::new(1.0, 2.0, 3.0));
    let key = world_key(base, 0.0).unwrap();
    assert_eq!(key.position, [1.0, 2.0, 3.0]);
    assert!(Vec3::from(key.scale).abs_diff_eq(Vec3::new(2.0, 3.0, 4.0), 1e-5));
    let cached = Cached { target: AnimationTarget::Node(1), base, enabled: true, motion: None,
        keys: vec![key, ObjectKeyframe { time: 1.0, ..key }], duration: 1.0, looping: false };
    assert!(cached.sample(0.0, true, false).abs_diff_eq(base, 1e-5));
    let mut sheared = base;
    sheared.y_axis += base.x_axis * 0.25;
    assert!(world_key(sheared, 0.0).is_none());
}
