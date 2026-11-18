//! Minimal DOM helpers. The page skeleton lives in `web/index.html`; Rust fills and drives it.

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement, HtmlInputElement, Window};

pub fn window() -> Window {
    web_sys::window().expect("window")
}

pub fn document() -> Document {
    window().document().expect("document")
}

pub fn by_id(id: &str) -> HtmlElement {
    document().get_element_by_id(id).unwrap_or_else(|| panic!("#{id} missing from index.html")).unchecked_into()
}

pub fn input(id: &str) -> HtmlInputElement {
    by_id(id).unchecked_into()
}

pub fn el(tag: &str, class: &str) -> HtmlElement {
    let e: HtmlElement = document().create_element(tag).unwrap().unchecked_into();
    if !class.is_empty() {
        e.set_class_name(class);
    }
    e
}

pub fn el_text(tag: &str, class: &str, text: &str) -> HtmlElement {
    let e = el(tag, class);
    e.set_text_content(Some(text));
    e
}

pub fn show(id: &str, visible: bool) {
    by_id(id).set_hidden(!visible);
}

pub fn set_text(id: &str, text: &str) {
    by_id(id).set_text_content(Some(text));
}

pub fn clear(e: &Element) {
    e.set_text_content(None);
}

/// Attach a listener for the life of the page.
pub fn on<E: JsCast + 'static>(target: &web_sys::EventTarget, event: &str, mut f: impl FnMut(E) + 'static) {
    let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| f(e.unchecked_into::<E>()));
    target.add_event_listener_with_callback(event, c.as_ref().unchecked_ref()).unwrap();
    c.forget();
}

/// Attach a non-passive listener (needed to `preventDefault` wheel events).
pub fn on_active<E: JsCast + 'static>(target: &web_sys::EventTarget, event: &str, mut f: impl FnMut(E) + 'static) {
    let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| f(e.unchecked_into::<E>()));
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_passive(false);
    target.add_event_listener_with_callback_and_add_event_listener_options(event, c.as_ref().unchecked_ref(), &opts).unwrap();
    c.forget();
}

pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_bytes(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GB", n as f64 / (1u64 << 30) as f64)
    } else if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", n / 1024)
    }
}

pub fn now_ms() -> f64 {
    window().performance().map(|p| p.now()).unwrap_or_else(js_sys::Date::now)
}

pub fn log(s: &str) {
    web_sys::console::log_1(&s.into());
}

/// One `?key=value` from the page URL (`None` when absent).
pub fn url_param(key: &str) -> Option<String> {
    let search = window().location().search().ok()?;
    web_sys::UrlSearchParams::new_with_str(&search).ok()?.get(key)
}

/// Replace URL query parameters in place (no new history entry, no reload).
pub fn set_url_params(pairs: &[(&str, &str)]) {
    let loc = window().location();
    let Ok(href) = loc.href() else { return };
    let Ok(url) = web_sys::Url::new(&href) else { return };
    let q = url.search_params();
    for (k, v) in pairs {
        q.set(k, v);
    }
    if let Ok(h) = window().history() {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url.href()));
    }
}

pub fn local_get(key: &str) -> Option<String> {
    window().local_storage().ok().flatten().and_then(|s| s.get_item(key).ok().flatten())
}

pub fn local_set(key: &str, value: &str) {
    if let Some(s) = window().local_storage().ok().flatten() {
        let _ = s.set_item(key, value);
    }
}
