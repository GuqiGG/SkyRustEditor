use anyhow::{ensure, Context, Result};
use std::{collections::HashMap, fs, path::{Component, Path}};

const MANIFEST: &str = "initial/Data/Manifests/win/resource.manifest";

struct Entry { key: String, size: u32, sha1: [u8; 20] }

fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(offset..offset + 4).context("truncated native manifest")?.try_into()?))
}

fn text(bytes: &[u8], offset: usize, start: usize) -> Result<&str> {
    ensure!(offset >= start, "native manifest string points into records");
    let tail = bytes.get(offset..).context("native manifest string outside file")?;
    let end = tail.iter().position(|b| *b == 0).context("unterminated native manifest string")?;
    Ok(std::str::from_utf8(&tail[..end])?)
}

fn safe_path(path: &str) -> bool {
    !path.is_empty() && !path.contains('\\') && !path.contains(':')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

fn parse(bytes: &[u8]) -> Result<HashMap<String, Entry>> {
    ensure!(bytes.len() <= 8 * 1024 * 1024 && bytes.get(..16) == Some(b"\0TGCManifest\r\n\0\0"), "unsupported native resource manifest");
    ensure!(word(bytes, 16)? == 3 && word(bytes, 20)? as usize == bytes.len(), "native manifest version or length mismatch");
    let count = word(bytes, 28)? as usize;
    ensure!(count <= 100_000, "native manifest entry budget exceeded");
    let start = 44usize.checked_add(count.checked_mul(28).context("manifest overflow")?).context("manifest overflow")?;
    ensure!(start <= bytes.len(), "truncated native manifest records");
    let mut entries = HashMap::new();
    for i in 0..count {
        let at = 44 + i * 28;
        let bundle = text(bytes, word(bytes, at + 8)? as usize, start)?;
        let path = text(bytes, word(bytes, at + 12)? as usize, start)?;
        ensure!(safe_path(bundle) && !bundle.contains('/') && safe_path(path) && path.starts_with("Data/"), "unsafe native manifest path");
        let hash_at = word(bytes, at + 16)? as usize;
        ensure!(hash_at >= start, "native manifest hash points into records");
        let sha1 = bytes.get(hash_at..hash_at + 20).context("truncated native resource hash")?.try_into()?;
        let entry = Entry { key: format!("{bundle}/{path}"), size: word(bytes, at + 4)?, sha1 };
        ensure!(entries.insert(path.to_ascii_lowercase(), entry).is_none(), "ambiguous native resource path");
    }
    Ok(entries)
}

// Only reference immutable, already indexed game resources; never add or rewrite the manifest.
pub(super) fn verify_existing(assets: &Path, key: &str) -> Result<()> {
    ensure!(safe_path(key), "unsafe native resource key");
    let (_, relative) = key.split_once('/').context("native resource lacks bundle")?;
    let entries = parse(&fs::read(assets.join(MANIFEST))?)?;
    let entry = entries.get(&relative.to_ascii_lowercase()).context("resource is absent from Steam native manifest")?;
    ensure!(entry.key.eq_ignore_ascii_case(key), "native manifest resource belongs to a different bundle");
    let root = assets.canonicalize()?;
    let file = assets.join(&entry.key).canonicalize()?;
    ensure!(file.starts_with(&root), "native resource escapes assets");
    ensure!(fs::metadata(&file)?.len() == u64::from(entry.size), "native resource size differs from manifest");
    let bytes = fs::read(file)?;
    ensure!(digest(&bytes)? == entry.sha1, "native resource hash differs from manifest");
    Ok(())
}

pub(super) fn resolve_existing(assets: &Path, relative: &str) -> Result<String> {
    ensure!(safe_path(relative), "unsafe native resource path");
    let entries = parse(&fs::read(assets.join(MANIFEST))?)?;
    let key = entries.get(&relative.to_ascii_lowercase()).context("resource is absent from Steam native manifest")?.key.clone();
    verify_existing(assets, &key)?;
    Ok(key)
}

#[cfg(windows)]
fn digest(bytes: &[u8]) -> Result<[u8; 20]> {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptOpenAlgorithmProvider(handle: *mut *mut c_void, algorithm: *const u16, implementation: *const u16, flags: u32) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
        fn BCryptHash(handle: *mut c_void, secret: *const u8, secret_len: u32, input: *const u8, input_len: u32, output: *mut u8, output_len: u32) -> i32;
    }
    let mut handle = std::ptr::null_mut();
    let algorithm: Vec<u16> = "SHA1\0".encode_utf16().collect();
    let input_len = u32::try_from(bytes.len())?;
    let mut output = [0; 20];
    unsafe {
        ensure!(BCryptOpenAlgorithmProvider(&mut handle, algorithm.as_ptr(), std::ptr::null(), 0) >= 0, "cannot open native SHA1 provider");
        let status = BCryptHash(handle, std::ptr::null(), 0, bytes.as_ptr(), input_len, output.as_mut_ptr(), 20);
        let closed = BCryptCloseAlgorithmProvider(handle, 0);
        ensure!(status >= 0 && closed >= 0, "native resource hash failed");
    }
    Ok(output)
}

#[cfg(not(windows))]
fn digest(_: &[u8]) -> Result<[u8; 20]> { anyhow::bail!("native Steam resource verification requires Windows") }

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(path: &str) -> Vec<u8> {
        let mut bytes = vec![0; 72];
        bytes[..16].copy_from_slice(b"\0TGCManifest\r\n\0\0");
        bytes[16..20].copy_from_slice(&3u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&1u32.to_le_bytes());
        bytes[52..56].copy_from_slice(&72u32.to_le_bytes());
        bytes.extend_from_slice(b"initial\0");
        let at = bytes.len() as u32;
        bytes[56..60].copy_from_slice(&at.to_le_bytes());
        bytes.extend_from_slice(path.as_bytes()); bytes.push(0);
        let at = bytes.len() as u32;
        bytes[60..64].copy_from_slice(&at.to_le_bytes());
        bytes.extend_from_slice(&[0; 20]);
        let len = bytes.len() as u32;
        bytes[20..24].copy_from_slice(&len.to_le_bytes());
        bytes
    }
    #[test]
    fn manifest_parser_rejects_offsets_versions_and_unsafe_paths() {
        let bytes = fixture("Data/Meshes/Bin/Cube.mesh");
        assert_eq!(parse(&bytes).unwrap()["data/meshes/bin/cube.mesh"].key, "initial/Data/Meshes/Bin/Cube.mesh");
        let mut bad = bytes.clone(); bad[56..60].copy_from_slice(&44u32.to_le_bytes()); assert!(parse(&bad).is_err());
        let mut bad = bytes.clone(); bad[16..20].copy_from_slice(&4u32.to_le_bytes()); assert!(parse(&bad).is_err());
        for path in ["Data/../secret", "Data/./secret", "Data//secret"] {
            assert!(parse(&fixture(path)).is_err());
        }
    }
    #[test]
    #[cfg(windows)]
    fn native_sha1_matches_known_digest() {
        assert_eq!(digest(b"abc").unwrap(), [0xa9,0x99,0x3e,0x36,0x47,0x06,0x81,0x6a,0xba,0x3e,0x25,0x71,0x78,0x50,0xc2,0x6c,0x9c,0xd0,0xd8,0x9d]);
    }
    #[test]
    #[ignore = "requires installed Steam assets; reads only immutable original resources"]
    fn installed_manifest_verifies_existing_cube_and_foreign_boat() {
        let assets = std::path::PathBuf::from(std::env::var_os("SKY_TEST_STEAM_ASSETS").unwrap());
        verify_existing(&assets, "initial/Data/Meshes/Bin/Cube.mesh").unwrap();
        verify_existing(&assets, "dawn/Data/Meshes/Bin/BoatDayAnimCheap_01.mesh").unwrap();
        assert!(verify_existing(&assets, "initial/Data/Meshes/Bin/BoatDayAnimCheap_01.mesh").is_err());
    }
}
