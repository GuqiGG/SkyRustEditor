//! Remember the picked directory between sessions.
//!
//! A `FileSystemDirectoryHandle` can be stored in IndexedDB. On the next visit
//! the browser usually needs one permission confirmation, which must come from
//! a click — so the import screen shows "继续使用上次的目录" and calls
//! `request_permission` from that click.

use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{FileSystemDirectoryHandle, IdbDatabase, IdbRequest, IdbTransactionMode};

const DB: &str = "sky-editor";
const STORE: &str = "kv";
const KEY_HANDLE: &str = "assets-handle";

fn request_future(req: &IdbRequest) -> JsFuture {
    let req = req.clone();
    let p = Promise::new(&mut |resolve: Function, reject: Function| {
        let r2 = req.clone();
        let ok = Closure::once_into_js(move || {
            let _ = resolve.call1(&JsValue::NULL, &r2.result().unwrap_or(JsValue::UNDEFINED));
        });
        let err = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("IndexedDB request failed"));
        });
        req.set_onsuccess(Some(ok.unchecked_ref()));
        req.set_onerror(Some(err.unchecked_ref()));
    });
    JsFuture::from(p)
}

async fn open() -> Result<IdbDatabase, JsValue> {
    let factory = crate::dom::window().indexed_db()?.ok_or("IndexedDB unavailable")?;
    let req = factory.open_with_u32(DB, 1)?;
    let upgrade = Closure::<dyn FnMut(web_sys::IdbVersionChangeEvent)>::new(move |e: web_sys::IdbVersionChangeEvent| {
        let target: web_sys::IdbOpenDbRequest = e.target().unwrap().unchecked_into();
        let db: IdbDatabase = target.result().unwrap().unchecked_into();
        if !db.object_store_names().contains(STORE) {
            let _ = db.create_object_store(STORE);
        }
    });
    req.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let db = request_future(&req).await?;
    drop(upgrade);
    Ok(db.unchecked_into())
}

pub async fn save_handle(handle: &FileSystemDirectoryHandle) -> Result<(), JsValue> {
    let db = open().await?;
    let tx = db.transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)?;
    let store = tx.object_store(STORE)?;
    request_future(&store.put_with_key(handle, &KEY_HANDLE.into())?).await?;
    Ok(())
}

pub async fn load_handle() -> Option<FileSystemDirectoryHandle> {
    let db = open().await.ok()?;
    let tx = db.transaction_with_str(STORE).ok()?;
    let store = tx.object_store(STORE).ok()?;
    let v = request_future(&store.get(&KEY_HANDLE.into()).ok()?).await.ok()?;
    if v.is_undefined() || v.is_null() {
        None
    } else {
        Some(v.unchecked_into())
    }
}

async fn permission(handle: &FileSystemDirectoryHandle, method: &str) -> String {
    let Ok(f) = Reflect::get(handle, &method.into()) else { return "denied".into() };
    let Some(f) = f.dyn_ref::<Function>() else { return "denied".into() };
    let opts = js_sys::Object::new();
    let _ = Reflect::set(&opts, &"mode".into(), &"read".into());
    let Ok(p) = f.call1(handle, &opts) else { return "denied".into() };
    JsFuture::from(Promise::from(p)).await.ok().and_then(|v| v.as_string()).unwrap_or_else(|| "denied".into())
}

pub async fn query_permission(handle: &FileSystemDirectoryHandle) -> String {
    permission(handle, "queryPermission").await
}

/// Must be called from a user gesture.
pub async fn request_permission(handle: &FileSystemDirectoryHandle) -> String {
    permission(handle, "requestPermission").await
}
