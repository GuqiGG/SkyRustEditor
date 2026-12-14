//! Game data formats. Pure Rust, no browser dependencies, so every parser can
//! be regression-tested natively against a real `assets` directory with
//! `sky-tools`.
//!
//! Format status (details in `docs/FORMATS.md`):
//! - `shader_ref`  `.win.ref` reflection          — parsed
//! - `ktx`         KTX 1.1 textures               — parsed
//! - `mesh`        `*.mesh` (v32, plain streams)  — parsed; zipped avatar streams pending
//! - `tgcl`        `Objects.level.bin`            — parsed (all levels to EOF)
//! - `baked`       `BstBaked.meshes` GEO0         — parsed; LOD0/METR pending
//! - `level`       renderable view over TGCL      — mesh instances, materials

pub mod actionbar;
pub mod animpack;
pub mod baked;
pub mod ktx;
pub mod level;
pub mod luadefs;
pub mod clouds;
pub mod lz4;
pub mod mesh;
pub mod mesh_write;
pub mod motion;
pub mod meshopt;
pub mod pvr;
pub mod shader_ref;
pub mod tgcl;
pub mod vol;

pub use baked::Baked;
pub use ktx::Ktx;
pub use mesh::Mesh;
pub use shader_ref::ShaderRef;
pub use tgcl::Tgcl;
