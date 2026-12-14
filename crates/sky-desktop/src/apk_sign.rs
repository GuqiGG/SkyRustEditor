//! Local signing for exported monolithic APKs. This module never uploads files or modifies the input.
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use zip::ZipArchive;

const LATEST_MANIFEST_SHA256: &str = "03b2bbd3c6f9c08a370d20bee13ae90eff177899655ec8d7de9d3aec85168b47";
const KEY_ALIAS: &str = "sky-editor";
static UNIQUE: AtomicU64 = AtomicU64::new(0);

/// Signs one already-exported latest monolithic APK and returns a user-facing local-certificate notice.
/// Existing output is never overwritten; split/APKS containers and unrecognized manifests are rejected.
pub fn sign(unsigned: &Path, output: &Path, key_dir: &Path) -> Result<String> {
    ensure!(unsigned.is_file(), "待签名APK不存在");
    ensure!(!output.exists(), "签名输出已存在，拒绝覆盖：{}", output.display());
    ensure!(unsigned != output, "输入和输出路径不能相同");
    let manifest_hash = apk_manifest_sha256(unsigned)?;
    ensure!(manifest_hash == LATEST_MANIFEST_SHA256, "仅支持已验证的latest单体APK；split或未知APK不支持签名");

    fs::create_dir_all(key_dir).with_context(|| format!("无法创建本地签名目录：{}", key_dir.display()))?;
    let sdk = android_sdk()?;
    let (zipalign, apksigner) = find_signing_tools(&sdk)?;
    let java = find_java()?;
    let keytool = find_keytool()?;
    let key = key_dir.join("sky-editor.p12");
    let store_password_path = key_dir.join("sky-editor.pass");
    ensure!(key.exists() == store_password_path.exists(), "签名密钥文件不完整，请先备份后手动修复");
    if !key.exists() {
        let password = new_password()?;
        create_secret(&store_password_path, &password)?;
        let created = (|| -> Result<()> {
            let result = Command::new(&keytool)
                .args([OsString::from("-genkeypair"), OsString::from("-noprompt"), OsString::from("-storetype"), OsString::from("PKCS12"), OsString::from("-keystore")])
                .arg(&key)
                .args(["-alias", KEY_ALIAS, "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000", "-dname", "CN=Sky Rust Editor, OU=Local APK Signing, O=Sky Rust Editor, C=US"])
                .arg("-storepass:file").arg(&store_password_path)
                .output().context("无法启动JDK keytool")?;
            check_output("keytool", result)?;
            Ok(())
        })();
        if let Err(err) = created {
            let _ = fs::remove_file(&store_password_path);
            let _ = fs::remove_file(&key);
            return Err(err);
        }
    }

    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("无法创建APK输出目录：{}", parent.display()))?;
    ensure!(!output.exists(), "签名输出已存在，拒绝覆盖");
    let work = create_work_dir(parent)?;
    let aligned = work.join("aligned.apk");
    let signed = work.join("signed.apk");
    let result = (|| -> Result<String> {
        // Only the installed SDK's legacy 4 KiB mode is used until 16 KiB compatibility is validated.
        let align_args = vec![OsString::from("-f"), OsString::from("-p"), OsString::from("4")];
        run(&zipalign, align_args, unsigned.as_os_str(), &aligned)?;
        let signer = Command::new(&java)
            .arg("-jar").arg(&apksigner).arg("sign")
            .arg("--ks").arg(&key)
            .arg("--ks-key-alias").arg(KEY_ALIAS)
            // PKCS12 uses the store password for its key; omit --key-pass so apksigner reads the file once.
            .arg("--ks-pass").arg(format!("file:{}", store_password_path.display()))
            .arg("--v1-signing-enabled").arg("true")
            .arg("--v2-signing-enabled").arg("true")
            .arg("--v3-signing-enabled").arg("true")
            .arg("--out").arg(&signed)
            .arg(&aligned).output().context("无法启动apksigner")?;
        check_output("apksigner sign", signer)?;
        let verify = Command::new(&java).arg("-jar").arg(&apksigner).arg("verify").arg("--verbose").arg("--print-certs").arg(&signed)
            .output().context("无法启动apksigner verify")?;
        let certificate = check_output("apksigner verify", verify)?;
        let zipcheck = Command::new(&zipalign).arg("-c").arg("-p").arg("4").arg(&signed).output().context("无法启动zipalign校验")?;
        check_output("zipalign check", zipcheck)?;
        ensure!(!output.exists(), "签名输出已存在，拒绝覆盖");
        publish_new_file(&signed, output).with_context(|| format!("无法以不覆盖方式发布签名APK：{}", output.display()))?;
        Ok(certificate)
    })();
    let _ = fs::remove_dir_all(&work);
    let cert = result?;
    Ok(format!("APK已由本机Sky Rust Editor独立证书签名并通过签名与zipalign校验。当前zipalign流程按4 KiB页对齐；尚未验证16 KiB设备兼容。此独立证书无法覆盖官方签名安装；未自动安装或启动。证书信息：\n{}", cert.trim()))
}

fn apk_manifest_sha256(path: &Path) -> Result<String> {
    let file = File::open(path).context("无法读取待签名APK")?;
    let mut zip = ZipArchive::new(file).context("待签名文件不是有效APK ZIP")?;
    let mut manifest = zip.by_name("AndroidManifest.xml").context("APK缺少AndroidManifest.xml（split容器不支持）")?;
    ensure!(manifest.size() <= 32 << 20, "AndroidManifest.xml异常过大");
    let mut hash = Sha256::new();
    let mut buf = [0u8; 8192];
    loop { let n = manifest.read(&mut buf)?; if n == 0 { break; } hash.update(&buf[..n]); }
    Ok(format!("{:x}", hash.finalize()))
}

fn android_sdk() -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for name in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(v) = env::var_os(name).filter(|v| !v.is_empty()) { candidates.push(PathBuf::from(v)); }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") { candidates.push(PathBuf::from(local).join("Android/Sdk")); }
    candidates.into_iter().find(|p| p.join("build-tools").is_dir()).context("未找到Android SDK build-tools（ANDROID_SDK_ROOT/ANDROID_HOME/LOCALAPPDATA）")
}
fn find_signing_tools(sdk: &Path) -> Result<(PathBuf, PathBuf)> {
    let mut dirs = fs::read_dir(sdk.join("build-tools"))?.filter_map(std::result::Result::ok).filter(|e| e.path().is_dir()).map(|e| e.path()).collect::<Vec<_>>();
    dirs.sort_by(|a, b| version_parts(b).cmp(&version_parts(a)));
    for dir in dirs {
        let zipalign = dir.join(if cfg!(windows) { "zipalign.exe" } else { "zipalign" });
        let apksigner = dir.join("lib/apksigner.jar");
        if zipalign.is_file() && apksigner.is_file() { return Ok((zipalign, apksigner)); }
    }
    bail!("Android SDK build-tools中找不到成套zipalign与lib/apksigner.jar")
}
fn version_parts(path: &Path) -> Vec<u64> {
    path.file_name().and_then(|name| name.to_str()).unwrap_or("").split('.').map(|part| part.parse().unwrap_or(0)).collect()
}
fn find_java_tool(name: &str) -> Result<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.into() };
    if let Some(home) = env::var_os("JAVA_HOME") { let p = PathBuf::from(home).join("bin").join(&exe); if p.is_file() { return Ok(p); } }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) { let p = dir.join(&exe); if p.is_file() { return Ok(p); } }
    }
    bail!("找不到JDK {name}；请配置JAVA_HOME或PATH")
}
fn find_java() -> Result<PathBuf> { find_java_tool("java") }
fn find_keytool() -> Result<PathBuf> { find_java_tool("keytool") }
fn check_output(tool: &str, out: Output) -> Result<String> {
    if !out.status.success() {
        bail!("{tool}失败（退出码 {:?}）：{}", out.status.code(), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}
fn publish_new_file(source: &Path, destination: &Path) -> Result<()> {
    let mut input = File::open(source)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut output = options.open(destination)?;
    if let Err(error) = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all()) {
        let _ = fs::remove_file(destination);
        return Err(error).context("签名APK复制到目标路径失败");
    }
    Ok(())
}

fn run(program: &Path, args: Vec<OsString>, input: &std::ffi::OsStr, output: &Path) -> Result<()> {
    let result = Command::new(program).args(args).arg(input).arg(output).output().with_context(|| format!("无法启动{}", program.display()))?;
    check_output("zipalign", result)?;
    Ok(())
}
fn create_work_dir(parent: &Path) -> Result<PathBuf> {
    for _ in 0..16 {
        let dir = unique_path(parent, "sky-sign-work", "");
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err).context("无法创建临时签名目录"),
        }
    }
    bail!("无法分配唯一临时签名目录")
}
fn unique_path(dir: &Path, prefix: &str, suffix: &str) -> PathBuf {
    let nonce = UNIQUE.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{prefix}-{}-{nonce}{suffix}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()))
}
fn new_password() -> Result<String> {
    let mut bytes = [0u8; 32];
    #[cfg(windows)] {
        #[link(name = "bcrypt")]
        unsafe extern "system" { fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, buffer: *mut u8, length: u32, flags: u32) -> i32; }
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 2.
        let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, 2) };
        ensure!(status >= 0, "Windows系统随机数生成器失败");
    }
    #[cfg(not(windows))] {
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn create_secret(path: &Path, secret: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).context("无法安全创建签名密码文件")?;
    if let Err(err) = writeln!(file, "{secret}") {
        let _ = fs::remove_file(path);
        return Err(err.into());
    }
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with SKY_TEST_APK_UNSIGNED and SKY_TEST_APK_SIGNED set to a disposable exported fixture.
    #[test]
    #[ignore = "requires a generated latest unsigned APK fixture and Android SDK/JDK"]
    fn signs_exported_fixture() {
        let unsigned = PathBuf::from(env::var_os("SKY_TEST_APK_UNSIGNED").expect("set SKY_TEST_APK_UNSIGNED"));
        let output = PathBuf::from(env::var_os("SKY_TEST_APK_SIGNED").expect("set SKY_TEST_APK_SIGNED"));
        let key_dir = output.parent().unwrap_or_else(|| Path::new(".")).join(".sky-apk-sign-test-key");
        let notice = sign(&unsigned, &output, &key_dir).expect("fixture signing and verification");
        assert!(output.is_file(), "signed fixture must exist");
        assert!(notice.contains("独立证书") && notice.contains("16 KiB"), "notice must preserve certificate and alignment limitations");
    }
}
