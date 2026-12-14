//! Data produced by workers and consumed by the renderer. Plain data, no GL.

use serde::{Deserialize, Serialize};
use sky_formats::level::{BinMotion, LevelMaterial, MeshInstance};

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
    #[serde(default)]
    pub rain: Option<crate::rain::RainParams>,
    #[serde(default)]
    pub desaturation: Option<sky_formats::level::DesaturationEffect>,
    /// Object index → averaged baked light sample (a_light0..2) from LOD0.
    #[serde(default)]
    pub mesh_light: std::collections::HashMap<u32, [u8; 12]>,
    /// Object index -> LOD0 per-welded-vertex baked light (12 B each), see
    /// `sky_formats::clouds::mesh_light_vertices`.
    #[serde(default)]
    pub mesh_light_vertex: std::collections::HashMap<u32, Vec<u8>>,
    /// The global ocean and/or authored local Water surfaces.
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
    #[serde(default)]
    pub motes: MoteData,
    #[serde(default)]
    pub dark_creatures: Vec<DarkCreatureData>,
    /// Shoreline foam ribbons (TGCL OceanFoamLine).
    #[serde(default)]
    pub foam_lines: Vec<FoamLineData>,
    #[serde(default)]
    pub portals: Vec<PortalData>,
    #[serde(default)]
    pub flames: Vec<[f32; 5]>,
    /// Native region records; old cached payloads remain valid.
    #[serde(default)]
    pub regions: Vec<RegionData>,
    pub parse_ms: f32,
    pub warnings: Vec<String>,
}

/// Native records, not editable scene nodes. `object` is the TGCL ordinal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionData {
    pub object: u32,
    pub geometry_object: u32,
    /// portal / trigger / collision.
    pub category: String,
    pub ty: String,
    pub name: String,
    pub target: String,
    pub enabled: Option<bool>,
    pub shape: RegionShape,
    pub note: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionShape {
    Point { position: [f32; 3] },
    /// Native transform of a unit cube. Interpretation is described in `note`.
    Box { transform: [f32; 16] },
    /// Actual collision flag, but preview mesh bounds are not exact collision.
    MeshBounds { object: u32 },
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
    /// LOD 1.. (static meshes only), coarser with distance. Empty for old caches.
    #[serde(default)]
    pub lods: Vec<LodData>,
}

/// One coarser level of detail; same vertex layout as LOD 0.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LodData {
    /// Official switch distance (metres from the camera).
    pub distance: f32,
    pub positions: Vec<u8>,
    pub normals: Vec<u8>,
    pub uvs: Vec<u8>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortalData {
    pub transform: [f32; 16],
    pub uv: [f32; 4],
    pub image: String,
    pub enabled: bool,
    pub seed: f32,
    pub glow: f32,
    pub brightness: f32,
    pub highlight: f32,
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
    pub global: bool,
    pub local: Vec<LocalWater>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalWater {
    pub transform: [f32; 16],
    pub motion: Vec<BinMotion>,
}

/// A point of interest: kind 0 checkpoint, 1 level link (label = target level),
/// 2 map shrine, 3 ancestor spirit, 4 NPC, 5 bench / interaction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapMarker {
    pub kind: u8,
    pub label: String,
    pub pos: [f32; 3],
    #[serde(default)]
    pub link: Option<PortalLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortalLink {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Maps the unit trigger box (−0.5…0.5) to world coordinates.
    pub transform: Option<[f32; 16]>,
    pub arrival: Option<([f32; 3], [f32; 4])>,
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
    /// Authored FlowerPatch volumes, grown at runtime by `flowers::FlowerBarn`.
    #[serde(default)]
    pub patches: Vec<FlowerPatchData>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MoteSpawner {
    /// SpawnMotes `transform` (column-major); column 1 is the emission direction.
    pub transform: [f32; 16],
    pub number: u32,
    /// `time`: seconds over which `number` motes are released.
    pub duration: f32,
    /// `vel`: initial speed.
    pub speed: f32,
    pub auto_start: bool,
    /// MoteParams.
    pub radius: f32,
    pub sadness: f32,
    pub use_light_house: bool,
    /// MoteParams.wanderRegion Marker as an OBB: half-extent axes (cols 0..2), centre (col 3).
    pub region: Option<[f32; 16]>,
}

/// One TGCL Rail as Catmull-Rom control points.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RailData {
    pub points: Vec<[f32; 3]>,
    pub looped: bool,
}

/// A DarkCreature (krill) and its DarkCreatureParams.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DarkCreatureData {
    /// TGCL object index of the creature (matches its body / eye instances).
    pub object: u32,
    pub transform: [f32; 16],
    pub start_in_rest: bool,
    pub can_move_backwards: bool,
    pub cooldown_time: f32,
    pub wait_before_eye_open: f32,
    pub patrol: RailData,
    pub cooldown: RailData,
    /// Rest-pose model-space positions of M_head_Con, M_belly_Sim, M_tail4_Sim,
    /// M_tail7_Sim and M_eye (CharDarkCreatureAnim skeleton).
    pub bones: [[f32; 3]; 5],
}

/// Butterflies: spawners plus the CharFlyBeingMiniAAnim mesh (LOD 0).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MoteData {
    pub spawners: Vec<MoteSpawner>,
    pub positions: Vec<[f32; 3]>,
    pub colors: Vec<[u8; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// One TGCL FlowerPatch, in object order (the barn's patch indices refer to it).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FlowerPatchData {
    pub pos: [f32; 3],
    /// Raw xyzw; the original setup does not normalize it.
    pub quat: [f32; 4],
    pub scale: [f32; 3],
    pub color_min: [f32; 3],
    pub color_max: [f32; 3],
    /// sizeMin, sizeMax.
    pub size: [f32; 2],
    /// heightMin, heightMax.
    pub height: [f32; 2],
    pub density: f32,
    pub noisiness: f32,
    pub enabled: bool,
    /// 0 unbounded, 1 ellipsoid, 2 box.
    pub shape: u32,
    /// `type` 1: grass blades instead of flower heads.
    pub blade: bool,
    pub material: u8,
    /// Usable as the export donor for brush-placed patches (enabled, not a
    /// mystical-sphere patch, growPercentage > 0, density > 0).
    #[serde(default)]
    pub donor: bool,
    /// growPercentage: scales blade / flower height and size, 0 hides the patch.
    #[serde(default = "full_growth")]
    pub grow: f32,
}

fn full_growth() -> f32 { 1.0 }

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


/// A Sky Kid assembled from OutfitDefs: one mesh instance per worn part (official Avatar*
/// shaders + material params) and the action pack that poses it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvatarData {
    pub parts: Vec<MeshInstance>,
    pub pack: sky_formats::animpack::AnimPack,
    /// Global frame of the initial stance.
    pub stance_frame: u32,
}
