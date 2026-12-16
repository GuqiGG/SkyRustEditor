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
use sky_render::camera::{BodycamMotion, Camera};
use sky_render::target::BodycamPass;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{HtmlCanvasElement, KeyboardEvent, PointerEvent, WheelEvent};

use crate::app::{self, app};
use crate::dom::*;

// Candle placements precede standalone Flame objects in the worker payload.
fn visible_flames(flames: &[[f32; 5]], show_candles: bool) -> &[[f32; 5]] {
    if show_candles { flames } else { &flames[flames.partition_point(|f| f[4] > 0.0)..] }
}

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
    bodycam_motion: BodycamMotion,
    pub timeline_pose: bool,
    keys: HashSet<String>,
    pub looking: bool,
    dolly: Vec3,
    flight_speed: f32,
    target_flight_speed: f32,
    fly: Option<Fly>,
    center: Vec3,
    diag: f32,
    /// Q/E turn the view left/right (true) or move down/up (false); T toggles.
    pub qe_rotate: bool,
}

impl Default for CameraCtl {
    fn default() -> Self {
        let speed = local_get("sky.flightSpeed")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
            .clamp(0.1, 10.0);
        Self { cam: Camera::default(), bodycam_motion: BodycamMotion::default(), timeline_pose: false, keys: HashSet::new(), looking: false, dolly: Vec3::ZERO, flight_speed: speed, target_flight_speed: speed, fly: None, center: Vec3::ZERO, diag: 500.0,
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
    pub(crate) fn clear_keys(&mut self) { self.keys.clear(); }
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
        let base = (self.diag * 0.04).clamp(6.0, 120.0) * self.flight_speed;
        if self.keys.contains("ShiftLeft") || self.keys.contains("ShiftRight") {
            base * 4.0
        } else {
            base
        }
    }

    fn set_flight_speed(&mut self, speed: f32, reduced_motion: bool) {
        self.target_flight_speed = speed.clamp(0.1, 10.0);
        if reduced_motion {
            self.flight_speed = self.target_flight_speed;
        }
    }

    /// Dolly along the direction the camera faces.
    fn on_wheel(&mut self, delta_y: f32) {
        let dir = self.cam.forward();
        let reference = (self.cam.position - self.center).length().clamp(4.0, self.diag);
        let notches = (-delta_y / 100.0).clamp(-4.0, 4.0);
        let step = reference * 0.14 * notches;
        self.dolly += dir * step;
        self.fly = None;
    }

    pub fn on_look(&mut self, dx: f32, dy: f32, walking: bool) {
        // Drag in screen space: undo the bank so dragging right still turns
        // towards the screen's right edge when the view is tilted.
        let (s, c) = self.cam.roll.sin_cos();
        let (dx, dy) = (dx * c - dy * s, dx * s + dy * c);
        if walking {
            self.bodycam_motion.queue_look(dx * LOOK_SENS, -dy * LOOK_SENS);
        } else {
            self.cam.yaw += dx * LOOK_SENS;
            self.cam.pitch = (self.cam.pitch - dy * LOOK_SENS).clamp(-1.55, 1.55);
        }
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
    fn update_walk(&mut self, dt: f32, world: &crate::walk::CollisionWorld, walker: &mut crate::walk::Walker, reduced_motion: bool) -> Camera {
        self.turn(dt);
        self.bodycam_motion.update_look(&mut self.cam, dt, reduced_motion);
        let before = walker.eye();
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
        let moved = self.cam.position - before;
        let speed = if walker.grounded() { moved.x.hypot(moved.z) / dt.clamp(0.0001, 0.05) } else { 0.0 };
        self.bodycam_motion.pose(self.cam, speed, dt, reduced_motion)
    }

    pub fn reset_bodycam(&mut self) {
        self.bodycam_motion = BodycamMotion::default();
        self.timeline_pose = false;
    }

    /// Returns true while anything is animating.
    pub fn update(&mut self, dt: f32) -> bool {
        let mut active = false;
        let approach = 1.0 - (-DOLLY_RATE * dt).exp();
        self.flight_speed += (self.target_flight_speed - self.flight_speed) * approach;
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
            let step = self.dolly * approach;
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

fn sync_flight_speed(speed: f32) {
    let value = format!("{speed:.2}×");
    let slider = input("flight-speed");
    slider.set_value_as_number(speed as f64);
    let _ = slider.set_attribute("aria-valuetext", &value);
    set_text("flight-speed-value", &value);
    set_text("flight-speed-hud-value", &value);
}

pub fn wire(canvas: &HtmlCanvasElement) {
    let win: web_sys::EventTarget = window().into();
    on(&win, "keydown", |e: KeyboardEvent| {
        if !typing(&e) && editor_visible() && crate::placement::key(&mut app().borrow_mut(), &e) {
            e.prevent_default();
            return;
        }
        if (typing(&e) && e.code() != "F1") || !editor_visible() || e.ctrl_key() || e.meta_key() || e.alt_key() {
            return;
        }
        let code = e.code();
        if matches!(code.as_str(), "F1" | "KeyG") && crate::dom::url_param("play").as_deref() == Some("1") {
            e.prevent_default();
            return;
        }
        match code.as_str() {
            "KeyG" => app::toggle_walk(),
            "KeyT" => app::toggle_qe(),
            "KeyR" => app::level_roll(),
            "KeyC" if app().borrow().walker.is_some() => {
                if !e.repeat() {
                    app().borrow_mut().cam.bodycam_motion.toggle_zoom();
                }
                e.prevent_default();
            }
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
    on(&win, "blur", |_: web_sys::Event| {
        let state = app();
        let mut a = state.borrow_mut();
        a.cam.clear_keys();
        a.placement.hover = None;
    });
    for event in ["pointerleave", "pointercancel"] {
        on(canvas, event, |_: PointerEvent| app().borrow_mut().placement.hover = None);
    }

    let down_at: Rc<RefCell<Option<(f64, f64)>>> = Rc::new(RefCell::new(None));
    let c2 = canvas.clone();
    let d2 = down_at.clone();
    on(canvas, "pointerdown", move |e: PointerEvent| {
        if !editor_visible() { return; }
        let _ = c2.focus();
        if crate::placement::selection_pointer_down(&mut app().borrow_mut(), &e) {
            *d2.borrow_mut() = None;
            e.prevent_default();
            return;
        }
        match e.button() {
            2 => {
                {
                    let state = app();
                    let mut a = state.borrow_mut();
                    a.cam.looking = true;
                    a.placement.hover = None;
                }
                // Pointer lock keeps the cursor fixed (and hidden) while looking.
                if let Ok(f) = js_sys::Reflect::get(&c2, &"requestPointerLock".into()) {
                    if let Some(f) = f.dyn_ref::<js_sys::Function>() {
                        let _ = f.call0(&c2);
                    }
                }
                let _ = c2.set_pointer_capture(e.pointer_id());
                c2.class_list().add_1("looking").ok();
            }
            0 => {
                let state = app();
                let mut a = state.borrow_mut();
                let ray = input_ray(&a.cam.cam, &c2, e.offset_x() as f32, e.offset_y() as f32);
                if crate::placement::begin_stroke(&mut a, ray) {
                    let _ = c2.set_pointer_capture(e.pointer_id());
                } else {
                    *d2.borrow_mut() = Some((e.client_x() as f64, e.client_y() as f64));
                    if crate::placement::begin_box(&mut a, &e) { let _ = c2.set_pointer_capture(e.pointer_id()); }
                }
            }
            _ => {}
        }
    });
    let stroke_canvas = canvas.clone();
    on(canvas, "pointermove", move |e: PointerEvent| {
        if !editor_visible() { return; }
        let a = app();
        let mut a = a.borrow_mut();
        if a.cam.looking {
            let walking = a.walker.is_some();
            a.cam.on_look(e.movement_x() as f32, e.movement_y() as f32, walking);
        } else {
            let x = e.offset_x() as f32;
            let y = e.offset_y() as f32;
            a.placement.hover = (e.pointer_type() != "touch" && e.buttons() & 2 == 0
                && x >= 0.0 && y >= 0.0 && x < stroke_canvas.client_width() as f32 && y < stroke_canvas.client_height() as f32)
                .then_some(glam::Vec2::new(x, y));
            if e.buttons() & 1 != 0 && !crate::placement::move_box(&mut a, &e) {
                let ray = input_ray(&a.cam.cam, &stroke_canvas, x, y);
                crate::placement::stroke_move(&mut a, ray);
            }
        }
    });
    let c3 = canvas.clone();
    let d3 = down_at.clone();
    on(canvas, "pointerup", move |e: PointerEvent| {
        if !editor_visible() { return; }
        if e.button() == 2 {
            app().borrow_mut().cam.looking = false;
            let _ = c3.release_pointer_capture(e.pointer_id());
            c3.class_list().remove_1("looking").ok();
            document().exit_pointer_lock();
        }
        if e.button() == 0 {
            if crate::placement::finish_box(&mut app().borrow_mut(), &e) { *d3.borrow_mut() = None; return; }
            if let Some((x, y)) = d3.borrow_mut().take() {
                if (e.client_x() as f64 - x).hypot(e.client_y() as f64 - y) < 5.0 {
                    pick(&c3, e.client_x() as f32, e.client_y() as f32);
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
    on(canvas, "contextmenu", |e: web_sys::MouseEvent| {
        if editor_visible() { e.prevent_default(); }
    });
    let reduced_motion = window().match_media("(prefers-reduced-motion: reduce)").ok().flatten();
    let slider = input("flight-speed");
    sync_flight_speed(app().borrow().cam.target_flight_speed);
    let settings_motion = reduced_motion.clone();
    on(&slider, "input", move |e: web_sys::Event| {
        let slider: web_sys::HtmlInputElement = e.target().unwrap().unchecked_into();
        let speed = slider.value_as_number() as f32;
        if speed.is_finite() {
            app().borrow_mut().cam.set_flight_speed(speed, settings_motion.as_ref().is_some_and(|q| q.matches()));
            sync_flight_speed(speed);
        }
    });
    on(&slider, "change", |_: web_sys::Event| {
        local_set("sky.flightSpeed", &app().borrow().cam.target_flight_speed.to_string());
    });
    let hud = by_id("flight-speed-hud");
    let hide_hud = Closure::<dyn FnMut()>::new(move || {
        let _ = hud.class_list().remove_1("visible");
    });
    let mut hide_timer = 0;
    on_active(canvas, "wheel", move |e: WheelEvent| {
        if !editor_visible() { return; }
        e.prevent_default();
        let dy = match e.delta_mode() {
            1 => e.delta_y() as f32 * 33.0,
            2 => e.delta_y() as f32 * 300.0,
            _ => e.delta_y() as f32,
        };
        let state = app();
        let mut state = state.borrow_mut();
        if e.alt_key() {
            if state.walker.is_none() && dy.is_finite() && dy != 0.0 {
                let speed = state.cam.target_flight_speed * 1.2_f32.powf(-dy / 100.0);
                state.cam.set_flight_speed(speed, reduced_motion.as_ref().is_some_and(|q| q.matches()));
                let speed = state.cam.target_flight_speed;
                sync_flight_speed(speed);
                local_set("sky.flightSpeed", &speed.to_string());
                let _ = by_id("flight-speed-hud").class_list().add_1("visible");
                window().clear_timeout_with_handle(hide_timer);
                hide_timer = window().set_timeout_with_callback_and_timeout_and_arguments_0(
                    hide_hud.as_ref().unchecked_ref(), 1100,
                ).unwrap_or_default();
            }
        } else if state.walker.is_some() {
            if !e.ctrl_key() && !e.meta_key() {
                state.cam.bodycam_motion.adjust_zoom(-dy / 100.0);
            }
        } else {
            state.cam.on_wheel(dy);
        }
    });
}

fn input_ray(cam: &Camera, canvas: &HtmlCanvasElement, x: f32, y: f32) -> glam::Vec3 {
    let w = canvas.client_width().max(1) as f32;
    let h = canvas.client_height().max(1) as f32;
    cam.ray(x / w * 2.0 - 1.0, 1.0 - y / h * 2.0)
}

fn pick(canvas: &HtmlCanvasElement, client_x: f32, client_y: f32) {
    let bounds = canvas.get_bounding_client_rect();
    let x = client_x - bounds.left() as f32;
    let y = client_y - bounds.top() as f32;
    let hit = {
        let a = app();
        let mut a = a.borrow_mut();
        if !a.placement.editing() && crate::region_overlay::pick(&mut a, client_x, client_y) { return; }
        if a.walker.is_some() { return; }
        let dir = input_ray(&a.cam.cam, canvas, x, y);
        if crate::placement::click(&mut a, dir, client_x, client_y) { return; }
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

thread_local! {
    /// Dynamic resolution multiplier (0.5–1.0) applied on top of the user's render scale.
    static AUTO_SCALE: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
    static AUTO: std::cell::RefCell<AutoState> = std::cell::RefCell::new(AutoState::default());
}

#[derive(Default)]
struct AutoState {
    good: u32,
    /// Scale and fps before the last drop, and windows waited since.
    trial: Option<(f64, f64, u32)>,
    /// No further drops before this time (ms): a drop that did not help means a frame cap, not the GPU.
    blocked_until: f64,
}

/// One step per stats window (~0.5 s). Pure policy, testable without a browser.
fn auto_step(state: &mut AutoState, auto: f64, fps: f64, cpu_ms: f64, now: f64) -> f64 {
    if let Some((before, fps_before, waited)) = state.trial {
        if waited < 2 { state.trial = Some((before, fps_before, waited + 1)); return auto; }
        state.trial = None;
        if fps < fps_before * 1.1 {
            state.blocked_until = now + 30_000.0;
            return before;
        }
    }
    let frame_ms = 1000.0 / fps;
    if fps < 42.0 && cpu_ms < frame_ms * 0.6 && auto > 0.5 && now >= state.blocked_until {
        state.good = 0;
        state.trial = Some((auto, fps, 0));
        return ((auto - 0.1).max(0.5) * 10.0).round() / 10.0;
    }
    if fps > 56.0 && auto < 1.0 {
        state.good += 1;
        if state.good >= 4 { state.good = 0; return ((auto + 0.1).min(1.0) * 10.0).round() / 10.0; }
        return auto;
    }
    state.good = 0;
    auto
}

fn adapt_scale(fps: f64, cpu_ms: f64) -> f64 {
    let auto = AUTO_SCALE.with(|c| c.get());
    let hidden = web_sys::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
    if hidden || fps < 5.0 { return auto; }
    let next = AUTO.with(|s| auto_step(&mut s.borrow_mut(), auto, fps, cpu_ms, now_ms()));
    AUTO_SCALE.with(|c| c.set(next));
    if let Some(body) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.body()) {
        let _ = body.class_list().toggle_with_force("perf-low", next < 1.0);
    }
    next
}

#[cfg(test)]
mod auto_scale_tests {
    use super::*;
    #[test]
    fn gpu_bound_drops_and_keeps_when_it_helps() {
        let mut s = AutoState::default();
        let a = auto_step(&mut s, 1.0, 30.0, 3.0, 0.0);
        assert_eq!(a, 0.9);
        assert_eq!(auto_step(&mut s, a, 50.0, 3.0, 500.0), 0.9);
        assert_eq!(auto_step(&mut s, a, 50.0, 3.0, 1000.0), 0.9);
        assert_eq!(auto_step(&mut s, a, 50.0, 3.0, 1500.0), 0.9); // improved 30→50: kept
    }
    #[test]
    fn frame_cap_reverts_and_blocks() {
        let mut s = AutoState::default();
        let mut a = auto_step(&mut s, 1.0, 30.0, 3.0, 0.0);
        for t in [500.0, 1000.0, 1500.0] { a = auto_step(&mut s, a, 30.0, 3.0, t); }
        assert_eq!(a, 1.0);
        assert_eq!(auto_step(&mut s, a, 30.0, 3.0, 2000.0), 1.0); // blocked
        assert!(auto_step(&mut s, a, 30.0, 3.0, 40_000.0) < 1.0);
    }
    #[test]
    fn cpu_bound_never_drops_and_recovers_slowly() {
        let mut s = AutoState::default();
        assert_eq!(auto_step(&mut s, 1.0, 30.0, 25.0, 0.0), 1.0);
        let mut a = 0.6;
        for i in 0..4 { a = auto_step(&mut s, a, 60.0, 3.0, i as f64); }
        assert_eq!(a, 0.7);
    }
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
    let reduced_motion = window().match_media("(prefers-reduced-motion: reduce)").ok().flatten();
    let editor = by_id("screen-editor");
    let player = crate::dom::url_param("play").as_deref() == Some("1");
    let mut bodycam_pass = None;
    let mut bodycam_history: Option<(Camera, f32)> = None;
    let mut bodycam_previous = None;
    let mut footprint = None;
    let mut ground_preview_cache: Option<((u32, u32), sky_core::scene_edits::ClayStamp, Rc<sky_render::terrain_edits::TerrainClayMesh>)> = None;
    let mut occlusion_version = None;
    *g.borrow_mut() = Some(Closure::new(move |_t: f64| {
        let now = now_ms();
        let dt = {
            let mut s = stats.borrow_mut();
            let dt = ((now - s.last) / 1000.0).clamp(0.0, 0.1) as f32;
            s.last = now;
            dt
        };
        let editing_view = editor_visible();
        let menu = !editing_view && {
            let state = app();
            let a = state.borrow();
            a.menu_scene && a.level.is_some()
        };
        if editing_view || menu {
            let t0 = now_ms();
            let portal;
            let edit_travel;
            let draw = {
                let a = app();
                let mut a = a.borrow_mut();
                let walking = editing_view && a.walker.is_some();
                let bodycam_preset = a.bodycam_preset;
                let reduce = reduced_motion.as_ref().is_some_and(|query| query.matches());
                let recording = editor.class_list().contains("recording");
                let fixed_time = if menu { -1.0 } else { FIXED_CLOCK.with(|c| c.get()) };
                let capture = recording || fixed_time >= 0.0;
                let timeline = editing_view && std::mem::take(&mut a.cam.timeline_pose);
                let before = a.walker.as_ref().map_or(a.cam.cam.position, |walker| walker.feet);
                let direct_motion = walking || a.cam.fly.is_none();
                let walk_pose = {
                    let crate::app::App { cam, walker, collision, .. } = &mut *a;
                    walker.as_mut().filter(|_| walking).map(|walker| {
                        // Capture keeps the last displayed magnification, independent of RAF timing.
                        if !capture {
                            cam.bodycam_motion.update_zoom(dt, reduce);
                        }
                        let pose = if timeline || capture {
                            if timeline {
                                *walker = crate::walk::Walker::new(cam.cam.position);
                            }
                            cam.cam
                        } else {
                            cam.update_walk(dt, collision, walker, reduce)
                        };
                        cam.bodycam_motion.zoomed(pose)
                    })
                };
                if editing_view && (walking || a.cam.update(dt) || a.cam.looking) {
                    by_id("viewport-hint").class_list().add_1("gone").ok();
                }
                // Seamless portals: entering a trigger box shifts player and camera by the
                // portal's displacement in the same frame (game: OnRegion → AvatarSetPos relMarker).
                let mut walk_pose = walk_pose;
                if editing_view && !capture && !timeline && !a.placement.editing() {
                    let hops = sky_core::seamless::hops(a.placement.nodes());
                    let probe = a.walker.as_ref().filter(|_| walking).map_or(a.cam.cam.position, |w| w.feet + glam::Vec3::Y * 0.5);
                    let inside: std::collections::HashSet<u32> = hops.iter().filter(|h| h.contains(probe)).map(|h| h.from).collect();
                    if let Some(hop) = hops.iter().find(|h| inside.contains(&h.from) && !a.seamless_inside.contains(&h.from)) {
                        let delta = hop.delta();
                        if let Some(w) = a.walker.as_mut() { w.feet += delta; }
                        a.cam.cam.position += delta;
                        if let Some(pose) = walk_pose.as_mut() { pose.position += delta; }
                        a.seamless_inside = hops.iter().filter(|h| h.contains(probe + delta)).map(|h| h.from).collect();
                    } else {
                        a.seamless_inside = inside;
                    }
                }
                let after = a.walker.as_ref().map_or(a.cam.cam.position, |walker| walker.feet);
                let can_cross = a.auto_travel && editing_view && direct_motion && !capture && !timeline && !a.placement.editing();
                edit_travel = if can_cross && walking && a.payload.is_some() {
                    let crate::app::App { edit_travel, placement, index, level_entry, payload, .. } = &mut *a;
                    index.as_ref().zip(level_entry.as_ref()).and_then(|(index, entry)| {
                        crate::edit_travel::tick(edit_travel, placement, index, entry, before, after,
                            walking, payload.as_ref().and_then(|p| p.spawn))
                    })
                } else { None };
                portal = if can_cross && edit_travel.is_none() {
                    app::crossed_portal(&a, before, after)
                } else { None };
                let canvas: HtmlCanvasElement = by_id("canvas").unchecked_into();
                // Render scale (settings, 50–200%): the canvas backing store is
                // rendered at this multiple of the display resolution and the
                // browser scales it to the element size (200% = 2×2 supersampling).
                // Recording/exports always render at the requested resolution.
                let auto = if capture { 1.0 } else { AUTO_SCALE.with(|c| c.get()) };
                let dpr = window().device_pixel_ratio().min(2.0) * a.render_scale as f64 * auto;
                let w = (canvas.client_width() as f64 * dpr).round().clamp(1.0, 8192.0) as u32;
                let h = (canvas.client_height() as f64 * dpr).round().clamp(1.0, 8192.0) as u32;
                if canvas.width() != w || canvas.height() != h {
                    canvas.set_width(w);
                    canvas.set_height(h);
                }
                a.cam.cam.aspect = w as f32 / h as f32;
                let mut cam = walk_pose.unwrap_or(a.cam.cam);
                cam.aspect = a.cam.cam.aspect;
                if editing_view {
                    crate::placement::update_gizmo(&a, &cam, canvas.client_width() as f32, canvas.client_height() as f32);
                    crate::region_overlay::tick(&a, &cam, &canvas);
                    if let Some(p) = a.payload.as_ref().filter(|_| !walking) {
                        crate::app::update_markers(&p.markers, &cam, canvas.client_width() as f32, canvas.client_height() as f32);
                    }
                    if let (Some(_), Some(entry)) = (a.level.as_ref(), a.level_entry.as_ref()) {
                        crate::app::update_cam_hud(&cam, &entry.name);
                    }
                }
                let collision_version = (a.generation, a.placement.collision_revision);
                let ghost = if editing_view && !capture && !timeline {
                    a.placement.hover.and_then(|p| crate::placement::hover_ghost(&a, input_ray(&cam, &canvas, p.x, p.y)))
                } else { None };
                let gl = a.gl.clone();
                let time = match fixed_time {
                    _ if menu && reduce => 0.0,
                    t if t >= 0.0 => t as f32,
                    _ => ((now - a.started_at) / 1000.0) as f32,
                };
                if editing_view && a.placement.editing() && !capture { crate::edit_thumbnails::stock_brushes(&mut a); }
                let placing = editing_view && a.placement.editing();
                sky_render::official::set_material_view(false);
                let mode = "false";
                if canvas.get_attribute("data-material-view").as_deref() != Some(mode) {
                    let _ = canvas.set_attribute("data-material-view", mode);
                }
                a.target.resize(&gl, w as i32, h as i32);
                if !placing && editing_view && !walking && a.motion_blur > 0 && a.accum.is_none() && a.target.hdr {
                    match sky_render::motion_blur::Accum::new(&gl) {
                        Ok(acc) => a.accum = Some(acc),
                        Err(e) => {
                            crate::dom::log(&format!("motion blur: {e}"));
                            a.motion_blur = 0;
                        }
                    }
                }
                let samples = shutter_samples(PREV_CAM.with(|p| p.replace((editing_view && !walking).then_some((cam, time)))), cam, time, if !placing && editing_view && !walking && a.target.hdr && (capture || timeline) { a.motion_blur } else { 0 }, a.cam.diag);
                let sample_count = samples.len();
                let mut stats = None;
                if walking && !player && bodycam_pass.is_none() {
                    bodycam_pass = Some(BodycamPass::new(&gl).map_err(|error| {
                        crate::dom::log(&format!("Body camera: {error}"));
                    }));
                }
                let bodycam_active = walking && bodycam_pass.as_ref().is_some_and(Result::is_ok);
                let mut body_portals = None;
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
                if sample_index == 0 {
                    crate::avatar::tick(a, dt);
                    crate::vegetation::sync(a);
                    let crate::app::App { motes, collision, krill, krill_lights, level, walker, .. } = &mut *a;
                    if let Some(m) = motes.as_mut() {
                        m.step(dt as f32, cam.position, &mut |o, d| collision.raycast(o, d));
                    }
                    krill_lights.clear();
                    let avatar = walker.as_ref().map(|w| w.feet);
                    for (creature, body, eye) in krill.iter_mut() {
                        let f = creature.step(dt as f32, avatar, &mut |o, d| collision.raycast(o, d).map(|(t, _)| t));
                        if let Some(l) = level.as_mut() {
                            if let Some(i) = *body { l.drive(i, f.body); }
                            if let Some(i) = *eye {
                                l.drive(i, f.eye);
                                l.set_instance_vec4(i, "u_diffuseColor", f.eye_color);
                            }
                        }
                        // Editor stand-in for the spotlight circle: a point light at the spot.
                        let c = f.eye_color;
                        if c[0] + c[1] + c[2] > 0.0 {
                            krill_lights.push(sky_render::light_tiles::EditorLight {
                                position: (f.spot + glam::Vec3::Y * 0.5).to_array(), color: [c[0], c[1], c[2]],
                                intensity: 1.0, radius: f.spot_radius,
                            });
                        }
                    }
                }
                {
                let crate::app::App { level, renderer, .. } = &mut *a;
                if let Some(l) = level.as_mut() {
                    // Sculpt/hover depth can change before a stroke is committed.
                    // Never retain a hidden result across that transient geometry.
                    if placing || occlusion_version != Some(collision_version) {
                        l.invalidate_occlusion(&gl);
                        occlusion_version = Some(collision_version);
                    }
                    l.animate(&gl, time, &cam, renderer);
                }
                }
                crate::placement::tick_animation(a, time);
                if let Some(edits) = a.placement.scene_edits() { a.imported_assets.sync(&gl, edits); }
                let crate::app::App { renderer, level, official_terrain, official_sky, official_clouds, official_models, foam, portals, flames, vegetation, show_vegetation, motes, programs, frame_ubo, env, terrain_textures, black, white, cube, sem, target, payload, accum, collision, placement, placed_blocks, edit_primitives, edit_assets, imported_assets, edit_catalog, pool, avatar, krill_lights: a_krill_lights, .. } = &mut *a;
                let mut placed_lights = placement.lights();
                placed_lights.extend(avatar.light);
                placed_lights.extend(a_krill_lights.iter().copied());
                let sub_stats = level.as_ref().map(|level| {
                    let use_official = placing || renderer.terrain_view == 0;
                    let lighting = renderer.lighting;
                    let show_candles = renderer.show_candles;
                    let show_portals = renderer.layer_visible[sky_render::preview::Layer::Transparent as usize];
                    let show_progress = !renderer.hidden_events.contains(sky_formats::level::CONDITIONAL_EVENT);
                    sky_render::official::set_render_options(lighting.shadows, lighting.ao, lighting.baked, lighting.materials);
                    official_models.begin_frame();
                    if use_official {
                        let main = sky_render::preview::main_camera(&cam, level);
                        official_models.light_tiles.update_with_lights(&gl, &main, payload.as_ref().map_or(&[][..], |p| visible_flames(&p.flames, show_candles)), &placed_lights);
                    }
                    imported_assets.set_lights(&placed_lights);
                    if let (Some(t), Some(p)) = (official_terrain.as_mut(), payload.as_ref()) {
                        t.set_terrain_copies(&gl, &p.terrain, placement.terrain_copies());
                    }
                    let ground_preview = match ghost.as_ref() {
                        Some(crate::edit_ghost::Ghost::Brush { ground: Some(stamp), .. }) => {
                            if ground_preview_cache.as_ref().is_none_or(|(version, cached, _)| *version != collision_version || cached != stamp) {
                                ground_preview_cache = payload.as_ref().map(|p| (collision_version, *stamp, Rc::new(sky_render::terrain_edits::build_terrain_clay(&p.terrain, &[*stamp]))));
                            }
                            ground_preview_cache.as_ref().map(|(_, _, mesh)| Rc::clone(mesh))
                        }
                        _ => { ground_preview_cache = None; None }
                    };
                    let mut ot = |c: &Camera, light_tiles: &sky_render::light_tiles::LightTiles| -> Option<(u32, u64)> {
                        let t = official_terrain.as_ref().filter(|_| use_official)?;
                        let mut stats = t.draw(&gl, programs, frame_ubo, c, env.as_ref()?, time, (w as i32, h as i32), terrain_textures, black, cube, sem, light_tiles);
                        if let Some(mesh) = ground_preview.as_ref() {
                            let extra = t.draw_passes(&gl, programs, frame_ubo, c, env.as_ref()?, time, (w as i32, h as i32), terrain_textures, black, cube, sem, light_tiles, Some(mesh));
                            stats.0 += extra.0;
                            stats.1 += extra.1;
                        }
                        Some(stats)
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
                        // Wardrobe backdrop: keep the exposure the level had (a mostly-sea frame would blow the kid out).
                        clouds.auto_exposure = OM_MODE.with(|_| crate::dom::url_param("ae").as_deref() != Some("0")) && !renderer.avatar_only;
                        clouds.probe_log = crate::dom::url_param("probe").is_some();
                        sky_render::models::set_debug_flags(crate::dom::url_param("lod").as_deref() != Some("0"), crate::dom::url_param("cull").as_deref() != Some("0"));
                        clouds.show_clouds = lighting.clouds;
                        use crate::edit_ghost::Ghost;
                        use sky_render::edit_primitives::PrimitiveKind;
                        let mut nodes = Vec::new();
                        if editing_view && clouds.has_cloud_brush() {
                            nodes.extend(placement.primitives().iter()
                                .filter(|i| i.kind == PrimitiveKind::Cloud)
                                .map(|i| i.transform));
                        }
                        let hover = match ghost.as_ref() {
                            Some(Ghost::Brush { cloud: Some(instance), .. }) => Some(instance.transform),
                            Some(Ghost::Primitive(instance)) if instance.kind == PrimitiveKind::Cloud => Some(instance.transform),
                            _ => None,
                        };
                        clouds.set_brush_hover(hover);
                        clouds.set_authored_clouds(&nodes);
                        clouds.show_fog = !walking && lighting.fog;
                        const OCEAN_ENABLED: bool = true;
                        let ocean = payload.as_ref().and_then(|p| p.ocean.as_ref()).filter(|_| OCEAN_ENABLED).map(|o| (o, &*terrain_textures, &*cube));
                        if ocean.is_none() && !OCEAN_LOGGED.with(|f| f.replace(true)) {
                            crate::dom::log(&format!("ocean: no SetOceanRender in payload (payload={})", payload.is_some()));
                        }
                        let desaturation = payload.as_ref().and_then(|p| p.desaturation.as_ref());
                        match clouds.draw(&gl, programs, c, env.as_ref()?, time, &scene_fbo, (w as i32, h as i32), black, ocean, desaturation) {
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
                    let terrain_lights = official_models.light_tiles.clone();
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
                            let blended = b.layer == sky_render::preview::Layer::Transparent && !ice
                                && !sky_render::models::is_wing_halo(level, b);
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
                    let mut flame_stats = None;
                    let mut block_stats = (0, 0);
                    let mut s = renderer.draw(&gl, level, &cam, &mut os, &mut |c| ot(c, &terrain_lights), &mut oc, &mut om, &mut |_c: &Camera| {
                        // Grass and flowers (official GrassBlade / Flower), opaque, before the depth copy.
                        if use_official && (placing || *show_vegetation) {
                            if let (Some(plants), Some(environment)) = (vegetation.as_mut(), env.as_ref()) {
                                type G = web_sys::WebGl2RenderingContext;
                                // The opaque pass and Vegetation::draw both use reversed-Z GEQUAL.
                                plants.draw(&gl, programs, _c, environment, time, (w as i32, h as i32), terrain_textures, black);
                                gl.depth_func(G::GEQUAL);
                            }
                        }
                        if use_official {
                            if let (Some(m), Some(program), Some(environment)) = (motes.as_mut(), programs.get(sky_render::motes::SHADER), env.as_ref()) {
                                m.draw(&gl, program, _c, environment, time, (w as f32, h as f32));
                            }
                        }
                        if editing_view {
                            if let Some(blocks) = placed_blocks.as_ref() {
                                block_stats = blocks.draw(&gl, _c, placement.positions());
                            }
                            if let Some(primitives) = edit_primitives {
                                // Air walls and light markers are editor-only helpers.
                                let shown: Vec<_> = placement.primitives().iter().copied()
                                    .filter(|i| placing || !matches!(i.kind, sky_render::edit_primitives::PrimitiveKind::Barrier | sky_render::edit_primitives::PrimitiveKind::Light | sky_render::edit_primitives::PrimitiveKind::SeamlessPortal))
                                    .collect();
                                let stats = primitives.draw(&gl, _c, &shown);
                                block_stats.0 += stats.0;
                                block_stats.1 += stats.1;
                            }
                            let stats = edit_assets.draw(&gl, _c, pool, edit_catalog, placement.assets());
                            block_stats.0 += stats.0;
                            block_stats.1 += stats.1;
                            let stats = imported_assets.draw(&gl, _c, placement.assets());
                            block_stats.0 += stats.0;
                            block_stats.1 += stats.1;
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
                                if !bodycam_active && show_portals && alpha_fbo.borrow().is_some() {
                                    if let (Some(pass), Some(program), Some(env), Some(payload), Some(depth)) = (
                                        portals.as_mut(), programs.get(sky_render::portal::SHADER), env.as_ref(), payload.as_ref(), target.opaque_depth(),
                                    ) {
                                        type G = web_sys::WebGl2RenderingContext;
                                        gl.enable(G::BLEND);
                                        gl.blend_func_separate(G::SRC_ALPHA, G::ONE_MINUS_SRC_ALPHA, G::ONE, G::ONE_MINUS_SRC_ALPHA);
                                        gl.depth_mask(false);
                                        gl.enable(G::DEPTH_TEST);
                                        pass.draw(&gl, program, &payload.portals, show_progress, _c, env, time, (w as f32, h as f32), terrain_textures, depth, black, white);
                                    }
                                }
                            }
                            type G = web_sys::WebGl2RenderingContext;
                            if alpha_fbo.borrow().is_none() {
                                gl.bind_framebuffer(G::FRAMEBUFFER, Some(&scene_fbo2));
                                gl.color_mask(true, true, true, false);
                            }
                            if let (Some(pass), Some(program), Some(env), Some(payload)) = (
                                flames.as_mut(), programs.get(sky_render::flame::SHADER), env.as_ref(), payload.as_ref(),
                            ) {
                                gl.enable(G::DEPTH_TEST);
                                gl.depth_func(G::GEQUAL);
                                gl.depth_mask(false);
                                gl.enable(G::BLEND);
                                gl.disable(G::CULL_FACE);
                                flame_stats = pass.draw(&gl, program, _c, time, env, w as f32, h as f32, visible_flames(&payload.flames, show_candles), alpha_fbo.borrow().is_some());
                                gl.depth_mask(true);
                                gl.disable(G::BLEND);
                            }
                            gl.bind_framebuffer(G::FRAMEBUFFER, Some(&scene_fbo2));
                            gl.color_mask(true, true, true, false);
                        }
                    }, walking, target.opaque_depth().unwrap_or(black), &|o, d| if editing_view { collision.raycast(o, d) } else { None });
                    s.draw_calls += block_stats.0;
                    s.triangles += block_stats.1;
                    if let Some((draws, triangles)) = flame_stats {
                        s.draw_calls += draws;
                        s.triangles += triangles;
                    }
                    if bodycam_active && use_official && show_portals {
                        if let (Some(pass), Some(program), Some(env), Some(payload), Some(depth)) = (
                            portals.as_mut(), programs.get(sky_render::portal::SHADER), env.as_ref(), payload.as_ref(), target.opaque_depth(),
                        ) {
                            if !payload.portals.is_empty() {
                                body_portals = target.begin_body_portals(&gl);
                                if body_portals.is_some() {
                                    type G = web_sys::WebGl2RenderingContext;
                                    gl.enable(G::BLEND);
                                    gl.blend_func_separate(G::SRC_ALPHA, G::ONE_MINUS_SRC_ALPHA, G::ONE, G::ONE_MINUS_SRC_ALPHA);
                                    gl.enable(G::DEPTH_TEST);
                                    gl.depth_func(G::GEQUAL);
                                    gl.depth_mask(false);
                                    let main = sky_render::preview::main_camera(&cam, level);
                                    pass.draw(&gl, program, &payload.portals, show_progress, &main, env, time, (w as f32, h as f32), terrain_textures, depth, black, white);
                                    gl.depth_mask(true);
                                    gl.disable(G::BLEND);
                                    target.bind(&gl);
                                }
                            }
                        }
                    }
                    if let Some(ghost) = ghost.as_ref() {
                        use crate::edit_ghost::{Footprint, Ghost};
                        target.bind(&gl);
                        let main = sky_render::preview::main_camera(&cam, level);
                        match ghost {
                            Ghost::Asset(instance) => {
                                if instance.key.starts_with("imported/") { let _ = imported_assets.draw_ghost(&gl, &main, instance); }
                                else { let _ = edit_assets.draw_ghost(&gl, &main, pool, edit_catalog, instance); }
                            }
                            Ghost::Primitive(instance) => {
                                if let Some(pass) = edit_primitives.as_mut() { pass.draw_ghost(&gl, &main, instance); }
                            }
                            Ghost::Brush { .. } => {
                                if let Ok(pass) = footprint.get_or_insert_with(|| Footprint::new(&gl).inspect_err(|e| crate::dom::log(e))) {
                                    pass.draw(&gl, &main, collision, collision_version, ghost);
                                }
                            }
                        }
                    }
                    if !menu && renderer.terrain_view == 0 {
                        if let Some(rain) = payload.as_ref().and_then(|p| p.rain) {
                            let main = sky_render::preview::main_camera(&cam, level);
                            if let Some((draws, triangles)) = target.draw_rain(
                                &gl, &main, time, rain,
                                reduced_motion.as_ref().is_some_and(|query| query.matches()),
                                programs.get(sky_render::rain::SHADER), cube,
                            ) {
                                s.draw_calls += draws;
                                s.triangles += triangles;
                            }
                        }
                    }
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
                let crate::app::App { renderer, official_clouds, official_tonemap, bloom, programs, env, black, white, target, level, .. } = &mut *a;
                // Official bloom on the linear HDR scene, before the tonemap.
                if !walking && renderer.terrain_view == 0 {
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
                if let Some(Ok(pass)) = bodycam_pass.as_ref().filter(|_| walking) {
                    let cam = level.as_ref().map_or(cam, |level| sky_render::preview::main_camera(&cam, level));
                    // Exports can draw the same fixed-clock frame more than once.
                    if bodycam_history.is_some_and(|(_, t)| time < t) {
                        bodycam_history = None;
                    }
                    if !recording || bodycam_history.is_none_or(|(_, t)| t != time) {
                        bodycam_previous = bodycam_history.replace((cam, time));
                    }
                    let prior = bodycam_previous.filter(|(prev, t)| {
                        time - t < 0.25 && prev.aspect == cam.aspect
                            && prev.position.distance(cam.position) < 12.0 && prev.forward().dot(cam.forward()) > 0.3
                    });
                    let clouds = official_clouds.as_ref().filter(|_| renderer.terrain_view == 0 && renderer.lighting.clouds)
                        .and_then(|c| c.cloud_layer()).unwrap_or((black, black));
                    target.present_bodycam(&gl, pass, cam, prior.map(|(view, _)| view), time,
                        if reduce { 0.0 } else { 1.25 }, tonemapped, clouds,
                        body_portals.as_ref().unwrap_or(black), bodycam_preset, reduce);
                } else {
                    bodycam_history = None;
                    bodycam_previous = None;
                    target.present(&gl, 1.0, tonemapped);
                }
                crate::watermark::draw(&gl);
                sky_render::official::set_material_view(false);
                stats
            };
            if let Some(travel) = edit_travel {
                app::apply_edit_travel(travel);
            } else if let Some(i) = portal {
                app::travel_portal(i);
            }
            if editing_view {
                let cpu = now_ms() - t0;
                let mut s = stats.borrow_mut();
                s.acc_ms += cpu;
                s.frames += 1;
                if now - s.window_start > 500.0 {
                    let fps = s.frames as f64 * 1000.0 / (now - s.window_start);
                    let cpu_ms = s.acc_ms / s.frames as f64;
                    let auto = adapt_scale(fps, cpu_ms);
                    let scale_note = if auto < 1.0 { format!(" · 自适应 {:.0}%", auto * 100.0) } else { String::new() };
                    set_text("stat-fps", &format!("{fps:.0} fps · CPU {cpu_ms:.1} ms{scale_note}"));
                    if let Some(st) = draw {
                        set_text("stat-draws", &format!("{} 次绘制", st.draw_calls));
                        set_text("stat-tris", &format!("{} 三角形", fmt_int(st.triangles)));
                    }
                    s.window_start = now;
                    s.frames = 0;
                    s.acc_ms = 0.0;
                }
            }
        }
        window().request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref()).unwrap();
    }));
    window().request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref()).unwrap();
}
