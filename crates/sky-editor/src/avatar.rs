//! Sky Kid assembly for the wardrobe (worker side): OutfitDefs items → mesh instances drawn with
//! the official Avatar* shaders, plus the ground-state action pack that poses them.

use serde_json::Value;
use sky_core::{Error, Result, ResultExt};
use sky_formats::animpack;
use sky_formats::level::{LodParams, MeshInstance, ParamValue, ShaderParam};
use sky_render::payload::AvatarData;

use crate::vfs::Vfs;

/// Default look: classic shorts plus each slot's default part (slots whose default is
/// "Outfit_None" are left empty).
const DEFAULT_BODY: &str = "CharSkyKid_Body_ClassicShortPants";
const DEFAULT_SLOTS: &[&str] = &["hair", "mask", "wing"];
pub const STANCE_PACK: &str = "CharKidAnimGroundState";
/// Kid meshes are authored about 14 units tall; the in-game kid is about 1.2 m.
pub const SCALE: f32 = 0.085;
const STANCE_CLIP: &str = "idleStandNeutral";

fn tex(uniform: &str, name: &str) -> ShaderParam {
    ShaderParam { uniform: uniform.into(), value: ParamValue::Texture(name.into()) }
}

/// One worn part as a level mesh instance.
pub fn part(item: &Value, index: usize, transform: [f32; 16]) -> Option<MeshInstance> {
    let mesh = item["mesh"].as_str().filter(|m| !m.is_empty() && *m != "Outfit_None")?;
    let shader = item["shader"].as_str().unwrap_or("Avatar");
    let mut params = Vec::new();
    if let Some(t) = item["diffuseTex"].as_str().filter(|t| !t.is_empty()) { params.push(tex("u_diffuse1Tex", t)); }
    if let Some(t) = item["attribTex"].as_str().filter(|t| !t.is_empty()) { params.push(tex("u_attribTex", t)); }
    if let Some(t) = item["normTex"].as_str().filter(|t| !t.is_empty()) { params.push(tex("u_normTex", t)); }
    // Emissive regions of the attrib texture (eyes, glowing trims) are scaled by this.
    params.push(ShaderParam { uniform: "u_emissionScale".into(), value: ParamValue::Vec4([1.0, 1.0, 1.0, 1.0]) });
    // Capes discard pixels whose wear exceeds the integrity: an intact cape is 1.
    params.push(ShaderParam { uniform: "u_capeIntegrity".into(), value: ParamValue::Vec4([1.0, 1.0, 1.0, 1.0]) });
    // Tinted parts (classic capes etc.): OutfitDefs base_hsv = [H 0..360, S 0..100, V 0..100].
    if item["color_override"].as_bool() == Some(true) {
        if let Some(hsv) = item["base_hsv"].as_array().filter(|v| v.len() == 3) {
            let f = |i: usize| hsv[i].as_f64().unwrap_or(0.0) as f32;
            let [r, g, b] = hsv_to_rgb(f(0), f(1) / 100.0, f(2) / 100.0);
            params.push(ShaderParam { uniform: "u_diffuseColor".into(), value: ParamValue::Vec4([r, g, b, 1.0]) });
        }
    }
    Some(MeshInstance {
        // Out of the level's object range: these are not level objects.
        object: u32::MAX - index as u32,
        name: item["name"].as_str().unwrap_or(mesh).to_string(),
        resource: mesh.to_string(),
        shader: shader.to_string(),
        transform,
        enabled: true,
        render: true,
        material: 0,
        params,
        events: Vec::new(),
        motion: Vec::new(),
        lod: LodParams::default(),
    })
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(360.0)) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// The outfit: named items, or the default look when `items` is empty.
pub fn choose<'a>(defs: &'a [Value], items: &[String]) -> Vec<&'a Value> {
    let by_name = |n: &str| defs.iter().find(|d| d["name"].as_str() == Some(n));
    if !items.is_empty() {
        return items.iter().filter_map(|n| by_name(n)).collect();
    }
    let mut out: Vec<&Value> = by_name(DEFAULT_BODY).into_iter().collect();
    for slot in DEFAULT_SLOTS {
        if let Some(d) = defs.iter().find(|d| d["type"].as_str() == Some(slot) && d["isDefault"].as_bool() == Some(true)
            && d["mesh"].as_str().is_some_and(|m| m != "Outfit_None")) {
            out.push(d);
        }
    }
    out
}

pub async fn load(v: &Vfs, data_dir: &str, items: &[String], transform: [f32; 16]) -> Result<AvatarData> {
    let defs_path = format!("{data_dir}Resources/OutfitDefs.json");
    let text = v.read(&defs_path).await?;
    let defs: Vec<Value> = serde_json::from_slice(text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text))
        .map_err(|e| Error::invalid(e.to_string())).at(defs_path.clone())?;
    let parts: Vec<MeshInstance> = choose(&defs, items).into_iter().enumerate()
        .filter_map(|(i, d)| part(d, i, transform)).collect();
    if parts.is_empty() { return Err(Error::invalid("OutfitDefs 中没有可用的光崽部件")); }
    let pack_path = format!("{data_dir}Meshes/Bin/{STANCE_PACK}.animpack");
    let pack = animpack::parse(&v.read(&pack_path).await?).at(pack_path)?;
    let list_path = format!("{data_dir}Meshes/Bin/AnimationList.dat");
    let stance_frame = v.read(&list_path).await.ok()
        .and_then(|b| animpack::parse_list(&b).into_iter().find(|(p, _)| p == STANCE_PACK))
        .and_then(|(_, clips)| clips.into_iter().find(|c| c.name == STANCE_CLIP))
        .map_or(pack.first_frame, |c| c.first);
    Ok(AvatarData { parts, pack, stance_frame })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_outfit_skips_none_parts() {
        let defs: Vec<Value> = serde_json::from_str(r#"[
            {"name":"CharSkyKid_Body_ClassicShortPants","type":"body","mesh":"Body_ClassicShortPants","shader":"Avatar","diffuseTex":"CharRampAvatar","attribTex":"Attrib_General"},
            {"name":"CharSkyKid_Hair_A","type":"hair","mesh":"Hair_A","shader":"AvatarHairClipped","isDefault":true,"normTex":"HairNormal"},
            {"name":"CharSkyKid_Hat_None","type":"hat","mesh":"Outfit_None","isDefault":true},
            {"name":"CharSkyKid_Mask_None","type":"mask","mesh":"Outfit_None","isDefault":true}
        ]"#).unwrap();
        let chosen = choose(&defs, &[]);
        assert_eq!(chosen.iter().map(|d| d["name"].as_str().unwrap()).collect::<Vec<_>>(), ["CharSkyKid_Body_ClassicShortPants", "CharSkyKid_Hair_A"]);
        let p = part(chosen[1], 1, [0.0; 16]).unwrap();
        assert_eq!((p.resource.as_str(), p.shader.as_str()), ("Hair_A", "AvatarHairClipped"));
        assert!(p.params.iter().any(|q| q.uniform == "u_normTex"));
        assert!(part(&defs[2], 2, [0.0; 16]).is_none());
    }
}

// ======================= main thread: wardrobe state, outfit, actions =======================

use std::collections::HashMap;
use std::rc::Rc;
use glam::{Mat4, Quat, Vec3};
use sky_formats::animpack::AnimPack;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::app::{app, App};
use crate::protocol::{RequestBody, ResponseBody};

const FPS: f32 = 30.0;

/// One clip segment on a pack's global timeline; `hold` = loop segment of an Enter/Loop/Exit emote.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct Segment { pub f1: u32, pub f2: u32, #[serde(default)] pub hold: bool }

#[derive(Default)]
pub struct Playback { pub pack: String, pub seq: Vec<Segment>, pub idx: usize, pub t: f32, pub playing: bool }

#[derive(Default)]
pub struct AvatarState {
    pub spawn: Option<([f32; 3], [f32; 4])>,
    pub items: Vec<String>,
    pub packs: HashMap<String, Rc<AnimPack>>,
    pub play: Option<Playback>,
    pub looping: bool,
    /// Wardrobe key light (drawn through the editor light tiles the Avatar shaders sample).
    pub light: Option<sky_render::light_tiles::EditorLight>,
    /// Renderer switches saved while the wardrobe backdrop is on.
    saved: Option<([bool; 7], bool, bool)>,
}

fn data_dir(a: &App) -> Option<String> {
    let path = a.index.as_ref()?.mesh_path("Body_ClassicPants")?;
    path.find("Meshes/Bin/").map(|at| path[..at].to_string())
}

fn placement(a: &App) -> ([f32; 3], [f32; 4]) {
    a.avatar.spawn.unwrap_or_else(|| {
        let c = a.cam.cam.position;
        ([c.x, c.y - 1.5, c.z - 3.0], [0.0, 0.0, 0.0, 1.0])
    })
}

pub fn part_transform(a: &App) -> [f32; 16] {
    let (p, q) = placement(a);
    Mat4::from_scale_rotation_translation(Vec3::splat(SCALE), Quat::from_array(q), Vec3::from(p)).to_cols_array()
}

/// Load programs, meshes and textures the level does not have yet (after an outfit change).
async fn load_missing(generation: u32) {
    let (pool, jobs, meshes, textures) = {
        let a = app();
        let a = a.borrow();
        let (Some(idx), Some(level), Some(entry)) = (a.index.as_ref(), a.level.as_ref(), a.level_entry.as_ref()) else { return };
        let variant = a.sem["shaderVariant"].as_str().unwrap_or("13f").to_string();
        let legacy = entry.is_legacy();
        let mut shaders: Vec<String> = level.batches.iter().filter(|b| !b.instances.is_empty()).map(|b| b.shader.clone()).collect();
        shaders.sort();
        shaders.dedup();
        let jobs: Vec<RequestBody> = shaders.into_iter().filter(|s| !s.is_empty() && !a.programs.contains_key(s)).filter_map(|name| {
            let v = idx.shader_for_level(&name, &variant, legacy)?;
            Some(RequestBody::TranslateProgram { name: name.clone(), vs: v.vs.clone()?, fs: v.fs.clone()?, reflection: v.reflection.clone() })
        }).collect();
        let meshes: Vec<(String, String)> = level.pending_meshes().into_iter()
            .filter_map(|k| idx.mesh_path_in_context(&k, &entry.dir).map(|p| (k.clone(), p.clone()))).collect();
        let textures: Vec<(String, String)> = level.wanted_textures().into_iter()
            .filter_map(|n| idx.texture_path_in_context(&n, &entry.dir).map(|p| (n.clone(), p.clone()))).collect();
        (a.pool.clone(), jobs, meshes, textures)
    };
    let programs = futures::future::join_all(jobs.into_iter().map(|j| pool.request(j))).await;
    let meshes = futures::future::join_all(meshes.into_iter().map(|(key, path)| pool.request(RequestBody::LoadMesh { key, path }))).await;
    let textures = futures::future::join_all(textures.into_iter().map(|(name, path)| pool.request(RequestBody::LoadTexture { name, path }))).await;
    if !crate::app::still_current(generation) { return; }
    let state = app();
    let mut a = state.borrow_mut();
    let gl = a.gl.clone();
    for r in programs {
        if let ResponseBody::Program { name, program } = r {
            match sky_render::official::GlProgram::build(&gl, &name, &program) {
                Ok(p) => { a.programs.insert(name, p); }
                Err(e) => a.program_errors.push(e),
            }
        }
    }
    let App { renderer, level, .. } = &mut *a;
    let Some(level) = level.as_mut() else { return };
    for r in meshes { if let ResponseBody::Mesh(m) = r { renderer.add_mesh(&gl, level, &m); } }
    for r in textures { if let ResponseBody::Texture(t) = r { let _ = renderer.add_texture(&gl, level, &t); } }
}

/// Dress the kid (empty = default look). Adds the kid to the current level when absent.
pub async fn set_outfit(items: Vec<String>) -> std::result::Result<(), String> {
    let (pool, dir, transform, generation) = {
        let a = app();
        let a = a.borrow();
        if a.level.is_none() { return Err("请先打开一张地图".into()); }
        (a.pool.clone(), data_dir(&a).ok_or("找不到游戏 Data 目录")?, part_transform(&a), a.generation)
    };
    let data = match pool.request(RequestBody::LoadAvatar { data_dir: dir, items: items.clone(), transform }).await {
        ResponseBody::Avatar(d) => d,
        ResponseBody::Failed(e) => return Err(e.to_string()),
        _ => return Err("光崽加载失败".into()),
    };
    if !crate::app::still_current(generation) { return Ok(()); }
    {
        let state = app();
        let mut a = state.borrow_mut();
        let gl = a.gl.clone();
        let legacy = a.level_entry.as_ref().is_some_and(|e| e.is_legacy());
        let groups = a.index.as_ref().map(|i| i.shader_groups_for_level(legacy)).unwrap_or_default();
        let pack = a.avatar.packs.entry(STANCE_PACK.into()).or_insert_with(|| Rc::new(data.pack.clone())).clone();
        a.avatar.items = items;
        let App { renderer, level, avatar, .. } = &mut *a;
        let Some(level) = level.as_mut() else { return Ok(()) };
        renderer.set_avatar_parts(&gl, level, &data.parts, &groups);
        if level.avatar.is_none() {
            level.avatar = Some(sky_render::preview::AvatarPose::new(pack, data.stance_frame as f32));
            avatar.play = Some(Playback { pack: STANCE_PACK.into(), seq: vec![Segment { f1: data.stance_frame, f2: data.stance_frame, hold: false }], idx: 0, t: 0.0, playing: false });
        }
    }
    load_missing(generation).await;
    Ok(())
}

async fn ensure_pack(name: &str) -> std::result::Result<Rc<AnimPack>, String> {
    if let Some(p) = app().borrow().avatar.packs.get(name) { return Ok(p.clone()); }
    let (pool, dir) = {
        let a = app();
        let a = a.borrow();
        (a.pool.clone(), data_dir(&a).ok_or("找不到游戏 Data 目录")?)
    };
    match pool.request(RequestBody::LoadAnimPack { path: format!("{dir}Meshes/Bin/{name}.animpack") }).await {
        ResponseBody::AnimPack(p) => {
            let p = Rc::new(*p);
            app().borrow_mut().avatar.packs.insert(name.to_string(), p.clone());
            Ok(p)
        }
        ResponseBody::Failed(e) => Err(e.to_string()),
        _ => Err("动作包加载失败".into()),
    }
}

pub async fn play(pack: String, seq: Vec<Segment>) -> std::result::Result<(), String> {
    if seq.is_empty() { return Err("动作为空".into()); }
    let p = ensure_pack(&pack).await?;
    let state = app();
    let mut a = state.borrow_mut();
    a.avatar.play = Some(Playback { pack, seq, idx: 0, t: 0.0, playing: true });
    if let Some(level) = a.level.as_mut() {
        if level.avatar.as_ref().is_some_and(|pose| !Rc::ptr_eq(&pose.pack, &p)) {
            level.avatar = Some(sky_render::preview::AvatarPose::new(p, 0.0));
        }
    }
    Ok(())
}

/// Advance playback (once per frame) and pose the kid.
pub fn tick(a: &mut App, dt: f32) {
    let looping = a.avatar.looping;
    let Some(pb) = a.avatar.play.as_mut() else { return };
    if pb.playing && !pb.seq.is_empty() {
        pb.t += dt;
        let seg = pb.seq[pb.idx];
        let len = (seg.f2 - seg.f1 + 1) as f32 / FPS;
        if pb.t >= len {
            if seg.hold && looping { pb.t %= len.max(1e-3); }
            else if pb.idx + 1 < pb.seq.len() { pb.idx += 1; pb.t = 0.0; }
            else if looping { pb.idx = pb.seq.iter().position(|s| s.hold).unwrap_or(0); pb.t = 0.0; }
            else { pb.t = len - 1e-3; pb.playing = false; }
        }
    }
    let Some(seg) = pb.seq.get(pb.idx).copied() else { return };
    let frame = (seg.f1 as f32 + (pb.t * FPS).floor()).min(seg.f2 as f32);
    if let Some(pose) = a.level.as_mut().and_then(|l| l.avatar.as_mut()) { pose.frame = frame; }
}

/// Frame the kid: camera in front of it, slightly above, looking at the chest.
pub fn focus(a: &mut App) {
    let (p, q) = placement(a);
    let p = Vec3::from(p);
    let forward = Quat::from_array(q) * Vec3::Z;
    let forward = Vec3::new(forward.x, 0.0, forward.z).try_normalize().unwrap_or(Vec3::Z);
    // Kid meshes face local -Z: stand on that side of the kid.
    a.cam.cam.position = p - forward * 3.2 + Vec3::Y * 1.3;
    a.cam.cam.look_at(p + Vec3::Y * 0.65);
}

/// Stances + emotes with icons for the action bar.
pub async fn action_bar_json(v: &Vfs, data_dir: &str) -> Result<String> {
    use sky_formats::actionbar;
    let atlas = v.read(&format!("{data_dir}Resources/UIPackedAtlas.lua")).await?;
    let icons = actionbar::parse_icons(&String::from_utf8_lossy(&atlas));
    let list = animpack::parse_list(&v.read(&format!("{data_dir}Meshes/Bin/AnimationList.dat")).await?);
    let bar = actionbar::build(&icons, &list);
    let icon = |i: &actionbar::Icon| serde_json::json!({ "name": i.name, "image": i.image, "uv": i.uv });
    let clip = |c: &actionbar::ClipRef| serde_json::json!({ "pack": c.pack, "name": c.clip.name, "f1": c.clip.first, "f2": c.clip.last, "hold": c.part == "Loop" });
    let json = serde_json::json!({
        "stances": bar.stances.iter().map(|s| serde_json::json!({ "icon": icon(&s.icon), "clip": clip(&s.clip) })).collect::<Vec<_>>(),
        "emotes": bar.emotes.iter().map(|e| serde_json::json!({ "icon": icon(&e.icon), "base": e.base,
            "tiers": e.tiers.iter().map(|t| t.iter().map(clip).collect::<Vec<_>>()).collect::<Vec<_>>() })).collect::<Vec<_>>(),
    });
    Ok(json.to_string())
}

// ----------------------------- exports for the wardrobe UI -----------------------------

#[wasm_bindgen]
pub async fn avatar_outfit(items_json: String) -> std::result::Result<(), JsValue> {
    let items: Vec<String> = serde_json::from_str(&items_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    set_outfit(items).await.map_err(|e| JsValue::from_str(&e))
}

/// `{ "pack": "...", "seq": [{ "f1": n, "f2": n, "hold": bool }] }`
#[wasm_bindgen]
pub async fn avatar_play(json: String) -> std::result::Result<(), JsValue> {
    #[derive(serde::Deserialize)]
    struct Req { pack: String, seq: Vec<Segment> }
    let r: Req = serde_json::from_str(&json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    play(r.pack, r.seq).await.map_err(|e| JsValue::from_str(&e))
}

#[wasm_bindgen]
pub fn avatar_set_playing(playing: bool) {
    let state = app();
    let mut a = state.borrow_mut();
    if let Some(pb) = a.avatar.play.as_mut() {
        if playing && !pb.playing && pb.idx + 1 == pb.seq.len() {
            let s = pb.seq[pb.idx];
            if pb.t >= (s.f2 - s.f1) as f32 / FPS { pb.idx = 0; pb.t = 0.0; }
        }
        pb.playing = playing;
    }
}

#[wasm_bindgen]
pub fn avatar_set_looping(looping: bool) { app().borrow_mut().avatar.looping = looping; }

/// `{ "active": bool, "playing": bool, "looping": bool, "items": [...] }`
#[wasm_bindgen]
pub fn avatar_state() -> String {
    let a = app();
    let a = a.borrow();
    serde_json::json!({
        "active": a.level.as_ref().is_some_and(|l| l.avatar.is_some()),
        "playing": a.avatar.play.as_ref().is_some_and(|p| p.playing),
        "looping": a.avatar.looping,
        "items": a.avatar.items,
    }).to_string()
}

#[wasm_bindgen]
pub fn avatar_focus() { focus(&mut app().borrow_mut()); }

#[wasm_bindgen]
pub async fn avatar_actionbar() -> std::result::Result<String, JsValue> {
    let (pool, dir) = {
        let a = app();
        let a = a.borrow();
        (a.pool.clone(), data_dir(&a))
    };
    let dir = dir.ok_or_else(|| JsValue::from_str("找不到游戏 Data 目录"))?;
    match pool.request(RequestBody::LoadActionBar { data_dir: dir }).await {
        ResponseBody::Json(s) => Ok(s),
        ResponseBody::Failed(e) => Err(JsValue::from_str(&e.to_string())),
        _ => Err(JsValue::from_str("动作栏加载失败")),
    }
}

/// Asset-relative `…/Data/` path, so the page can fetch OutfitDefs.json and atlases via /__assets/.
#[wasm_bindgen]
pub fn avatar_data_dir() -> String { data_dir(&app().borrow()).unwrap_or_default() }


/// Kid chest point (light orbit / camera target).
fn center(a: &App) -> Vec3 { Vec3::from(placement(a).0) + Vec3::Y * 0.62 }

fn canvas_size() -> (f32, f32) {
    crate::dom::document().get_element_by_id("canvas")
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        .map_or((1.0, 1.0), |c| (c.client_width().max(1) as f32, c.client_height().max(1) as f32))
}

/// Wardrobe backdrop: only the kid and the official sky/atmosphere (terrain, cloud sea,
/// level models, candles and vegetation hidden); restores the previous switches when off.
#[wasm_bindgen]
pub fn avatar_set_backdrop(on: bool) {
    use sky_render::preview::Layer;
    let state = app();
    let mut a = state.borrow_mut();
    if on {
        if a.avatar.saved.is_none() {
            let saved = (a.renderer.layer_visible, a.renderer.show_candles, a.show_vegetation);
            a.avatar.saved = Some(saved);
        }
        a.renderer.layer_visible[Layer::Terrain as usize] = false;
        a.renderer.layer_visible[Layer::Clouds as usize] = false;
        a.renderer.show_candles = false;
        a.show_vegetation = false;
        a.renderer.avatar_only = true;
    } else if let Some((layers, candles, vegetation)) = a.avatar.saved.take() {
        a.renderer.layer_visible = layers;
        a.renderer.show_candles = candles;
        a.show_vegetation = vegetation;
        a.renderer.avatar_only = false;
    }
    if let Some(level) = a.level.as_ref() { level.invalidate_occlusion(&a.gl.clone()); }
}

#[wasm_bindgen]
pub fn avatar_center() -> Vec<f32> { center(&app().borrow()).to_array().to_vec() }

/// World point → CSS pixels on the 3D canvas; empty when behind the camera.
#[wasm_bindgen]
pub fn avatar_project(x: f32, y: f32, z: f32) -> Vec<f32> {
    let a = app();
    let a = a.borrow();
    let cam = &a.cam.cam;
    let p = Vec3::new(x, y, z);
    if (p - cam.position).dot(cam.forward()) <= 0.05 { return Vec::new(); }
    let q = cam.view_proj_gl().project_point3(p);
    let (w, h) = canvas_size();
    vec![(q.x * 0.5 + 0.5) * w, (0.5 - q.y * 0.5) * h]
}

/// CSS pixels on the 3D canvas → [origin xyz, direction xyz].
#[wasm_bindgen]
pub fn avatar_ray(sx: f32, sy: f32) -> Vec<f32> {
    let a = app();
    let a = a.borrow();
    let (w, h) = canvas_size();
    let d = a.cam.cam.ray(sx / w * 2.0 - 1.0, 1.0 - sy / h * 2.0);
    let o = a.cam.cam.position;
    vec![o.x, o.y, o.z, d.x, d.y, d.z]
}

/// Linear RGB 0..1, intensity, radius in metres. `intensity <= 0` removes the light.
#[wasm_bindgen]
pub fn avatar_set_light(x: f32, y: f32, z: f32, r: f32, g: f32, b: f32, intensity: f32, radius: f32) {
    app().borrow_mut().avatar.light = (intensity > 0.0).then_some(sky_render::light_tiles::EditorLight {
        position: [x, y, z], color: [r, g, b], intensity, radius,
    });
}
