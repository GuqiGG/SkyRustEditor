//! Data produced by workers and consumed by the renderer. Plain data, no GL.

use serde::{Deserialize, Serialize};
use sky_formats::level::{LevelMaterial, MeshInstance};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TerrainData {
    pub vertex_count: u32,
    /// Exact game layout, 36 bytes per vertex (see `sky_formats::baked`).
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    /// Per-chunk (index_start, index_count, bounds_min, bounds_max, extra-group).
    pub chunks: Vec<ChunkBounds>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    /// One draw per terrain material (cloud-sea chunks excluded), as the
    /// official TerrainMats shaders expect.
    pub materials: Vec<TerrainMaterialDraw>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainMaterialDraw {
    /// `LevelMaterial.material` enum.
    pub material: u8,
    /// Global vertex indices of every triangle touching this material.
    pub indices: Vec<u32>,
    /// Per vertex snorm8 normal xyz + w = this material's blend weight × 2 − 1.
    pub normals: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ChunkBounds {
    pub index_start: u32,
    pub index_count: u32,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub extra: bool,
}

/// Lightweight row for the outliner (all objects, not only renderables).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectRow {
    pub name: String,
    pub ty: String,
    /// Human-meaningful label when the object has one (mesh resource, material name).
    pub label: Option<String>,
    /// Original `enabled` value, if the type has one.
    pub enabled: Option<bool>,
    /// Translation, if the object has a transform or position.
    pub position: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LevelPayload {
    pub name: String,
    pub region: String,
    pub terrain: TerrainData,
    pub materials: Vec<LevelMaterial>,
    pub instances: Vec<MeshInstance>,
    pub objects: Vec<ObjectRow>,
    /// (type name, count), sorted by count.
    pub type_counts: Vec<(String, usize)>,
    /// ScheduledEvent names; `MeshInstance::events` indexes this.
    #[serde(default)]
    pub events: Vec<String>,
    /// The level-wide environment node: field name → floats.
    pub env: Vec<(String, Vec<f32>)>,
    /// First checkpoint's resume marker: (position, rotation quaternion xyzw).
    pub spawn: Option<([f32; 3], [f32; 4])>,
    pub parse_ms: f32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshData {
    pub key: String,
    pub vertex_count: u32,
    pub positions: Vec<u8>,
    pub normals: Vec<u8>,
    pub uvs: Vec<u8>,
    pub indices: Vec<u32>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}
