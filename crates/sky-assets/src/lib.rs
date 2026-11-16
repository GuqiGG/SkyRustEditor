//! Asset directory recognition, indexing, version fingerprinting and diffing.
//!
//! Everything here is pure: the platform layer (browser worker or native CLI)
//! walks the directory and hands over a flat list of [`FileEntry`]s.

pub mod detect;
pub mod diff;
pub mod index;

pub use detect::{detect_root, RootGuess};
pub use diff::{diff, IndexDiff};
pub use index::{AssetIndex, FileEntry, LevelEntry, ShaderEntry, ShaderVariant};
