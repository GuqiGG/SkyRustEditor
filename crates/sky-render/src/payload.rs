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
    /// Authored time-of-day environments [night, day, sunset] (CandleSpace only).
    #[serde(default)]
    pub time_profiles: Vec<Vec<(String, Vec<f32>)>>,
    /// Enabled EnvNode volumes, blended over `env` by camera position.
    #[serde(default)]
    pub env_volumes: Vec<EnvVolumeData>,
    /// Object index → averaged baked light sample (a_light0..2) from LOD0.
    #[serde(default)]
    pub mesh_light: std::collections::HashMap<u32, [u8; 12]>,
    /// Object index -> LOD0 per-welded-vertex baked light (12 B each), see
    /// `sky_formats::clouds::mesh_light_vertices`.
    #[serde(default)]
    pub mesh_light_vertex: std::collections::HashMap<u32, Vec<u8>>,
    /// The engine ocean (SetOceanRender autoStart + render), if the level has it.
    #[serde(default)]
    pub ocean: Option<OceanParams>,
    /// First checkpoint's resume marker: (position, rotation quaternion xyzw).
    pub spawn: Option<([f32; 3], [f32; 4])>,
    /// Points of interest shown as floating markers in the viewport.
    #[serde(default)]
    pub markers: Vec<MapMarker>,
    /// Grass blades and FlowerPatch flowers scattered on the baked terrain.
    #[serde(default)]
    pub vegetation: VegetationData,
    /// Shoreline foam ribbons (TGCL OceanFoamLine).
    #[serde(default)]
    pub foam_lines: Vec<FoamLineData>,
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
    /// 8 bytes per vertex (u8 bone[4], unorm8 weight[4]) when animated.
    #[serde(default)]
    pub skin: Vec<u8>,
    /// Skeleton with an embedded clip (CPU-skinned every frame).
    #[serde(default)]
    pub skeleton: Option<sky_formats::mesh::Skeleton>,
    pub indices: Vec<u32>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

/// One EnvNode environment volume: an oriented box (`transform` maps the unit
/// cube −0.5…0.5 to world), a falloff in world units, a layer (higher layers
/// apply later) and its environment fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvVolumeData {
    pub object: u32,
    pub transform: [f32; 16],
    pub falloff: f32,
    pub layer: u32,
    pub fields: Vec<(String, Vec<f32>)>,
}

/// SetOceanRender values the official Ocean shader reads (PerObject fs).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OceanParams {
    pub brighten: f32,
    pub blue_tear: f32,
    pub ripple_speed: f32,
    pub ripple_angle: f32,
}

/// A point of interest: kind 0 checkpoint, 1 level link (label = target level),
/// 2 map shrine, 3 ancestor spirit, 4 NPC, 5 bench / interaction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapMarker {
    pub kind: u8,
    pub label: String,
    pub pos: [f32; 3],
}

/// One `OceanFoamLine`: its rail and generation parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoamLineData {
    pub points: Vec<[f32; 3]>,
    pub looped: bool,
    pub width: f32,
    pub samples_per_unit: f32,
    pub shore_subdivisions: i32,
    pub fade_edges: bool,
    pub snap_to_geometry: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VegetationData {
    pub tiles: Vec<VegetationTile>,
    pub flower_patches: u32,
    pub wind_regions: Vec<WindRegion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindRegion {
    pub transform: [f32; 16],
    pub intensity: f32,
    pub falloff: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VegetationTile {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// One root per blade: xyz, unorm8 colour, baked light0 and light1.
    pub grass: Vec<u8>,
    /// Flower points: xyz, user data (height, size, head/stem), colour,
    /// snorm8 normal and the two packed baked lighting attributes.
    pub flowers: Vec<u8>,
}
