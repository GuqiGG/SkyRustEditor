//! Sky Editor wasm entry points.
//!
//! One binary, two entries: `main_start` (UI thread) and `worker_start`
//! (parsing/decoding workers). See `docs/ARCHITECTURE.md`.

pub mod app;
pub mod dom;
pub mod persist;
pub mod pool;
pub mod protocol;
pub mod vfs;
pub mod viewport;
pub mod worker;
mod avatar;
mod candles;
mod vegetation;
mod motes;
mod krill;
mod winged_light;
mod walk;
mod watermark;
mod travel;
mod placement;
mod clipboard;
mod edit_assets;
mod import_assets;
mod model_import;
mod edit_ghost;
mod edit_material;
mod edit_thumbnails;
mod edit_travel;
pub mod region_overlay;

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn main_start() {
    console_error_panic_hook::set_once();
    if let Err(e) = app::start() {
        dom::document().body().unwrap().set_text_content(Some(&format!("无法启动编辑器：{e}")));
    }
}

#[wasm_bindgen]
pub fn worker_start() {
    console_error_panic_hook::set_once();
    worker::start();
}

/// Camera for the keyframe timeline (web/camtrack.js): [x, y, z, yaw, pitch, roll].
#[wasm_bindgen]
pub fn cam_get() -> Vec<f32> {
    let a = app::app();
    let a = a.borrow();
    let c = &a.cam.cam;
    vec![c.position.x, c.position.y, c.position.z, c.yaw, c.pitch, c.roll]
}

/// Place the camera (timeline playback / scrubbing). Cancels any fly-to
/// animation and pending dolly so the free camera does not fight it.
#[wasm_bindgen]
pub fn cam_set(x: f32, y: f32, z: f32, yaw: f32, pitch: f32, roll: f32) {
    let a = app::app();
    let mut a = a.borrow_mut();
    a.cam.place(glam::Vec3::new(x, y, z), yaw, pitch, if roll.is_finite() { roll } else { 0.0 });
    a.cam.timeline_pose = true;
}

/// Vertical field of view in degrees.
#[wasm_bindgen]
pub fn cam_fov_get() -> f32 {
    app::app().borrow().cam.cam.fov_y.to_degrees()
}

#[wasm_bindgen]
pub fn cam_fov_set(deg: f32) {
    if deg.is_finite() {
        app::app().borrow_mut().cam.cam.fov_y = deg.clamp(5.0, 150.0).to_radians();
    }
}

/// Scene animation clock in seconds (water, clouds, animated models).
#[wasm_bindgen]
pub fn clock_now() -> f64 {
    let fixed = viewport::FIXED_CLOCK.with(|c| c.get());
    if fixed >= 0.0 { fixed } else { (dom::now_ms() - app::app().borrow().started_at) / 1000.0 }
}

/// Pin the scene clock (frame-exact video export); negative releases it.
#[wasm_bindgen]
pub fn clock_fix(t: f64) {
    viewport::FIXED_CLOCK.with(|c| c.set(t));
}

/// Name of the open level (export file names).
#[wasm_bindgen]
pub fn level_name() -> String {
    app::app().borrow().level_entry.as_ref().map(|l| l.name.clone()).unwrap_or_default()
}
