//! Application controller: screens, directory selection, indexing, map list,
//! level loading and switching, map panel, inspector and layers.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use futures::StreamExt;
use glam::{Mat4, Vec3};
use js_sys::{Object, Reflect};
use sky_assets::{AssetIndex, LevelEntry};
use sky_formats::level::ParamValue;
use sky_render::payload::{MapMarker, ObjectRow};
use sky_render::official::{self, Environment, GlProgram, OfficialTerrain, TerrainUniforms};
use sky_render::preview::{Layer, LevelGpu, PreviewRenderer, LAYERS};
use sky_render::target::SceneTarget;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{FileSystemDirectoryHandle, HtmlElement, KeyboardEvent, MouseEvent, WebGl2RenderingContext as GL};

use crate::dom::*;
use crate::pool::Pool;
use crate::protocol::*;
use crate::viewport::CameraCtl;
use crate::{persist, travel, viewport};

pub const ROW_H: f64 = 26.0;

#[derive(Default)]
pub struct LoadState {
    pub meshes_total: usize,
    pub meshes_done: usize,
    pub tex_total: usize,
    pub tex_done: usize,
    pub failures: Vec<String>,
    pub started: f64,
    pub finished: Option<f64>,
}

pub struct App {
    pub pool: Rc<Pool>,
    pub source: Option<JsValue>,
    pub index: Option<AssetIndex>,
    pub gl: GL,
    pub renderer: PreviewRenderer,
    pub placement: crate::placement::Placement,
    pub edit_catalog: crate::edit_assets::AssetCatalog,
    edit_material_scan_started: bool,
    pub edit_assets: crate::edit_assets::EditAssets,
    pub imported_assets: crate::import_assets::ImportedAssets,
    pub edit_primitives: Option<sky_render::edit_primitives::EditPrimitives>,
    pub edit_travel: crate::edit_travel::TravelState,
    pub placed_blocks: Option<sky_render::placed_blocks::PlacedBlocks>,
    pub level: Option<LevelGpu>,
    pub level_entry: Option<LevelEntry>,
    pub rows: Vec<ObjectRow>,
    /// object index → mesh instance index
    pub instance_of_object: HashMap<u32, u32>,
    pub generation: u32,
    pub menu_scene: bool,
    pub cam: CameraCtl,
    pub selected_object: Option<u32>,
    pub load: LoadState,
    pub layer_counts: [usize; 7],
    pub ui_open_groups: bool,
    pub ui_open_events: bool,
    // Official shader path.
    pub target: SceneTarget,
    pub sem: serde_json::Value,
    pub programs: HashMap<String, GlProgram>,
    program_cache_legacy: Option<bool>,
    pub program_errors: Vec<String>,
    /// Wardrobe / Sky Kid state (outfit, action packs, playback).
    pub avatar: crate::avatar::AvatarState,
    pub official_terrain: Option<OfficialTerrain>,
    pub official_sky: Option<sky_render::sky::OfficialSky>,
    pub official_clouds: Option<sky_render::clouds::OfficialClouds>,
    pub official_tonemap: Option<sky_render::tonemap::OfficialTonemap>,
    /// Mesh instances drawn with their official shaders.
    pub official_models: sky_render::models::OfficialModels,
    /// Lowercase level name → Chinese title (game string table, runtime only).
    pub level_titles: std::collections::HashMap<String, String>,
    /// Shoreline foam ribbons (official OceanFoamLine program).
    pub foam: Option<sky_render::foam::FoamLines>,
    pub portals: Option<sky_render::portal::Portals>,
    portal_targets: BTreeMap<String, String>,
    pub auto_travel: bool,
    pub flames: Option<sky_render::flame::FlameRenderer>,
    /// Butterflies (SpawnMotes, official MoteAnim).
    pub motes: Option<sky_render::motes::Motes>,
    /// Dark creatures with their body / eye instance indices, and last frame's spotlights.
    pub krill: Vec<(sky_render::dark_creature::DarkCreature, Option<usize>, Option<usize>)>,
    pub krill_lights: Vec<sky_render::light_tiles::EditorLight>,
    /// Seamless portals the player / camera was inside last frame (edge trigger).
    pub seamless_inside: std::collections::HashSet<u32>,
    /// Grass blades and flowers (official GrassBlade / Flower programs).
    /// Plant nodes the current FlowerBarn was built from; `None` forces a rebuild.
    pub vegetation_key: Option<Vec<[f32; 10]>>,
    pub vegetation: Option<sky_render::vegetation::Vegetation>,
    /// Draw grass and flowers (layers panel 草花 switch, persisted).
    pub show_vegetation: bool,
    /// Real motion blur for camera moves: sub-frames per displayed frame
    /// (0 = off; layers panel 动态模糊, persisted).
    pub motion_blur: u32,
    pub accum: Option<sky_render::motion_blur::Accum>,
    /// Home (遇境) time of day in hours; None = follow the local clock.
    pub time_hour: Option<f32>,
    /// Render resolution multiplier (0.5–2.0), persisted.
    pub render_scale: f32,
    pub bodycam_preset: i32,
    /// Walk mode collision (terrain + static opaque models) and character.
    pub collision: crate::walk::CollisionWorld,
    pub walker: Option<crate::walk::Walker>,
    /// Official bloom (BloomDownOld / BloomUpOld) on the HDR scene.
    pub bloom: Option<sky_render::bloom::Bloom>,
    pub env: Option<Environment>,
    pub frame_ubo: TerrainUniforms,
    pub terrain_textures: HashMap<String, web_sys::WebGlTexture>,
    pub black: web_sys::WebGlTexture,
    /// 1x1 white texel. The official tonemap's `u_lensLUT` is an identity
    /// lookup table — sampling white leaves the uv untouched — and the engine
    /// ships no LUT image, so this stands in for it.
    pub white: web_sys::WebGlTexture,
    pub cube: web_sys::WebGlTexture,
    pub payload: Option<Rc<sky_render::payload::LevelPayload>>,
    pub started_at: f64,
}

thread_local! {
    /// `?cam=` is a one-shot test hook: it must not re-pin the camera when the
    /// user switches maps inside the same session.
    static CAM_APPLIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

pub fn app() -> Rc<RefCell<App>> {
    APP.with(|a| a.borrow().clone()).expect("app not started")
}

fn screen(name: &str) {
    for s in ["screen-import", "screen-progress", "screen-title", "screen-maps", "screen-editor"] {
        show(s, s == name);
    }
}

pub fn start() -> Result<(), String> {
    if let Some(m) = dom::url_param("fogdbg").and_then(|v| v.parse::<u32>().ok()) {
        sky_render::official::FOG_DEBUG.store(m, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(b) = dom::url_param("bloom").and_then(|v| v.parse::<f32>().ok()) {
        sky_render::bloom::BLOOM_DEBUG.store(b.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    let workers = (dom::window().navigator().hardware_concurrency() as usize).saturating_sub(1).clamp(1, 6);
    let pool = Pool::new(workers)?;
    let canvas: web_sys::HtmlCanvasElement = by_id("canvas").unchecked_into();
    let gl = sky_render::gl::context(&canvas)?;
    let mut renderer = PreviewRenderer::new(&gl)?;
    renderer.show_events = dom::url_param("activities").as_deref() != Some("0");
    let target = SceneTarget::new(&gl)?;
    let placed_blocks = sky_render::placed_blocks::PlacedBlocks::new(&gl)
        .map_err(|e| log(&format!("placement preview: {e}"))).ok();
    let black = official::solid_texture(&gl, [0, 0, 0, 0]);
    let white = official::solid_texture(&gl, [255, 255, 255, 255]);
    let cube = official::solid_cube(&gl, [128, 128, 128, 255]);
    log(&format!("Sky Editor: {workers} workers, GPU {:?}, caps {:?}", renderer.caps.renderer, renderer.caps));
    let app = Rc::new(RefCell::new(App {
        pool,
        source: None,
        index: None,
        gl: gl.clone(),
        renderer,
        placement: Default::default(),
        edit_primitives: sky_render::edit_primitives::EditPrimitives::new(&gl).ok(),
        edit_catalog: Default::default(),
        edit_material_scan_started: false,
        edit_assets: Default::default(),
        imported_assets: Default::default(),
        edit_travel: Default::default(),
        placed_blocks,
        level: None,
        level_entry: None,
        rows: vec![],
        instance_of_object: HashMap::new(),
        generation: 0,
        menu_scene: false,
        cam: CameraCtl::default(),
        selected_object: None,
        load: LoadState::default(),
        layer_counts: [0; 7],
        ui_open_groups: false,
        ui_open_events: false,
        target,
        sem: official::semantics(),
        programs: HashMap::new(),
        program_cache_legacy: None,
        program_errors: vec![],
        avatar: Default::default(),
        official_terrain: None,
        official_sky: None,
        official_clouds: None,
        official_tonemap: None,
        official_models: Default::default(),
        level_titles: Default::default(),
        foam: None,
        portals: None,
        portal_targets: BTreeMap::new(),
        auto_travel: true,
        flames: None,
        motes: None,
        krill: Vec::new(),
        krill_lights: Vec::new(),
        seamless_inside: std::collections::HashSet::new(),
        vegetation_key: None,
        vegetation: None,
        bloom: None,
        show_vegetation: local_get("sky.grass").as_deref() != Some("0"),
        motion_blur: local_get("sky.mblur").and_then(|v| v.parse().ok()).filter(|n| [0, 4, 8, 16].contains(n)).unwrap_or(0),
        accum: None,
        time_hour: None,
        collision: Default::default(),
        walker: None,
        bodycam_preset: local_get("sky.bodycamPreset").and_then(|v| v.parse().ok())
            .filter(|v| (0..=3).contains(v)).unwrap_or(0),
        render_scale: local_get("sky.renderScale").and_then(|v| v.parse().ok()).filter(|v: &f32| (0.25..=2.0).contains(v)).unwrap_or(1.0),
        env: None,
        frame_ubo: TerrainUniforms::default(),
        terrain_textures: HashMap::new(),
        black,
        white,
        cube,
        payload: None,
        started_at: now_ms(),
    }));
    APP.with(|a| *a.borrow_mut() = Some(app));

    wire_import();
    wire_editor();
    viewport::wire(&canvas);
    crate::placement::wire();
    crate::model_import::wire();
    viewport::start_loop();

    // Dev-only source: the local dev server serves a game directory at /__assets/.
    let search = dom::window().location().search().unwrap_or_default();
    if dom::url_param("dev").as_deref() == Some("1") && dom::url_param("setup").as_deref() != Some("1") {
        let src = Object::new();
        let _ = Reflect::set(&src, &"kind".into(), &"http".into());
        let import_id = web_sys::UrlSearchParams::new_with_str(&search).ok().and_then(|p| p.get("legacy"));
        let base = import_id.filter(|id| !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .map_or_else(|| "/__assets/".to_string(), |id| format!("/__legacy/{id}/"));
        let _ = Reflect::set(&src, &"base".into(), &base.into());
        spawn_local(use_source(src.into()));
        return Ok(());
    }

    screen("screen-title");
    spawn_local(async {
        if let Some(h) = persist::load_handle().await {
            show("btn-resume", true);
            by_id("btn-pick").set_class_name("btn large");
            by_id("btn-pick").set_text_content(Some("选择其他目录"));
            let name = h.name();
            by_id("btn-resume").set_text_content(Some(&format!("继续使用上次的目录（{name}）")));
        }
    });
    Ok(())
}

// ---------------------------------------------------------------- import

fn show_import_error(title: &str, body: &str, detail: &str) {
    screen("screen-import");
    show("import-error", true);
    show("project-import-back", project_id().is_some());
    set_text("import-error-title", title);
    set_text("import-error-body", body);
    set_text("import-error-detail", detail);
}

fn wire_import() {
    on(&by_id("btn-pick"), "click", |_: MouseEvent| {
        let w = dom::window();
        if w.location().hostname().as_deref() == Ok("sky.localhost") {
            if let Ok(ipc) = Reflect::get(&w, &"ipc".into()) {
                if let Ok(post) = Reflect::get(&ipc, &"postMessage".into()) {
                    if let Some(post) = post.dyn_ref::<js_sys::Function>() {
                        let _ = post.call1(&ipc, &"import-assets".into());
                        return;
                    }
                }
            }
        }
        pick_directory();
    });
    on(&by_id("btn-resume"), "click", |_: MouseEvent| {
        spawn_local(async {
            let Some(h) = persist::load_handle().await else { return };
            let state = persist::query_permission(&h).await;
            let state = if state == "granted" { state } else { persist::request_permission(&h).await };
            if state != "granted" {
                show_import_error("没有获得读取权限", "浏览器需要你的确认才能读取这个目录。再点一次并选择“允许”，或选择其他目录。", "");
                return;
            }
            use_source(handle_source(&h)).await;
        });
    });
    on(&by_id("btn-title-journey"), "click", |_: MouseEvent| {
        if app().borrow().index.is_some() {
            show_map_list();
        } else {
            screen("screen-import");
            let _ = by_id("import-title").unchecked_into::<web_sys::HtmlElement>().focus();
        }
    });
    on(&by_id("btn-maps-title"), "click", |_: MouseEvent| {
        show_title();
        let _ = by_id("btn-title-journey").unchecked_into::<web_sys::HtmlElement>().focus();
    });
    on(&by_id("dir-input"), "change", |_: web_sys::Event| {
        let input = input("dir-input");
        let Some(files) = input.files() else { return };
        if files.length() == 0 {
            return;
        }
        let arr = js_sys::Array::new();
        for i in 0..files.length() {
            if let Some(f) = files.get(i) {
                arr.push(&f);
            }
        }
        let src = Object::new();
        let _ = Reflect::set(&src, &"kind".into(), &"files".into());
        let _ = Reflect::set(&src, &"files".into(), &arr);
        input.set_value("");
        spawn_local(use_source(src.into()));
    });
}

fn handle_source(h: &FileSystemDirectoryHandle) -> JsValue {
    let src = Object::new();
    let _ = Reflect::set(&src, &"kind".into(), &"handle".into());
    let _ = Reflect::set(&src, &"handle".into(), h);
    src.into()
}

fn pick_directory() {
    let w = dom::window();
    let picker = Reflect::get(&w, &"showDirectoryPicker".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    let Some(picker) = picker else {
        // Fallback for browsers without the File System Access API.
        input("dir-input").click();
        return;
    };
    let opts = Object::new();
    let _ = Reflect::set(&opts, &"id".into(), &"sky-assets".into());
    let _ = Reflect::set(&opts, &"mode".into(), &"read".into());
    let promise = match picker.call1(&w, &opts) {
        Ok(p) => js_sys::Promise::from(p),
        Err(_) => {
            input("dir-input").click();
            return;
        }
    };
    spawn_local(async move {
        match JsFuture::from(promise).await {
            Ok(h) => {
                let h: FileSystemDirectoryHandle = h.unchecked_into();
                let _ = persist::save_handle(&h).await;
                use_source(handle_source(&h)).await;
            }
            Err(e) => {
                // AbortError = user closed the picker; stay quietly on the import screen.
                let name = Reflect::get(&e, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
                if name != "AbortError" {
                    show_import_error("无法打开目录", "浏览器拒绝了访问。请重试，或换用 Chrome / Edge。", &format!("{e:?}"));
                }
            }
        }
    });
}

async fn use_source(src: JsValue) {
    if app().borrow().menu_scene {
        set_menu_canvas(false);
        reset_scene(false);
    }
    show("import-error", false);
    screen("screen-progress");
    set_text("progress-title", "正在读取目录");
    set_text("progress-count", "已索引 0 个文件");
    by_id("progress-track").set_class_name("progress-track indeterminate");
    let pool = app().borrow().pool.clone();
    if let Err(e) = pool.set_source(&src).await {
        show_import_error("无法读取目录", &e.message, e.path.as_deref().unwrap_or(""));
        return;
    }
    let t0 = now_ms();
    let progress: Box<dyn Fn(Stage, u32, u32)> = Box::new(|stage, done, _total| {
        match stage {
            Stage::Listing => set_text("progress-count", &format!("已索引 {} 个文件", fmt_int(done as u64))),
            Stage::Indexing => {
                set_text("progress-title", "正在整理索引");
                set_text("progress-count", &format!("已索引 {} 个文件", fmt_int(done as u64)));
            }
            Stage::Parsing => {}
        }
    });
    let resp = pool.request_on(0, RequestBody::BuildIndex, None, Some(progress)).await;
    match resp {
        ResponseBody::Index { index, root, titles, placeables } => {
            // Tell every worker where the assets root is.
            let _ = Reflect::set(&src, &"root".into(), &root.clone().into());
            if let Err(e) = pool.set_source(&src).await {
                show_import_error("无法读取目录", &e.message, "");
                return;
            }
            let (vs, fs, cs) = index.shader_stage_count();
            log(&format!(
                "index: {} files in {:.0} ms, root {root:?}, fingerprint {}, {} levels, shaders {vs}/{fs}/{cs}",
                index.file_count,
                now_ms() - t0,
                index.fingerprint,
                index.levels.len()
            ));
            {
                let a = app();
                let mut a = a.borrow_mut();
                a.source = Some(src);
                a.program_cache_legacy = None;
                a.edit_catalog = crate::edit_assets::AssetCatalog::from_index(&index);
                a.edit_catalog.bind_placeables(placeables);
                a.edit_material_scan_started = false;
                a.edit_assets.reset();
                crate::edit_thumbnails::reset();
                a.index = Some(*index);
                a.level_titles = titles.into_iter().collect();
            }
            // `?level=<Name>` opens a map directly (deep link / testing).
            let wanted = web_sys::UrlSearchParams::new_with_str(&dom::window().location().search().unwrap_or_default()).ok().and_then(|p| p.get("level"));
            let player = dom::url_param("play").as_deref() == Some("1");
            if player && !app().borrow().index.as_ref().is_some_and(|idx| {
                crate::placement::Placement::player_snapshot(&idx.fingerprint, "initial/data/levels/candlespace").is_some()
            }) {
                show_import_error("无法加载遇境存档", "场景快照与这份 Steam 资源库不匹配，或快照格式无效。", "请使用打包时匹配的 Steam assets。");
                return;
            }
            let entry = wanted.and_then(|w| app().borrow().index.as_ref().and_then(|i| i.levels.iter().find(|l| l.dir.eq_ignore_ascii_case(&w))
                .or_else(|| i.levels.iter().rev().find(|l| l.name.eq_ignore_ascii_case(&w))).cloned()));
            let entry = entry.or_else(|| {
                project_id()?;
                let a = app();
                let a = a.borrow();
                let levels = &a.index.as_ref()?.levels;
                levels.iter().rev().find(|l| l.name.eq_ignore_ascii_case("CandleSpace"))
                    .or_else(|| levels.first()).cloned()
            });
            match entry {
                Some(e) => open_level(e),
                None => show_title(),
            }
        }
        ResponseBody::Failed(e) => {
            let title = match e.kind {
                sky_core::error::ErrorKind::NotFound => "这个目录不对",
                _ => "读取目录时出错",
            };
            show_import_error(title, &e.message, e.path.as_deref().unwrap_or(""));
        }
        other => show_import_error("读取目录时出错", "工作线程返回了意外的结果。", &format!("{other:?}")),
    }
}

// ---------------------------------------------------------------- map list

fn region_label(r: &str) -> String {
    match r.to_ascii_lowercase().as_str() {
        "initial" => "通用".into(),
        "dawn" => "晨岛 · Dawn".into(),
        "prairie" => "云野 · Prairie".into(),
        "rain" => "雨林 · Rain".into(),
        "sunset" => "霞谷 · Sunset".into(),
        "dusk" => "暮土 · Dusk".into(),
        "night" => "禁阁 · Night".into(),
        "storm" => "暴风眼 · Storm".into(),
        other => other.to_string(),
    }
}

/// Chinese title of a level (`Dusk_PearlIsland` → 珍珠村), when known.
pub fn level_title(name: &str) -> Option<String> {
    app().borrow().level_titles.get(&name.to_ascii_lowercase()).cloned()
}

/// Map names shown in Chinese first (toggle in the map panel, default on).
pub fn zh_first() -> bool {
    local_get("sky.zhFirst").as_deref() != Some("0")
}

/// Display name: "中文" (Chinese-first mode) or "Name（中文）".
fn level_label(name: &str) -> String {
    match level_title(name) {
        Some(t) if zh_first() => t,
        Some(t) => format!("{name}（{t}）"),
        None => name.to_string(),
    }
}

/// (main, secondary) text for list rows.
fn level_parts(name: &str) -> (String, Option<String>) {
    match level_title(name) {
        Some(t) if zh_first() => (t, Some(name.to_string())),
        Some(t) => (name.to_string(), Some(format!("（{t}）"))),
        None => (name.to_string(), None),
    }
}

/// Collapsed region groups in the side map list (persisted).
fn folded_regions() -> Vec<String> {
    local_get("sky.foldedRegions").map(|s| s.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

fn grouped_levels(filter: &str) -> Vec<(String, Vec<LevelEntry>)> {
    let a = app();
    let a = a.borrow();
    let Some(idx) = &a.index else { return vec![] };
    let f = filter.trim().to_ascii_lowercase();
    let mut groups: Vec<(String, Vec<LevelEntry>)> = Vec::new();
    for l in &idx.levels {
        let title = a.level_titles.get(&l.name.to_ascii_lowercase()).map(|t| t.to_ascii_lowercase()).unwrap_or_default();
        if !f.is_empty() && !l.name.to_ascii_lowercase().contains(&f) && !region_label(&l.region).to_ascii_lowercase().contains(&f) && !title.contains(&f) {
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == l.region) {
            Some(g) => g.1.push(l.clone()),
            None => groups.push((l.region.clone(), vec![l.clone()])),
        }
    }
    let order = ["initial", "dawn", "prairie", "rain", "sunset", "dusk", "night", "storm"];
    groups.sort_by_key(|g| order.iter().position(|o| o.eq_ignore_ascii_case(&g.0)).unwrap_or(99));
    groups
}

fn show_title() {
    screen("screen-title");
    set_text("title-scene-status", "");
}

fn show_map_list() {
    screen("screen-maps");
    {
        let a = app();
        let a = a.borrow();
        if let Some(idx) = &a.index {
            set_text("maps-summary", &format!("{} 张地图 · {} 个文件 · {}", idx.levels.len(), fmt_int(idx.file_count as u64), fmt_bytes(idx.total_bytes)));
        }
    }
    render_map_list("");
    let search = input("maps-search");
    search.set_value("");
    let _ = by_id("maps-title").unchecked_into::<web_sys::HtmlElement>().focus();
}

fn render_map_list(filter: &str) {
    let body = by_id("maps-body");
    clear(&body);
    let current = app().borrow().level_entry.as_ref().map(|l| l.dir.clone());
    for (region, levels) in grouped_levels(filter) {
        let sec = el("section", "region");
        sec.append_child(&el_text("div", "region-name", &region_label(&region))).unwrap();
        let grid = el("div", "map-grid");
        for l in levels {
            let b = el("button", if current.as_deref() == Some(l.dir.as_str()) { "map-item current" } else { "map-item" });
            let (main, sub) = level_parts(&l.name);
            b.append_child(&el_text("span", "", &main)).unwrap();
            if let Some(sub) = sub {
                b.append_child(&el_text("span", "zh", &sub)).unwrap();
            }
            b.append_child(&el_text("span", "meta", &fmt_bytes(l.bytes))).unwrap();
            let entry = l.clone();
            on(&b, "click", move |_: MouseEvent| open_level(entry.clone()));
            grid.append_child(&b).unwrap();
        }
        sec.append_child(&grid).unwrap();
        body.append_child(&sec).unwrap();
    }
    if body.child_element_count() == 0 {
        body.append_child(&el_text("div", "caption", "没有匹配的地图。")).unwrap();
    }
}

// ---------------------------------------------------------------- level loading

pub fn apply_edit_travel(travel: crate::edit_travel::Travel) {
    match travel {
        crate::edit_travel::Travel::CrossMap { level, checkpoint } => {
            open_level_inner(level, Some(PortalArrival {
                from: String::new(), link_name: String::new(), walking: true, authored: Some(checkpoint),
            }));
        }
        crate::edit_travel::Travel::SameMap((position, rotation)) => {
            let state = app();
            let mut a = state.borrow_mut();
            let feet = Vec3::from_array(position);
            let walker = crate::walk::Walker::spawn(&a.collision, feet + Vec3::Y * 1.5, Some(feet));
            let eye = walker.eye();
            let direction = glam::Quat::from_array(rotation) * Vec3::Z;
            a.cam.start_at(eye, glam::Quat::from_array(rotation));
            a.cam.cam.look_at(eye + Vec3::new(direction.x, 0.0, direction.z).try_normalize().unwrap_or(Vec3::NEG_Z));
            a.cam.reset_bodycam();
            a.walker = Some(walker);
        }
    }
}

pub(crate) fn preview_edit_travel(travel: crate::edit_travel::Travel) {
    match travel {
        crate::edit_travel::Travel::CrossMap { level, checkpoint } => open_level_inner(level, Some(PortalArrival {
            from: String::new(), link_name: String::new(), walking: false, authored: Some(checkpoint),
        })),
        crate::edit_travel::Travel::SameMap((position, rotation)) => {
            let state = app();
            let mut a = state.borrow_mut();
            a.walker = None;
            a.cam.start_at(Vec3::from_array(position) + Vec3::Y * 1.5, glam::Quat::from_array(rotation));
            a.cam.reset_bodycam();
        }
    }
}

pub fn open_level(entry: LevelEntry) {
    open_level_inner(entry, None);
}

struct PortalArrival {
    from: String,
    link_name: String,
    walking: bool,
    authored: Option<Option<u32>>,
}

fn open_level_inner(entry: LevelEntry, portal: Option<PortalArrival>) {
    screen("screen-editor");
    set_text("map-switch-name", &level_label(&entry.name));
    set_text("map-switch-region", &region_label(&entry.region));
    show("project-back", project_id().is_some());
    if project_id().is_none() { local_set("sky.lastLevel", &entry.dir); }
    set_menu_canvas(false);
    let generation = reset_scene(false);
    {
        let a = app();
        let mut a = a.borrow_mut();
        a.portal_targets = a.index.as_ref().and_then(|idx| local_get(&portal_storage_key(idx, &entry)))
            .and_then(|stored| serde_json::from_str(&stored).ok()).unwrap_or_default();
        a.level_entry = Some(entry.clone());
        let editing = a.placement.editing();
        a.edit_travel = Default::default();
        a.placement = if dom::url_param("play").as_deref() == Some("1") {
            a.index.as_ref().and_then(|idx| crate::placement::Placement::player_snapshot(&idx.fingerprint, &entry.dir)).unwrap_or_default()
        } else {
            a.index.as_ref().map(|idx| crate::placement::Placement::load(&idx.fingerprint, &entry.dir, project_id().as_deref())).unwrap_or_default()
        };
        {
            let App { edit_catalog, imported_assets, placement, .. } = &mut *a;
            imported_assets.reset();
            if let Some(edits) = placement.scene_edits() { edit_catalog.sync_imported(edits); }
        }
        crate::placement::reload_workspace(&mut a, editing);
    }
    show("viewport-msg", true);
    set_text("viewport-msg-text", &format!("正在加载 {}", entry.name));
    set_status(&format!("正在解析 {} …", entry.name), false);
    render_inspector();
    render_side_maps();
    clear(&by_id("markers"));
    show("portal-tools", false);
    spawn_local(load_level(entry, generation, portal, false));
}

fn set_menu_canvas(active: bool) {
    let Some(host) = document().get_element_by_id("menu-background") else { return };
    let canvas = by_id("canvas");
    if active {
        host.append_child(&canvas).expect("mount menu canvas");
        let _ = canvas.set_attribute("tabindex", "-1");
    } else if canvas.parent_element().as_ref() == Some(&host) {
        let viewport = by_id("viewport");
        let anchor = by_id("flight-speed-hud");
        viewport.insert_before(&canvas, Some(&anchor)).expect("restore editor canvas");
        let _ = canvas.set_attribute("tabindex", "0");
    }
    show("menu-background", active);
}

fn reset_scene(menu: bool) -> u32 {
    let _ = by_id("edit-toggle").set_attribute("disabled", "");
    let a = app();
    let mut a = a.borrow_mut();
    a.generation += 1;
    a.menu_scene = menu;
    if let Some(old) = a.level.take() {
        let gl = a.gl.clone();
        a.renderer.free_level(&gl, old);
    }
    if let Some(t) = a.official_terrain.take() {
        let gl = a.gl.clone();
        t.free(&gl);
    }
    if let Some(s) = a.official_sky.take() {
        let gl = a.gl.clone();
        s.free(&gl);
    }
    if let Some(c) = a.official_clouds.take() {
        let gl = a.gl.clone();
        c.free(&gl);
    }
    {
        let m = std::mem::take(&mut a.official_models);
        m.free(&a.gl);
    }
    if let Some(b) = a.bloom.take() {
        let gl = a.gl.clone();
        b.free(&gl);
    }
    a.vegetation_key = None;
    if let Some(v) = a.vegetation.take() {
        let gl = a.gl.clone();
        v.free(&gl);
    }
    if let Some(flames) = a.flames.take() {
        flames.free(&a.gl);
    }
    if let Some(motes) = a.motes.take() {
        motes.free(&a.gl);
    }
    a.krill.clear();
    a.krill_lights.clear();
    if let Some(portals) = a.portals.take() {
        portals.free(&a.gl);
    }
    if let Some(f) = a.foam.take() {
        let gl = a.gl.clone();
        f.free(&gl);
    }
    if let Some(t) = a.official_tonemap.take() {
        let gl = a.gl.clone();
        t.free(&gl);
    }
    let old_tex: Vec<_> = a.terrain_textures.drain().map(|(_, t)| t).collect();
    for t in old_tex {
        a.gl.delete_texture(Some(&t));
    }
    a.payload = None;
    a.env = None;
    if !menu {
        a.rows.clear();
        a.instance_of_object.clear();
        a.selected_object = None;
        // Default-off cutscene creatures start hidden (the game shows them only in events).
        a.renderer.hidden_events.insert(sky_formats::level::CUTSCENE_CHARS.to_string());
    }
    a.load = LoadState { started: now_ms(), ..Default::default() };
    a.generation
}

fn set_status(msg: &str, error: bool) {
    set_status_kind(msg, if error { "msg error" } else { "msg" });
}

fn set_status_kind(msg: &str, class: &str) {
    let s = by_id("status-msg");
    s.set_text_content(Some(msg));
    s.set_class_name(class);
}

pub(crate) fn still_current(generation: u32) -> bool {
    app().borrow().generation == generation
}

pub fn scan_edit_materials(a: &mut App) {
    if a.edit_material_scan_started { return; }
    let (Some(index), Some(source)) = (a.index.clone(), a.source.clone()) else { return };
    a.edit_material_scan_started = true;
    let pool = a.pool.clone();
    spawn_local(async move {
        let response = pool.request(RequestBody::ScanEditMaterials(Box::new(index))).await;
        let state = app();
        let mut a = state.borrow_mut();
        if a.source.as_ref() != Some(&source) { return; }
        match response {
            ResponseBody::EditMaterials(bindings) => {
                log(&format!("asset materials: scanned {} mesh bindings", bindings.len()));
                if a.edit_catalog.bind_scanned_materials(bindings) {
                    a.edit_assets.reset();
                    crate::edit_thumbnails::reset();
                    if a.placement.editing() { crate::placement::refresh_catalog(&a); }
                }
            }
            _ => a.edit_material_scan_started = false,
        }
    });
}

async fn load_level(entry: LevelEntry, generation: u32, portal: Option<PortalArrival>, menu: bool) {
    let pool = app().borrow().pool.clone();
    let resp = pool.request(RequestBody::LoadLevel(entry.clone())).await;
    if !still_current(generation) {
        return;
    }
    let mut payload = match resp {
        ResponseBody::Level(p) => p,
        ResponseBody::Failed(e) => {
            if menu {
                set_text("title-scene-status", "云海暂不可用；仍可进入地图列表。");
                log(&format!("TitleWater background: {e}"));
            } else if dom::url_param("play").as_deref() == Some("1") {
                show_import_error("无法加载地图", &e.message, e.path.as_deref().unwrap_or(""));
            } else {
                show("viewport-msg", false);
                set_status(&format!("无法加载 {}：{}", entry.name, e), true);
            }
            return;
        }
        _ => return,
    };
    // Wardrobe / Sky Kid (`?avatar=1`): official Avatar-shaded parts join the level's instances,
    // so their shaders, textures and meshes load through the normal level path.
    let avatar = if !menu && dom::url_param("avatar").as_deref() == Some("1") {
        let data_dir = app().borrow().index.as_ref()
            .and_then(|i| i.mesh_path("Body_ClassicPants").cloned())
            .and_then(|path| path.find("Meshes/Bin/").map(|at| path[..at].to_string()));
        match data_dir {
            Some(data_dir) => {
                let (pos, rot) = payload.spawn.unwrap_or(([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]));
                // Kid meshes are authored ~14 units tall; the in-game kid is about 1.2 m.
                let transform = Mat4::from_scale_rotation_translation(Vec3::splat(crate::avatar::SCALE), glam::Quat::from_array(rot), Vec3::from(pos)).to_cols_array();
                match pool.request(RequestBody::LoadAvatar { data_dir, items: Vec::new(), transform }).await {
                    ResponseBody::Avatar(data) => {
                        payload.instances.extend(data.parts.iter().cloned());
                        log(&format!("光崽部件：{:?}", data.parts.iter().map(|p| (p.resource.as_str(), p.shader.as_str())).collect::<Vec<_>>()));
                        Some(data)
                    }
                    ResponseBody::Failed(e) => { log(&format!("光崽加载失败：{e}")); None }
                    _ => None,
                }
            }
            None => { log("光崽：找不到游戏 Data 目录"); None }
        }
    } else { None };
    if !still_current(generation) { return; }
    let (mesh_jobs, tex_jobs) = {
        let a = app();
        let mut a = a.borrow_mut();
        let gl = a.gl.clone();
        let groups = a.index.as_ref().map(|i| i.shader_groups_for_level(entry.is_legacy())).unwrap_or_default();
        let mut level = a.renderer.build_level(&gl, &payload, &groups);
        a.avatar.spawn = payload.spawn;
        a.avatar.items.clear();
        a.avatar.play = None;
        if let Some(data) = &avatar {
            level.avatar = Some(sky_render::preview::AvatarPose::new(std::rc::Rc::new(data.pack.clone()), data.stance_frame as f32));
        }
        let (fmin, fmax) = framing_bounds(&payload);
        a.cam.frame_level(fmin, fmax, payload.terrain.vertex_count > 0);
        if menu {
            a.cam.cam.position = Vec3::new(3.1, 3.6, 8.2);
            a.cam.cam.yaw = 173_f32.to_radians();
            a.cam.cam.pitch = (-4_f32).to_radians();
            a.cam.cam.roll = 0.0;
            a.cam.set_scene_extent(level.bounds_min, level.bounds_max);
        } else {
            // The overview shows the whole level; the first checkpoint is kept in the
            // payload for the `?spawn=1` deep link (it often sits inside clouds).
            let portal_pose = portal.as_ref().and_then(|p| match p.authored {
                Some(checkpoint) => crate::edit_travel::arrival(&a.placement, checkpoint),
                None => travel::arrival(&payload.markers, &p.from, &p.link_name),
            }).or(payload.spawn);
            let player = dom::url_param("play").as_deref() == Some("1");
            if player || portal.is_some() || dom::url_param("spawn").is_some() {
                if let Some((p, q)) = portal_pose {
                    a.cam.start_at(glam::Vec3::from_array(p), glam::Quat::from_array(q));
                }
            }
            dom::log(&format!(
                "level framing: spawn {:?}, cam {:?} near {:.3} far {:.0}",
                payload.spawn, a.cam.cam.position, a.cam.cam.near, a.cam.cam.far
            ));
            // `?cam=x,y,z` pins the camera (testing: park it at sea level). One-shot:
            // a later in-session map switch must frame the new level normally.
            if let Some(c) = dom::url_param("cam").filter(|_| portal.is_none() && !CAM_APPLIED.with(|f| f.replace(true))) {
                let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() >= 3 {
                    a.cam.cam.position = glam::Vec3::new(v[0], v[1], v[2]);
                    a.cam.cam.pitch = v.get(4).copied().unwrap_or(-0.1);
                    if let Some(&yaw) = v.get(3) {
                        a.cam.cam.yaw = yaw;
                    }
                    a.cam.cam.roll = v.get(5).copied().unwrap_or(0.0);
                }
            }
            a.cam.set_scene_extent(level.bounds_min, level.bounds_max);
            // Walk-mode collision: baked terrain (cloud-sea chunks excluded).
            a.collision.clear();
            a.walker = None;
            a.cam.reset_bodycam();
            let _ = by_id("btn-walk").set_attribute("aria-pressed", "false");
            {
                let source = &payload.terrain;
                let edited = a.placement.source_terrain(source);
                let t = edited.as_deref().unwrap_or(source);
                let mut idx: Vec<u32> = Vec::new();
                for c in t.chunks.iter().filter(|c| !c.extra) {
                    let s = c.index_start as usize;
                    let e = (s + c.index_count as usize).min(t.indices.len());
                    idx.extend_from_slice(&t.indices[s..e]);
                }
                if edited.is_some() { level.set_source_terrain(&gl, t); }
                a.collision.set_terrain(&t.vertices, &idx);
            }
            {
                let App { collision, placement, .. } = &mut *a;
                placement.rebuild_collision(collision, Some(&payload.terrain));
            }
            if player || portal.is_some_and(|p| p.walking) {
                let spawn = portal_pose.map(|s| Vec3::from(s.0));
                if let Some((p, q)) = portal_pose {
                    let eye = Vec3::from(p) + Vec3::Y * 1.5;
                    a.cam.cam.position = eye;
                    let fwd = glam::Quat::from_array(q) * Vec3::Z;
                    a.cam.cam.look_at(eye + Vec3::new(fwd.x, 0.0, fwd.z).try_normalize().unwrap_or(Vec3::NEG_Z));
                }
                let eye = spawn.map_or(a.cam.cam.position, |p| p + Vec3::Y * 1.5);
                let walker = crate::walk::Walker::spawn(&a.collision, eye, spawn);
                a.cam.cam.position = walker.eye();
                a.walker = Some(walker);
                let _ = by_id("btn-walk").set_attribute("aria-pressed", "true");
            }
            a.instance_of_object = payload.instances.iter().enumerate().map(|(i, inst)| (inst.object, i as u32)).collect();
            a.rows = payload.objects.clone();
            let mut counts = [0usize; 7];
            counts[Layer::Terrain as usize] = payload.terrain.chunks.iter().filter(|c| !c.extra).count();
            counts[Layer::Clouds as usize] = payload.terrain.chunks.iter().filter(|c| c.extra).count();
            for b in &level.batches {
                counts[b.layer as usize] += b.instances.len();
            }
            a.layer_counts = counts;
        }
        let idx = a.index.as_ref().unwrap();
        let mut failures = payload.warnings.clone();
        let mut mesh_jobs = Vec::new();
        for key in level.pending_meshes() {
            match idx.mesh_path_in_context(&key, &entry.dir) {
                Some(path) => mesh_jobs.push((key, path.clone())),
                None => failures.push(format!("缺少模型 {key}.mesh")),
            }
        }
        let mut tex_jobs = Vec::new();
        for name in level.wanted_textures() {
            if let Some(path) = idx.texture_path_in_context(&name, &entry.dir) {
                tex_jobs.push((name, path.clone()));
            }
        }
        a.env = Some(Environment::from_payload(&payload));
        // Time of day (only levels with authored time profiles, i.e. Home).
        let has_time = payload.time_profiles.len() == 3;
        if !menu {
            let _ = by_id("time-row").class_list().toggle_with_force("hidden", !has_time);
        }
        if has_time {
            let hour = a.time_hour.unwrap_or_else(local_hour);
            if let Some(env) = a.env.as_mut() {
                env.set_time(&payload.time_profiles, Some(hour));
            }
            if !menu { show_time(hour, a.time_hour.is_none()); }
        }
        if !menu { build_markers(&payload.markers, &a); }
        if let Some(env) = &a.env {
            let amb = env.ambience(a.cam.cam.position);
            log(&format!(
                "env: sunColor×int {:?} sunDir {:?} exposure {} tints {:?} grassTint {:?}",
                env.sun_color(),
                env.sun_dir(),
                env.exposure(),
                env.atmosphere_inputs().tints,
                env.tint("grassTint")
            ));
            log(&format!(
                "ambience: sky {:?} occl {:.3} skybox {:?} sample {:.3} (old guess {:?})",
                amb.average_sky, amb.sky_occlusion, amb.average_skybox, amb.sample, env.average_sky()
            ));
        }
        let materials_changed = !menu && {
            let App { index, edit_catalog, .. } = &mut *a;
            index.as_ref().is_some_and(|index| edit_catalog.bind_level(index, &payload, entry.is_legacy()))
        };
        if materials_changed {
            a.edit_assets.reset();
            crate::edit_thumbnails::reset();
            if a.placement.editing() { crate::placement::refresh_catalog(&a); }
        }
        a.payload = Some(Rc::new((*payload).clone()));
        a.load.meshes_total = mesh_jobs.len();
        a.load.tex_total = tex_jobs.len();
        a.load.failures = failures;
        if !menu {
            let edits: Vec<_> = a.placement.original_edits().iter().filter_map(|edit| {
                let sky_core::scene_edits::OriginalTarget::Instance(index) = edit.target else { return None };
                let source = payload.instances.get(index as usize)?;
                let transform = sky_render::source_edits::source_instance_transform(&source.transform, edit);
                Some((index, transform.to_cols_array(), edit.deleted))
            }).collect();
            level.set_source_instance_edits(&gl, &edits);
        }
        a.level = Some(level);
        log(&format!(
            "level {}: {} objects, {} instances ({} with BIN motion), {} terrain verts, parsed in {:.0} ms",
            payload.name,
            payload.objects.len(),
            payload.instances.len(),
            payload.instances.iter().filter(|i| !i.motion.is_empty()).count(),
            payload.terrain.vertex_count,
            payload.parse_ms
        ));
        (mesh_jobs, tex_jobs)
    };
    if menu {
        set_menu_canvas(true);
        set_text("title-scene-status", "正在抵达云海…");
    } else {
        if project_id().is_some() {
            if let Ok(f) = Reflect::get(&window(), &"skyProjectLevel".into()) {
                if let Some(f) = f.dyn_ref::<js_sys::Function>() {
                    let _ = f.call1(&JsValue::NULL, &entry.dir.as_str().into());
                }
            }
        }
        show("viewport-msg", false);
        render_portal_settings();
        render_layers();
        update_load_status();
    }
    spawn_local(load_official_terrain(generation, entry, menu));

    // Stream meshes then textures; each arrival is uploaded immediately.
    let conc = (pool.len() * 6).max(8);
    let meshes = futures::stream::iter(mesh_jobs.into_iter().map(|(key, path)| {
        let pool = pool.clone();
        async move {
            let r = pool.request_retry(|| RequestBody::LoadMesh { key: key.clone(), path: path.clone() }, 3).await;
            (key, r)
        }
    }))
    .buffer_unordered(conc);
    let textures = futures::stream::iter(tex_jobs.into_iter().map(|(name, path)| {
        let pool = pool.clone();
        async move {
            let r = pool.request_retry(|| RequestBody::LoadTexture { name: name.clone(), path: path.clone() }, 3).await;
            (name, r)
        }
    }))
    .buffer_unordered(conc);
    let mut all = futures::stream::select(meshes, textures);
    while let Some((key, resp)) = all.next().await {
        if !still_current(generation) {
            return;
        }
        {
            let a = app();
            let mut a = a.borrow_mut();
            let gl = a.gl.clone();
            let App { renderer, level, load, collision, .. } = &mut *a;
            let Some(level) = level.as_mut() else { return };
            match resp {
                ResponseBody::Mesh(m) => {
                    renderer.add_mesh(&gl, level, &m);
                    load.meshes_done += 1;
                    for batch in level.batches.iter().filter(|b| !menu && b.mesh == m.key && b.layer == Layer::Opaque
                        && !b.instances.iter().any(|&i| level.instances[i as usize].object >= sky_render::preview::AVATAR_OBJECT_FLOOR)) {
                        for &index in &batch.instances {
                            collision.add_source_mesh(index, level.source_collision_triangles(index, true));
                            if level.source_instance_overridden(index) {
                                collision.add_source_override(index, level.source_collision_triangles(index, false));
                            }
                        }
                    }
                }
                ResponseBody::Texture(t) => {
                    if let Err(e) = renderer.add_texture(&gl, level, &t) {
                        load.failures.push(e);
                    }
                    load.tex_done += 1;
                }
                ResponseBody::Failed(e) => {
                    if level.batches.iter().any(|b| b.mesh == key) {
                        level.mesh_failures.insert(key.clone(), e.message.clone());
                        load.meshes_done += 1;
                    } else {
                        load.tex_done += 1;
                    }
                    load.failures.push(format!("{key}: {}", e.message));
                }
                _ => {}
            }
        }
        if !menu { update_load_status(); }
    }
    if menu {
        if still_current(generation) {
            set_text("title-scene-status", "");
        }
        return;
    }
    {
        let a = app();
        let mut a = a.borrow_mut();
        a.load.finished = Some(now_ms());
        // Saved components need their library materials even outside editing mode.
        if !a.placement.assets().is_empty() {
            scan_edit_materials(&mut a);
        }
        let _ = by_id("edit-toggle").remove_attribute("disabled");
    }
    update_load_status();
    render_side_maps();
}

/// Translate + compile the official terrain and sky shaders, load the
/// engine-bound terrain textures, then switch the terrain and the sky to the
/// official path.
async fn load_official_terrain(generation: u32, entry: LevelEntry, menu: bool) {
    let legacy = entry.is_legacy();
    let (pool, jobs, tex_jobs) = {
        let a = app();
        let mut a = a.borrow_mut();
        if a.generation != generation { return; }
        if a.program_cache_legacy != Some(legacy) {
            let gl = a.gl.clone();
            for (_, program) in a.programs.drain() {
                gl.delete_program(Some(&program.program));
            }
            a.frame_ubo.clear(&gl);
            a.program_errors.clear();
            a.program_cache_legacy = Some(legacy);
        }
        let (Some(p), Some(idx)) = (&a.payload, &a.index) else { return };
        let variant = a.sem["shaderVariant"].as_str().unwrap_or("13f").to_string();
        let mut wanted = if p.terrain.materials.is_empty() {
            Vec::new()
        } else {
            OfficialTerrain::required_shaders(p, &a.sem)
        };
        wanted.extend(sky_render::sky::OfficialSky::required_shaders());
        wanted.extend(sky_render::tonemap::OfficialTonemap::required_shaders());
        wanted.extend(sky_render::clouds::required_shaders());
        if p.desaturation.is_some() {
            wanted.push(sky_render::clouds::FOG_SAT.to_owned());
        }
        if !p.foam_lines.is_empty() {
            wanted.push(sky_render::foam::SHADER.to_string());
        }
        if p.rain.is_some() {
            wanted.push(sky_render::rain::SHADER.to_owned());
        }
        if !p.portals.is_empty() {
            wanted.push(sky_render::portal::SHADER.to_owned());
        }
        if !p.flames.is_empty() {
            wanted.push(sky_render::flame::SHADER.to_owned());
        }
        if !p.motes.spawners.is_empty() {
            wanted.push(sky_render::motes::SHADER.to_owned());
        }
        wanted.extend([sky_render::vegetation::GRASS, sky_render::vegetation::FLOWER].map(str::to_owned));
        wanted.extend(sky_render::bloom::SHADERS.map(str::to_owned));
        // Model shaders: drawn officially when their inputs fit (models.rs).
        wanted.extend(p.instances.iter().filter(|i| i.render && !i.shader.is_empty()).map(|i| i.shader.clone()));
        wanted.sort_unstable();
        wanted.dedup();
        let mut jobs = Vec::new();
        for name in wanted {
            if a.programs.contains_key(&name) {
                continue;
            }
            let Some(v) = idx.shader_for_level(&name, &variant, legacy) else { continue };
            if let (Some(vs), Some(fs)) = (&v.vs, &v.fs) {
                jobs.push(RequestBody::TranslateProgram { name: name.clone(), vs: vs.clone(), fs: fs.clone(), reflection: v.reflection.clone() });
            }
        }
        let mut images = official::terrain_texture_images(&a.sem, p);
        images.push("UpNormal".to_owned());
        if !p.portals.is_empty() {
            images.extend(sky_render::portal::IMAGES.map(str::to_owned));
            images.extend(p.portals.iter().filter(|portal| !portal.image.is_empty()).map(|portal| portal.image.clone()));
        }
        // Snow / ice: engine images their shaders sample implicitly.
        if let Some(level) = a.level.as_ref() {
            for b in &level.batches {
                images.extend(sky_render::models::shader_images(&b.shader).iter().map(|n| (*n).to_owned()));
            }
        }
        images.sort();
        images.dedup();
        if !p.foam_lines.is_empty() {
            images.push(sky_render::foam::IMAGE.to_owned());
        }
        images.push(sky_render::vegetation::WIND_TEXTURE.to_owned());
        images.extend(p.instances.iter().filter(|i| i.render).flat_map(|i| &i.params).filter_map(|param| match &param.value {
            sky_formats::level::ParamValue::Texture(name) if !name.is_empty() => Some(name.clone()),
            _ => None,
        }));
        images.sort_unstable_by_key(|s| s.to_ascii_lowercase());
        images.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let tex_jobs: Vec<RequestBody> = images
            .into_iter()
            .filter_map(|image| idx.texture_path_in_context(&image, &entry.dir).map(|path| RequestBody::LoadTexture { name: format!("@{}", image.to_ascii_lowercase()), path: path.clone() }))
            .collect();
        (a.pool.clone(), jobs, tex_jobs)
    };
    let results = futures::future::join_all(jobs.into_iter().map(|j| pool.request(j))).await;
    let textures = futures::future::join_all(tex_jobs.into_iter().map(|j| pool.request(j))).await;
    if !still_current(generation) {
        return;
    }
    let a = app();
    let mut a = a.borrow_mut();
    let gl = a.gl.clone();
    for r in results {
        match r {
            ResponseBody::Program { name, program } => match GlProgram::build(&gl, &name, &program) {
                Ok(p) => {
                    a.programs.insert(name, p);
                }
                Err(e) => a.program_errors.push(e),
            },
            ResponseBody::Failed(e) => a.program_errors.push(e.to_string()),
            _ => {}
        }
    }
    for name in a.programs.keys().filter(|n| n.starts_with("Avatar")) { log(&format!("官方程序已就绪：{name}")); }
    for e in a.program_errors.iter().filter(|e| e.contains("Avatar")) { log(&format!("官方程序失败：{e}")); }
    let caps = a.renderer.caps.clone();
    for t in textures {
        if let ResponseBody::Texture(t) = t {
            if let Ok(tex) = sky_render::texture::upload(&gl, &caps, &t) {
                a.terrain_textures.insert(t.name.trim_start_matches('@').to_string(), tex);
            }
        }
    }
    let payload = a.payload.clone();
    let edited_terrain = payload.as_ref().filter(|_| !menu).and_then(|p| a.placement.source_terrain(&p.terrain));
    if let Some(p) = payload {
        a.foam = sky_render::foam::FoamLines::build(&gl, &p.foam_lines);
        if !p.portals.is_empty() {
            if let Some(program) = a.programs.get(sky_render::portal::SHADER) {
                match sky_render::portal::Portals::new(&gl, program, &p.portals) {
                    Ok(portals) => a.portals = Some(portals),
                    Err(error) => log(&format!("portals: {error}")),
                }
            }
        }
        if !p.flames.is_empty() && a.programs.contains_key(sky_render::flame::SHADER) {
            match sky_render::flame::FlameRenderer::new(&gl) {
                Ok(flames) => a.flames = Some(flames),
                Err(error) => log(&format!("flames: {error}")),
            }
        }
        a.bloom = sky_render::bloom::Bloom::build(&gl, &a.programs);
        a.krill = p.dark_creatures.iter().filter_map(|d| {
            let find = |res: &str| p.instances.iter().position(|i| i.object == d.object && i.resource == res);
            Some((sky_render::dark_creature::DarkCreature::new(d)?, find("CharDarkCreatureAnim"), find("SpUnitBall")))
        }).collect();
        if !a.krill.is_empty() { log(&format!("dark creatures: {}", a.krill.len())); }
        if a.programs.contains_key(sky_render::motes::SHADER) {
            a.motes = sky_render::motes::Motes::new(&gl, &p.motes);
            if let Some(m) = &a.motes { log(&format!("butterflies: {} spawners", p.motes.spawners.len())); let _ = m; }
        }
        // FlowerBarn is (re)built by vegetation::sync on the next frame.
        a.vegetation_key = None;
        if let Some(l) = p.foam_lines.first() {
            log(&format!("foam: {} lines, first rail {} pts from {:?}, width {}", p.foam_lines.len(), l.points.len(), l.points.first(), l.width));
        }
    }
    let built = {
        let App { payload, sem, programs, .. } = &*a;
        payload.as_ref().map(|p| OfficialTerrain::build(&gl, p, sem, programs))
    };
    match built {
        Some(Ok(mut t)) => {
            if let Some(effective) = edited_terrain {
                t.set_source_terrain(&gl, &effective);
            }
            log(&format!("official terrain: {} material draws, programs {:?}", t.material_count(), a.programs.keys().collect::<Vec<_>>()));
            a.official_terrain = Some(t);
            if !menu { crate::placement::rebuild_clay(&mut a); }
        }
        Some(Err(e)) => a.program_errors.push(e),
        None => {}
    }
    // The level's sky: its SkyboxCloud instances with the official program.
    let sky_plan = {
        let App { payload, index, .. } = &*a;
        match (payload.as_ref(), index.as_ref()) {
            (Some(p), Some(idx)) => {
                let inst = sky_render::sky::sky_instances(&p.instances);
                let meshes: Vec<(sky_formats::level::MeshInstance, String, String)> = inst
                    .into_iter()
                    .filter_map(|i| idx.mesh_path_in_context(&i.resource, &entry.dir).map(|path| (i.clone(), i.resource.to_ascii_lowercase(), path.clone())))
                    .collect();
                let texs: Vec<(String, String)> = sky_render::sky::sky_textures(&p.instances)
                    .into_iter()
                    .filter_map(|n| idx.texture_path_in_context(&n, &entry.dir).map(|path| (n, path.clone())))
                    .collect();
                let vol = idx.volumes.get("cloudfluffy").cloned();
                Some((meshes, texs, vol))
            }
            _ => None,
        }
    };
    drop(a);
    if let Some((meshes, texs, Some(vol))) = sky_plan.filter(|p| !p.0.is_empty()) {
        let mesh_res = futures::future::join_all(meshes.iter().map(|(_, key, path)| pool.request(RequestBody::LoadMesh { key: key.clone(), path: path.clone() }))).await;
        let tex_res = futures::future::join_all(texs.iter().map(|(n, path)| pool.request(RequestBody::LoadTexture { name: n.clone(), path: path.clone() }))).await;
        let noise = pool.request(RequestBody::BuildCloudNoise { path: vol }).await;
        if !still_current(generation) {
            return;
        }
        let a2 = app();
        let mut a = a2.borrow_mut();
        let gl = a.gl.clone();
        let caps = a.renderer.caps.clone();
        let mut items = Vec::new();
        for ((inst, _, _), r) in meshes.into_iter().zip(mesh_res) {
            match r {
                ResponseBody::Mesh(m) => items.push((inst, *m)),
                ResponseBody::Failed(e) => a.program_errors.push(format!("sky mesh: {e}")),
                _ => {}
            }
        }
        let mut textures = HashMap::new();
        for r in tex_res {
            if let ResponseBody::Texture(t) = r {
                if let Ok(tex) = sky_render::texture::upload(&gl, &caps, &t) {
                    textures.insert(t.name.to_ascii_lowercase(), tex);
                }
            }
        }
        let built = match (noise, a.programs.get(sky_render::sky::SKY_SHADER)) {
            (ResponseBody::Volume { size, voxels }, Some(prog)) => Some(sky_render::sky::OfficialSky::build(&gl, prog, &items, textures, size, &voxels)),
            (ResponseBody::Failed(e), _) => Some(Err(format!("CloudNoise3D: {e}"))),
            _ => None,
        };
        match built {
            Some(Ok(s)) => {
                log(&format!("official sky: SkyboxCloud × {}", s.item_count()));
                a.official_sky = Some(s);
            }
            Some(Err(e)) => a.program_errors.push(e),
            None => {}
        }
        drop(a);
    }
    // Volumetric clouds: the level's baked cloud grid + the runtime CloudNoise3D.
    let cloud_plan = {
        let a = app();
        let a = a.borrow();
        let baked = entry.baked.clone();
        let vol = a.index.as_ref().and_then(|i| i.volumes.get("cloudfluffy").cloned());
        baked.zip(vol)
    };
    if let Some((baked, vol)) = cloud_plan {
        let pool = app().borrow().pool.clone();
        let (grid, noise) = futures::join!(pool.request(RequestBody::BuildClouds { path: baked }), pool.request(RequestBody::BuildCloudNoise { path: vol }));
        if !still_current(generation) {
            return;
        }
        let a2 = app();
        let mut a = a2.borrow_mut();
        let gl = a.gl.clone();
        let mat = official::material_entry(&a.sem, sky_render::clouds::CLOUD_MATERIAL)["color"]
            .as_array()
            .map(|c| [0, 1, 2].map(|i| c.get(i).and_then(|v| v.as_f64()).unwrap_or(0.45) as f32))
            .unwrap_or([0.45626; 3]);
        match (grid, noise) {
            (ResponseBody::Clouds(Some(t)), ResponseBody::Volume { size, voxels }) => match sky_render::clouds::OfficialClouds::build(&gl, Some((&t, mat, size, &voxels))) {
                Ok(c) => {
                    log(&format!("official clouds: grid {:?}, dist {:?}, amb {:?}", t.dims, t.dist_size, t.amb_size));
                    a.official_clouds = Some(c);
                    // The volumetric clouds replace the flat preview of the baked
                    // cloud-sea surface; it stays available in the layers panel.
                    if !menu { a.renderer.layer_visible[Layer::Clouds as usize] = false; }
                    // The game has no skybox: the sky colour comes from the
                    // atmosphere in the fog composite. The level's SkyboxCloud
                    // meshes stay available in the layers panel.
                    if !menu { a.renderer.layer_visible[Layer::Sky as usize] = false; }
                }
                Err(e) => a.program_errors.push(format!("clouds: {e}")),
            },
            (ResponseBody::Clouds(None), _) => log("level has no cloud grid"),
            (ResponseBody::Failed(e), _) | (_, ResponseBody::Failed(e)) => a.program_errors.push(format!("clouds: {e}")),
            _ => {}
        }
    }
    let fallback = if menu { None } else {
        let state = app();
        let a = state.borrow();
        a.index.as_ref().and_then(|index| {
            if a.official_clouds.as_ref().is_some_and(|c| c.has_cloud_brush()) { return None; }
            let baked = index.level("Storm", false).and_then(|l| l.baked.clone())
                .or_else(|| index.files.iter().find(|f| f.path.replace('\\', "/").to_ascii_lowercase().ends_with("/storm/bstbaked.meshes")).map(|f| f.path.clone()))?;
            Some((baked, index.volumes.get("cloudfluffy")?.clone()))
        })
    };
    let fallback = if let Some((baked, vol)) = fallback {
        let pool = app().borrow().pool.clone();
        let (grid, noise) = futures::join!(pool.request(RequestBody::BuildClouds { path: baked }), pool.request(RequestBody::BuildCloudNoise { path: vol }));
        if !still_current(generation) { return; }
        match (grid, noise) {
            (ResponseBody::Clouds(Some(t)), ResponseBody::Volume { size, voxels }) => Some((t, size, voxels)),
            _ => None,
        }
    } else { None };
    let a2 = app();
    let mut a = a2.borrow_mut();
    let gl = a.gl.clone();
    // Atmosphere and blended effects are independent of the baked cloud grid.
    if a.official_clouds.is_none() && a.programs.contains_key(sky_render::clouds::COMPOSITE_HDR) {
        match sky_render::clouds::OfficialClouds::build(&gl, None) {
            Ok(c) => {
                log("official atmosphere: no volumetric cloud grid");
                a.official_clouds = Some(c);
                if !menu { a.renderer.layer_visible[Layer::Sky as usize] = false; }
            }
            Err(e) => a.program_errors.push(format!("atmosphere: {e}")),
        }
    }
    if let (Some((t, size, voxels)), Some(clouds)) = (fallback, a.official_clouds.as_mut()) {
        if let Err(error) = clouds.set_authored_cloud_grid(&gl, (&t, [0.45626; 3], size, &voxels)) {
            log(&format!("cloud brush: {error}"));
        }
    }
    // The official tonemap (`Tonemap_rec709_sRGB`) finishes the frame: it
    // reads the HDR scene and writes the sRGB LDR texture the canvas shows.
    let tm = {
        let App { sem, programs, .. } = &*a;
        match programs.get(sky_render::tonemap::TONEMAP_SHADER) {
            Some(prog) => Some(sky_render::tonemap::OfficialTonemap::build(&gl, sem, prog)),
            None => None,
        }
    };
    match tm {
        Some(Ok(t)) => {
            log("official tonemap: Tonemap_rec709_sRGB");
            a.official_tonemap = Some(t);
        }
        Some(Err(e)) => a.program_errors.push(e),
        None => {}
    }
    if !a.program_errors.is_empty() {
        log(&format!("official shader errors: {:?}", a.program_errors));
    }
    drop(a);
    if !menu {
        render_layers();
        update_load_status();
    }
}

/// Where to put the camera on load: the terrain if there is one, otherwise the
/// central 80% of instance positions (skyboxes and distant cloud cards sit far
/// outside the playable area and would push the camera kilometres away).
fn framing_bounds(p: &sky_render::payload::LevelPayload) -> (Vec3, Vec3) {
    if p.terrain.vertex_count > 0 {
        return (Vec3::from(p.terrain.bounds_min), Vec3::from(p.terrain.bounds_max));
    }
    let mut xs: Vec<Vec3> = p.instances.iter().filter(|i| i.render).map(|i| Mat4::from_cols_array(&i.transform).w_axis.truncate()).collect();
    if xs.is_empty() {
        return (Vec3::splat(-50.0), Vec3::splat(50.0));
    }
    let pick = |xs: &mut Vec<Vec3>, axis: usize| {
        xs.sort_by(|a, b| a[axis].partial_cmp(&b[axis]).unwrap_or(std::cmp::Ordering::Equal));
        let lo = xs[xs.len() / 10][axis];
        let hi = xs[(xs.len() * 9 / 10).min(xs.len() - 1)][axis];
        (lo, hi)
    };
    let (x0, x1) = pick(&mut xs, 0);
    let (y0, y1) = pick(&mut xs, 1);
    let (z0, z1) = pick(&mut xs, 2);
    let lo = Vec3::new(x0, y0, z0) - Vec3::splat(10.0);
    let hi = Vec3::new(x1, y1, z1) + Vec3::splat(10.0);
    (lo, hi)
}

pub fn update_load_status() {
    let a = app();
    let a = a.borrow();
    let l = &a.load;
    let name = a.level_entry.as_ref().map(|e| e.name.as_str()).unwrap_or("");
    if l.finished.is_none() {
        set_status(&format!("正在加载 {name}：模型 {}/{} · 贴图 {}/{}", l.meshes_done, l.meshes_total, l.tex_done, l.tex_total), false);
    } else {
        let secs = (l.finished.unwrap() - l.started) / 1000.0;
        if l.failures.is_empty() {
            set_status(&format!("{name} 已加载（{secs:.1} 秒）"), false);
        } else {
            set_status_kind(&format!("{name} 已加载（{secs:.1} 秒）· {} 项未能加载，悬停查看", l.failures.len()), "msg warn");
        }
        by_id("status-msg").set_title(&l.failures.join("\n"));
    }
    if let Some(level) = &a.level {
        set_text("stat-mem", &format!("贴图 {}", fmt_bytes(level.texture_bytes)));
    }
    let (text, tip) = if a.official_terrain.is_some() {
        (
            "地形：官方着色器 · 模型/天空：预览着色",
            "地形由官方 .spv 机器转译后渲染；部分引擎参数仍是暂定值（见 data/semantics.json）。模型和天空仍是编辑器预览着色，色调映射尚未接入官方 Tonemap。",
        )
    } else {
        ("预览着色 · 非官方画面", "官方 .spv 着色器接入前，视口使用编辑器自己的预览着色（贴图 × 烘焙光）。这不是游戏画面。")
    };
    set_text("render-badge-text", text);
    by_id("render-badge").set_title(tip);
}

// ---------------------------------------------------------------- editor chrome

fn wire_editor() {
    on(&by_id("btn-markers"), "click", |_: MouseEvent| {
        let b = by_id("btn-markers");
        let on_ = b.get_attribute("aria-pressed").as_deref() != Some("true");
        let _ = b.set_attribute("aria-pressed", if on_ { "true" } else { "false" });
        let _ = by_id("markers").class_list().toggle_with_force("off", !on_);
    });
    // Map names: Chinese first vs English（中文）.
    {
        let b = by_id("btn-zh-names");
        let _ = b.set_attribute("aria-pressed", if zh_first() { "true" } else { "false" });
        on(&b, "click", |e: MouseEvent| {
            e.stop_propagation();
            local_set("sky.zhFirst", if zh_first() { "0" } else { "1" });
            let _ = by_id("btn-zh-names").set_attribute("aria-pressed", if zh_first() { "true" } else { "false" });
            render_side_maps();
            let entry = app().borrow().level_entry.clone();
            if let Some(e) = entry {
                set_text("map-switch-name", &level_label(&e.name));
            }
            let a = app();
            let a = a.borrow();
            if let Some(p) = a.payload.as_ref() {
                build_markers(&p.markers, &a);
            }
        });
    }
    // Grass / flowers on-off.
    {
        let on_ = app().borrow().show_vegetation;
        let _ = by_id("btn-grass").set_attribute("aria-pressed", if on_ { "true" } else { "false" });
        on(&by_id("btn-grass"), "click", |_: MouseEvent| {
            let on_ = {
                let a = app();
                let mut a = a.borrow_mut();
                a.show_vegetation = !a.show_vegetation;
                a.show_vegetation
            };
            local_set("sky.grass", if on_ { "1" } else { "0" });
            let _ = by_id("btn-grass").set_attribute("aria-pressed", if on_ { "true" } else { "false" });
        });
    }
    on(&by_id("btn-walk"), "click", |_: MouseEvent| toggle_walk());
    let lens: web_sys::HtmlSelectElement = by_id("bodycam-preset").unchecked_into();
    lens.set_value(&app().borrow().bodycam_preset.to_string());
    on(&lens, "change", |_: web_sys::Event| {
        let lens: web_sys::HtmlSelectElement = by_id("bodycam-preset").unchecked_into();
        let preset = lens.value().parse().ok().filter(|v| (0..=3).contains(v)).unwrap_or(0);
        app().borrow_mut().bodycam_preset = preset;
        local_set("sky.bodycamPreset", &preset.to_string());
    });
    update_qe_hint(app().borrow().cam.qe_rotate);
    // Render scale (top bar).
    {
        let sel: web_sys::HtmlSelectElement = by_id("render-scale").unchecked_into();
        let cur = app().borrow().render_scale;
        sel.set_value(&format!("{}", (cur * 100.0).round() as i32));
        on(&sel, "change", |_: web_sys::Event| {
            let sel: web_sys::HtmlSelectElement = by_id("render-scale").unchecked_into();
            let pct: f32 = sel.value().parse().unwrap_or(100.0);
            let s = (pct / 100.0).clamp(0.25, 2.0);
            app().borrow_mut().render_scale = s;
            local_set("sky.renderScale", &s.to_string());
        });
    }
    // Time of day (Home): slider = manual hour, 本地时间 = follow the clock.
    on(&by_id("time-slider"), "input", |_: web_sys::Event| {
        let v: f32 = input("time-slider").value().parse().unwrap_or(12.0);
        apply_time(Some(v));
    });
    on(&by_id("time-local"), "click", |_: MouseEvent| apply_time(None));
    // Real motion blur: off / 4 / 8 / 16 sub-frames per frame, persisted.
    {
        let paint = |n: u32| {
            let _ = by_id("btn-mblur").set_attribute("aria-pressed", if n > 0 { "true" } else { "false" });
            let zh = if n > 0 { format!("动态模糊 ×{n}") } else { "动态模糊".to_owned() };
            let en = if n > 0 { format!("Motion blur ×{n}") } else { "Motion blur".to_owned() };
            let b = by_id("btn-mblur");
            let _ = b.set_attribute("data-en", &en);
            let _ = b.set_attribute("data-zh", &zh);
            let english = dom::window().document().and_then(|d| d.document_element()).and_then(|e| e.get_attribute("lang")).is_some_and(|l| l.starts_with("en"));
            b.set_text_content(Some(if english { &en } else { &zh }));
        };
        paint(app().borrow().motion_blur);
        on(&by_id("btn-mblur"), "click", move |_: MouseEvent| {
            let n = {
                let a = app();
                let mut a = a.borrow_mut();
                a.motion_blur = match a.motion_blur { 0 => 4, 4 => 8, 8 => 16, _ => 0 };
                a.motion_blur
            };
            local_set("sky.mblur", &n.to_string());
            paint(n);
        });
    }
    // Per-kind marker visibility (layers panel chips), persisted.
    let hidden = local_get("sky.hiddenMarkers").unwrap_or_default();
    for k in 0..6i32 {
        let chip = by_id(&format!("mk-{k}"));
        let off = hidden.split(',').any(|x| x == k.to_string());
        let _ = chip.set_attribute("aria-pressed", if off { "false" } else { "true" });
        let _ = by_id("markers").class_list().toggle_with_force(&format!("hide-k{k}"), off);
        on(&chip, "click", move |_: MouseEvent| {
            let chip = by_id(&format!("mk-{k}"));
            let off = chip.get_attribute("aria-pressed").as_deref() == Some("true");
            let _ = chip.set_attribute("aria-pressed", if off { "false" } else { "true" });
            let _ = by_id("markers").class_list().toggle_with_force(&format!("hide-k{k}"), off);
            let list: Vec<String> = (0..6i32).filter(|i| by_id(&format!("mk-{i}")).get_attribute("aria-pressed").as_deref() == Some("false")).map(|i| i.to_string()).collect();
            local_set("sky.hiddenMarkers", &list.join(","));
        });
    }
    on(&by_id("btn-change-dir"), "click", |_: MouseEvent| screen("screen-import"));
    on(&by_id("portal-source"), "change", |_: web_sys::Event| render_portal_destination());
    on(&by_id("portal-destination"), "change", |_: web_sys::Event| save_portal_destination());
    on(&by_id("portal-travel"), "click", |_: MouseEvent| {
        if let Some(i) = selected_portal() { travel_portal(i); }
    });
    on(&by_id("side-maps-search"), "input", |_: web_sys::Event| render_side_maps());
    on(&by_id("side-maps-search"), "keydown", |e: KeyboardEvent| {
        if e.key() == "Enter" {
            if let Some(l) = grouped_levels(&input("side-maps-search").value()).into_iter().flat_map(|g| g.1).next() {
                open_level(l);
            }
        }
    });
    on(&by_id("maps-search"), "input", |_: web_sys::Event| render_map_list(&input("maps-search").value()));
    on(&by_id("maps-search"), "keydown", |e: KeyboardEvent| {
        if e.key() == "Enter" {
            if let Some((_, levels)) = grouped_levels(&input("maps-search").value()).into_iter().next() {
                if let Some(l) = levels.into_iter().next() {
                    open_level(l);
                }
            }
        }
    });
    let switches: [(&str, fn(&mut App) -> &mut bool); 3] = [
        ("auto-travel", |a| &mut a.auto_travel),
        ("candles", |a| &mut a.renderer.show_candles),
        ("wings", |a| &mut a.renderer.show_wings),
    ];
    for (name, field) in switches {
        let checkbox = input(&format!("scene-{name}"));
        let key = format!("sky.scene.{name}");
        let checked = local_get(&key).as_deref() != Some("0");
        checkbox.set_checked(checked);
        *field(&mut app().borrow_mut()) = checked;
        let control = checkbox.clone();
        on(&checkbox, "change", move |_: web_sys::Event| {
            let checked = control.checked();
            *field(&mut app().borrow_mut()) = checked;
            local_set(&key, if checked { "1" } else { "0" });
        });
    }
    use sky_render::preview::Lighting;
    let switches: [(&str, fn(&mut Lighting) -> &mut bool); 6] = [
        ("clouds", |v| &mut v.clouds),
        ("fog", |v| &mut v.fog),
        ("shadows", |v| &mut v.shadows),
        ("ao", |v| &mut v.ao),
        ("baked", |v| &mut v.baked),
        ("materials", |v| &mut v.materials),
    ];
    for (name, field) in switches {
        let checkbox = dom::input(&format!("lighting-{name}"));
        let key = format!("sky.lighting.{name}");
        let checked = local_get(&key).as_deref() != Some("0");
        checkbox.set_checked(checked);
        *field(&mut app().borrow_mut().renderer.lighting) = checked;
        let control = checkbox.clone();
        on(&checkbox, "change", move |_: web_sys::Event| {
            let checked = control.checked();
            *field(&mut app().borrow_mut().renderer.lighting) = checked;
            local_set(&key, if checked { "1" } else { "0" });
        });
    }
    for b in dom::document().query_selector_all("[data-tview]").unwrap().values() {
        let b: HtmlElement = b.unwrap().unchecked_into();
        let b2 = b.clone();
        on(&b, "click", move |_: MouseEvent| {
            let v: i32 = b2.get_attribute("data-tview").unwrap().parse().unwrap();
            app().borrow_mut().renderer.terrain_view = v;
            for o in dom::document().query_selector_all("[data-tview]").unwrap().values() {
                let o: HtmlElement = o.unwrap().unchecked_into();
                let on = o.get_attribute("data-tview").as_deref() == Some(&v.to_string());
                let _ = o.set_attribute("aria-pressed", if on { "true" } else { "false" });
            }
        });
    }
}

/// Chinese label for an official ShaderDefs group.
fn group_label(g: &str) -> &'static str {
    match g {
        "Opaque" => "不透明",
        "OpaqueTwoFace" => "不透明（双面）",
        "OpaqueDepthEqual" => "不透明（深度相等）",
        "AlphaTestOpaque" => "镂空（Alpha 测试）",
        "AlphaTestDepth" => "镂空（深度）",
        "Motion" => "动画 / 摆动",
        "MotionTwoFace" => "动画 / 摆动（双面）",
        "Blended" => "半透明",
        "BlendedWithBackfaces" => "半透明（含背面）",
        "BlendedWithBackfacesForeground" => "半透明（前景）",
        "BlendedBackfacesNoDepth" => "半透明（无深度）",
        "BlendedDepth" => "半透明（写深度）",
        "BlendedBackground" => "背景半透明",
        "Decal" => "贴花",
        "ObjectDecal" => "物件贴花",
        "ObjectSkirt" => "物件裙边",
        "Cloud" => "云",
        "FogVolume" => "雾体积",
        "Ocean" | "OceanModel" => "海洋",
        "Flowers" => "花",
        "FlowerShadows" => "花影",
        "LensFlare" => "镜头光晕",
        "Flames" => "火焰",
        "Sprites" => "精灵",
        "Trails" => "拖尾",
        "Ghostly" => "幽灵",
        "Skybox" => "天空盒",
        "Pano" => "全景",
        "TerrainMats" => "地形材质",
        "" => "未分组",
        _ => "其他",
    }
}

/// Chinese hint for a ScheduledEvent name (the raw name is always shown too).
fn event_label(name: &str) -> String {
    if name == sky_formats::level::CONDITIONAL_EVENT {
        return "条件触发 · 默认关闭（任务 / 剧情 / 道具）".into();
    }
    if name == sky_formats::level::CUTSCENE_CHARS {
        return "过场生物（默认关闭的巨型角色）".into();
    }
    if name == sky_formats::level::ACTIVITY_PROPS {
        return "活动道具（季节 / 先祖 / 节日）".into();
    }
    if let Some(ty) = name.strip_prefix(sky_formats::level::SEASON_PREFIX) {
        let zh = match ty {
            "IsInActiveSeason" => "当前季节",
            "SeasonQuestGiver" => "季节任务",
            "SeasonEndCompleted" => "季节结束",
            "OnSeasonPassPurchase" => "季卡",
            "IfLevelBundleAvailable" => "季节内容包",
            "VisitingVendor" => "复刻先祖",
            "ShowSeasonEnd" => "季节结束展示",
            _ => "季节",
        };
        return format!("季节 · {zh}");
    }
    let n = name.to_ascii_lowercase();
    let hint = if let Some(s) = n.strip_prefix("season_") {
        format!("季节 {s}")
    } else if n.contains("bloom") {
        "花期".into()
    } else if n.contains("treasure") {
        "宝藏日".into()
    } else if n.contains("cycle") {
        "循环".into()
    } else if n.contains("day") {
        "节日".into()
    } else {
        return name.to_string();
    };
    format!("{hint} · {name}")
}

fn layer_row(label: &str, count: usize, on_: bool, sub: bool) -> HtmlElement {
    let row = el("button", if sub { "layer-row sub" } else { "layer-row" });
    let _ = row.set_attribute("aria-pressed", if on_ { "true" } else { "false" });
    row.set_inner_html(&format!(
        r##"<svg class="eye" aria-hidden="true"><use href="#{}"/></svg><span class="name"></span><span class="count">{}</span>"##,
        if on_ { "i-eye" } else { "i-eye-off" },
        fmt_int(count as u64)
    ));
    if let Some(n) = row.query_selector(".name").ok().flatten() {
        n.set_text_content(Some(label));
    }
    let _ = row.set_attribute("title", label);
    let _ = row.set_attribute("aria-label", &format!("{label}，{}", if on_ { "显示中" } else { "已隐藏" }));
    row
}

fn layer_head(host: &HtmlElement, title: &str, open: bool, toggle: impl Fn() + 'static) {
    let h = el("button", "layer-head");
    let _ = h.set_attribute("aria-expanded", if open { "true" } else { "false" });
    h.set_text_content(Some(title));
    on(&h, "click", move |_: MouseEvent| {
        toggle();
        render_layers();
    });
    host.append_child(&h).unwrap();
}

pub fn render_layers() {
    let host = by_id("layers");
    clear(&host);
    let (vis, counts) = {
        let a = app();
        let a = a.borrow();
        (a.renderer.layer_visible, a.layer_counts)
    };
    let (open_groups, open_events, hidden_groups, show_events, hidden_events, group_counts, event_counts, ev_total) = {
        let a = app();
        let a = a.borrow();
        let mut gc: BTreeMap<String, usize> = BTreeMap::new();
        let mut ec: Vec<(String, usize)> = Vec::new();
        let mut ev_total = 0usize;
        if let Some(l) = &a.level {
            ec = l.events.iter().map(|n| (n.clone(), 0)).collect();
            for b in &l.batches {
                if b.layer == Layer::Sky {
                    continue;
                }
                *gc.entry(b.group.clone()).or_default() += b.instances.len();
                // The "default-off" pseudo event is its own switch, not part of the activities.
                let conditional = |e: &u16| l.events.get(*e as usize).map(|n| n == sky_formats::level::CONDITIONAL_EVENT).unwrap_or(false);
                if b.events.iter().any(|e| !conditional(e)) {
                    ev_total += b.instances.len();
                }
                for &e in &b.events {
                    if let Some(x) = ec.get_mut(e as usize) {
                        x.1 += b.instances.len();
                    }
                }
            }
        }
        if let Some(l) = &a.payload {
            let hidden_portals = l.portals.iter().filter(|portal| !portal.enabled).count();
            if hidden_portals > 0 {
                let conditional = sky_formats::level::CONDITIONAL_EVENT;
                if let Some((_, n)) = ec.iter_mut().find(|(name, _)| name == conditional) {
                    *n += hidden_portals;
                } else {
                    ec.push((conditional.to_string(), hidden_portals));
                }
            }
        }
        ec.retain(|e| e.1 > 0);
        (a.ui_open_groups, a.ui_open_events, a.renderer.hidden_groups.clone(), a.renderer.show_events, a.renderer.hidden_events.clone(), gc, ec, ev_total)
    };
    for layer in LAYERS {
        let i = layer as usize;
        let row = el("button", "layer-row");
        let _ = row.set_attribute("aria-pressed", if vis[i] { "true" } else { "false" });
        row.set_inner_html(&format!(
            r##"<svg class="eye" aria-hidden="true"><use href="#{}"/></svg><span>{}</span><span class="count">{}</span>"##,
            if vis[i] { "i-eye" } else { "i-eye-off" },
            layer.label(),
            fmt_int(counts[i] as u64)
        ));
        let _ = row.set_attribute("aria-label", &format!("{}，{}", layer.label(), if vis[i] { "显示中" } else { "已隐藏" }));
        on(&row, "click", move |_: MouseEvent| {
            {
                let a = app();
                let mut a = a.borrow_mut();
                a.renderer.layer_visible[i] = !a.renderer.layer_visible[i];
            }
            render_layers();
        });
        host.append_child(&row).unwrap();
    }

    // Official material groups (ShaderDefs.lua `group`), largest first.
    if !group_counts.is_empty() {
        layer_head(&host, &format!("材质分类 · {}", group_counts.len()), open_groups, || {
            let a = app();
            let mut a = a.borrow_mut();
            a.ui_open_groups = !a.ui_open_groups;
        });
        if open_groups {
            let mut gs: Vec<(String, usize)> = group_counts.into_iter().collect();
            gs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            for (g, n) in gs {
                let label = if g.is_empty() { group_label(&g).to_string() } else { format!("{} · {}", group_label(&g), g) };
                let row = layer_row(&label, n, !hidden_groups.contains(&g), true);
                on(&row, "click", move |_: MouseEvent| {
                    {
                        let a = app();
                        let mut a = a.borrow_mut();
                        if !a.renderer.hidden_groups.remove(&g) {
                            a.renderer.hidden_groups.insert(g.clone());
                        }
                    }
                    render_layers();
                });
                host.append_child(&row).unwrap();
            }
        }
    }

    // Disabled objects outside every event graph (quest / story / progress props,
    // but also permanent pieces such as the Home realm gates): a separate switch,
    // shown by default and NOT tied to the activity master toggle.
    let cond = sky_formats::level::CONDITIONAL_EVENT;
    let event_counts: Vec<(String, usize)> = {
        if let Some((_, n)) = event_counts.iter().find(|e| e.0 == cond) {
            let on_ = !hidden_events.contains(cond);
            let row = layer_row("进度物件 / 光效（门、光束）", *n, on_, false);
            let _ = row.set_attribute("title", "预览初始禁用的传送门面和非活动进度物件。遇境常驻门框始终归原模型图层。");
            on(&row, "click", move |_: MouseEvent| {
                {
                    let a = app();
                    let mut a = a.borrow_mut();
                    if !a.renderer.hidden_events.remove(cond) {
                        a.renderer.hidden_events.insert(cond.to_string());
                    }
                }
                render_layers();
            });
            host.append_child(&row).unwrap();
        }
        event_counts.into_iter().filter(|e| e.0 != cond).collect()
    };

    // Event-controlled objects: seasons, days, travelling spirits, …
    if !event_counts.is_empty() {
        let master = layer_row("活动物件（季节 / 节日）", ev_total, show_events, false);
        on(&master, "click", move |_: MouseEvent| {
            {
                let a = app();
                let mut a = a.borrow_mut();
                a.renderer.show_events = !a.renderer.show_events;
            }
            render_layers();
        });
        host.append_child(&master).unwrap();
        layer_head(&host, &format!("活动列表 · {}", event_counts.len()), open_events, || {
            let a = app();
            let mut a = a.borrow_mut();
            a.ui_open_events = !a.ui_open_events;
        });
        if open_events {
            for (name, n) in event_counts {
                let row = layer_row(&event_label(&name), n, show_events && !hidden_events.contains(&name), true);
                if !show_events {
                    let _ = row.set_attribute("disabled", "");
                }
                on(&row, "click", move |_: MouseEvent| {
                    {
                        let a = app();
                        let mut a = a.borrow_mut();
                        if !a.renderer.hidden_events.remove(&name) {
                            a.renderer.hidden_events.insert(name.clone());
                        }
                    }
                    render_layers();
                });
                host.append_child(&row).unwrap();
            }
        }
    }
}

/// Left panel: every map, grouped by region; click to switch.
pub fn render_side_maps() {
    let host = by_id("side-maps");
    clear(&host);
    let filter = input("side-maps-search").value();
    let (current, loading) = {
        let a = app();
        let a = a.borrow();
        (a.level_entry.as_ref().map(|l| l.dir.clone()), a.load.finished.is_none() && a.level_entry.is_some())
    };
    let mut n = 0;
    let folded = folded_regions();
    for (region, levels) in grouped_levels(&filter) {
        // Region header: click to fold/unfold (a search always shows matches).
        let has_cur = levels.iter().any(|l| current.as_deref() == Some(l.dir.as_str()));
        let is_folded = filter.is_empty() && folded.iter().any(|r| r == &region);
        let head = el("button", if is_folded { "grp fold folded" } else { "grp fold" });
        let _ = head.set_attribute("aria-expanded", if is_folded { "false" } else { "true" });
        head.append_child(&el("span", "chev")).unwrap();
        head.append_child(&el_text("span", "", &region_label(&region))).unwrap();
        head.append_child(&el_text("span", if has_cur { "meta dot" } else { "meta" }, &levels.len().to_string())).unwrap();
        let key = region.clone();
        on(&head, "click", move |_: MouseEvent| {
            let mut f = folded_regions();
            match f.iter().position(|r| r == &key) {
                Some(i) => {
                    f.remove(i);
                }
                None => f.push(key.clone()),
            }
            local_set("sky.foldedRegions", &f.join(","));
            render_side_maps();
        });
        host.append_child(&head).unwrap();
        n += levels.len();
        if is_folded {
            continue;
        }
        for l in levels {
            let is_cur = current.as_deref() == Some(l.dir.as_str());
            let cls = match (is_cur, is_cur && loading) {
                (true, true) => "opt current loading",
                (true, false) => "opt current",
                _ => "opt",
            };
            let o = el("button", cls);
            let _ = o.set_attribute("role", "option");
            let _ = o.set_attribute("aria-selected", if is_cur { "true" } else { "false" });
            let (main, sub) = level_parts(&l.name);
            o.append_child(&el_text("span", "", &main)).unwrap();
            if let Some(sub) = sub {
                o.append_child(&el_text("span", "zh", &sub)).unwrap();
            }
            o.append_child(&el_text("span", "meta", &fmt_bytes(l.bytes))).unwrap();
            let _ = o.set_attribute("title", &match level_title(&l.name) {
                Some(t) => format!("{t} · {}", l.name),
                None => l.name.clone(),
            });
            let entry = l.clone();
            on(&o, "click", move |_: MouseEvent| {
                if app().borrow().level_entry.as_ref().map(|c| c.dir == entry.dir).unwrap_or(false) {
                    return;
                }
                open_level(entry.clone());
            });
            host.append_child(&o).unwrap();
            if is_cur && filter.is_empty() {
                o.scroll_into_view_with_bool(false);
            }
        }
    }
    set_text("side-maps-count", &n.to_string());
}

pub fn select_object(obj: Option<u32>, _scroll_into_view: bool) {
    {
        let a = app();
        let mut a = a.borrow_mut();
        a.selected_object = obj;
        let inst = obj.and_then(|o| a.instance_of_object.get(&o).copied());
        let gl = a.gl.clone();
        let App { renderer, level, .. } = &mut *a;
        if let Some(level) = level.as_mut() {
            renderer.set_selected(&gl, level, inst);
        }
    }
    render_inspector();
}

pub fn select_instance(inst: Option<u32>) {
    let obj = inst.and_then(|i| app().borrow().level.as_ref().and_then(|l| l.instances.get(i as usize).map(|x| x.object)));
    select_object(obj, true);
}

pub fn focus_selected() {
    let a = app();
    let mut a = a.borrow_mut();
    let Some(obj) = a.selected_object else { return };
    let bounds = a.instance_of_object.get(&obj).and_then(|&i| a.level.as_ref().and_then(|l| l.instance_world_bounds(i)));
    let target = match bounds {
        Some((lo, hi)) => Some((lo, hi)),
        None => a.rows.get(obj as usize).and_then(|r| r.position).map(|p| (Vec3::from(p) - Vec3::splat(2.0), Vec3::from(p) + Vec3::splat(2.0))),
    };
    if let Some((lo, hi)) = target {
        a.cam.fly_to_bounds(lo, hi);
    }
}

fn prop(group: &HtmlElement, k: &str, v: &str, mono: bool) {
    let p = el("div", "prop");
    p.append_child(&el_text("span", "k", k)).unwrap();
    p.append_child(&el_text("span", if mono { "v mono" } else { "v" }, v)).unwrap();
    group.append_child(&p).unwrap();
}

fn fmt_v3(v: Vec3) -> String {
    format!("{:.2}, {:.2}, {:.2}", v.x, v.y, v.z)
}

pub fn render_inspector() {
    let host = by_id("inspector");
    clear(&host);
    let a = app();
    let a = a.borrow();
    let Some(obj) = a.selected_object else {
        host.append_child(&el_text("div", "empty", "在视口中点击一个物体查看它的属性。")).unwrap();
        return;
    };
    let Some(row) = a.rows.get(obj as usize) else { return };
    let head = el("div", "prop-group");
    head.append_child(&el_text("div", "obj-title", row.label.as_deref().unwrap_or(&row.name))).unwrap();
    if row.label.is_some() {
        head.append_child(&el_text("span", "caption mono", &row.name)).unwrap();
    }
    let tags = el("div", "");
    let _ = tags.style().set_property("display", "flex");
    let _ = tags.style().set_property("gap", "4px");
    let _ = tags.style().set_property("flex-wrap", "wrap");
    tags.append_child(&el_text("span", "tag", &row.ty)).unwrap();
    match row.enabled {
        Some(false) => {
            let t = el_text("span", "tag warn", "原始 enabled = 关");
            t.set_title("游戏里平时不启用（活动、季节或剧情阶段才出现）。编辑器默认照常显示。");
            tags.append_child(&t).unwrap();
        }
        Some(true) => {
            tags.append_child(&el_text("span", "tag", "原始 enabled = 开")).unwrap();
        }
        None => {}
    }
    head.append_child(&tags).unwrap();
    host.append_child(&head).unwrap();

    let g = el("div", "prop-group");
    if let Some(&ii) = a.instance_of_object.get(&obj) {
        if let Some(inst) = a.level.as_ref().and_then(|l| l.instances.get(ii as usize)) {
            let m = Mat4::from_cols_array(&inst.transform);
            let (s, r, t) = m.to_scale_rotation_translation();
            let (ry, rx, rz) = r.to_euler(glam::EulerRot::YXZ);
            prop(&g, "位置", &fmt_v3(t), true);
            prop(&g, "旋转 (°)", &fmt_v3(Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees())), true);
            prop(&g, "缩放", &fmt_v3(s), true);
            host.append_child(&g).unwrap();
            let g2 = el("div", "prop-group");
            prop(&g2, "模型", &inst.resource, false);
            let key = inst.resource.to_ascii_lowercase();
            let level = a.level.as_ref().unwrap();
            let status = if let Some(err) = level.mesh_failures.get(&key) {
                format!("未加载：{err}")
            } else if level.pending_meshes().contains(&key) {
                "加载中".to_string()
            } else {
                "已加载".to_string()
            };
            prop(&g2, "模型状态", &status, false);
            prop(&g2, "着色器", &inst.shader, false);
            prop(&g2, "材质编号", &inst.material.to_string(), true);
            prop(&g2, "渲染", if inst.render { "是" } else { "否（仅碰撞）" }, false);
            host.append_child(&g2).unwrap();
            if !inst.params.is_empty() {
                let g3 = el("div", "prop-group");
                g3.append_child(&el_text("span", "section-title", "材质参数")).unwrap();
                for p in &inst.params {
                    let v = match &p.value {
                        ParamValue::Texture(t) if t.is_empty() => "—".to_string(),
                        ParamValue::Texture(t) => {
                            let loaded = level.textures.contains_key(&t.to_ascii_lowercase());
                            format!("{t}{}", if loaded { "" } else { "（未加载）" })
                        }
                        ParamValue::Vec4(v) => format!("{:.3}, {:.3}, {:.3}, {:.3}", v[0], v[1], v[2], v[3]),
                    };
                    prop(&g3, &p.uniform, &v, true);
                }
                host.append_child(&g3).unwrap();
            }
        }
    } else {
        if let Some(p) = row.position {
            prop(&g, "位置", &fmt_v3(Vec3::from(p)), true);
        }
        prop(&g, "序号", &obj.to_string(), true);
        host.append_child(&g).unwrap();
    }
    let actions = el("div", "actions");
    let b = el_text("button", "btn", "聚焦");
    b.set_title("把镜头移到这个物体（F）");
    on(&b, "click", |_: MouseEvent| focus_selected());
    actions.append_child(&b).unwrap();
    host.append_child(&actions).unwrap();
}

use crate::dom;

fn project_id() -> Option<String> {
    Reflect::get(&window(), &"skyProjectId".into()).ok()?.as_string()
}

fn portal_storage_key(index: &AssetIndex, entry: &LevelEntry) -> String {
    let key = format!("sky.portalDestinations.{}:{}", index.fingerprint, entry.dir.to_ascii_lowercase());
    project_id().map_or_else(|| key.clone(), |id| format!("sky.project.{id}.{key}"))
}

fn portal_destination<'a>(a: &'a App, marker: &MapMarker) -> Option<&'a LevelEntry> {
    let current = a.level_entry.as_ref()?;
    let index = a.index.as_ref()?;
    let link = marker.link.as_ref()?;
    let override_dir = a.portal_targets.get(&link.id).map(String::as_str).unwrap_or("");
    travel::destination(index, current, &marker.label, override_dir)
}

pub fn crossed_portal(a: &App, before: Vec3, after: Vec3) -> Option<usize> {
    if before == after { return None; }
    a.payload.as_ref()?.markers.iter().enumerate().filter_map(|(i, marker)| {
        let t = travel::crossing(marker, before, after, marker.link.as_ref().is_some_and(|link| a.portal_targets.contains_key(&link.id)), a.walker.is_some())?;
        portal_destination(a, marker)?;
        Some((i, t))
    }).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

pub fn travel_portal(i: usize) {
    let (entry, arrival) = {
        let a = app();
        let a = a.borrow();
        let Some(marker) = a.payload.as_ref().and_then(|p| p.markers.get(i)) else { return };
        let Some(entry) = portal_destination(&a, marker) else { return };
        let Some(current) = &a.level_entry else { return };
        let link_name = marker.link.as_ref().map(|link| link.name.clone()).unwrap_or_default();
        (entry.clone(), PortalArrival { from: current.name.clone(), link_name, walking: a.walker.is_some(), authored: None })
    };
    open_level_inner(entry, Some(arrival));
}

fn portal_select(id: &str) -> web_sys::HtmlSelectElement {
    by_id(id).unchecked_into()
}

fn selected_portal() -> Option<usize> {
    portal_select("portal-source").value().parse().ok()
}

fn select_option(select: &web_sys::HtmlSelectElement, value: &str, label: &str) {
    let option = el_text("option", "", label);
    let _ = option.set_attribute("value", value);
    let _ = select.append_child(&option);
}

fn render_portal_settings() {
    let source = portal_select("portal-source");
    clear(&source);
    let a = app();
    let a = a.borrow();
    if let Some(p) = a.payload.as_ref() {
        let mut links: Vec<_> = p.markers.iter().enumerate().filter_map(|(i, m)| Some((i, m, m.link.as_ref()?))).collect();
        links.sort_by_key(|(_, _, link)| !link.enabled);
        for (i, marker, link) in links {
            let name = if link.name.is_empty() { &link.id } else { &link.name };
            let target = if marker.label.is_empty() { "—" } else { &marker.label };
            select_option(&source, &i.to_string(), &format!("{target} · {name}"));
        }
    }
    drop(a);
    show("portal-tools", selected_portal().is_some());
    render_portal_destination();
}

fn render_portal_destination() {
    let destination = portal_select("portal-destination");
    clear(&destination);
    let a = app();
    let a = a.borrow();
    let selected = selected_portal().and_then(|i| a.payload.as_ref()?.markers.get(i));
    let button = by_id("portal-travel");
    if selected.and_then(|m| portal_destination(&a, m)).is_some() {
        let _ = button.remove_attribute("disabled");
    } else {
        let _ = button.set_attribute("disabled", "");
    }
    let (Some(marker), Some(idx), Some(current)) = (selected, &a.index, &a.level_entry) else { return };
    let Some(link) = &marker.link else { return };
    let en = js_sys::Reflect::get(&window(), &"skyLang".into()).ok().and_then(|v| v.as_string()).as_deref() == Some("en");
    let authored = if marker.label.is_empty() { "—" } else { &marker.label };
    select_option(&destination, "", &format!("{} ({authored})", if en { "Authored" } else { "原始目的地" }));
    for entry in idx.levels.iter().filter(|e| e.objects.is_some() && e.dir != current.dir) {
        select_option(&destination, &entry.dir, &format!("{} · {}", entry.name, entry.region));
        if let Some(option) = destination.last_element_child() { let _ = option.set_attribute("title", &entry.dir); }
    }
    destination.set_value(a.portal_targets.get(&link.id).map(String::as_str).unwrap_or(""));
}

fn save_portal_destination() {
    let value = portal_select("portal-destination").value();
    let a = app();
    let mut a = a.borrow_mut();
    let Some(id) = selected_portal().and_then(|i| a.payload.as_ref()?.markers.get(i)?.link.as_ref()).map(|l| l.id.clone()) else { return };
    let (Some(index), Some(entry)) = (&a.index, &a.level_entry) else { return };
    let key = portal_storage_key(index, entry);
    if value.is_empty() {
        a.portal_targets.remove(&id);
    } else if value != entry.dir && index.levels.iter().any(|l| l.dir == value && l.objects.is_some()) {
        a.portal_targets.insert(id, value);
    }
    if let Ok(targets) = serde_json::to_string(&a.portal_targets) { local_set(&key, &targets); }
    if let Some(p) = &a.payload { build_markers(&p.markers, &a); }
    drop(a);
    render_portal_destination();
}

/// Create one floating label per point of interest (positions are updated
/// every frame by `update_markers`).
fn build_markers(markers: &[MapMarker], a: &App) {
    let root = by_id("markers");
    root.set_inner_html("");
    let en = js_sys::Reflect::get(&window(), &"skyLang".into()).ok().and_then(|v| v.as_string()).as_deref() == Some("en");
    for (i, m) in markers.iter().enumerate() {
        let destination = portal_destination(a, m);
        let (icon, zh, en_name) = match m.kind {
            0 => ("S", "存档点", "Checkpoint"),
            1 => ("→", "传送", "Portal"),
            2 => ("◆", "神龛", "Shrine"),
            3 => ("★", "先祖", "Spirit"),
            4 => ("N", "NPC", "NPC"),
            _ => ("•", "互动", "Interact"),
        };
        let el = document().create_element("div").unwrap();
        el.set_class_name(&format!("marker k{}", m.kind));
        let _ = el.set_attribute("data-i", &i.to_string());
        let name = if en { en_name } else { zh };
        let label = destination.map_or_else(|| m.label.clone(), |level| {
            match a.level_titles.get(&level.name.to_ascii_lowercase()) {
                Some(t) if zh_first() => t.clone(),
                Some(t) => format!("{}（{t}）", level.name),
                None => level.name.clone(),
            }
        });
        let text = if label.is_empty() { name.to_string() } else { format!("{name} · {label}") };
        el.set_inner_html(&format!(
            "<span class=\"ic\">{icon}</span><span class=\"nm\">{}</span><span class=\"xyz\"><span>X {:.1}</span><span>Y {:.1}</span><span>Z {:.1}</span></span>",
            text.replace('<', "&lt;"),
            m.pos[0],
            m.pos[1],
            m.pos[2]
        ));
        if destination.is_some() {
            el.set_class_name(&format!("marker k{} go", m.kind));
            let _ = el.set_attribute("title", if en { "Click to travel" } else { "左键传送" });
            on(&el, "click", move |e: MouseEvent| {
                if e.button() == 0 {
                    e.stop_propagation();
                    travel_portal(i);
                }
            });
        }
        let _ = root.append_child(&el);
    }
}

/// Project the markers with the current camera; hide ones behind it or far away.
pub fn update_markers(markers: &[sky_render::payload::MapMarker], cam: &sky_render::camera::Camera, css_w: f32, css_h: f32) {
    let root = by_id("markers");
    if root.class_list().contains("off") {
        return;
    }
    let vp = cam.view_proj_gl();
    // A still camera needs no DOM writes (each write re-styles the marker layer).
    let key = (vp.to_cols_array().map(f32::to_bits), css_w.to_bits(), css_h.to_bits(), markers.len(), root.child_element_count());
    if MARKER_KEY.with(|k| k.replace(Some(key)) == Some(key)) { return; }
    let kids = root.child_nodes();
    for (i, m) in markers.iter().enumerate() {
        let Some(el) = kids.item(i as u32) else { break };
        let el: web_sys::HtmlElement = el.unchecked_into();
        let w = glam::Vec3::from_array(m.pos) + glam::Vec3::new(0.0, 1.5, 0.0);
        let c = vp * w.extend(1.0);
        let dist = (w - cam.position).length();
        let style = el.style();
        if c.w <= 0.1 || dist > 600.0 {
            let _ = style.set_property("display", "none");
            continue;
        }
        let (x, y) = (c.x / c.w, c.y / c.w);
        if x.abs() > 1.1 || y.abs() > 1.1 {
            let _ = style.set_property("display", "none");
            continue;
        }
        let sx = (x * 0.5 + 0.5) * css_w;
        let sy = (0.5 - y * 0.5) * css_h;
        let _ = style.set_property("display", "flex");
        let _ = style.set_property("transform", &format!("translate({sx:.1}px, {sy:.1}px) translate(-50%, -100%)"));
        let _ = style.set_property("opacity", &format!("{:.2}", (1.0 - dist / 600.0).clamp(0.35, 1.0)));
    }
}

thread_local! {
    static MARKER_KEY: std::cell::Cell<Option<([u32; 16], u32, u32, usize, u32)>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// Last camera text shown, last URL write time (ms), URL write pending.
    static CAM_HUD: std::cell::RefCell<(String, f64, bool)> = std::cell::RefCell::new((String::new(), 0.0, false));
}

/// Bottom-right camera readout (X Y Z, yaw, pitch) and the `?cam=` / `?level=`
/// URL parameters, so a copied link reopens the same view. Called only once a
/// level is loaded (so the incoming `?cam=` is applied before it is ever
/// rewritten). The URL is written at most every 300 ms, and the final resting
/// view is always written (trailing write).
pub fn update_cam_hud(cam: &sky_render::camera::Camera, level: &str) {
    let p = cam.position;
    let text = format!(
        "X {:.1}  Y {:.1}  Z {:.1}  ·  朝向 {:.0}°  俯仰 {:.0}°",
        p.x,
        p.y,
        p.z,
        cam.yaw.to_degrees().rem_euclid(360.0),
        cam.pitch.to_degrees()
    ) + &if cam.roll.abs() > 0.004 { format!("  倾斜 {:.0}°", cam.roll.to_degrees()) } else { String::new() };
    let now = js_sys::Date::now();
    let write = CAM_HUD.with(|h| {
        let mut h = h.borrow_mut();
        if h.0 != text {
            h.0 = text.clone();
            h.2 = true;
            set_text("stat-cam", &text);
        }
        if h.2 && now - h.1 >= 300.0 {
            h.1 = now;
            h.2 = false;
            true
        } else {
            false
        }
    });
    if write {
        let mut cam_param = format!("{:.2},{:.2},{:.2},{:.3},{:.3}", p.x, p.y, p.z, cam.yaw, cam.pitch);
        if cam.roll.abs() > 1e-4 {
            cam_param += &format!(",{:.3}", cam.roll);
        }
        dom::set_url_params(&[("level", level), ("cam", &cam_param)]);
    }
}

/// Local clock as fractional hours (the game drives Home with OnLocalTime).
fn local_hour() -> f32 {
    let d = js_sys::Date::new_0();
    d.get_hours() as f32 + d.get_minutes() as f32 / 60.0
}

fn show_time(hour: f32, local: bool) {
    let h = hour.rem_euclid(24.0);
    set_text("time-label", &format!("{:02}:{:02}", h as u32, ((h.fract()) * 60.0) as u32));
    let slider = input("time-slider");
    slider.set_value(&format!("{h:.2}"));
    let _ = by_id("time-local").set_attribute("aria-pressed", if local { "true" } else { "false" });
}

/// Apply a time of day (None = local clock) to the current level's environment.
pub fn apply_time(hour: Option<f32>) {
    let a = app();
    let mut a = a.borrow_mut();
    a.time_hour = hour;
    let h = hour.unwrap_or_else(local_hour);
    let App { env, payload, .. } = &mut *a;
    if let (Some(env), Some(p)) = (env.as_mut(), payload.as_ref()) {
        if p.time_profiles.len() == 3 {
            env.set_time(&p.time_profiles, Some(h));
        }
    }
    drop(a);
    show_time(h, hour.is_none());
}

/// 真实模式 on/off (button / G): drop a character at the camera position.
pub fn toggle_walk() {
    let on_ = {
        let a = app();
        let mut a = a.borrow_mut();
        a.cam.reset_bodycam();
        let on_ = if a.walker.is_some() {
            a.walker = None;
            false
        } else {
            let eye = a.cam.cam.position;
            let spawn = a.payload.as_ref().and_then(|p| p.spawn.map(|s| glam::Vec3::from(s.0)));
            let w = crate::walk::Walker::spawn(&a.collision, eye, spawn);
            a.walker = Some(w);
            true
        };
        on_
    };
    let _ = by_id("btn-walk").set_attribute("aria-pressed", if on_ { "true" } else { "false" });
    let n = app().borrow().collision.triangle_count();
    set_text("status-msg", &if on_ { format!("真实模式：WASD 走，Shift 跑，空格跳，G 退出（碰撞三角形 {n}）") } else { "已退出真实模式".to_string() });
}

/// T: Q/E turn the view ↔ Q/E move down/up (persisted).
pub fn toggle_qe() {
    let rotate = {
        let a = app();
        let mut a = a.borrow_mut();
        a.cam.qe_rotate = !a.cam.qe_rotate;
        a.cam.qe_rotate
    };
    local_set("sky.qeRotate", if rotate { "1" } else { "0" });
    update_qe_hint(rotate);
    set_text("status-msg", if rotate { "Q / E：倾斜镜头，R 回正（T 切换为升降）" } else { "Q / E：升降（T 切换为倾斜镜头）" });
}

/// R: level the camera (clear the Q/E tilt).
pub fn level_roll() {
    app().borrow_mut().cam.cam.roll = 0.0;
    set_text("status-msg", "镜头已回正");
}

pub fn update_qe_hint(rotate: bool) {
    if let Some(el) = dom::document().get_element_by_id("hint-qe") {
        el.set_text_content(Some(if rotate { "倾斜" } else { "升降" }));
        let _ = el.set_attribute("data-en", if rotate { "Tilt" } else { "Up/down" });
    }
}
