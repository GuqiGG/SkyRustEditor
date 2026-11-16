//! Official `.spv` → GLSL ES 3.00 machine translation.
//!
//! `translate_program` links a vertex/fragment pair: varyings are unified by
//! location, names come from the official `.win.ref`, and the result lists
//! every uniform block / sampler / attribute the runtime has to bind.

pub mod glsl;
pub mod module;
pub mod spv;

use serde::{Deserialize, Serialize};
use sky_core::{Result, ResultExt};
use sky_formats::shader_ref::{ShaderRef, StageKind};

pub use glsl::{AttribBinding, SamplerBinding, Stage, StageOutput, UboBinding};
pub use module::Module;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Program {
    pub vs: StageOutput,
    pub fs: StageOutput,
}

pub fn translate_program(vs_spv: &[u8], fs_spv: &[u8], refl: Option<&ShaderRef>) -> Result<Program> {
    let vm = Module::parse(vs_spv).at("vertex .spv")?;
    let fm = Module::parse(fs_spv).at("fragment .spv")?;
    let varyings = glsl::link_varyings(&vm, &fm);
    let vs = glsl::translate_stage(
        &vm,
        &glsl::StageOptions { stage: Stage::Vertex, refl: refl.and_then(|r| r.stage(StageKind::Vertex)), varyings: varyings.clone() },
    )
    .at("vertex stage")?;
    let fs = glsl::translate_stage(&fm, &glsl::StageOptions { stage: Stage::Fragment, refl: refl.and_then(|r| r.stage(StageKind::Fragment)), varyings })
        .at("fragment stage")?;
    Ok(Program { vs, fs })
}
