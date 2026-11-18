//! Viewport input, camera control and the render loop.
//!
//! Controls: W A S D move, Q/E down/up, Shift ×4 speed, hold right mouse to
//! look (mouse right → look right, mouse up → look up), wheel dolly toward
//! the cursor (animated, stackable, interruptible), left click selects,
//! F frames the selection, Esc clears it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use glam::Vec3;
use sky_render::camera::Camera;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{HtmlCanvasElement, KeyboardEvent, PointerEvent, WheelEvent};

use crate::app::{self, app};
use crate::dom::*;

const LOOK_SENS: f32 = 0.0025;
const DOLLY_RATE: f32 = 14.0; // 1/s, exponential approach
const FLY_TIME: f32 = 0.45; // s

thread_local! {
    static OM_MODE: std::cell::Cell<u8> = std::cell::Cell::new(crate::dom::url_param("om").and_then(|v| v.bytes().next()).unwrap_or(b'a'));
    static OCEAN_LOGGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Fly {
    from: Vec3,
    to: Vec3,
    from_yaw: f32,
    to_yaw: f32,
    from_pitch: f32,
    to_pitch: f32,
    t: f32,
}

pub struct CameraCtl {
    pub cam: Camera,
    keys: HashSet<String>,
    pub looking: bool,
    dolly: Vec3,
    fly: Option<Fly>,
    center: Vec3,
    diag: f32,
    /// Q/E turn the view left/right (true) or move down/up (false); T toggles.
    pub qe_rotate: bool,
}

impl Default for CameraCtl {
    fn default() -> Self {
        Self { cam: Camera::default(), keys: HashSet::new(), looking: false, dolly: Vec3::ZERO, fly: None, center: Vec3::ZERO, diag: 500.0,
            qe_rotate: crate::dom::local_get("sky.qeRotate").as_deref() != Some("0") }
    }
}

fn ease(t: f32) -> f32 {
    // ease-in-out cubic
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut d = (b - a) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    a + d * t
}

impl CameraCtl {
    pub fn frame_level(&mut self, min: Vec3, max: Vec3, _has_terrain: bool) {
        self.center = (min + max) * 0.5;
        self.diag = (max - min).length().max(50.0);
        self.cam.far = (self.diag * 3.0).max(2000.0);
        self.cam.near = (self.diag * 0.0002).clamp(0.1, 1.0);
        self.cam.position = self.center + Vec3::new(0.0, self.diag * 0.22, self.diag * 0.32);
        self.cam.look_at(self.center);
        self.dolly = Vec3::ZERO;
        self.fly = None;
    }

    /// Stand behind and above a spawn marker, looking along its facing.
    pub fn start_at(&mut self, pos: Vec3, rot: glam::Quat) {
        let mut fwd = rot * Vec3::Z;
        fwd.y = 0.0;
        let fwd = fwd.try_normalize().unwrap_or(Vec3::NEG_Z);
        self.cam.position = pos - fwd * 14.0 + Vec3::Y * 6.0;
        self.cam.look_at(pos + fwd * 30.0 + Vec3::Y * 2.0);
    }

    /// Whole-scene extent (including skyboxes) only widens the far plane.
    pub fn set_scene_extent(&mut self, min: Vec3, max: Vec3) {
        let far_needed = (max - min).length() * 1.5;
        self.cam.far = self.cam.far.max(far_needed).min(60000.0);
    }

    pub fn fly_to_bounds(&mut self, lo: Vec3, hi: Vec3) {
        let c = (lo + hi) * 0.5;
        let r = ((hi - lo).length() * 0.5).max(1.0);
        let dist = r / (self.cam.fov_y * 0.5).tan() * 1.2;
        let dir = self.cam.forward();
        let to = c - dir * dist;
        let mut probe = self.cam;
        probe.position = to;
        probe.look_at(c);
        self.fly = Some(Fly { from: self.cam.position, to, from_yaw: self.cam.yaw, to_yaw: probe.yaw, from_pitch: self.cam.pitch, to_pitch: probe.pitch, t: 0.0 });
        self.dolly = Vec3::ZERO;
    }

    fn move_speed(&self) -> f32 {
        let base = (self.diag * 0.04).clamp(6.0, 120.0);
        if self.keys.contains("ShiftLeft") || self.keys.contains("ShiftRight") {
            base * 4.0
        } else {
            base
        }
    }

    /// Dolly along the direction the camera faces.
    pub fn on_wheel(&mut self, delta_y: f32, _ndc_x: f32, _ndc_y: f32) {
        let dir = self.cam.forward();
        let reference = (self.cam.position - self.center).length().clamp(4.0, self.diag);
        let notches = (-delta_y / 100.0).clamp(-4.0, 4.0);
        let step = reference * 0.14 * notches;
        self.dolly += dir * step;
        self.fly = None;
    }

    pub fn on_look(&mut self, dx: f32, dy: f32) {
        // Drag in screen space: undo the bank so dragging right still turns
        // towards the screen's right edge when the view is tilted.
        let (s, c) = self.cam.roll.sin_cos();
        let (dx, dy) = (dx * c - dy * s, dx * s + dy * c);
        self.cam.yaw += dx * LOOK_SENS;
        self.cam.pitch = (self.cam.pitch - dy * LOOK_SENS).clamp(-1.55, 1.55);
        self.fly = None;
    }

    /// Put the camera at an exact pose (keyframe timeline).
    pub fn place(&mut self, pos: Vec3, yaw: f32, pitch: f32, roll: f32) {
        self.cam.position = pos;
        self.cam.roll = roll;
        self.cam.yaw = yaw;
        self.cam.pitch = pitch;
        self.fly = None;
        self.dolly = Vec3::ZERO;
    }

    /// Q/E tilt (when `qe_rotate`): bank the camera ~45°/s (Shift doubles),
    /// Q leans left, E right; R levels it. Returns true while tilting.
    fn turn(&mut self, dt: f32) -> bool {
        if !self.qe_rotate {
            return false;
        }
        let k = |c: &str| self.keys.contains(c);
        let dir = (k("KeyE") as i32 - k("KeyQ") as i32) as f32;
        if dir == 0.0 {
            return false;
        }
        let fast = if k("ShiftLeft") || k("ShiftRight") { 2.0 } else { 1.0 };
        let pi = std::f32::consts::PI;
        self.cam.roll = (self.cam.roll + dir * 0.8 * fast * dt + pi).rem_euclid(std::f32::consts::TAU) - pi;
        self.fly = None;
        true
    }

    /// Walk mode (真实模式): WASD relative to the view heading, Shift runs,
    /// Space jumps; the camera sits at the character's eye.
    pub fn update_walk(&mut self, dt: f32, world: &crate::walk::CollisionWorld, walker: &mut crate::walk::Walker) {
        self.turn(dt);
        let k = |c: &str| self.keys.contains(c);
        let fwd = { let f = self.cam.forward(); Vec3::new(f.x, 0.0, f.z).normalize_or_zero() };
        let right = self.cam.right();
        let mut wish = Vec3::ZERO;
        if k("KeyW") { wish += fwd; }
        if k("KeyS") { wish -= fwd; }
        if k("KeyD") { wish += right; }
        if k("KeyA") { wish -= right; }
        let wish = wish.normalize_or_zero();
        walker.step(world, wish, k("ShiftLeft") || k("ShiftRight"), k("Space"), dt);
        self.cam.position = walker.eye();
        self.fly = None;
        self.dolly = Vec3::ZERO;
    }

    /// Returns true while anything is animating.
    pub fn update(&mut self, dt: f32) -> bool {
        let mut active = false;
        let turned = self.turn(dt);
        let mut mv = Vec3::ZERO;
        let k = |c: &str| self.keys.contains(c);
        if k("KeyW") {
            mv += self.cam.forward();
        }
        if k("KeyS") {
            mv -= self.cam.forward();
        }
        if k("KeyD") {
            mv += self.cam.right();
        }
        if k("KeyA") {
            mv -= self.cam.right();
        }
        if turned {
            active = true;
        } else if !self.qe_rotate {
            if k("KeyE") {
                mv += Vec3::Y;
            }
            if k("KeyQ") {
                mv -= Vec3::Y;
            }
        }
        if mv != Vec3::ZERO {
            self.cam.position += mv.normalize() * self.move_speed() * dt;
            self.fly = None;
            active = true;
        }
        if self.dolly.length_squared() > 1e-6 {
            let f = 1.0 - (-DOLLY_RATE * dt).exp();
            let step = self.dolly * f;
            self.cam.position += step;
            self.dolly -= step;
            if self.dolly.length() < 0.001 {
                self.dolly = Vec3::ZERO;
            }
            active = true;
        }
        if let Some(fl) = &mut self.fly {
            fl.t = (fl.t + dt / FLY_TIME).min(1.0);
            let e = ease(fl.t);
            self.cam.position = fl.from.lerp(fl.to, e);
            self.cam.yaw = lerp_angle(fl.from_yaw, fl.to_yaw, e);
            self.cam.pitch = fl.from_pitch + (fl.to_pitch - fl.from_pitch) * e;
            if fl.t >= 1.0 {
                self.fly = None;
            }
            active = true;
        }
        active
    }
}

fn typing(e: &KeyboardEvent) -> bool {
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .map(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
        .unwrap_or(false)
}

fn editor_visible() -> bool {
    !by_id("screen-editor").hidden()
}

pub fn wire(canvas: &HtmlCanvasElement) {
    let win: web_sys::EventTarget = window().into();
    on(&win, "keydown", |e: KeyboardEvent| {
        if typing(&e) || !editor_visible() || e.ctrl_key() || e.meta_key() || e.alt_key() {
            return;
        }
        let code = e.code();
        match code.as_str() {
            "KeyG" => app::toggle_walk(),
            "KeyT" => app::toggle_qe(),
            "KeyR" => app::level_roll(),
            "Space" if app().borrow().walker.is_some() => {
                app().borrow_mut().cam.keys.insert(code);
                e.prevent_default();
            }
            "KeyW" | "KeyA" | "KeyS" | "KeyD" | "KeyQ" | "KeyE" | "ShiftLeft" | "ShiftRight" => {
                app().borrow_mut().cam.keys.insert(code);
                e.prevent_default();
            }
            "KeyF" => app::focus_selected(),
            // F1: hide / show every floating panel (screenshot / immersive view).
            "F1" => {
                e.prevent_default();
                if let Some(ed) = crate::dom::document().get_element_by_id("screen-editor") {
                    let _ = ed.class_list().toggle("ui-hidden");
                }
            }
            "Escape" => app::select_object(None, false),
            _ => {}
        }
    });
    on(&win, "keyup", |e: KeyboardEvent| {
        app().borrow_mut().cam.keys.remove(&e.code());
    });
    on(&win, "blur", |_: web_sys::Event| app().borrow_mut().cam.keys.clear());

    let down_at: Rc<RefCell<Option<(f64, f64)>>> = Rc::new(RefCell::new(None));
    let c2 = canvas.clone();
    let d2 = down_at.clone();
    on(canvas, "pointerdown", move |e: PointerEvent| {
        let _ = c2.focus();
        match e.button() {
            2 => {
                app().borrow_mut().cam.looking = true;
                // Pointer lock keeps the cursor fixed (and hidden) while looking.
                if let Ok(f) = js_sys::Reflect::get(&c2, &"requestPointerLock".into()) {
                    if let Some(f) = f.dyn_ref::<js_sys::Function>() {
                        let _ = f.call0(&c2);
                    }
                }
                let _ = c2.set_pointer_capture(e.pointer_id());
                c2.class_list().add_1("looking").ok();
            }
            0 => *d2.borrow_mut() = Some((e.client_x() as f64, e.client_y() as f64)),
            _ => {}
        }
    });
    on(canvas, "pointermove", |e: PointerEvent| {
        let a = app();
        let mut a = a.borrow_mut();
        if a.cam.looking {
            a.cam.on_look(e.movement_x() as f32, e.movement_y() as f32);
        }
    });
    let c3 = canvas.clone();
    let d3 = down_at.clone();
    on(canvas, "pointerup", move |e: PointerEvent| {
        if e.button() == 2 {
            app().borrow_mut().cam.looking = false;
            let _ = c3.release_pointer_capture(e.pointer_id());
            c3.class_list().remove_1("looking").ok();
            document().exit_pointer_lock();
        }
        if e.button() == 0 {
            if let Some((x, y)) = d3.borrow_mut().take() {
                if (e.client_x() as f64 - x).abs() + (e.client_y() as f64 - y).abs() < 5.0 {
                    pick(&c3, e.offset_x() as f32, e.offset_y() as f32);
                }
            }
        }
    });
    // Esc (or the browser) can drop the lock: stop looking when that happens.
    on(&document(), "pointerlockchange", |_: web_sys::Event| {
        if document().pointer_lock_element().is_none() {
            app().borrow_mut().cam.looking = false;
            by_id("canvas").class_list().remove_1("looking").ok();
        }
    });
    on(canvas, "contextmenu", |e: web_sys::MouseEvent| e.prevent_default());
    let c4 = canvas.clone();
    on_active(canvas, "wheel", move |e: WheelEvent| {
        e.prevent_default();
        let w = c4.client_width().max(1) as f32;
        let h = c4.client_height().max(1) as f32;
        let nx = e.offset_x() as f32 / w * 2.0 - 1.0;
        let ny = 1.0 - e.offset_y() as f32 / h * 2.0;
        let dy = match e.delta_mode() {
            1 => e.delta_y() as f32 * 33.0,
            2 => e.delta_y() as f32 * 300.0,
            _ => e.delta_y() as f32,
        };
        app().borrow_mut().cam.on_wheel(dy, nx, ny);
    });
}

fn pick(canvas: &HtmlCanvasElement, x: f32, y: f32) {
    let hit = {
        let a = app();
        let a = a.borrow();
        let w = canvas.client_width().max(1) as f32;
        let h = canvas.client_height().max(1) as f32;
        let dir = a.cam.cam.ray(x / w * 2.0 - 1.0, 1.0 - y / h * 2.0);
        a.level.as_ref().and_then(|l| l.pick(a.cam.cam.position, dir, &a.renderer.batch_filter(l)))
    };
    app::select_instance(hit);
}

thread_local! {
    /// Scene clock override in seconds (video export steps it by exactly
    /// 1/fps per frame); negative = follow the wall clock.
    pub static FIXED_CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) };
    /// Camera and scene time of the previous displayed frame (motion blur).
    static PREV_CAM: std::cell::Cell<Option<(Camera, f32)>> = const { std::cell::Cell::new(None) };
}

/// 180° shutter: the exposure covers the last half of the frame interval.
const SHUTTER: f32 = 0.5;

/// Sub-frame cameras and scene times for real motion blur. The interval is
/// the scene-clock step, so frame-exact video export blurs exactly per frame.
/// One sample (no blur) when the camera is still, on a teleport, or when off.
fn shutter_samples(prev: Option<(Camera, f32)>, cam: Camera, time: f32, count: u32, diag: f32) -> Vec<(Camera, f32)> {
    let Some((prev, prev_time)) = prev.filter(|_| count > 1) else { return vec![(cam, time)] };
    let dt = time - prev_time;
    let moved = prev.position.distance(cam.position);
    let turned = (lerp_angle(prev.yaw, cam.yaw, 1.0) - prev.yaw).abs() + (cam.pitch - prev.pitch).abs();
    if !(dt > 0.0 && dt < 0.25) || (moved < 1e-4 && turned < 1e-5) || moved > diag.max(500.0) * 0.5 || turned > 1.5 {
        return vec![(cam, time)];
    }
    (0..count)
        .map(|i| {
            // u = 1 is now; the shutter opens at 1 − SHUTTER.
            let u = 1.0 - SHUTTER * (1.0 - (i as f32 + 0.5) / count as f32);
            let mut c = cam;
            c.position = prev.position.lerp(cam.position, u);
            c.yaw = lerp_angle(prev.yaw, cam.yaw, u);
            c.pitch = prev.pitch + (cam.pitch - prev.pitch) * u;
            c.fov_y = prev.fov_y + (cam.fov_y - prev.fov_y) * u;
            (c, time - dt * (1.0 - u))
        })
        .collect()
}

struct FrameStats {
    last: f64,
    acc_ms: f64,
    frames: u32,
    window_start: f64,
}

pub fn start_loop() {
    let f: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let g = f.clone();
    let stats = Rc::new(RefCell::new(FrameStats { last: now_ms(), acc_ms: 0.0, frames: 0, window_start: now_ms() }));
    *g.borrow_mut() = Some(Closure::new(move |_t: f64| {
        let now = now_ms();
        let dt = {
            let mut s = stats.borrow_mut();
            let dt = ((now - s.last) / 1000.0).clamp(0.0, 0.1) as f32;
            s.last = now;
            dt
        };
        if editor_visible() {
            let t0 = now_ms();
            let draw = {
                let a = app();
                let mut a = a.borrow_mut();
                let walking = {
                    let crate::app::App { cam, walker, collision, .. } = &mut *a;
                    match walker.as_mut() {
                        Some(w) => {
                            cam.update_walk(dt, collision, w);
                            true
                        }
                        None => false,
                    }
                };
                if walking || a.cam.update(dt) || a.cam.looking {
                    by_id("viewport-hint").class_list().add_1("gone").ok();
                }
                let canvas: HtmlCanvasElement = by_id("canvas").unchecked_into();
                // Render scale (settings, 50–200%): the canvas backing store is
                // rendered at this multiple of the display resolution and the
                // browser scales it to the element size (200% = 2×2 supersampling).
                let dpr = window().device_pixel_ratio().min(2.0) * a.render_scale as f64;
                let w = (canvas.client_width() as f64 * dpr).round().clamp(1.0, 8192.0) as u32;
                let h = (canvas.client_height() as f64 * dpr).round().clamp(1.0, 8192.0) as u32;
                if canvas.width() != w || canvas.height() != h {
                    canvas.set_width(w);
                    canvas.set_height(h);
                }
                a.cam.cam.aspect = w as f32 / h as f32;
                let cam = a.cam.cam;
                if let Some(p) = a.payload.as_ref() {
                    crate::app::update_markers(&p.markers, &cam, canvas.client_width() as f32, canvas.client_height() as f32);
                }
                if let (Some(_), Some(entry)) = (a.level.as_ref(), a.level_entry.as_ref()) {
                    crate::app::update_cam_hud(&cam, &entry.name);
                }
                let gl = a.gl.clone();
                let time = match FIXED_CLOCK.with(|c| c.get()) {
                    t if t >= 0.0 => t as f32,
                    _ => ((now - a.started_at) / 1000.0) as f32,
                };
                a.target.resize(&gl, w as i32, h as i32);
                if a.motion_blur > 0 && a.accum.is_none() && a.target.hdr {
                    match sky_render::motion_blur::Accum::new(&gl) {
                        Ok(acc) => a.accum = Some(acc),
                        Err(e) => {
                            crate::dom::log(&format!("motion blur: {e}"));
                            a.motion_blur = 0;
                        }
                    }
                }
                let samples = shutter_samples(PREV_CAM.with(|p| p.replace(Some((cam, time)))), cam, time, if a.target.hdr { a.motion_blur } else { 0 }, a.cam.diag);
                let sample_count = samples.len();
                let mut stats = None;
                for (sample_index, (cam, time)) in samples.into_iter().enumerate() {
                let a = &mut *a;
                a.target.bind(&gl);
                // Alpha 0 everywhere: FogUpsample reads opaque.w = 1 as "show over
                // clouds in front"; the scene passes mask alpha writes.
                gl.clear_color(0.051, 0.059, 0.071, 0.0);
                gl.clear_depth(0.0); // reversed Z: 0 = infinitely far
                gl.clear(web_sys::WebGl2RenderingContext::COLOR_BUFFER_BIT | web_sys::WebGl2RenderingContext::DEPTH_BUFFER_BIT);
                if let Some(env) = a.env.as_mut() {
                    env.set_camera(cam.position);
                }
                let crate::app::App { renderer, level, official_terrain, official_sky, official_clouds, official_models, foam, vegetation, show_vegetation, programs, frame_ubo, env, terrain_textures, black, white, cube, sem, target, payload, accum, .. } = &mut *a;
                if let Some(l) = level.as_mut() {
                    l.animate(&gl, time, &cam);
                }
                let sub_stats = level.as_ref().map(|level| {
                    let use_official = renderer.terrain_view == 0;
                    let mut ot = |c: &Camera| -> Option<(u32, u64)> {
                        let t = official_terrain.as_ref().filter(|_| use_official)?;
                        Some(t.draw(&gl, programs, frame_ubo, c, env.as_ref()?, time, (w as i32, h as i32), terrain_textures, black, cube, sem))
                    };
                    let mut os = |c: &Camera| -> Option<(u32, u64)> {
                        let s = official_sky.as_mut()?;
                        let p = programs.get(sky_render::sky::SKY_SHADER)?;
                        Some(s.draw(&gl, p, c, env.as_ref()?, time, (w as i32, h as i32), white))
                    };
                    let scene_fbo = target.fbo.clone();
                    // Shared by the cloud composite and the blended-layer setup.
                    let official_clouds = std::cell::RefCell::new(&mut *official_clouds);
                    let mut oc = |c: &Camera| -> Option<(u32, u64)> {
                        let mut guard = official_clouds.borrow_mut();
                        let clouds = guard.as_mut().filter(|_| use_official)?;
                        clouds.auto_exposure = OM_MODE.with(|_| crate::dom::url_param("ae").as_deref() != Some("0"));
                        clouds.probe_log = crate::dom::url_param("probe").is_some();
                        const OCEAN_ENABLED: bool = true;
                        let ocean = payload.as_ref().and_then(|p| p.ocean.as_ref()).filter(|_| OCEAN_ENABLED).map(|o| (o, &*terrain_textures, &*cube));
                        if ocean.is_none() && !OCEAN_LOGGED.with(|f| f.replace(true)) {
                            crate::dom::log(&format!("ocean: no SetOceanRender in payload (payload={})", payload.is_some()));
                        }
                        match clouds.draw(&gl, programs, c, env.as_ref()?, time, &scene_fbo, (w as i32, h as i32), black, ocean) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                crate::dom::log(&format!("clouds: {e}"));
                                None
                            }
                        }
                    };
                    // Scene alpha stays 0 (see the clear above); scene passes must not write it.
                    // Engine blended layer: begun after the opaque passes (see opaque_ready).
                    let alpha_fbo: std::cell::RefCell<Option<web_sys::WebGlFramebuffer>> = std::cell::RefCell::new(None);
                    // Refractive ice (MeshIceRefraction) samples a copy of the opaque scene colour.
                    let opaque_color: std::cell::RefCell<Option<web_sys::WebGlTexture>> = std::cell::RefCell::new(None);
                    let has_ice = level.batches.iter().any(|batch| batch.shader == sky_render::models::ICE);
                    let scene_fbo2 = target.fbo.clone();
                    let mut om = |c: &Camera, b: &sky_render::preview::Batch, only: Option<u32>| -> Option<(u32, u64)> {
                        if !use_official {
                            return None;
                        }
                        // Debug: ?om=0 disables official models, ?om=o opaque/decal only, ?om=t transparent only.
                        match OM_MODE.with(|m| m.get()) {
                            b'0' => return None,
                            b'o' if b.layer == sky_render::preview::Layer::Transparent => return None,
                            b't' if b.layer != sky_render::preview::Layer::Transparent => return None,
                            _ => {}
                        }
                        let light = payload.as_ref().map(|p| &p.mesh_light)?;
                        {
                            // BlendedDepth (MeshIceRefraction) composites the refracted opaque
                            // scene itself: it draws straight into the scene with depth, after
                            // the opaque copy, not into the blended layer.
                            let ice = b.shader == sky_render::models::ICE;
                            let blended = b.layer == sky_render::preview::Layer::Transparent && !ice;
                            if ice {
                                type G = web_sys::WebGl2RenderingContext;
                                gl.disable(G::BLEND);
                                gl.depth_mask(true);
                            }
                            let layer = alpha_fbo.borrow().clone().filter(|_| blended);
                            official_models.only_instance = only;
                            type G = web_sys::WebGl2RenderingContext;
                            let r = if let Some(f) = &layer {
                                // Engine blended layer (rtAlpha0/1): the shaders output straight
                                // (not premultiplied) colour, so both targets use ordinary alpha
                                // blending; FogUpsample divides by the accumulated alpha.
                                gl.bind_framebuffer(G::FRAMEBUFFER, Some(f));
                                gl.blend_func_separate(G::SRC_ALPHA, G::ONE_MINUS_SRC_ALPHA, G::ONE, G::ONE_MINUS_SRC_ALPHA);
                                let r = official_models.draw(&gl, level, b, programs, env.as_ref()?, c, time, w as f32, h as f32, terrain_textures, white, black, cube, light, &payload.as_ref()?.mesh_light_vertex, target.opaque_depth(), opaque_color.borrow().as_ref());
                                gl.draw_buffers(&js_sys::Array::of2(&G::COLOR_ATTACHMENT0.into(), &G::COLOR_ATTACHMENT1.into()));
                                gl.bind_framebuffer(G::FRAMEBUFFER, Some(&scene_fbo2));
                                gl.blend_func(G::SRC_ALPHA, G::ONE_MINUS_SRC_ALPHA);
                                gl.color_mask(true, true, true, false);
                                r
                            } else {
                                official_models.draw(&gl, level, b, programs, env.as_ref()?, c, time, w as f32, h as f32, terrain_textures, white, black, cube, light, &payload.as_ref()?.mesh_light_vertex, target.opaque_depth(), opaque_color.borrow().as_ref())
                            };
                            r
                        }
                    };
                    let s = renderer.draw(&gl, level, &cam, &mut os, &mut ot, &mut oc, &mut om, &mut |_c: &Camera| {
                        // Grass and flowers (official GrassBlade / Flower), opaque, before the depth copy.
                        if use_official && *show_vegetation {
                            if let (Some(plants), Some(environment)) = (vegetation.as_mut(), env.as_ref()) {
                                type G = web_sys::WebGl2RenderingContext;
                                let func = gl.get_parameter(G::DEPTH_FUNC).ok().and_then(|v| v.as_f64()).map(|v| v as u32);
                                plants.draw(&gl, programs, _c, environment, time, (w as i32, h as i32), terrain_textures, black);
                                if let Some(f) = func { gl.depth_func(f); }
                            }
                        }
                        target.capture_depth(&gl);
                        if use_official && has_ice {
                            *opaque_color.borrow_mut() = target.capture_color(&gl);
                        }
                        if use_official {
                            if let Some(clouds) = official_clouds.borrow_mut().as_mut() {
                                *alpha_fbo.borrow_mut() = clouds.begin_alpha_layer(&gl, (w as i32, h as i32), &target.depth);
                                // Shoreline foam (official OceanFoamLine) into the blended layer.
                                if let (Some(fm), Some(p), Some(env), Some(tex)) = (foam.as_mut(), programs.get(sky_render::foam::SHADER), env.as_ref(), terrain_textures.get(&sky_render::foam::IMAGE.to_ascii_lowercase())) {
                                    if alpha_fbo.borrow().is_some() {
                                        type G = web_sys::WebGl2RenderingContext;
                                        gl.enable(G::BLEND);
                                        gl.blend_func_separate(G::SRC_ALPHA, G::ONE_MINUS_SRC_ALPHA, G::ONE, G::ONE_MINUS_SRC_ALPHA);
                                        gl.depth_mask(false);
                                        gl.enable(G::DEPTH_TEST);
                                        let _ = fm.draw(&gl, p, env, _c, time, (w as f32, h as f32), tex, black);
                                    }
                                }
                                gl.bind_framebuffer(web_sys::WebGl2RenderingContext::FRAMEBUFFER, Some(&scene_fbo2));
                                gl.color_mask(true, true, true, false);
                            }
                        }
                    });
                    gl.color_mask(true, true, true, true);
                    s
                });
                stats = stats.or(sub_stats);
                if sample_count > 1 {
                    if let Some(acc) = accum.as_mut() {
                        if let Err(e) = acc.add(&gl, target, 1.0 / sample_count as f32, sample_index == 0) {
                            crate::dom::log(&format!("motion blur: {e}"));
                        } else if sample_index + 1 == sample_count {
                            acc.resolve(&gl, target);
                        }
                    }
                }
                }
                let crate::app::App { renderer, official_tonemap, bloom, programs, env, black, white, target, .. } = &mut *a;
                // Official bloom on the linear HDR scene, before the tonemap.
                if renderer.terrain_view == 0 {
                    if let (Some(pass), Some(environment)) = (bloom.as_mut(), env.as_ref()) {
                        if let Err(error) = pass.draw(&gl, programs, target, environment) {
                            crate::dom::log(&error);
                            bloom.take().unwrap().free(&gl);
                        }
                    }
                }
                // The official tonemap reads the HDR scene and writes the sRGB
                // texture the canvas shows. Without it, present() clamps and
                // encodes by hand (labelled in the UI).
                let tonemapped = match (official_tonemap.as_mut(), programs.get(sky_render::tonemap::TONEMAP_SHADER), env.as_ref()) {
                    (Some(t), Some(p), Some(env)) => {
                        target.bind_ldr(&gl);
                        gl.clear_color(0.0, 0.0, 0.0, 1.0);
                        gl.clear(web_sys::WebGl2RenderingContext::COLOR_BUFFER_BIT);
                        t.draw(&gl, p, &cam, env, time, (w as i32, h as i32), &target.color, white, black);
                        true
                    }
                    _ => false,
                };
                target.present(&gl, 1.0, tonemapped);
                stats
            };
            let cpu = now_ms() - t0;
            let mut s = stats.borrow_mut();
            s.acc_ms += cpu;
            s.frames += 1;
            if now - s.window_start > 500.0 {
                let fps = s.frames as f64 * 1000.0 / (now - s.window_start);
                set_text("stat-fps", &format!("{fps:.0} fps · CPU {:.1} ms", s.acc_ms / s.frames as f64));
                if let Some(st) = draw {
                    set_text("stat-draws", &format!("{} 次绘制", st.draw_calls));
                    set_text("stat-tris", &format!("{} 三角形", fmt_int(st.triangles)));
                }
                s.window_start = now;
                s.frames = 0;
                s.acc_ms = 0.0;
            }
        }
        window().request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref()).unwrap();
    }));
    window().request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref()).unwrap();
}
