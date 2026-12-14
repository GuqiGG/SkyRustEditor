//! Latest-package discovery and confirmed, cancellable streaming downloads.
use std::{fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc}, time::{Duration, Instant}};
use reqwest::{blocking::{Client, Response}, redirect::Policy, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const ENDPOINT: &str = "https://gvqi.top/skyapk";
const MAX_APK: u64 = 8 * 1024 * 1024 * 1024;
const MAX_METADATA: u64 = 64 * 1024;
#[derive(Clone, Debug)]
pub struct Request { pub id: u64, action: String }
impl Request {
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > 256 { return None; }
        let value: Value = serde_json::from_str(text).ok()?;
        let id = value.get("id")?.as_u64()?;
        let action = value.get("action")?.as_str()?;
        matches!(action, "metadata" | "start" | "cancel").then(|| Self { id, action: action.into() })
    }
}
#[derive(Clone, Debug)]
struct Package { url: String, version: Option<String>, size: Option<u64>, sha256: Option<String> }
#[derive(Default)]
struct State { package: Option<Package>, active: Option<(u64, Arc<AtomicBool>)> }
pub struct Worker { cache: PathBuf, state: Arc<Mutex<State>> }
impl Worker {
    pub fn new(cache: PathBuf) -> Self { Self { cache, state: Arc::default() } }
    pub fn request(&self, request: Request, emit: impl Fn(Value) + Send + 'static) {
        let state = self.state.clone();
        let cache = self.cache.clone();
        if request.action == "cancel" {
            let locked = state.lock().unwrap();
            if let Some((id, cancel)) = &locked.active { if *id == request.id { cancel.store(true, Ordering::SeqCst); } }
            return;
        }
        let mut locked = state.lock().unwrap();
        if locked.active.is_some() { emit(json!({"id":request.id,"state":"busy","error":"另一个包体任务正在进行。"})); return; }
        let cancel = Arc::new(AtomicBool::new(false));
        locked.active = Some((request.id, cancel.clone()));
        let package = locked.package.clone();
        if request.action == "metadata" { locked.package = None; }
        drop(locked);
        std::thread::spawn(move || {
            let id = request.id;
            let result: Result<(), String> = (|| {
                if request.action == "metadata" {
                    let (tx, rx) = mpsc::sync_channel(1);
                    std::thread::spawn(move || { let _ = tx.send(discover()); });
                    let discovered = loop {
                        if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                        match rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(result) => break result?,
                            Err(mpsc::RecvTimeoutError::Timeout) => {},
                            Err(_) => return Err("包体检查意外终止。".into()),
                        }
                    };
                    match discovered {
                        Some(package) => {
                            if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                            state.lock().unwrap().package = Some(package.clone());
                            emit(json!({"id":id,"state":"ready","version":package.version,"total":package.size,"sha256":package.sha256}));
                        }
                        None => emit(json!({"id":id,"state":"empty","message":"还没有导入包体"})),
                    }
                } else {
                    let package = package.ok_or("请先检查最新版包体信息。")?;
                    let path = download(&package, &cache, id, &cancel, &emit)?;
                    if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                    emit(json!({"id":id,"state":"importing","message":"下载完成，正在创建独立资源库…"}));
                    // The existing importer always allocates a fresh library id.
                    let source = super::legacy::import(&path)?;
                    emit(json!({"id":id,"state":"complete","source":source}));
                }
                Ok(())
            })();
            state.lock().unwrap().active = None;
            if let Err(error) = result {
                emit(if error == "cancelled" { json!({"id":id,"state":"cancelled"}) } else { json!({"id":id,"state":"error","error":error}) });
            }
        });
    }
}
fn validate_url(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| "包体下载地址无效。")?;
    let host = url.host_str().ok_or("包体下载地址缺少主机名。")?;
    let local_ip = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok().map(|ip| match ip {
        std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast(),
        std::net::IpAddr::V6(ip) => ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00 == 0xfc00) || (ip.segments()[0] & 0xffc0 == 0xfe80),
    }).unwrap_or(false);
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") || local_ip {
        return Err("仅允许公开 HTTPS 包体地址。".into());
    }
    Ok(url)
}
fn client() -> Result<Client, String> {
    Client::builder().https_only(true).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(1800))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || validate_url(attempt.url().as_str()).is_err() { attempt.error("不安全或过多的重定向") } else { attempt.follow() }
        })).user_agent("SkyEditor/APKDownloader").build().map_err(|e| e.to_string())
}
fn response(url: &str, timeout: Duration) -> Result<Response, String> {
    client()?.get(validate_url(url)?).timeout(timeout).header(reqwest::header::ACCEPT_ENCODING, "identity").send().map_err(|e| format!("连接包体服务失败：{e}"))
}
fn text_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| value.get(*key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned))
}
fn parse_metadata(value: &Value) -> Result<Option<Package>, String> {
    if value.get("ok") == Some(&Value::Bool(false)) {
        let error = text_field(value, &["error", "message"]).unwrap_or_else(|| "包体服务暂不可用。".into());
        if error.contains("还没有导入包体") { return Ok(None); }
        return Err(error);
    }
    let data = value.get("data").filter(|v| v.is_object()).unwrap_or(value);
    let url = text_field(data, &["url", "download_url", "downloadUrl", "apk_url", "apkUrl"])
        .ok_or("包体接口尚未返回有效的下载地址。")?;
    validate_url(&url)?;
    let size = ["size", "bytes", "file_size"].iter().find_map(|k| data.get(*k).and_then(Value::as_u64));
    if size.is_some_and(|n| n == 0 || n > MAX_APK) { return Err("服务返回的包体大小无效或超过 8 GiB。".into()); }
    let sha256 = text_field(data, &["sha256", "sha256sum"]).map(|s| s.to_ascii_lowercase());
    if sha256.as_ref().is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())) { return Err("服务返回的 SHA-256 无效。".into()); }
    Ok(Some(Package { url, size, sha256, version: text_field(data, &["version", "versionName", "version_name"]) }))
}
fn discover() -> Result<Option<Package>, String> {
    let response = response(ENDPOINT, Duration::from_secs(30))?;
    let status = response.status();
    let is_json = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|h| h.to_str().ok()).is_some_and(|v| v.contains("json"));
    if status.is_success() && !is_json {
        let size = response.content_length();
        if size.is_some_and(|n| n == 0 || n > MAX_APK) { return Err("包体大小无效或超过 8 GiB。".into()); }
        return Ok(Some(Package { url: response.url().to_string(), version: None, size, sha256: None }));
    }
    let mut body = Vec::new();
    response.take(MAX_METADATA + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if body.len() as u64 > MAX_METADATA { return Err("包体接口信息过大。".into()); }
    if let Ok(value) = serde_json::from_slice::<Value>(&body) {
        if status.is_success() || (status.as_u16() == 404 && value.get("ok") == Some(&Value::Bool(false))) { return parse_metadata(&value); }
    }
    Err(format!("包体服务返回 HTTP {}。请稍后重试。", status.as_u16()))
}
fn inspect_cache(path: &Path, package: &Package, cancel: &AtomicBool) -> Result<bool, String> {
    let Ok(mut file) = File::open(path) else { return Ok(false); };
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size == 0 || size > MAX_APK || package.size.is_some_and(|n| n != size) { return Ok(false); }
    let mut hasher = Sha256::new(); let mut buffer = [0u8; 65536]; let mut first = true;
    loop {
        if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        if first && !buffer[..n].starts_with(b"PK\x03\x04") { return Ok(false); }
        first = false; hasher.update(&buffer[..n]);
    }
    Ok(package.sha256.as_ref().is_none_or(|expected| format!("{:x}", hasher.finalize()) == *expected))
}
enum Chunk { Headers(Option<u64>), Bytes(Vec<u8>), End, Error(String) }
fn download(package: &Package, cache: &Path, id: u64, cancel: &AtomicBool, emit: &impl Fn(Value)) -> Result<PathBuf, String> {
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let key = format!("{:x}", Sha256::digest(format!("{}\n{:?}\n{:?}\n{:?}", package.url, package.version, package.size, package.sha256)));
    let complete = cache.join(format!("{key}.apk"));
    // An unversioned mutable endpoint cannot establish that an old cache is still latest.
    if (package.sha256.is_some() || package.version.is_some()) && inspect_cache(&complete, package, cancel)? { return Ok(complete); }
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let part = cache.join(format!("{key}-{nonce}.part"));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&part).map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::sync_channel(2);
        let url = package.url.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let mut response = response(&url, Duration::from_secs(1800))?;
                if !response.status().is_success() { return Err(format!("下载返回 HTTP {}。", response.status().as_u16())); }
                if tx.send(Chunk::Headers(response.content_length())).is_err() { return Ok(()); }
                loop {
                    let mut bytes = vec![0; 65536]; let n = response.read(&mut bytes).map_err(|e| format!("下载中断：{e}"))?;
                    if n == 0 { let _ = tx.send(Chunk::End); break; }
                    bytes.truncate(n); if tx.send(Chunk::Bytes(bytes)).is_err() { break; }
                }
                Ok(())
            })();
            if let Err(error) = result { let _ = tx.send(Chunk::Error(error)); }
        });
        let mut total = None; let mut received = 0u64; let mut hash = Sha256::new(); let mut signature = Vec::with_capacity(4);
        let mut sample = Instant::now(); let mut sample_bytes = 0; let mut speed = 0.0;
        emit(json!({"id":id,"state":"downloading","received":0,"total":total,"speed":0}));
        loop {
            if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Chunk::Headers(length)) => {
                    if length.is_some_and(|n| n == 0 || n > MAX_APK) { return Err("包体大小无效或超过 8 GiB。".into()); }
                    if let (Some(expected), Some(actual)) = (package.size, length) { if expected != actual { return Err("包体大小与接口信息不符，请重新检查版本。".into()); } }
                    // Only the actual response Content-Length makes transfer progress determinate.
                    total = length;
                }
                Ok(Chunk::Bytes(bytes)) => {
                    if signature.len() < 4 { signature.extend_from_slice(&bytes[..bytes.len().min(4 - signature.len())]); }
                    if signature.len() == 4 && signature != b"PK\x03\x04" { return Err("下载内容不是有效的 APK / ZIP 包体。".into()); }
                    received += bytes.len() as u64;
                    if received > MAX_APK || total.is_some_and(|n| received > n) || package.size.is_some_and(|n| received > n) { return Err("下载大小超过服务声明或 8 GiB 上限。".into()); }
                    file.write_all(&bytes).map_err(|e| format!("写入缓存失败：{e}"))?; hash.update(&bytes);
                    if sample.elapsed() >= Duration::from_millis(200) {
                        speed = (received - sample_bytes) as f64 / sample.elapsed().as_secs_f64(); sample = Instant::now(); sample_bytes = received;
                        emit(json!({"id":id,"state":"downloading","received":received,"total":total,"speed":speed}));
                    }
                }
                Ok(Chunk::End) => break,
                Ok(Chunk::Error(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if sample.elapsed() >= Duration::from_secs(1) { speed = (received - sample_bytes) as f64 / sample.elapsed().as_secs_f64(); sample = Instant::now(); sample_bytes = received; emit(json!({"id":id,"state":"downloading","received":received,"total":total,"speed":speed})); }
                }
                Err(_) => return Err("下载连接意外关闭。".into()),
            }
        }
        if received < 4 || total.is_some_and(|n| n != received) || package.size.is_some_and(|n| n != received) { return Err("包体下载不完整。".into()); }
        if package.sha256.as_ref().is_some_and(|expected| *expected != format!("{:x}", hash.finalize())) { return Err("SHA-256 校验失败，请重试。".into()); }
        file.sync_all().map_err(|e| e.to_string())?; drop(file);
        if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
        // Never replace a complete cache entry, even if it failed validation.
        let destination = if complete.exists() { cache.join(format!("{key}-{nonce}.apk")) } else { complete };
        fs::rename(&part, &destination).map_err(|e| e.to_string())?;
        emit(json!({"id":id,"state":"downloading","received":received,"total":Some(received),"speed":speed}));
        Ok(destination)
    })();
    let _ = fs::remove_file(&part);
    result
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn empty_is_not_a_version() { assert!(parse_metadata(&json!({"ok":false,"error":"还没有导入包体"})).unwrap().is_none()); }
    #[test] fn live_metadata_shape_accepts_large_apk() {
        let value = json!({"name":"Sky 光遇国际服","package":"com.tgc.sky.android","version":"0.35.2","file":"sky-global-0.35.2.apk","format":"apk","source_format":"apks","resigned":true,"size":2854004003u64,"sha256":"66712115a933bbad087f61135113d3517bc092860dcb633deb4285f294e1788e","ok":true,"url":"https://gvqi.top/skyapk/download"});
        let package = parse_metadata(&value).unwrap().unwrap();
        assert_eq!(package.url, "https://gvqi.top/skyapk/download");
        assert_eq!(package.version.as_deref(), Some("0.35.2"));
        assert_eq!(package.size, Some(2854004003));
        assert_eq!(package.sha256.as_deref(), Some("66712115a933bbad087f61135113d3517bc092860dcb633deb4285f294e1788e"));
    }
    #[test] fn complete_cache_is_checked_and_cancel_does_not_remove_it() {
        let root = std::env::temp_dir().join(format!("sky-apk-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let path = root.join("complete.apk");
        let bytes = b"PK\x03\x04test-package";
        fs::write(&path, bytes).unwrap();
        let package = Package { url: "https://example.com/a.apk".into(), version: None, size: Some(bytes.len() as u64), sha256: Some(format!("{:x}", Sha256::digest(bytes))) };
        assert!(inspect_cache(&path, &package, &AtomicBool::new(false)).unwrap());
        assert_eq!(inspect_cache(&path, &package, &AtomicBool::new(true)).unwrap_err(), "cancelled");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let wrong = Package { size: Some(1), ..package.clone() };
        assert!(!inspect_cache(&path, &wrong, &AtomicBool::new(false)).unwrap());
        let wrong = Package { sha256: Some("0".repeat(64)), ..package };
        assert!(!inspect_cache(&path, &wrong, &AtomicBool::new(false)).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
    #[test] fn rejects_unsafe_urls_and_metadata() {
        for url in ["http://gvqi.top/a.apk", "https://user:pass@example.com/a", "https://127.0.0.1/a", "https://[::1]/a", "https://localhost/a"] { assert!(validate_url(url).is_err(), "{url}"); }
        assert!(parse_metadata(&json!({"url":"https://example.com/a.apk","sha256":"fake"})).is_err());
        assert!(parse_metadata(&json!({"url":"https://example.com/a.apk","size":MAX_APK+1})).is_err());
        assert!(parse_metadata(&json!({"url":"https://example.com/a.apk"})).unwrap().unwrap().size.is_none());
        assert!(Request::parse(r#"{"id":1,"action":"start","url":"https://example.com"}"#).is_some());
        assert!(Request::parse(r#"{"id":1,"action":"execute"}"#).is_none());
    }
}
