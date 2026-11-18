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
    /// Skeleton (and embedded clip) of skinned meshes, when it could be read.
    #[serde(default)]
    pub skeleton: Option<Skeleton>,
}

/// One bone transform: scale, rotation quaternion (x, y, z, w), translation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct Trs {
    pub s: [f32; 3],
    pub q: [f32; 4],
    pub t: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Bone {
    pub name: String,
    /// Index of the parent bone, −1 for a root.
    pub parent: i32,
    /// Inverse bind matrix, column-major.
    pub inv_bind: [f32; 16],
}

/// Skeleton block that follows the LOD payload of a skinned mesh:
/// ```text
/// u32 version (11) · char name[64] · u32 bones · u32 frames · u32 fps · u32 ? · u8 ?
/// bones × { char name[64]; f32 inv_bind[16] (column-major); i32 parent+1 (0 = root) }
/// bones × Trs (40 B: s[3] q[4] t[3])            — reference pose
/// u32 csize · u32 rsize · LZ4 block → clip:
///   u32 1 · u32 scale keys · u32 rotation keys · u32 f32 translation keys · u32 u16 translation keys · u32 ?
///   bones × Trs                                  — base pose of the clip
///   u32 0 · u32 frames−1 · u32 1 · f32 bounds[6] · f32 pos_min[3] · f32 pos_extent[3]
///   bones × u8 flags (1 = scale keyed, 2 = rotation keyed, 4 = translation keyed)
///   frames × { keyed scales × f32 s[3], keyed rotations × u16 q[4] (v/65535·2−1), keyed translations × u16 t[3] (min + u/65535·extent) }
/// ```
/// Verified on CharSkyRayMotherAnim (38 bones, 90 frames: 90 × (36·8 + 14·6) = 33480 B
/// exactly; the first keyed rotations reproduce the base-pose quaternions).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
    pub rest: Vec<Trs>,
    pub fps: f32,
    /// Full local pose per frame (empty when the mesh has no embedded clip).
    pub frames: Vec<Vec<Trs>>,
    /// Bytes of the clip block left unread (0 = layout fully understood).
    #[serde(default)]
    pub clip_trailing: usize,
}

fn read_trs(r: &mut Reader) -> Result<Trs> {
    let mut f = [0f32; 10];
    for v in &mut f {
        *v = r.f32()?;
    }
    Ok(Trs { s: [f[0], f[1], f[2]], q: [f[3], f[4], f[5], f[6]], t: [f[7], f[8], f[9]] })
}

fn parse_skeleton(tail: &[u8]) -> Result<Skeleton> {
    let mut r = Reader::new(tail);
    let _version = r.u32()?;
    let _name = r.fixed_str(64)?;
    let nb = r.u32()? as usize;
    let frames_hdr = r.u32()? as usize;
    let fps = r.u32()? as f32;
    let _ = r.u32()?;
    let _ = r.u8()?;
    if nb == 0 || nb > 512 {
        return Err(Error::invalid(format!("implausible bone count {nb}")));
    }
    let mut bones = Vec::with_capacity(nb);
    for _ in 0..nb {
        let name = r.fixed_str(64)?;
        let mut m = [0f32; 16];
        for v in &mut m {
            *v = r.f32()?;
        }
        let parent = r.u32()? as i32 - 1;
        bones.push(Bone { name, parent, inv_bind: m });
    }
    let rest = (0..nb).map(|_| read_trs(&mut r)).collect::<Result<Vec<_>>>()?;
    let mut sk = Skeleton { bones, rest, fps: if fps > 0.0 { fps } else { 30.0 }, frames: Vec::new(), clip_trailing: 0 };
    // Embedded clip (optional).
    let mut trailing = 0usize;
    let clip = (|| -> Result<Vec<Vec<Trs>>> {
        let csize = r.u32()? as usize;
        let rsize = r.u32()? as usize;
        let blob = lz4::decompress_block(r.bytes(csize)?, rsize)?;
        let mut c = Reader::new(&blob);
        // Header: 1, scale keys, rotation keys, f32 translation keys, u16 translation keys, ?.
        let mut hdr = [0u32; 6];
        for h in &mut hdr {
            *h = c.u32()?;
        }
        // Translations are full f32 when the clip counts f32 translation keys
        // (AP32_Oldman_Boat_Sail, CineAncestorDuskElder: sizes match exactly).
        let pos_f32 = hdr[3] > 0;
        let base = (0..nb).map(|_| read_trs(&mut c)).collect::<Result<Vec<_>>>()?;
        let _ = c.u32()?;
        let frames = c.u32()? as usize + 1;
        let _ = c.u32()?;
        for _ in 0..6 {
            c.f32()?;
        }
        let pmin = [c.f32()?, c.f32()?, c.f32()?];
        let pmax = [c.f32()?, c.f32()?, c.f32()?];
        let flags = c.bytes(nb)?.to_vec();
        if frames == 0 || frames > 100_000 || (frames_hdr != 0 && frames != frames_hdr) {
            return Err(Error::invalid("clip frame count"));
        }
        let scl: Vec<usize> = (0..nb).filter(|&b| flags[b] & 1 != 0).collect();
        let rot: Vec<usize> = (0..nb).filter(|&b| flags[b] & 2 != 0).collect();
        let pos: Vec<usize> = (0..nb).filter(|&b| flags[b] & 4 != 0).collect();
        // Per frame: scale keys (3 × f32) first, then rotations, then translations
        // (CharBirdLowAnim: 9·12 + 13·8 + 2·6 = 224 B per frame, frame 0 matches
        // the base pose; flag 1 = scale keyed).
        let mut out = Vec::with_capacity(frames);
        let un = |v: u16| v as f32 / 65535.0;
        for _ in 0..frames {
            let mut pose = base.clone();
            let mut read_scale = |c: &mut Reader, pose: &mut Vec<Trs>| -> Result<()> {
                for &b in &scl {
                    pose[b].s = [c.f32()?, c.f32()?, c.f32()?];
                }
                Ok(())
            };
            read_scale(&mut c, &mut pose)?;
            for &b in &rot {
                let mut q = [0f32; 4];
                for v in &mut q {
                    *v = un(c.u16()?) * 2.0 - 1.0;
                }
                let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt().max(1e-6);
                pose[b].q = q.map(|v| v / l);
            }
            for &b in &pos {
                if pos_f32 {
                    pose[b].t = [c.f32()?, c.f32()?, c.f32()?];
                    continue;
                }
                let mut t = [0f32; 3];
                for (k, v) in t.iter_mut().enumerate() {
                    // pos box = (min[3], extent[3]): t = min + u·extent (verified on
                    // ray / bird / lighthorn: frame 0 reproduces the base translations).
                    *v = pmin[k] + un(c.u16()?) * pmax[k];
                }
                pose[b].t = t;
            }
            out.push(pose);
        }
        trailing = blob.len().saturating_sub(c.pos());
        Ok(out)
    })();
    if let Ok(f) = clip {
        sk.frames = f;
    }
    sk.clip_trailing = trailing;
    Ok(sk)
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
        // The skeleton follows the (compressed) payload.
        let skeleton = if skinned && lz == 1 { data.get(0x5A + csize..).and_then(|t| parse_skeleton(t).ok()) } else { None };
        Ok(Mesh { name, skinned, lods, skeleton })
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
