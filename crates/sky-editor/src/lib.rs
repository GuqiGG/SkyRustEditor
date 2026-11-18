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
mod vegetation;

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
