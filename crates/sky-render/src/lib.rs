//! WebGL2 rendering core.
//!
//! - `gl`       context, capability detection, program/buffer helpers
//! - `camera`   fly camera math, frustum culling
//! - `texture`  KTX upload (BC7/BC4 direct when the GPU supports it)
//! - `payload`  worker → main thread data types
//! - `preview`  the editor's labelled preview view (until official shaders are wired)
//! - `official` official `.spv` programs (terrain) driven from `data/semantics.json`
//! - `sky`      the official procedural sky (`SkyDomeFade`) as a camera-centred dome
//! - `tonemap`  the official `Tonemap_rec709_sRGB` pass that finishes the frame
//! - `clouds`   the official volumetric clouds (`CloudFluffy` chain)

pub mod atmosphere;
pub mod camera;
pub mod clouds;
pub mod gl;
pub mod foam;
pub mod vegetation;
pub mod bloom;
pub mod models;
pub mod motion_blur;
mod motion;
pub mod official;
pub mod payload;
pub mod preview;
pub mod sky;
pub mod target;
pub mod tonemap;
pub mod texture;
