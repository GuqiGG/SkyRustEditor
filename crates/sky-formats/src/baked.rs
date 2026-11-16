//! `BstBaked.meshes` — baked level geometry and lighting.
//!
//! ```text
//! "LVL0" u32 version (60/61) u32 chunk_count
//! chunk_count × { char tag[4]; u32 offset; u32 size }    GEO0, LOD0, METR
//! GEO0:
//!   u32 index_count, vertex_count, terrain_chunks, extra_chunks, d, vb_size
//!   vb_size bytes: meshoptimizer vertex codec, stride 36:
//!       f32 pos[3]; snorm8 normal[4]; u8 material[4]; unorm8 weight[4];
//!       unorm8 light0[4]; unorm8 light1[4]; unorm8 light2[4]
//!   index_count × u8           indices local to their chunk
//!   (terrain_chunks + extra_chunks) × 56-byte chunk records:
//!       u32 index_start, u32 vertex_start, u32 id, u16 index_count, u8 vertex_count, u8 flags,
//!       f32 data[10]   (bounds etc.)
//! ```
//! Verified on every level: chunk index/vertex ranges are contiguous and sum to the totals.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

use crate::meshopt;

pub const TERRAIN_STRIDE: usize = 36;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkEntry {
    pub tag: String,
    pub offset: u32,
    pub size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainChunk {
    pub index_start: u32,
    pub index_count: u32,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub id: u32,
    pub flags: u8,
    pub data: [f32; 10],
    /// First `terrain_chunks` records are terrain; the rest are a second group.
    pub extra: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Terrain {
    pub vertex_count: u32,
    /// Interleaved, `TERRAIN_STRIDE` bytes per vertex (exact game layout).
    pub vertices: Vec<u8>,
    /// Global u32 indices (chunk-local u8 + vertex_start).
    pub indices: Vec<u32>,
    pub chunks: Vec<TerrainChunk>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Baked {
    pub version: u32,
    pub chunks: Vec<ChunkEntry>,
    pub terrain: Terrain,
}

impl Baked {
    pub fn parse(data: &[u8]) -> Result<Baked> {
        if data.len() < 12 || &data[..4] != b"LVL0" {
            return Err(Error::bad_magic("LVL0", String::from_utf8_lossy(&data[..data.len().min(4)])));
        }
        let mut r = Reader::at(data, 4);
        let version = r.u32()?;
        let n = r.u32()?;
        let mut chunks = Vec::new();
        for _ in 0..n {
            // Levels without baked geometry ship a header-only file.
            if r.remaining() < 12 {
                break;
            }
            let tag = String::from_utf8_lossy(r.bytes(4)?).into_owned();
            chunks.push(ChunkEntry { tag, offset: r.u32()?, size: r.u32()? });
        }
        let Some(geo) = chunks.iter().find(|c| c.tag == "GEO0" && c.size >= 24) else {
            return Ok(Baked { version, chunks, terrain: Terrain::default() });
        };
        let end = geo.offset as usize + geo.size as usize;
        let geo_data = data.get(geo.offset as usize..end).ok_or_else(|| Error::truncated("GEO0 chunk"))?;
        let terrain = parse_geo(geo_data)?;
        Ok(Baked { version, chunks, terrain })
    }
}

fn parse_geo(g: &[u8]) -> Result<Terrain> {
    let mut r = Reader::new(g);
    let index_count = r.u32()? as usize;
    let vertex_count = r.u32()? as usize;
    let terrain_chunks = r.u32()? as usize;
    let _extra_chunks = r.u32()?;
    let _d = r.u32()?;
    let vb_size = r.u32()? as usize;
    let vb = r.bytes(vb_size)?;
    let (vertices, used) = meshopt::decode_vertex_buffer(vb, vertex_count, TERRAIN_STRIDE)?;
    if used != vb_size - TERRAIN_STRIDE {
        return Err(Error::invalid(format!("GEO0 vertex stream: stride {TERRAIN_STRIDE} consumed {used} of {}", vb_size - TERRAIN_STRIDE)));
    }
    let local = r.bytes(index_count)?;
    let mut chunks = Vec::new();
    let mut indices = Vec::with_capacity(index_count);
    let (mut si, mut sv) = (0usize, 0usize);
    while si < index_count {
        let index_start = r.u32()? as usize;
        let vertex_start = r.u32()? as usize;
        let id = r.u32()?;
        let ic = r.u16()? as usize;
        let vc = r.u8()? as usize;
        let flags = r.u8()?;
        let mut data = [0f32; 10];
        for v in &mut data {
            *v = r.f32()?;
        }
        if index_start != si || vertex_start != sv {
            return Err(Error::invalid(format!("GEO0 chunk {} not contiguous", chunks.len())));
        }
        if si + ic > index_count || sv + vc > vertex_count {
            return Err(Error::invalid("GEO0 chunk range out of bounds"));
        }
        for &l in &local[si..si + ic] {
            if l as usize >= vc {
                return Err(Error::invalid(format!("GEO0 local index {l} ≥ chunk vertex count {vc}")));
            }
            indices.push((sv + l as usize) as u32);
        }
        chunks.push(TerrainChunk {
            index_start: si as u32,
            index_count: ic as u32,
            vertex_start: sv as u32,
            vertex_count: vc as u32,
            id,
            flags,
            data,
            extra: chunks.len() >= terrain_chunks,
        });
        si += ic;
        sv += vc;
    }
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for v in vertices.chunks_exact(TERRAIN_STRIDE) {
        for k in 0..3 {
            let x = f32::from_le_bytes([v[k * 4], v[k * 4 + 1], v[k * 4 + 2], v[k * 4 + 3]]);
            bmin[k] = bmin[k].min(x);
            bmax[k] = bmax[k].max(x);
        }
    }
    Ok(Terrain { vertex_count: vertex_count as u32, vertices, indices, chunks, bounds_min: bmin, bounds_max: bmax })
}
