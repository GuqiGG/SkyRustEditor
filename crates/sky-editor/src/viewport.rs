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
}

impl Default for CameraCtl {
    fn default() -> Self {
        Self { cam: Camera::default(), keys: HashSet::new(), looking: false, dolly: Vec3::ZERO, fly: None, center: Vec3::ZERO, diag: 500.0 }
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
        self.cam.yaw += dx * LOOK_SENS;
        self.cam.pitch = (self.cam.pitch - dy * LOOK_SENS).clamp(-1.55, 1.55);
        self.fly = None;
    }

    /// Returns true while anything is animating.
    pub fn update(&mut self, dt: f32) -> bool {
        let mut active = false;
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
        if k("KeyE") {
            mv += Vec3::Y;
        }
        if k("KeyQ") {
            mv -= Vec3::Y;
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
            "KeyW" | "KeyA" | "KeyS" | "KeyD" | "KeyQ" | "KeyE" | "ShiftLeft" | "ShiftRight" => {
                app().borrow_mut().cam.keys.insert(code);
                e.prevent_default();
            }
            "KeyF" => app::focus_selected(),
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
                if a.cam.update(dt) || a.cam.looking {
                    by_id("viewport-hint").class_list().add_1("gone").ok();
                }
                let canvas: HtmlCanvasElement = by_id("canvas").unchecked_into();
                let dpr = window().device_pixel_ratio().min(2.0);
                let w = (canvas.client_width() as f64 * dpr).round().max(1.0) as u32;
                let h = (canvas.client_height() as f64 * dpr).round().max(1.0) as u32;
                if canvas.width() != w || canvas.height() != h {
                    canvas.set_width(w);
                    canvas.set_height(h);
                }
                a.cam.cam.aspect = w as f32 / h as f32;
                let cam = a.cam.cam;
                let gl = a.gl.clone();
                let time = ((now - a.started_at) / 1000.0) as f32;
                a.target.resize(&gl, w as i32, h as i32);
                a.target.bind(&gl);
                gl.clear_color(0.051, 0.059, 0.071, 1.0);
                gl.clear_depth(0.0); // reversed Z: 0 = infinitely far
                gl.clear(web_sys::WebGl2RenderingContext::COLOR_BUFFER_BIT | web_sys::WebGl2RenderingContext::DEPTH_BUFFER_BIT);
                let crate::app::App { renderer, level, official_terrain, official_sky, official_clouds, official_tonemap, programs, frame_ubo, env, terrain_textures, black, white, cube, sem, target, .. } = &mut *a;
                let stats = level.as_ref().map(|level| {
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
                    let mut oc = |c: &Camera| -> Option<(u32, u64)> {
                        let clouds = official_clouds.as_mut().filter(|_| use_official)?;
                        match clouds.draw(&gl, programs, c, env.as_ref()?, time, &scene_fbo, (w as i32, h as i32), black) {
                            Ok(s) => Some(s),
                            Err(e) => {
                                crate::dom::log(&format!("clouds: {e}"));
                                None
                            }
                        }
                    };
                    renderer.draw(&gl, level, &cam, &mut os, &mut ot, &mut oc)
                });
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
