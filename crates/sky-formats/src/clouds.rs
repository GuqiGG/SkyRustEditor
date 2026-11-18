//! Baked volumetric cloud data (`BstBaked.meshes` → `LOD0` chunk) and the
//! engine's expansion of it into the six 3D textures `CloudFluffy` samples.
//!
//! LOD0 is one LZ4 block. Layout (Sky.exe `sub_141011440`):
//!   u32 mesh_count
//!   mesh_count × { u32 len, char name[len], u32 hash, u32 parts, u8 shared,
//!                  parts × { u32 verts, u32 bytes, (shared ? 12 : 12·verts) B, bytes B } }
//!   u32 has_clouds
//!   if has_clouds:
//!     i32 min_bin[3]        bin grid origin (bins are 16 world units)
//!     u32 dims[3]           bin grid size
//!     u32 count             occupied bins
//!     i16 coords[count][3]  occupied bin coordinates (grid space)
//!     u32 size[4]           compressed sizes of the four blobs below
//!     blob dist             LZ4: count·r³ u8           (r = dist_res)
//!     blob amb01            LZ4: count·a³ × 8 B        (a = amb_res)
//!     blob amb2             LZ4: count·a³ u8
//!     blob sparse_dist      LZ4: dims product × u16 (half float)
//!     f32 density_scale     → u_cloudMat.w
//!     u32 dist_res, u32 amb_res
//!
//! Expansion (Sky.exe `sub_141493390`): every occupied bin gets a tile in a
//! square atlas of side `ceil(sqrt(count + 1))` (tile 0 = empty); each tile
//! stores `res + 1` voxels per axis, the extra border voxel copied from the
//! neighbouring bin when it is occupied, otherwise from the bin's own edge.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Result};

use crate::baked::Baked;
use crate::lz4;

/// Bin edge in world units (`qword_141E54E40` = 16.0).
pub const BIN_SIZE: f32 = 16.0;

#[derive(Debug, Clone)]
pub struct CloudGrid {
    pub min_bin: [i32; 3],
    pub dims: [u32; 3],
    pub coords: Vec<[i16; 3]>,
    pub dist_res: u32,
    pub amb_res: u32,
    pub density_scale: f32,
    blobs: [Vec<u8>; 4],
}

/// The six textures plus the scalars the cloud uniforms derive from.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CloudTextures {
    /// RG8, `dims`: atlas tile (x, y) of each bin, (0,0) = empty.
    pub sparse: Vec<u8>,
    /// R16F (raw half bits), `dims`: distance to the nearest cloud bin.
    pub sparse_dist: Vec<u16>,
    /// R8_SNORM bytes (engine format 3), `packed_size(dist_res)`.
    pub dist: Vec<u8>,
    /// RGBA8 ×2 and R8, `packed_size(amb_res)`.
    pub amb0: Vec<u8>,
    pub amb1: Vec<u8>,
    pub amb2: Vec<u8>,
    pub dims: [u32; 3],
    pub dist_size: [u32; 3],
    pub amb_size: [u32; 3],
    pub min_bin: [i32; 3],
    pub dist_res: u32,
    pub amb_res: u32,
    pub atlas: u32,
    pub density_scale: f32,
}

struct Rd<'a> {
    d: &'a [u8],
    o: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self.d.get(self.o..self.o + n).ok_or_else(|| Error::truncated("LOD0"))?;
        self.o += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
}

/// The engine decodes LOD0 into a fixed 12 MiB buffer.
const LOD0_MAX: usize = 12 << 20;

/// Per-vertex baked mesh light from LOD0, keyed by the object's bstGuid.
/// Each entry is 12 bytes per *welded* vertex (a_light0, a_light1, a_light2,
/// RGBA8 each). Welding (verified on every Dawn entry: count == unique
/// (position, normal) of the .mesh LOD0, and first-occurrence vertex order gives
/// half the light difference across triangle edges of index order): LOD0
/// vertices are merged by exact position + normal, ids assigned in vertex
/// order. A `shared` entry has a single 12-byte sample for the whole mesh.
/// The trailing per-triangle byte array (one byte per LOD0 triangle) is not
/// understood yet and is skipped. Only the first part is returned.
pub fn mesh_light_vertices(data: &[u8], baked: &Baked) -> Result<std::collections::HashMap<u32, Vec<u8>>> {
    let mut result = std::collections::HashMap::new();
    let Some(chunk) = baked.chunks.iter().find(|c| c.tag == "LOD0") else { return Ok(result) };
    let source = data.get(chunk.offset as usize..(chunk.offset as usize + chunk.size as usize))
        .ok_or_else(|| Error::truncated("LOD0 mesh lighting"))?;
    let bytes = lz4::decompress_block_max(source, LOD0_MAX)?;
    let mut reader = Rd { d: &bytes, o: 0 };
    let count = reader.u32()?;
    for _ in 0..count {
        let name_len = reader.u32()? as usize;
        reader.take(name_len)?;
        let guid = reader.u32()?;
        let parts = reader.u32()?;
        let shared = reader.u8()? != 0;
        for part in 0..parts {
            let vertices = reader.u32()? as usize;
            let face_bytes = reader.u32()? as usize;
            let packed = reader.take(if shared { 12 } else { vertices * 12 })?;
            reader.take(face_bytes)?;
            if part == 0 && guid != 0 {
                result.insert(guid, packed.to_vec());
            }
        }
    }
    Ok(result)
}

/// Approximate a mesh's light attributes with its baked per-object samples
/// until the LOD0 face remap can be paired to the resource's vertex buffers.
pub fn mesh_light_samples(data: &[u8], baked: &Baked) -> Result<std::collections::HashMap<u32, [u8; 12]>> {
    let mut result = std::collections::HashMap::new();
    let Some(chunk) = baked.chunks.iter().find(|c| c.tag == "LOD0") else { return Ok(result) };
    let source = data.get(chunk.offset as usize..(chunk.offset as usize + chunk.size as usize))
        .ok_or_else(|| Error::truncated("LOD0 mesh lighting"))?;
    let bytes = lz4::decompress_block_max(source, LOD0_MAX)?;
    let mut reader = Rd { d: &bytes, o: 0 };
    let count = reader.u32()?;
    for _ in 0..count {
        let name_len = reader.u32()? as usize;
        reader.take(name_len)?;
        let guid = reader.u32()?;
        let parts = reader.u32()?;
        let shared = reader.u8()? != 0;
        let mut sum = [0.0f64; 12];
        let mut samples = 0u64;
        let mut first = None;
        for _ in 0..parts {
            let vertices = reader.u32()? as usize;
            let face_bytes = reader.u32()? as usize;
            let packed = reader.take(if shared { 12 } else { vertices * 12 })?;
            for sample in packed.chunks_exact(12) {
                first.get_or_insert_with(|| <[u8; 12]>::try_from(sample).unwrap());
                let alpha = f64::from(sample[3].max(1)) / 255.0;
                let unit = |i: usize| f64::from(sample[i]) / 255.0;
                for i in 0..3 {
                    sum[i] += unit(i).powi(2) / alpha;
                }
                sum[4] += unit(4);
                sum[5] += unit(5).powi(2);
                // Blue stores an exponent, alpha its mantissa: averaging the
                // encoded bytes would dim or amplify mixed point illumination.
                sum[7] += unit(7) * 2.0f64.powi(i32::from(sample[6]) - 128);
                for i in 8..12 {
                    sum[i] += unit(i);
                }
                samples += 1;
            }
            reader.take(face_bytes)?;
        }
        if guid != 0 && samples != 0 {
            let mut sample = if samples == 1 {
                first.unwrap()
            } else {
                let average = sum.map(|v| v / samples as f64);
                let unit = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                let alpha = (1.0 / average[..3].iter().copied().fold(1.0, f64::max)).clamp(1.0 / 255.0, 1.0);
                let a = unit(alpha).max(1);
                let alpha = f64::from(a) / 255.0;
                let exponent = average[7].max(f64::MIN_POSITIVE).log2().ceil().clamp(-128.0, 127.0) as i32;
                [
                    unit((average[0] * alpha).sqrt()), unit((average[1] * alpha).sqrt()),
                    unit((average[2] * alpha).sqrt()), a, unit(average[4]), unit(average[5].sqrt()),
                    (exponent + 128) as u8, unit(average[7] / 2.0f64.powi(exponent)),
                    unit(average[8]), unit(average[9]), unit(average[10]), unit(average[11]),
                ]
            };
            sample[3] = sample[3].max(1);
            result.insert(guid, sample);
        }
    }
    Ok(result)
}

impl CloudGrid {
    /// Read the cloud grid of a level from its `BstBaked.meshes` bytes.
    pub fn from_baked(data: &[u8]) -> Result<Option<CloudGrid>> {
        let bk = Baked::parse(data)?;
        let Some(c) = bk.chunks.iter().find(|c| c.tag == "LOD0") else { return Ok(None) };
        let src = data.get(c.offset as usize..(c.offset + c.size) as usize).ok_or_else(|| Error::truncated("LOD0 chunk"))?;
        let d = lz4::decompress_block_max(src, LOD0_MAX)?;
        let mut r = Rd { d: &d, o: 0 };
        let meshes = r.u32()?;
        for _ in 0..meshes {
            let len = r.u32()? as usize;
            r.take(len)?;
            let _hash = r.u32()?;
            let parts = r.u32()?;
            let shared = r.u8()? != 0;
            for _ in 0..parts {
                let verts = r.u32()? as usize;
                let bytes = r.u32()? as usize;
                r.take(if shared { 12 } else { 12 * verts })?;
                r.take(bytes)?;
            }
        }
        if r.o + 4 > d.len() || r.u32()? == 0 {
            return Ok(None);
        }
        let i = |b: &[u8], k: usize| i32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
        let h = r.take(12)?;
        let min_bin = [i(h, 0), i(h, 4), i(h, 8)];
        let dims = [r.u32()?, r.u32()?, r.u32()?];
        let count = r.u32()? as usize;
        let cb = r.take(6 * count)?;
        let coords = cb.chunks_exact(6).map(|c| [i16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]]), i16::from_le_bytes([c[4], c[5]])]).collect();
        let sizes = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
        let blobs = [r.take(sizes[0] as usize)?.to_vec(), r.take(sizes[1] as usize)?.to_vec(), r.take(sizes[2] as usize)?.to_vec(), r.take(sizes[3] as usize)?.to_vec()];
        let density_scale = f32::from_bits(r.u32()?);
        let dist_res = r.u32()?;
        let amb_res = r.u32()?;
        if dims.iter().any(|&n| n == 0 || n > 4096) || dist_res == 0 || amb_res == 0 || dist_res > 64 || amb_res > 64 {
            return Err(Error::invalid(format!("cloud grid dims {dims:?} res {dist_res}/{amb_res}")));
        }
        Ok(Some(CloudGrid { min_bin, dims, coords, dist_res, amb_res, density_scale, blobs }))
    }

    /// Atlas side in tiles: `ceil(sqrt(count + 1))`.
    pub fn atlas(&self) -> u32 {
        ((self.coords.len() as f32 + 1.0).sqrt().ceil()) as u32
    }

    pub fn packed_size(&self, res: u32) -> [u32; 3] {
        let a = self.atlas();
        [a * (res + 1), a * (res + 1), res + 1]
    }

    pub fn build(&self) -> Result<CloudTextures> {
        let [dx, dy, dz] = self.dims;
        let cells = (dx * dy * dz) as usize;
        let count = self.coords.len();
        let atlas = self.atlas();
        let cell = |c: [i32; 3]| (c[0] as u32 + dx * (c[1] as u32 + dy * c[2] as u32)) as usize;

        // Bin index grid and the sparse atlas lookup.
        let mut index = vec![-1i32; cells];
        let mut sparse = vec![0u8; cells * 2];
        for (i, c) in self.coords.iter().enumerate() {
            let c = [c[0] as i32, c[1] as i32, c[2] as i32];
            if c.iter().zip(self.dims).any(|(&v, n)| v < 0 || v as u32 >= n) {
                return Err(Error::invalid(format!("cloud bin {c:?} outside {:?}", self.dims)));
            }
            let k = cell(c);
            index[k] = i as i32;
            sparse[2 * k] = ((i as u32 + 1) % atlas) as u8;
            sparse[2 * k + 1] = ((i as u32 + 1) / atlas) as u8;
        }

        let dist_src = lz4::decompress_block(&self.blobs[0], count * (self.dist_res as usize).pow(3))?;
        let amb_src = lz4::decompress_block(&self.blobs[1], count * (self.amb_res as usize).pow(3) * 8)?;
        let amb2_src = lz4::decompress_block(&self.blobs[2], count * (self.amb_res as usize).pow(3))?;
        let sd = lz4::decompress_block(&self.blobs[3], cells * 2)?;
        let sparse_dist = sd.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();

        // Source voxel for tile voxel `l` (0..=res) of bin `b` (sub_14148EDA0/ED80/ED40).
        let source = |b: [i32; 3], l: [u32; 3], res: u32| -> usize {
            let (mut bin, mut loc) = (b, l);
            if l.iter().any(|&v| v == res) {
                let nb = [b[0] + (l[0] / res) as i32, b[1] + (l[1] / res) as i32, b[2] + (l[2] / res) as i32];
                let inside = nb.iter().zip(self.dims).all(|(&v, n)| v >= 0 && (v as u32) < n);
                if inside && index[cell(nb)] != -1 {
                    bin = nb;
                    loc = [l[0] % res, l[1] % res, l[2] % res];
                } else {
                    loc = [l[0].min(res - 1), l[1].min(res - 1), l[2].min(res - 1)];
                }
            }
            let idx = index[cell(bin)] as usize;
            loc[0] as usize + res as usize * (loc[1] as usize + res as usize * (loc[2] as usize + res as usize * idx))
        };
        // Destination in the packed atlas (sub_14148ED00).
        let dest = |ax: u32, ay: u32, l: [u32; 3], res: u32| -> usize {
            let e = res + 1;
            (l[0] + e * (atlas * (l[1] + e * (atlas * l[2] + ay)) + ax)) as usize
        };

        let dist_size = self.packed_size(self.dist_res);
        let amb_size = self.packed_size(self.amb_res);
        let mut dist = vec![0u8; dist_size.iter().product::<u32>() as usize];
        let n_amb = amb_size.iter().product::<u32>() as usize;
        let (mut amb0, mut amb1, mut amb2) = (vec![0u8; n_amb * 4], vec![0u8; n_amb * 4], vec![0u8; n_amb]);
        for (i, c) in self.coords.iter().enumerate() {
            let b = [c[0] as i32, c[1] as i32, c[2] as i32];
            let (ax, ay) = ((i as u32 + 1) % atlas, (i as u32 + 1) / atlas);
            let r = self.dist_res;
            for z in 0..=r {
                for y in 0..=r {
                    for x in 0..=r {
                        dist[dest(ax, ay, [x, y, z], r)] = dist_src[source(b, [x, y, z], r)];
                    }
                }
            }
            let r = self.amb_res;
            for z in 0..=r {
                for y in 0..=r {
                    for x in 0..=r {
                        let s = source(b, [x, y, z], r);
                        let d = dest(ax, ay, [x, y, z], r);
                        amb0[4 * d..4 * d + 4].copy_from_slice(&amb_src[8 * s..8 * s + 4]);
                        amb1[4 * d..4 * d + 4].copy_from_slice(&amb_src[8 * s + 4..8 * s + 8]);
                        amb2[d] = amb2_src[s];
                    }
                }
            }
        }
        Ok(CloudTextures {
            sparse,
            sparse_dist,
            dist,
            amb0,
            amb1,
            amb2,
            dims: self.dims,
            dist_size,
            amb_size,
            min_bin: self.min_bin,
            dist_res: self.dist_res,
            amb_res: self.amb_res,
            atlas,
            density_scale: self.density_scale,
        })
    }
}

impl CloudTextures {
    /// `u_cloudVoxelScales` = (16/r, 16/a, 1/(r+1), 1/(a+1)).
    pub fn voxel_scales(&self) -> [f32; 4] {
        let (r, a) = (self.dist_res as f32, self.amb_res as f32);
        [BIN_SIZE / r, BIN_SIZE / a, 1.0 / (r + 1.0), 1.0 / (a + 1.0)]
    }
    /// `u_cloudBinMinWorld` = min_bin·16 + 0.5·voxel (sub_141492DC0).
    pub fn bin_min_world(&self) -> [f32; 3] {
        let h = 0.5 * self.voxel_scales()[0];
        [self.min_bin[0] as f32 * BIN_SIZE + h, self.min_bin[1] as f32 * BIN_SIZE + h, self.min_bin[2] as f32 * BIN_SIZE + h]
    }
    /// `u_cloudBinRangeWorld` = dims·16 + 0.5·voxel.
    pub fn bin_range_world(&self) -> [f32; 3] {
        let h = 0.5 * self.voxel_scales()[0];
        [self.dims[0] as f32 * BIN_SIZE + h, self.dims[1] as f32 * BIN_SIZE + h, self.dims[2] as f32 * BIN_SIZE + h]
    }
    /// `u_cloudPackedBinDimInv` = 1 / atlas.
    pub fn packed_bin_dim_inv(&self) -> f32 {
        1.0 / self.atlas as f32
    }
}
