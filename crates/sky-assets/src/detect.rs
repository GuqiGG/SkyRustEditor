//! Find `data/assets` inside whatever directory the user picked.
//!
//! The user may pick the game root, `data`, or `assets` itself. We never
//! assume a drive or Steam library path — only the directory's structure.

use serde::{Deserialize, Serialize};

/// Markers that identify an `assets` directory, relative to it.
pub const SHADER_DIR: &str = "initial/Data/Shaders/Bin";
pub const MANIFEST: &str = "initial/Data/Manifests/win/resource.manifest";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RootGuess {
    /// The picked directory is `assets`.
    IsAssets,
    /// `assets` is at this sub-path (`data/assets` or `assets`).
    Inside(String),
    /// Not recognised; carries what was looked for.
    NotFound { looked_for: Vec<String> },
}

/// `top_level` lists entries directly under the picked directory (names only),
/// `has` answers whether a relative path exists (cheap probe on the VFS).
pub fn detect_root(top_level: &[String], has: impl Fn(&str) -> bool) -> RootGuess {
    let lower: Vec<String> = top_level.iter().map(|s| s.to_ascii_lowercase()).collect();
    if lower.iter().any(|s| s == "initial") && has(SHADER_DIR) {
        return RootGuess::IsAssets;
    }
    for prefix in ["data/assets", "assets"] {
        let first = prefix.split('/').next().unwrap();
        if lower.iter().any(|s| s == first) && has(&format!("{prefix}/{SHADER_DIR}")) {
            return RootGuess::Inside(prefix.to_string());
        }
    }
    RootGuess::NotFound {
        looked_for: vec![
            SHADER_DIR.to_string(),
            format!("data/assets/{SHADER_DIR}"),
            format!("assets/{SHADER_DIR}"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_variants() {
        let has = |p: &str| p.ends_with(SHADER_DIR);
        assert_eq!(detect_root(&["initial".into(), "dawn".into()], has), RootGuess::IsAssets);
        assert_eq!(detect_root(&["data".into(), "Sky.exe".into()], has), RootGuess::Inside("data/assets".into()));
        assert!(matches!(detect_root(&["foo".into()], |_| false), RootGuess::NotFound { .. }));
    }
}
