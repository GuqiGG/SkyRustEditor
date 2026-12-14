use super::*;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn request(addr: SocketAddr, method: &str, path: &str, host: &str) -> (String, Vec<u8>) {
    let timeout = Duration::from_secs(5);
    let mut socket = TcpStream::connect_timeout(&addr, timeout).unwrap();
    socket.set_read_timeout(Some(timeout)).unwrap();
    write!(socket, "{method} {path} HTTP/1.1\r\nHost: {host}:{}\r\nConnection: close\r\n\r\n", addr.port()).unwrap();
    let mut response = Vec::new();
    socket.read_to_end(&mut response).unwrap();
    let end = response.windows(4).position(|p| p == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8_lossy(&response[..end]).to_ascii_lowercase();
    let body = response.split_off(end + 4);
    if method != "HEAD" && headers.lines().any(|line| line == "transfer-encoding: chunked") {
        let mut remaining = body.as_slice();
        let mut decoded = Vec::new();
        loop {
            let line_end = remaining.windows(2).position(|p| p == b"\r\n").unwrap();
            let size = std::str::from_utf8(&remaining[..line_end]).unwrap().split(';').next().unwrap();
            let size = usize::from_str_radix(size, 16).unwrap();
            remaining = &remaining[line_end + 2..];
            if size == 0 { break; }
            decoded.extend_from_slice(&remaining[..size]);
            assert_eq!(&remaining[size..size + 2], b"\r\n");
            remaining = &remaining[size + 2..];
        }
        (headers, decoded)
    } else {
        (headers, body)
    }
}

#[test]
fn browser_serves_editor_and_read_only_assets_on_loopback() {
    let root = std::env::temp_dir().join(format!(
        "sky-browser-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    let assets = root.join("assets");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir(root.join("Strings")).unwrap();
    fs::write(assets.join("test file.bin"), b"asset").unwrap();
    fs::write(root.join("Strings/test.strings"), b"strings").unwrap();
    fs::write(root.join("outside.bin"), b"private").unwrap();

    let server = tiny_http::Server::http((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let list = OnceLock::new();
            for _ in 0..8 {
                let Some(req) = server.recv_timeout(Duration::from_secs(5)).unwrap() else { break };
                browser_request(req, &assets, &list, &[], addr.port());
            }
        });
        let (headers, page) = request(addr, "GET", "/?dev=1", "localhost");
        assert!(headers.starts_with("http/1.1 200"));
        assert!(headers.contains("content-type: text/html"));
        assert!(headers.contains("cross-origin-opener-policy: same-origin"));
        assert!(!headers.contains("access-control-allow-origin"));
        assert_eq!(page, web::FILES.iter().find(|(p, _)| *p == "index.html").unwrap().1);
        let (headers, body) = request(addr, "HEAD", "/boot.js", "127.0.0.1");
        assert!(headers.contains("content-type: text/javascript"));
        assert!(body.is_empty());
        let (_, body) = request(addr, "GET", "/__assets/__list.json", "localhost");
        assert_eq!(body, br#"[["test file.bin",5]]"#);
        let (_, body) = request(addr, "GET", "/__assets/test%20file.bin", "localhost");
        assert_eq!(body, b"asset");
        let (_, body) = request(addr, "GET", "/__assets/__strings/test.strings", "localhost");
        assert_eq!(body, b"strings");
        let (headers, _) = request(addr, "GET", "/__assets/%2e%2e%5coutside.bin", "localhost");
        assert!(headers.starts_with("http/1.1 403"));
        let (headers, _) = request(addr, "POST", "/", "localhost");
        assert!(headers.starts_with("http/1.1 405"));
        let (headers, _) = request(addr, "GET", "/__assets/__list.json", "example.org");
        assert!(headers.starts_with("http/1.1 403"));
        worker.join().unwrap();
    });
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires a bundled runtime and local APK, IPA, ZIP fixtures"]
fn bundled_import_converts_legacy_packages_without_path_tools() {
    let inputs = ["SKY_TEST_APK", "SKY_TEST_IPA", "SKY_TEST_ZIP"].map(|key| {
        PathBuf::from(std::env::var_os(key).expect(key))
    });
    let root = std::env::temp_dir().join(format!("sky-runtime-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let result = (|| -> Result<(), String> {
        for (i, package) in inputs.iter().enumerate() {
            let root = root.join(i.to_string());
            let id = legacy::import_into(package, &root)?;
            let levels = root.join(id).join("zlegacy/Data/Levels");
            let mut total = 0;
            for level in fs::read_dir(levels).map_err(|e| e.to_string())? {
                let level = level.map_err(|e| e.to_string())?;
                let mut file = fs::File::open(level.path().join("BstBaked.meshes")).map_err(|e| e.to_string())?;
                let mut header = [0; 8];
                file.read_exact(&mut header).map_err(|e| e.to_string())?;
                if &header != b"LVL0\x3d\0\0\0" {
                    return Err(format!("unexpected level version: {header:?}"));
                }
                total += 1;
            }
            if total == 0 || root.read_dir().map_err(|e| e.to_string())?.count() != 1 {
                return Err("missing converted levels or temporary files left behind".into());
            }
            println!("{}: {total} converted levels", package.display());
        }
        Ok(())
    })();
    fs::remove_dir_all(root).unwrap();
    result.unwrap();
}

#[test]
fn percent_decoder_handles_invalid_escapes_and_utf8() {
    assert_eq!(percent_decode("%aé"), "%aé");
    assert_eq!(percent_decode("%E5%85%89"), "光");
}
