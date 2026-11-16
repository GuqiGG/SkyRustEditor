//! Read-only virtual file system over the user's picked directory.
//!
//! Sources:
//! - `Handle`: File System Access API directory handle (Chromium). Preferred.
//! - `Files`:  `File` objects from `<input webkitdirectory>` (all browsers).
//! - `Http`:   dev-only; the local dev server exposes a directory at `/__assets/`.
//!
//! Nothing here can write: the game directory is never modified.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures::future::{join_all, LocalBoxFuture};
use js_sys::{Array, Reflect, Uint8Array};
use sky_assets::FileEntry;
use sky_core::{path, Error, Result};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, File, FileSystemDirectoryHandle, FileSystemFileHandle};

#[derive(Clone)]
pub enum Source {
    Handle(FileSystemDirectoryHandle),
    Files(Rc<HashMap<String, File>>),
    Http(String),
}

pub struct Vfs {
    pub source: Source,
    /// Sub-path of the assets root inside the picked directory ("" or "data/assets").
    pub root: String,
    /// Directory handle cache for the Handle source (lower-cased path → handle).
    dir_cache: RefCell<HashMap<String, FileSystemDirectoryHandle>>,
}

fn js_err(e: JsValue) -> Error {
    let msg = e
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"));
    Error::io(msg)
}

/// Directory names never needed by the editor (skipped during listing for speed).
const SKIP_DIRS: &[&str] = &["audioextra", "audio", "fonts", "videos"];

impl Vfs {
    pub fn from_js(v: &JsValue) -> Result<Vfs> {
        let kind = Reflect::get(v, &"kind".into()).ok().and_then(|k| k.as_string()).unwrap_or_default();
        let source = match kind.as_str() {
            "handle" => Source::Handle(Reflect::get(v, &"handle".into()).map_err(js_err)?.unchecked_into()),
            "files" => {
                let arr: Array = Reflect::get(v, &"files".into()).map_err(js_err)?.unchecked_into();
                let mut map = HashMap::new();
                for f in arr.iter() {
                    let f: File = f.unchecked_into();
                    let rel = Reflect::get(&f, &"webkitRelativePath".into()).ok().and_then(|p| p.as_string()).unwrap_or_else(|| f.name());
                    // Drop the picked folder's own name, keep the rest.
                    let rel = rel.split_once('/').map(|(_, r)| r.to_string()).unwrap_or(rel);
                    map.insert(path::key(&rel), f);
                }
                Source::Files(Rc::new(map))
            }
            "http" => Source::Http(Reflect::get(v, &"base".into()).ok().and_then(|b| b.as_string()).unwrap_or_else(|| "/__assets/".into())),
            other => return Err(Error::invalid(format!("unknown source kind {other:?}"))),
        };
        Ok(Vfs { source, root: String::new(), dir_cache: RefCell::new(HashMap::new()) })
    }

    pub fn with_root(&self, root: &str) -> Vfs {
        Vfs { source: self.source.clone(), root: root.to_string(), dir_cache: RefCell::new(HashMap::new()) }
    }

    fn full(&self, rel: &str) -> String {
        if self.root.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{}", self.root, rel)
        }
    }

    /// Names directly under the picked directory.
    pub async fn top_level(&self) -> Result<Vec<String>> {
        match &self.source {
            Source::Handle(h) => Ok(list_dir(h).await?.into_iter().map(|(n, _)| n).collect()),
            Source::Files(m) => {
                let mut v: Vec<String> = m.keys().filter_map(|k| k.split('/').next().map(str::to_string)).collect();
                v.sort();
                v.dedup();
                Ok(v)
            }
            Source::Http(_) => {
                let list = self.http_list().await?;
                let mut v: Vec<String> = list.iter().filter_map(|e| e.path.split('/').next().map(str::to_string)).collect();
                v.sort();
                v.dedup();
                Ok(v)
            }
        }
    }

    /// Does a directory exist (relative to the picked directory, not the root)?
    pub async fn has_dir_abs(&self, rel: &str) -> bool {
        match &self.source {
            Source::Handle(h) => dir_at(h, rel).await.is_ok(),
            Source::Files(m) => {
                let k = format!("{}/", path::key(rel));
                m.keys().any(|p| p.starts_with(&k))
            }
            Source::Http(_) => {
                let k = format!("{}/", path::key(rel));
                self.http_list().await.map(|l| l.iter().any(|e| e.path.to_ascii_lowercase().starts_with(&k))).unwrap_or(false)
            }
        }
    }

    /// List every file under the assets root, with progress callbacks.
    pub async fn walk(&self, progress: &dyn Fn(u32)) -> Result<Vec<FileEntry>> {
        match &self.source {
            Source::Handle(h) => {
                let root = if self.root.is_empty() { h.clone() } else { dir_at(h, &self.root).await? };
                let out = Rc::new(RefCell::new(Vec::new()));
                walk_handle(root, String::new(), out.clone(), progress).await?;
                let v = out.borrow().clone();
                Ok(v)
            }
            Source::Files(m) => {
                let prefix = if self.root.is_empty() { String::new() } else { format!("{}/", self.root.to_ascii_lowercase()) };
                let mut v = Vec::new();
                for (k, f) in m.iter() {
                    if let Some(rel) = k.strip_prefix(&prefix) {
                        let orig = Reflect::get(f, &"webkitRelativePath".into()).ok().and_then(|p| p.as_string()).unwrap_or_default();
                        // Recover original casing for the relative part.
                        let orig_rel = orig.split_once('/').map(|(_, r)| r).unwrap_or(&orig);
                        let cased = if orig_rel.len() >= prefix.len() { &orig_rel[prefix.len()..] } else { rel };
                        v.push(FileEntry { path: cased.to_string(), size: f.size() as u64 });
                    }
                }
                progress(v.len() as u32);
                Ok(v)
            }
            Source::Http(_) => {
                let list = self.http_list().await?;
                let prefix = if self.root.is_empty() { String::new() } else { format!("{}/", self.root) };
                let v: Vec<FileEntry> = list
                    .into_iter()
                    .filter_map(|e| e.path.strip_prefix(&prefix).map(|p| FileEntry { path: p.to_string(), size: e.size }))
                    .collect();
                progress(v.len() as u32);
                Ok(v)
            }
        }
    }

    /// Read a file relative to the assets root.
    pub async fn read(&self, rel: &str) -> Result<Vec<u8>> {
        let full = self.full(rel);
        let blob: Blob = match &self.source {
            Source::Handle(h) => {
                let (dir, name) = match full.rfind('/') {
                    Some(i) => (&full[..i], &full[i + 1..]),
                    None => ("", full.as_str()),
                };
                let d = self.cached_dir(h, dir).await.map_err(|e| e.at(rel))?;
                let fh: FileSystemFileHandle = JsFuture::from(d.get_file_handle(name)).await.map_err(|e| js_err(e).at(rel))?.unchecked_into();
                JsFuture::from(fh.get_file()).await.map_err(|e| js_err(e).at(rel))?.unchecked_into()
            }
            Source::Files(m) => m.get(&path::key(&full)).cloned().ok_or_else(|| Error::not_found("file missing from picked folder").at(rel))?.into(),
            Source::Http(base) => {
                let url = format!("{base}{}", encode_path(&full));
                let resp: web_sys::Response = JsFuture::from(fetch(&url)).await.map_err(|e| js_err(e).at(rel))?.unchecked_into();
                if !resp.ok() {
                    return Err(Error::not_found(format!("HTTP {}", resp.status())).at(rel));
                }
                JsFuture::from(resp.blob().map_err(js_err)?).await.map_err(js_err)?.unchecked_into()
            }
        };
        let buf = JsFuture::from(blob.array_buffer()).await.map_err(|e| js_err(e).at(rel))?;
        Ok(Uint8Array::new(&buf).to_vec())
    }

    async fn cached_dir(&self, root: &FileSystemDirectoryHandle, dir: &str) -> Result<FileSystemDirectoryHandle> {
        let key = dir.to_ascii_lowercase();
        if let Some(h) = self.dir_cache.borrow().get(&key) {
            return Ok(h.clone());
        }
        let h = dir_at(root, dir).await?;
        self.dir_cache.borrow_mut().insert(key, h.clone());
        Ok(h)
    }

    async fn http_list(&self) -> Result<Vec<FileEntry>> {
        let Source::Http(base) = &self.source else { return Ok(vec![]) };
        let resp: web_sys::Response = JsFuture::from(fetch(&format!("{base}__list.json"))).await.map_err(js_err)?.unchecked_into();
        if !resp.ok() {
            return Err(Error::not_found("dev asset listing unavailable"));
        }
        let text = JsFuture::from(resp.text().map_err(js_err)?).await.map_err(js_err)?.as_string().unwrap_or_default();
        serde_json::from_str::<Vec<(String, u64)>>(&text)
            .map(|v| v.into_iter().map(|(path, size)| FileEntry { path, size }).collect())
            .map_err(|e| Error::invalid(e.to_string()))
    }
}

fn encode_path(p: &str) -> String {
    p.split('/').map(|s| String::from(js_sys::encode_uri_component(s))).collect::<Vec<_>>().join("/")
}

fn fetch(url: &str) -> js_sys::Promise {
    let global = js_sys::global();
    let f: js_sys::Function = Reflect::get(&global, &"fetch".into()).unwrap().unchecked_into();
    f.call1(&global, &url.into()).unwrap().unchecked_into()
}

/// Resolve a `/`-separated directory path below `root`, matching names case-insensitively.
async fn dir_at(root: &FileSystemDirectoryHandle, rel: &str) -> Result<FileSystemDirectoryHandle> {
    let mut cur = root.clone();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        let next = match JsFuture::from(cur.get_directory_handle(part)).await {
            Ok(h) => h.unchecked_into(),
            Err(_) => {
                // Case-insensitive fallback.
                let entries = list_dir(&cur).await?;
                let found = entries.into_iter().find(|(n, is_dir)| *is_dir && n.eq_ignore_ascii_case(part));
                match found {
                    Some((n, _)) => JsFuture::from(cur.get_directory_handle(&n)).await.map_err(js_err)?.unchecked_into(),
                    None => return Err(Error::not_found(format!("directory {rel}"))),
                }
            }
        };
        cur = next;
    }
    Ok(cur)
}

/// (name, is_directory) for each entry.
async fn list_dir(h: &FileSystemDirectoryHandle) -> Result<Vec<(String, bool)>> {
    Ok(list_entries(h).await?.into_iter().map(|(n, v)| (n, Reflect::get(&v, &"kind".into()).ok().and_then(|k| k.as_string()).as_deref() == Some("directory"))).collect())
}

async fn list_entries(h: &FileSystemDirectoryHandle) -> Result<Vec<(String, JsValue)>> {
    let values: js_sys::Function = Reflect::get(h, &"values".into()).map_err(js_err)?.unchecked_into();
    let iter = values.call0(h).map_err(js_err)?;
    let next: js_sys::Function = Reflect::get(&iter, &"next".into()).map_err(js_err)?.unchecked_into();
    let mut out = Vec::new();
    loop {
        let r = JsFuture::from(js_sys::Promise::from(next.call0(&iter).map_err(js_err)?)).await.map_err(js_err)?;
        if Reflect::get(&r, &"done".into()).ok().and_then(|d| d.as_bool()).unwrap_or(true) {
            break;
        }
        let v = Reflect::get(&r, &"value".into()).map_err(js_err)?;
        let name = Reflect::get(&v, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
        out.push((name, v));
    }
    Ok(out)
}

fn walk_handle<'a>(dir: FileSystemDirectoryHandle, prefix: String, out: Rc<RefCell<Vec<FileEntry>>>, progress: &'a dyn Fn(u32)) -> LocalBoxFuture<'a, Result<()>> {
    Box::pin(async move {
        let entries = list_entries(&dir).await?;
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for (name, v) in entries {
            let kind = Reflect::get(&v, &"kind".into()).ok().and_then(|k| k.as_string()).unwrap_or_default();
            if kind == "directory" {
                if !SKIP_DIRS.contains(&name.to_ascii_lowercase().as_str()) {
                    subdirs.push((name, v.unchecked_into::<FileSystemDirectoryHandle>()));
                }
            } else {
                files.push((name, v.unchecked_into::<FileSystemFileHandle>()));
            }
        }
        // File sizes need getFile(); fetch them concurrently.
        let sizes = join_all(files.iter().map(|(_, fh)| async move {
            JsFuture::from(fh.get_file()).await.ok().map(|f| f.unchecked_into::<File>().size() as u64).unwrap_or(0)
        }))
        .await;
        {
            let mut o = out.borrow_mut();
            for ((name, _), size) in files.iter().zip(sizes) {
                o.push(FileEntry { path: format!("{prefix}{name}"), size });
            }
            progress(o.len() as u32);
        }
        let futs = subdirs.into_iter().map(|(name, h)| walk_handle(h, format!("{prefix}{name}/"), out.clone(), progress));
        for r in join_all(futs).await {
            r?;
        }
        Ok(())
    })
}
