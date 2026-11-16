//! `<Name>-<variant>.win.ref` — official shader reflection.
//!
//! Layout (reverse-engineered, verified over all 1233 files by `sky-tools refcheck`):
//!
//! ```text
//! u32 version (0x394)   u32 stage_count   u32 unk_a   u32 unk_b
//! per stage:
//!   u8 stage            0 = vertex, 3 = fragment (compute: see StageKind)
//!   u8 unk              always 1 so far
//!   u8 n_blocks         blocks with member lists (UBO layouts, gl_PerVertex)
//!   u8 n_inputs
//!   u8 n_outputs
//!   u8 n_samplers
//!   u8 n_ubos           UBO binding records
//!   u8 n_table          length of the trailing byte table
//!   u32 zero
//!   char entry[32]
//!   blocks:   char name[30], u16 n_members, then n_members × member
//!             member: char name[28], u8 type, u8 flags, u16 array_count, u24 offset, u8 0xff
//!   inputs:   vertex:   char name[28], u8 type, u8 semantic, u8 location, u8 pad
//!             others:   char name[30], u8 type, u8 location
//!   outputs:  char name[30], u8 type, u8 location
//!   samplers: char name[30], u8 type, u8 binding
//!   ubos:     char name[30], u8 set, u8 binding, u16 size, u16 flags
//!   table:    n_table bytes
//! ```
//!
//! SPIR-V carries the authoritative layout (offsets, bindings); this file is
//! the only source of *names* because the `.spv` files are stripped.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShaderRef {
    pub version: u32,
    pub unk_a: u32,
    pub unk_b: u32,
    pub stages: Vec<StageRef>,
    /// Trailing record table (56 + 48·k bytes); not decoded yet.
    pub trailer: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageKind {
    Vertex,
    Fragment,
    Compute,
    Other(u8),
}

impl StageKind {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Vertex,
            3 => Self::Fragment,
            5 => Self::Compute,
            x => Self::Other(x),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageRef {
    pub kind: StageKind,
    pub raw_stage: u8,
    pub entry: String,
    pub blocks: Vec<RefBlock>,
    pub inputs: Vec<RefInput>,
    pub outputs: Vec<RefVarying>,
    pub samplers: Vec<RefSampler>,
    pub ubos: Vec<RefUbo>,
    pub table: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefBlock {
    pub name: String,
    pub members: Vec<RefMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefMember {
    pub name: String,
    /// Type code: 1 float, 2 vec2, 3 vec3, 4 vec4, 0x23 mat4, … (see `type_name`).
    pub ty: u8,
    pub flags: u8,
    pub count: u16,
    pub offset: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefInput {
    pub name: String,
    pub ty: u8,
    /// Vertex attribute semantic (vertex stage only): 1 position, 2 color,
    /// 3 normal, 5 uv0, 6 uv1, 13..15 light0..2 …
    pub semantic: u8,
    pub location: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefVarying {
    pub name: String,
    pub ty: u8,
    pub location: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefSampler {
    pub name: String,
    pub ty: u8,
    pub binding: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefUbo {
    pub name: String,
    pub set: u8,
    pub binding: u8,
    pub size: u16,
    pub flags: u16,
}

pub const MAGIC_VERSION: u32 = 0x394;

impl ShaderRef {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let version = r.u32()?;
        if version != MAGIC_VERSION {
            return Err(Error::bad_magic(format_args!("ref version {MAGIC_VERSION:#x}"), format_args!("{version:#x}")));
        }
        let n_stages = r.u32()?;
        if n_stages == 0 || n_stages > 6 {
            return Err(Error::invalid(format!("implausible stage count {n_stages}")));
        }
        let unk_a = r.u32()?;
        let unk_b = r.u32()?;
        let mut stages = Vec::with_capacity(n_stages as usize);
        for _ in 0..n_stages {
            stages.push(parse_stage(&mut r)?);
        }
        let trailer = r.bytes(r.remaining())?.to_vec();
        Ok(Self { version, unk_a, unk_b, stages, trailer })
    }

    pub fn stage(&self, kind: StageKind) -> Option<&StageRef> {
        self.stages.iter().find(|s| s.kind == kind)
    }
}

impl StageRef {
    pub fn block(&self, name: &str) -> Option<&RefBlock> {
        self.blocks.iter().find(|b| b.name == name)
    }
    pub fn ubo_at(&self, set: u32, binding: u32) -> Option<&RefUbo> {
        self.ubos.iter().find(|u| u.set as u32 == set && u.binding as u32 == binding)
    }
    pub fn ubo_at_binding(&self, binding: u32) -> Option<&RefUbo> {
        self.ubos.iter().find(|u| u.binding as u32 == binding)
    }
}

fn parse_stage(r: &mut Reader) -> Result<StageRef> {
    let c = r.bytes(8)?;
    let (raw_stage, n_blocks, n_inputs, n_outputs, n_samplers, n_ubos, n_table) = (c[0], c[2], c[3], c[4], c[5], c[6], c[7]);
    let kind = StageKind::from_u8(raw_stage);
    let _zero = r.u32()?;
    let entry = r.fixed_str(32)?;
    let mut blocks = Vec::new();
    for _ in 0..n_blocks {
        let name = r.fixed_str(30)?;
        let n = r.u16()?;
        let mut members = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let mname = r.fixed_str(28)?;
            let ty = r.u8()?;
            let flags = r.u8()?;
            let count = r.u16()?;
            let off = r.u32()?;
            members.push(RefMember { name: mname, ty, flags, count, offset: off & 0x00ff_ffff });
        }
        blocks.push(RefBlock { name, members });
    }
    let mut inputs = Vec::new();
    for _ in 0..n_inputs {
        if kind == StageKind::Vertex {
            let name = r.fixed_str(28)?;
            let ty = r.u8()?;
            let semantic = r.u8()?;
            let location = r.u8()?;
            let _pad = r.u8()?;
            inputs.push(RefInput { name, ty, semantic, location });
        } else {
            let name = r.fixed_str(30)?;
            let ty = r.u8()?;
            let location = r.u8()?;
            inputs.push(RefInput { name, ty, semantic: 0, location });
        }
    }
    let mut outputs = Vec::new();
    for _ in 0..n_outputs {
        let name = r.fixed_str(30)?;
        let ty = r.u8()?;
        let location = r.u8()?;
        outputs.push(RefVarying { name, ty, location });
    }
    let mut samplers = Vec::new();
    for _ in 0..n_samplers {
        let name = r.fixed_str(30)?;
        let ty = r.u8()?;
        let binding = r.u8()?;
        samplers.push(RefSampler { name, ty, binding });
    }
    let mut ubos = Vec::new();
    for _ in 0..n_ubos {
        let name = r.fixed_str(30)?;
        let set = r.u8()?;
        let binding = r.u8()?;
        let size = r.u16()?;
        let flags = r.u16()?;
        ubos.push(RefUbo { name, set, binding, size, flags });
    }
    let table = r.bytes(n_table as usize)?.to_vec();
    Ok(StageRef { kind, raw_stage, entry, blocks, inputs, outputs, samplers, ubos, table })
}

/// Human-readable name for a ref type code (best effort; unknown codes are shown raw).
pub fn type_name(ty: u8) -> String {
    match ty {
        1 => "float".into(),
        2 => "vec2".into(),
        3 => "vec3".into(),
        4 => "vec4".into(),
        9 => "int".into(),
        0x23 => "mat4".into(),
        x => format!("type{x:#x}"),
    }
}
