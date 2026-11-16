//! Shared foundation: errors, little-endian reader, path normalisation, hashing.

pub mod error;
pub mod hash;
pub mod path;
pub mod reader;

pub use error::{Error, Result, ResultExt};
pub use reader::Reader;
