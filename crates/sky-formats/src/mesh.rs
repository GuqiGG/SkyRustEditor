//! `*.mesh` — prop, character and cosmetic meshes (version 0x20).
//!
//! File header:
//! ```text
//! 0x00 u32 version (0x20)
//! 0x04 char name[64]
//! 0x44 u32 lod_count
//! 0x48 u8  flag1          bit0 = skinned (skeleton block follows the payload)
//! 0x49 u8  flag2
//! 0x4E u32 lz4            1 = payload is an LZ4 block
//! 0x52 u32 compressed_size
//! 0x56 u32 raw_size
//! 0x5A     payload, then (skinned) skeleton
//! ```
//! Payload = `lod_count` LODs back to back. Each LOD:
//! ```text
//! +0x00 f32 switch distance          +0x04 f32 min[3], max[3]
//! +0x1C f32 pos_quant_min[3], pos_quant_max[3]
//! +0x34 f32 uv_quant_min[8], uv_quant_max[8]
//! +0x74 u32 vertex_count, index_count, idx32_flag, counts[5]
//! +0x94 u8 has_normals, has_adjacency, b3
//! +0x97 u32 pos_packed, uv_packed, extra_packed
//! +0xA3 u8 skin_block[16]
//! +0xB3 streams, in order:
//!   [!pos_packed]  vc × { f32 xyz; u8 color[4] }
//!   [has_normals]  vc × snorm8 normal[4]
//!   [!uv_packed]   vc × half uv[4][2]
//!   [skinned]      vc × { u8 bone[4]; unorm8 weight[4] }
//!   ic × index (u16, or u32 when idx32_flag or vc > 65535)
//!   [adjacency]    ic × index
//!   [counts[0]]    vc × index      [counts[1]] vc × index
//!   counts[2] × index   counts[3] × u32   counts[4] × 2 index
//!   (ic/3) × f32 triangle areas
//!   [pos_packed]   vc × u32 (x<<20 | y<<10 | z, 10 bits each, in the quant box), then vc × u8
//!   [uv_packed]    vc × 4 bytes (u = b0<<8|b2, v = b1<<8|b3, 16-bit in uv_quant[0])
//!   [extra_packed] vc × u32
//! ```
//! Layout cross-checked against the community tool `Sky Tools/sky_mesh_tool.py`
//! and verified over every mesh in the game by `sky-tools check`.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

use crate::lz4;

pub const VERSION: u32 = 0x20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MeshLod {
    pub distance: f32,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub vertex_count: u32,
    /// 16 bytes per vertex: f32 xyz + u8 color[4] (packed positions are expanded here).
    pub positions: Vec<u8>,
    /// 4 bytes per vertex, snorm8 xyz + pad. Synthesised (+Y) when the file strips normals.
    pub normals: Vec<u8>,
    pub normals_stripped: bool,
    /// 16 bytes per vertex, 4 × half2 (packed UVs are expanded here).
    pub uvs: Vec<u8>,
    /// 8 bytes per vertex when skinned: u8 bone[4], unorm8 weight[4].
    pub skin: Vec<u8>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Mesh {
    pub name: String,
    pub skinned: bool,
    /// LOD 0 first.
    pub lods: Vec<MeshLod>,
}

impl Mesh {
    pub fn lod0(&self) -> &MeshLod {
        &self.lods[0]
    }
}

pub fn read_header_name(data: &[u8]) -> Result<(u32, String)> {
    let mut r = Reader::new(data);
    let version = r.u32()?;
    let name = r.fixed_str(64)?;
    Ok((version, name))
}

/// f32 → IEEE half bits (round to nearest; UVs are small and finite).
pub fn f16_bits(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32 - 127 + 15;
    let mant = x & 0x7f_ffff;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (mant | 0x80_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7bff;
    }
    (sign as u32 | ((exp as u32) << 10) | ((mant + 0x1000) >> 13)) as u16
}

impl Mesh {
    pub fn parse(data: &[u8]) -> Result<Mesh> {
        let mut r = Reader::new(data);
        let version = r.u32()?;
        if version != VERSION {
            return Err(Error::unsupported(format!("mesh version {version:#x} (expected {VERSION:#x})")));
        }
        let name = r.fixed_str(64)?;
        let lod_count = r.u32()?;
        let flag1 = r.u8()?;
        r.seek(0x4E)?;
        let lz = r.u32()?;
        let csize = r.u32()? as usize;
        let rsize = r.u32()? as usize;
        let payload: Vec<u8> = if lz == 1 { lz4::decompress_block(r.bytes(csize)?, rsize)? } else { data[0x5A..].to_vec() };
        if lod_count == 0 || lod_count > 16 {
            return Err(Error::invalid(format!("implausible LOD count {lod_count}")));
        }
        let skinned = flag1 & 1 != 0;
        let mut p = Reader::new(&payload);
        let mut lods = Vec::with_capacity(lod_count as usize);
        for i in 0..lod_count {
            match parse_lod(&mut p, skinned) {
                Ok(l) => lods.push(l),
                // Later LODs are optional for display; never lose LOD 0 because of them.
                Err(e) if i > 0 => {
                    let _ = e;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Mesh { name, skinned, lods })
    }
}

fn parse_lod(p: &mut Reader, skinned: bool) -> Result<MeshLod> {
    let base = p.pos();
    let distance = p.f32()?;
    let bounds_min = p.vec3()?;
    let bounds_max = p.vec3()?;
    let qmin = p.vec3()?;
    let qmax = p.vec3()?;
    let mut uv_min = [0f32; 8];
    let mut uv_max = [0f32; 8];
    for v in &mut uv_min {
        *v = p.f32()?;
    }
    for v in &mut uv_max {
        *v = p.f32()?;
    }
    let vc = p.u32()? as usize;
    let ic = p.u32()? as usize;
    let idx32 = p.u32()? != 0 || vc > 0xFFFF;
    let mut counts = [0usize; 5];
    for c in &mut counts {
        *c = p.u32()? as usize;
    }
    let has_normals = p.u8()? != 0;
    let has_adj = p.u8()? != 0;
    let _b3 = p.u8()?;
    let pos_packed = p.u32()? != 0;
    let uv_packed = p.u32()? != 0;
    let extra_packed = p.u32()? != 0;
    p.seek(base + 0xB3)?;
    if vc > 4_000_000 || ic > 30_000_000 {
        return Err(Error::invalid(format!("implausible counts vc={vc} ic={ic}")));
    }
    let istride = if idx32 { 4 } else { 2 };

    let mut positions = if pos_packed { Vec::new() } else { p.bytes(vc * 16)?.to_vec() };
    let normals = if has_normals { p.bytes(vc * 4)?.to_vec() } else { [0u8, 127, 0, 0].repeat(vc) };
    let mut uvs = if uv_packed { Vec::new() } else { p.bytes(vc * 16)?.to_vec() };
    let skin = if skinned { p.bytes(vc * 8)?.to_vec() } else { Vec::new() };
    let ib = p.bytes(ic * istride)?;
    let indices: Vec<u32> = if idx32 {
        ib.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    } else {
        ib.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect()
    };
    if has_adj {
        p.skip(ic * istride)?;
    }
    if counts[0] >= 1 {
        p.skip(vc * istride)?;
    }
    if counts[1] >= 1 {
        p.skip(vc * istride)?;
    }
    p.skip(counts[2] * istride)?;
    p.skip(counts[3] * 4)?;
    p.skip(counts[4] * 2 * istride)?;
    p.skip((ic / 3) * 4)?;
    if pos_packed {
        let packed = p.bytes(vc * 4)?;
        p.skip(vc)?;
        positions.reserve(vc * 16);
        let size = [qmax[0] - qmin[0], qmax[1] - qmin[1], qmax[2] - qmin[2]];
        for c in packed.chunks_exact(4) {
            let pk = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let q = [(pk >> 20) & 0x3FF, (pk >> 10) & 0x3FF, pk & 0x3FF];
            for k in 0..3 {
                positions.extend_from_slice(&(qmin[k] + q[k] as f32 / 1023.0 * size[k]).to_le_bytes());
            }
            positions.extend_from_slice(&[255, 255, 255, 255]);
        }
    }
    if uv_packed {
        let packed = p.bytes(vc * 4)?;
        uvs.reserve(vc * 16);
        let (us, vs) = (uv_max[0] - uv_min[0], uv_max[1] - uv_min[1]);
        for c in packed.chunks_exact(4) {
            let u = uv_min[0] + (((c[0] as u32) << 8 | c[2] as u32) as f32 / 65535.0) * us;
            let v = uv_min[1] + (((c[1] as u32) << 8 | c[3] as u32) as f32 / 65535.0) * vs;
            let (hu, hv) = (f16_bits(u), f16_bits(v));
            // The single packed set fills both halves of a_uv0 (xy and zw).
            for h in [hu, hv, hu, hv, 0, 0, 0, 0] {
                uvs.extend_from_slice(&h.to_le_bytes());
            }
        }
    }
    if extra_packed {
        p.skip(vc * 4)?;
    }
    if let Some(&bad) = indices.iter().find(|&&i| i as usize >= vc) {
        return Err(Error::invalid(format!("index {bad} out of range ({vc} vertices)")));
    }
    Ok(MeshLod {
        distance,
        bounds_min,
        bounds_max,
        vertex_count: vc as u32,
        positions,
        normals,
        normals_stripped: !has_normals,
        uvs,
        skin,
        indices,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn half() {
        assert_eq!(super::f16_bits(1.0), 0x3C00);
        assert_eq!(super::f16_bits(0.5), 0x3800);
        assert_eq!(super::f16_bits(-2.0), 0xC000);
    }
}
