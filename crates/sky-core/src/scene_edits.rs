//! Portable non-destructive scene edits. Coordinates are world-space XYZ, Y up.

use serde::{Deserialize, Serialize};
use crate::imported_model::{ImportedModel, MAX_IMPORTED_MODELS, MAX_IMPORTED_BYTES};

pub const MAX_NODES: usize = 4096;

pub const BLOCK_VERTICES: [[f32; 3]; 8] = [
    [-0.5, 0.0, -0.5],
    [0.5, 0.0, -0.5],
    [0.5, 0.0, 0.5],
    [-0.5, 0.0, 0.5],
    [-0.5, 1.0, -0.5],
    [0.5, 1.0, -0.5],
    [0.5, 1.0, 0.5],
    [-0.5, 1.0, 0.5],
];

#[rustfmt::skip]
pub const BLOCK_INDICES: [u16; 36] = [
    0, 1, 2, 0, 2, 3, // bottom
    4, 7, 6, 4, 6, 5, // top
    0, 4, 5, 0, 5, 1, // -Z
    3, 2, 6, 3, 6, 7, // +Z
    0, 3, 7, 0, 7, 4, // -X
    1, 5, 6, 1, 6, 2, // +X
];

const V1: u32 = 1;
const V2: u32 = 2;
const V3: u32 = 3;
const V4: u32 = 4;
const V5: u32 = 5;
const V6: u32 = 6;
const V7: u32 = 7;
const V8: u32 = 8;
const V9: u32 = 9;
/// Seamless in-level portals (`PropKind::SeamlessPortal`, `PropNode::link`).
const V10: u32 = 10;
pub const MAX_POINT_LIGHTS: usize = 64;

pub const MAX_ANIMATION_KEYS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectKeyframe {
    /// Seconds from the start of the animation.
    pub time: f32,
    pub position: [f32; 3],
    /// World XYZ Euler angles in radians, as on PropNode.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "snake_case")]
pub enum AnimationTarget { Node(u32), OriginalInstance(u32) }

/// World-space TRS keyframes or a legacy native Rail path. Duration is seconds per traversal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectAnimation {
    pub target: AnimationTarget,
    pub points: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyframes: Vec<ObjectKeyframe>,
    pub duration: f32,
    pub looping: bool,
    pub orient: bool,
    pub enabled: bool,
}

impl ObjectAnimation {
    pub fn is_valid(&self) -> bool {
        (0.1..=86_400.0).contains(&self.duration)
            && !matches!(self.target, AnimationTarget::Node(0))
            && self.points.len() <= MAX_ANIMATION_KEYS
            && self.points.iter().copied().all(bounded_vector)
            && if self.keyframes.is_empty() {
                self.points.len() >= 2 && self.points.windows(2).any(|p| p[0] != p[1])
            } else {
                (2..=MAX_ANIMATION_KEYS).contains(&self.keyframes.len())
                    && self.keyframes[0].time == 0.0
                    && self.keyframes.last().is_some_and(|key| key.time == self.duration)
                    && self.keyframes.windows(2).all(|p| p[0].time < p[1].time)
                    && self.keyframes.iter().all(|key| bounded_vector(key.position)
                        && bounded_vector(key.rotation)
                        && key.scale.into_iter().all(|v| (0.001..=1_000.0).contains(&v)))
            }
    }
}
const MAX_REFERENCE_BYTES: usize = 512;
const MAX_ORIGINAL_EDITS: usize = 8192;
const ZERO_ROTATION: [f32; 3] = [0.0; 3];
const UNIT_SCALE: [f32; 3] = [1.0; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropKind {
    Block,
    Barrier,
    Light,
    Asset,
    Portal,
    Checkpoint,
    Cloud,
    Ground,
    Grass,
    Flower,
    /// In-level portal that relocates the player relative to its linked partner
    /// (exported as OnRegion → AvatarSetPos with relMarker), keeping offset, facing and speed.
    SeamlessPortal,
}

/// An instance of a terrain chunk in the current level's baked geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainCopy {
    pub chunk: u32,
    pub position: [f32; 3],
    pub scale: f32,
}

/// Linear RGB point light. Radius is measured in world meters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointLight {
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
}
impl Default for PointLight {
    fn default() -> Self { Self { color: [1.0; 3], intensity: 1.0, radius: 8.0 } }
}
impl PointLight {
    pub fn is_valid(&self) -> bool {
        self.color.into_iter().all(|v| (0.0..=1.0).contains(&v))
            && (0.0..=100.0).contains(&self.intensity) && (0.1..=100.0).contains(&self.radius)
    }
}

/// Per-instance preview properties. Native export requires a supported shader mapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive: Option<[f32; 3]>,
    #[serde(default)]
    pub emissive_strength: f32,
}

impl MaterialOverride {
    pub fn is_valid(&self) -> bool {
        self.roughness.is_none_or(|v| (0.0..=1.0).contains(&v))
            && self.emissive.is_none_or(|rgb| rgb.into_iter().all(|v| (0.0..=1.0).contains(&v)))
            && (0.0..=100.0).contains(&self.emissive_strength)
    }

    pub fn smoothness(&self) -> Option<f32> { self.roughness.map(|v| 1.0 - v) }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropNode {
    pub id: u32,
    pub kind: PropKind,
    pub position: [f32; 3],
    /// XYZ Euler angles in radians.
    #[serde(default, skip_serializing_if = "is_zero_rotation")]
    pub rotation: [f32; 3],
    #[serde(default = "unit_scale", skip_serializing_if = "is_unit_scale")]
    pub scale: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<PointLight>,
    /// Exact same-map original record; never substitute a generic mesh binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_instance: Option<SourceInstance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_override: Option<MaterialOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain_chunk: Option<u32>,
    /// Exact, case-preserved directory from the level index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_node_id: Option<u32>,
    /// Partner of a seamless portal (another SeamlessPortal node in this scene).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInstance {
    pub library: String,
    pub level: String,
    /// Payload instance index, not TGCL ordinal.
    pub index: u32,
    pub object_name: String,
    pub resource: String,
    /// Original world matrix, retaining handedness and shear.
    pub transform: [f32; 16],
}

impl SourceInstance {
    fn is_valid(&self) -> bool {
        valid_reference(&self.library) && valid_reference(&self.level)
            && !self.object_name.is_empty() && self.object_name.len() <= MAX_REFERENCE_BYTES
            && !self.object_name.chars().any(char::is_control)
            && valid_reference(&self.resource)
            && self.transform.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
            && self.transform[3] == 0.0 && self.transform[7] == 0.0
            && self.transform[11] == 0.0 && self.transform[15] == 1.0
    }
}

fn is_zero_rotation(rotation: &[f32; 3]) -> bool {
    *rotation == ZERO_ROTATION
}

fn unit_scale() -> [f32; 3] {
    UNIT_SCALE
}

fn is_unit_scale(scale: &[f32; 3]) -> bool {
    *scale == UNIT_SCALE
}

impl PropNode {
    pub fn new(kind: PropKind, position: [f32; 3]) -> Self {
        Self {
            id: 0,
            kind,
            position,
            rotation: ZERO_ROTATION,
            scale: UNIT_SCALE,
            asset_key: None,
            light: (kind == PropKind::Light).then(PointLight::default),
            source_instance: None,
            material_override: None,
            terrain_chunk: None,
            destination_dir: None,
            destination_node_id: None,
            link: None,
        }
    }

    fn is_v1_block(&self) -> bool {
        self.kind == PropKind::Block
            && is_zero_rotation(&self.rotation)
            && is_unit_scale(&self.scale)
            && self.asset_key.is_none()
            && self.light.is_none()
            && self.source_instance.is_none()
            && self.material_override.is_none()
            && self.terrain_chunk.is_none()
            && self.destination_dir.is_none()
            && self.destination_node_id.is_none()
            && self.link.is_none()
    }

    fn has_valid_data(&self) -> bool {
        self.light.as_ref().is_none_or(|light| self.kind == PropKind::Light && light.is_valid())
            && (!matches!(self.kind, PropKind::Barrier | PropKind::Light | PropKind::SeamlessPortal) || self.asset_key.is_none())
            && self.link.is_none_or(|id| self.kind == PropKind::SeamlessPortal && id != 0 && id != self.id)
            && bounded_vector(self.position)
            && bounded_vector(self.rotation)
            && self.scale.into_iter().all(|v| (0.001..=1_000.0).contains(&v))
            && self.asset_key.as_deref().map_or(true, valid_reference)
            && self.material_override.as_ref().is_none_or(|material| self.kind == PropKind::Asset && material.is_valid())
            && self.source_instance.as_ref().map_or(true, |source| {
                self.kind == PropKind::Asset && self.asset_key.is_some() && source.is_valid()
                    && self.terrain_chunk.is_none() && self.destination_dir.is_none()
                    && self.destination_node_id.is_none()
            })
            && self.terrain_chunk.map_or(true, |_| self.kind == PropKind::Ground)
            && self.destination_dir.as_deref().map_or(true, |dir| {
                self.kind == PropKind::Portal && valid_reference(dir)
            })
            && self.destination_node_id.map_or(true, |id| {
                id != 0 && self.destination_dir.is_some()
            })
    }
}

/// A local deformation sampled in world X/Z on the original terrain.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainStamp {
    pub center: [f32; 3],
    pub radius: f32,
    /// Height displacement at the brush center.
    pub height: f32,
    /// Rise per world unit along +X and +Z before radial falloff.
    pub slope: [f32; 2],
    /// When positive, blend toward center Y instead of applying height and slope.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub flatten: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub smooth: f32,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl TerrainStamp {
    pub fn is_valid(&self) -> bool {
        bounded_vector(self.center)
            && (0.1..=1_000.0).contains(&self.radius)
            && self.height.abs() <= 1_000.0
            && self.slope.into_iter().all(|v| v.abs() <= 10.0)
            && (0.0..=1.0).contains(&self.flatten)
            && (0.0..=1.0).contains(&self.smooth)
            && (self.smooth == 0.0 || (self.flatten == 0.0 && self.height == 0.0 && self.slope == [0.0; 2]))
            && (self.smooth > 0.0 || self.flatten > 0.0 || self.height != 0.0 || self.slope != [0.0; 2])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClayShape { #[default] Round, Plateau, Ridge, Dune }
fn is_round(shape: &ClayShape) -> bool { *shape == ClayShape::Round }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClayStamp {
    #[serde(default, skip_serializing_if = "is_round")]
    pub shape: ClayShape,
    pub center: [f32; 3],
    pub radius: f32,
    pub height: f32,
    pub subtract: bool,
    /// Use an installed grass terrain material; old clay keeps its sampled material.
    #[serde(default, skip_serializing_if = "is_false")]
    pub grass: bool,
}

fn is_false(value: &bool) -> bool { !*value }

/// Stable reference to geometry already present in the source level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "snake_case")]
pub enum OriginalTarget {
    /// Index into the level instance array.
    Instance(u32),
    /// Index of an original baked terrain chunk.
    TerrainChunk(u32),
}

/// Absolute world transform override for an original source element.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalEdit {
    pub target: OriginalTarget,
    pub position: [f32; 3],
    #[serde(default, skip_serializing_if = "is_zero_rotation")]
    pub rotation: [f32; 3],
    #[serde(default = "unit_scale", skip_serializing_if = "is_unit_scale")]
    pub scale: [f32; 3],
    #[serde(default, skip_serializing_if = "is_false")]
    pub deleted: bool,
}

impl OriginalEdit {
    fn is_valid(&self) -> bool {
        bounded_vector(self.position)
            && bounded_vector(self.rotation)
            && self.scale.into_iter().all(|v| (0.001..=1_000.0).contains(&v))
    }
}

impl ClayStamp {
    fn is_valid(&self) -> bool {
        bounded_vector(self.center)
            && (0.25..=32.0).contains(&self.radius)
            && (0.1..=32.0).contains(&self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SceneEditsWire")]
pub struct SceneEdits {
    version: u32,
    pub library: String,
    pub level: String,
    next_id: u32,
    nodes: Vec<PropNode>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    terrain_stamps: Vec<TerrainStamp>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    clay_stamps: Vec<ClayStamp>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    original_edits: Vec<OriginalEdit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    animations: Vec<ObjectAnimation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    imported_models: Vec<ImportedModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneEditsWire {
    version: u32,
    library: String,
    level: String,
    next_id: u32,
    nodes: Vec<PropNode>,
    #[serde(default)]
    terrain_stamps: Vec<TerrainStamp>,
    #[serde(default)]
    clay_stamps: Vec<ClayStamp>,
    #[serde(default)]
    original_edits: Vec<OriginalEdit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    animations: Vec<ObjectAnimation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    imported_models: Vec<ImportedModel>,
}

impl TryFrom<SceneEditsWire> for SceneEdits {
    type Error = &'static str;

    fn try_from(wire: SceneEditsWire) -> Result<Self, Self::Error> {
        let edits = Self {
            version: wire.version,
            library: wire.library,
            level: wire.level,
            next_id: wire.next_id,
            nodes: wire.nodes,
            terrain_stamps: wire.terrain_stamps,
            clay_stamps: wire.clay_stamps,
            original_edits: wire.original_edits,
            animations: wire.animations,
            imported_models: wire.imported_models,
        };
        if edits.is_valid() {
            Ok(edits)
        } else {
            Err("invalid scene edits or unsupported version")
        }
    }
}

fn bounded_vector(values: [f32; 3]) -> bool {
    values.into_iter().all(|v| v.abs() <= 1_000_000.0)
}

fn valid_reference(value: &str) -> bool {
    value.len() <= MAX_REFERENCE_BYTES
        && !value.contains(['\\', ':'])
        && !value.chars().any(char::is_control)
        && value.split('/').all(|part| {
            !part.is_empty() && part == part.trim() && !matches!(part, "." | "..")
        })
}

impl SceneEdits {
    pub fn new(library: String, level: String) -> Self {
        Self {
            version: V1,
            library,
            level,
            next_id: 1,
            nodes: Vec::new(),
            terrain_stamps: Vec::new(),
            clay_stamps: Vec::new(),
            original_edits: Vec::new(),
            animations: Vec::new(),
            imported_models: Vec::new(),
        }
    }

    fn is_valid(&self) -> bool {
        matches!(self.version, V1 | V2 | V3 | V4 | V5 | V6 | V7 | V8 | V9 | V10)
            && (self.version >= V10 || self.nodes.iter().all(|n| n.kind != PropKind::SeamlessPortal && n.link.is_none()))
            && (self.version >= V9 || self.nodes.iter().all(|n| !matches!(n.kind, PropKind::Barrier | PropKind::Light) && n.light.is_none()))
            && self.nodes.iter().filter(|n| n.kind == PropKind::Light).count() <= MAX_POINT_LIGHTS
            && (self.version >= V8 || (self.terrain_stamps.iter().all(|s| s.smooth == 0.0) && self.clay_stamps.iter().all(|s| s.shape == ClayShape::Round)))
            && (self.version >= V5 || self.animations.is_empty())
            && (self.version >= V7 || ((self.version == V6) == self.animations.iter().any(|track| !track.keyframes.is_empty())))
            && (self.version >= V7 || self.imported_models.is_empty())
            && self.imported_models.len() <= MAX_IMPORTED_MODELS
            && self.imported_models.iter().all(ImportedModel::is_valid)
            && self.imported_models.windows(2).all(|models| models[0].id < models[1].id)
            && self.imported_models.iter().flat_map(|model| &model.images).map(|image| image.bytes.len()).sum::<usize>() <= MAX_IMPORTED_BYTES
            && self.imported_models.iter().flat_map(|model| &model.images).filter_map(|image| image.rgba8.as_ref()).map(Vec::len).sum::<usize>() <= MAX_IMPORTED_BYTES
            && self.animations.len() <= MAX_NODES
            && self.animations.iter().all(|track| track.is_valid() && self.animation_target_exists(track.target))
            && self.animations.windows(2).all(|p| p[0].target < p[1].target)
            && (self.version >= V3 || (self.terrain_stamps.is_empty() && self.clay_stamps.is_empty()))
            && (self.version >= V4 || self.original_edits.is_empty())
            && self.original_edits.len() <= MAX_ORIGINAL_EDITS
            && self.original_edits.iter().all(OriginalEdit::is_valid)
            && self.original_edits.windows(2).all(|pair| pair[0].target < pair[1].target)
            && self.clay_stamps.iter().all(ClayStamp::is_valid)
            && self.terrain_stamps.iter().all(TerrainStamp::is_valid)
            && self.next_id != 0
            && self.nodes.len() <= MAX_NODES
            && self.nodes.iter().all(|node| {
                node.id != 0
                    && node.id < self.next_id
                    && node.has_valid_data()
                    && node.asset_key.as_deref().map_or(true, |key| !key.starts_with("imported/") || self.imported_model(key).is_some())
                    && node.source_instance.as_ref().map_or(true, |s| s.library == self.library && s.level == self.level)
                    && (self.version != V1 || node.is_v1_block())
            })
            && self.nodes.windows(2).all(|pair| pair[0].id < pair[1].id)
    }

    pub fn matches(&self, library: &str, level: &str) -> bool {
        self.library == library && self.level == level && self.is_valid()
    }

    pub fn nodes(&self) -> &[PropNode] {
        &self.nodes
    }

    pub fn imported_models(&self) -> &[ImportedModel] { &self.imported_models }

    pub fn imported_model(&self, asset_key: &str) -> Option<&ImportedModel> {
        let id = asset_key.strip_prefix("imported/")?;
        self.imported_models.binary_search_by(|model| model.id.as_str().cmp(id)).ok().map(|i| &self.imported_models[i])
    }

    /// Content-addressed model insertion; existing geometry is never overwritten by a hash collision.
    pub fn add_imported_model(&mut self, model: ImportedModel) -> Option<String> {
        if !model.is_valid() { return None; }
        let key = model.asset_key();
        match self.imported_models.binary_search_by(|old| old.id.cmp(&model.id)) {
            Ok(i) => {
                let old = &self.imported_models[i];
                if old.primitives != model.primitives || old.materials != model.materials
                    || old.images.len() != model.images.len() || old.images.iter().zip(&model.images)
                        .any(|(a,b)| a.bytes != b.bytes || a.mime_type != b.mime_type) { return None; }
            }
            Err(i) => {
                let bytes = self.imported_models.iter().flat_map(|m| &m.images).map(|image| image.bytes.len()).sum::<usize>();
                let rgba = self.imported_models.iter().flat_map(|m| &m.images).filter_map(|image| image.rgba8.as_ref()).map(Vec::len).sum::<usize>();
                if self.imported_models.len() >= MAX_IMPORTED_MODELS
                    || bytes.checked_add(model.images.iter().map(|image| image.bytes.len()).sum()).is_none_or(|n| n > MAX_IMPORTED_BYTES)
                    || rgba.checked_add(model.images.iter().filter_map(|image| image.rgba8.as_ref()).map(Vec::len).sum()).is_none_or(|n| n > MAX_IMPORTED_BYTES) { return None; }
                self.imported_models.insert(i, model);
            }
        }
        self.version = self.version.max(V7);
        Some(key)
    }

    pub fn animations(&self) -> &[ObjectAnimation] { &self.animations }

    pub fn animation(&self, target: AnimationTarget) -> Option<&ObjectAnimation> {
        self.animations.binary_search_by_key(&target, |track| track.target).ok().map(|i| &self.animations[i])
    }

    fn animation_target_exists(&self, target: AnimationTarget) -> bool {
        match target {
            AnimationTarget::Node(id) => self.node(id).map_or(false, |n| n.kind == PropKind::Asset),
            AnimationTarget::OriginalInstance(_) => true,
        }
    }

    pub fn upsert_animation(&mut self, track: ObjectAnimation) -> Option<()> {
        if !track.is_valid() || !self.animation_target_exists(track.target) { return None; }
        match self.animations.binary_search_by_key(&track.target, |t| t.target) {
            Ok(index) => self.animations[index] = track,
            Err(index) => {
                if self.animations.len() >= MAX_NODES { return None; }
                self.animations.insert(index, track);
            }
        }
        self.version = self.version.max(V5);
        self.refresh_animation_version();
        Some(())
    }

    pub fn remove_animation(&mut self, target: AnimationTarget) -> Option<ObjectAnimation> {
        let index = self.animations.binary_search_by_key(&target, |t| t.target).ok()?;
        let track = self.animations.remove(index);
        self.refresh_animation_version();
        Some(track)
    }

    fn refresh_animation_version(&mut self) {
        if self.version >= V7 { return; }
        if self.animations.iter().any(|track| !track.keyframes.is_empty()) {
            self.version = V6;
        } else if self.version == V6 {
            self.version = V5;
        }
    }

    pub fn original_edits(&self) -> &[OriginalEdit] { &self.original_edits }

    pub fn upsert_original(&mut self, edit: OriginalEdit) -> Option<()> {
        if !edit.is_valid() { return None; }
        match self.original_edits.binary_search_by_key(&edit.target, |e| e.target) {
            Ok(index) => self.original_edits[index] = edit,
            Err(index) => {
                if self.original_edits.len() >= MAX_ORIGINAL_EDITS { return None; }
                self.original_edits.insert(index, edit);
            }
        }
        self.version = self.version.max(V4);
        Some(())
    }

    pub fn remove_original(&mut self, target: OriginalTarget) -> Option<()> {
        let index = self.original_edits.binary_search_by_key(&target, |e| e.target).ok()?;
        self.original_edits.remove(index);
        Some(())
    }

    pub fn terrain_stamps(&self) -> &[TerrainStamp] {
        &self.terrain_stamps
    }

    pub fn clay_stamps(&self) -> &[ClayStamp] {
        &self.clay_stamps
    }

    pub fn add_clay_stamp(&mut self, stamp: ClayStamp) -> Option<()> {
        if !stamp.is_valid() {
            return None;
        }
        if stamp.shape != ClayShape::Round { self.version = self.version.max(V8); }
        self.clay_stamps.push(stamp);
        self.version = self.version.max(V3);
        Some(())
    }

    pub fn add_terrain_stamp(&mut self, stamp: TerrainStamp) -> Option<()> {
        if !stamp.is_valid() {
            return None;
        }
        if stamp.smooth > 0.0 { self.version = self.version.max(V8); }
        self.terrain_stamps.push(stamp);
        self.version = self.version.max(V3);
        Some(())
    }

    /// Replace a stroke in place so its replay order is preserved.
    pub fn replace_terrain_stamp(&mut self, index: usize, stamp: TerrainStamp) -> Option<()> {
        if !stamp.is_valid() {
            return None;
        }
        *self.terrain_stamps.get_mut(index)? = stamp;
        if stamp.smooth > 0.0 { self.version = self.version.max(V8); }
        Some(())
    }

    pub fn erase_terrain_stamps(&mut self, center: [f32; 3], radius: f32) {
        self.terrain_stamps.retain(|stamp| {
            let x = stamp.center[0] - center[0];
            let z = stamp.center[2] - center[2];
            x * x + z * z > radius * radius
        });
    }

    pub fn clear_terrain_stamps(&mut self) {
        self.terrain_stamps.clear();
    }

    fn node_index(&self, id: u32) -> Option<usize> {
        self.nodes.binary_search_by_key(&id, |node| node.id).ok()
    }

    pub fn node(&self, id: u32) -> Option<&PropNode> {
        self.node_index(id).map(|index| &self.nodes[index])
    }

    /// Assign a stable ID, ignoring any ID on the supplied node.
    pub fn add_node(&mut self, mut node: PropNode) -> Option<u32> {
        if self.nodes.len() >= MAX_NODES || !node.has_valid_data()
            || (node.kind == PropKind::Light && self.nodes.iter().filter(|n| n.kind == PropKind::Light).count() >= MAX_POINT_LIGHTS)
            || node.asset_key.as_deref().is_some_and(|key| key.starts_with("imported/") && self.imported_model(key).is_none()) {
            return None;
        }
        let id = self.next_id;
        self.next_id = id.checked_add(1)?;
        node.id = id;
        if matches!(node.kind, PropKind::Barrier | PropKind::Light) { self.version = self.version.max(V9); }
        if node.kind == PropKind::SeamlessPortal { self.version = self.version.max(V10); }
        if !node.is_v1_block() {
            self.version = self.version.max(V2);
        }
        self.nodes.push(node);
        Some(id)
    }

    pub fn place_block(&mut self, position: [f32; 3]) -> Option<u32> {
        self.add_node(PropNode::new(PropKind::Block, position))
    }

    pub fn move_node(&mut self, id: u32, position: [f32; 3]) -> Option<()> {
        self.mutate_node(id, |node| node.position = position)
    }

    pub fn remove_node(&mut self, id: u32) -> Option<PropNode> {
        let index = self.node_index(id)?;
        self.remove_animation(AnimationTarget::Node(id));
        Some(self.nodes.remove(index))
    }

    /// Apply an edit atomically. Invalid data or changes to the ID are rejected.
    pub fn mutate_node(&mut self, id: u32, mutate: impl FnOnce(&mut PropNode)) -> Option<()> {
        let index = self.node_index(id)?;
        let mut node = self.nodes[index].clone();
        mutate(&mut node);
        if node.id != id || !node.has_valid_data()
            || (node.kind == PropKind::Light && self.nodes.iter().filter(|n| n.id != id && n.kind == PropKind::Light).count() >= MAX_POINT_LIGHTS)
            || node.asset_key.as_deref().is_some_and(|key| key.starts_with("imported/") && self.imported_model(key).is_none()) {
            return None;
        }
        if matches!(node.kind, PropKind::Barrier | PropKind::Light) { self.version = self.version.max(V9); }
        if node.kind == PropKind::SeamlessPortal { self.version = self.version.max(V10); }
        if !node.is_v1_block() {
            self.version = self.version.max(V2);
        }
        self.nodes[index] = node;
        Some(())
    }

    pub fn undo_placement(&mut self) -> Option<u32> {
        let id = self.nodes.last()?.id;
        self.remove_node(id).map(|node| node.id)
    }

    /// Keep IDs allocated by the current scene when restoring an undo snapshot.
    pub fn preserve_allocator(&mut self, newer: &Self) -> Option<()> {
        if self.library != newer.library || self.level != newer.level {
            return None;
        }
        self.next_id = self.next_id.max(newer.next_id);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_models_are_deduplicated_persisted_and_required_by_asset_references() {
        use crate::imported_model::ImportedPrimitive;
        let model = ImportedModel { version: 1, id: format!("model-{}", "a".repeat(64)), name: "test.obj".into(),
            primitives: vec![ImportedPrimitive { positions: vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],
                normals: vec![[0.,0.,1.];3], uvs: vec![[0.,0.];3], indices: vec![0,1,2], material: None,
                transform: [1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.] }], materials: vec![], images: vec![] };
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let mut node = PropNode::new(PropKind::Asset, [0.;3]); node.asset_key = Some(model.asset_key());
        assert_eq!(edits.add_node(node.clone()), None);
        assert_eq!(edits.add_imported_model(model.clone()), Some(model.asset_key()));
        assert_eq!(edits.add_imported_model(model.clone()), Some(model.asset_key()));
        assert_eq!(edits.imported_models().len(), 1);
        assert!(edits.add_node(node).is_some()); assert!(edits.matches("library", "level"));
        let mut collision = model.clone(); collision.primitives[0].positions[1][0] = 2.;
        assert!(edits.add_imported_model(collision).is_none());
        assert_eq!(edits.imported_model(&model.asset_key()), Some(&model));
        let wire = SceneEditsWire { version: V7, library: edits.library.clone(), level: edits.level.clone(),
            next_id: edits.next_id, nodes: edits.nodes.clone(), terrain_stamps: vec![], clay_stamps: vec![],
            original_edits: vec![], animations: vec![], imported_models: edits.imported_models.clone() };
        let restored = SceneEdits::try_from(wire).unwrap(); assert_eq!(restored, edits);
        edits.version = V6; assert!(!edits.matches("library", "level"));
    }

    #[test]
    fn original_overrides_are_sorted_validated_and_keep_v4_after_sculpting() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let first = OriginalEdit { target: OriginalTarget::Instance(7), position: [1.0, 2.0, 3.0], rotation: [0.0; 3], scale: [1.0; 3], deleted: false };
        assert_eq!(edits.upsert_original(first), Some(()));
        let terrain = OriginalEdit { target: OriginalTarget::TerrainChunk(2), ..first };
        assert_eq!(edits.upsert_original(terrain), Some(()));
        let earlier = OriginalEdit { target: OriginalTarget::Instance(1), deleted: true, ..first };
        assert_eq!(edits.upsert_original(earlier), Some(()));
        assert_eq!(edits.original_edits(), &[earlier, first, terrain]);
        let changed = OriginalEdit { position: [4.0; 3], ..first };
        assert_eq!(edits.upsert_original(changed), Some(()));
        assert_eq!(edits.original_edits().len(), 3);
        let baseline = edits.clone();
        assert_eq!(edits.upsert_original(OriginalEdit { position: [f32::NAN; 3], ..first }), None);
        assert_eq!(edits.upsert_original(OriginalEdit { scale: [0.0; 3], ..first }), None);
        assert_eq!(edits, baseline);
        assert_eq!(edits.add_clay_stamp(ClayStamp { shape: ClayShape::Round,  center: [0.0; 3], radius: 1.0, height: 1.0, subtract: false, grass: false }), Some(()));
        assert_eq!(edits.version, V4);
        assert!(edits.matches("library", "level"));
        assert_eq!(edits.remove_original(first.target), Some(()));
        assert_eq!(edits.remove_original(first.target), None);
        assert_eq!(baseline.original_edits().len(), 3);
    }

    #[test]
    fn restores_v1_block_snapshots_without_reusing_ids() {
        let mut block = PropNode::new(PropKind::Block, [1.0, 2.0, 3.0]);
        block.id = 4;
        let mut edits = SceneEdits::try_from(SceneEditsWire {
            version: V1,
            library: "library".into(),
            level: "level".into(),
            next_id: 7,
            nodes: vec![block.clone()],
            terrain_stamps: Vec::new(),
            clay_stamps: Vec::new(),
            original_edits: Vec::new(),
            animations: Vec::new(),
            imported_models: Vec::new(),
        })
        .unwrap();
        assert_eq!(edits.nodes(), &[block]);
        assert!(edits.matches("library", "level"));
        assert!(!edits.matches("other", "level"));
        let mut snapshot = edits.clone();
        assert_eq!(edits.place_block([0.0; 3]), Some(7));
        assert_eq!(edits.version, V1);
        assert_eq!(edits.undo_placement(), Some(7));
        assert_eq!(edits.place_block([0.0; 3]), Some(8));
        assert_eq!(snapshot.preserve_allocator(&edits), Some(()));
        assert_eq!(snapshot.place_block([0.0; 3]), Some(9));
        assert_eq!(snapshot.preserve_allocator(&SceneEdits::new("other".into(), "level".into())), None);
    }

    #[test]
    fn edits_nodes_by_stable_id_and_rejects_invalid_changes() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        assert_eq!(edits.place_block([f32::NAN; 3]), None);
        let id = edits.place_block([0.0; 3]).unwrap();
        assert_eq!(id, 1);
        assert_eq!(edits.move_node(id, [f32::INFINITY; 3]), None);
        assert_eq!(edits.move_node(id, [3.0, 2.0, 1.0]), Some(()));
        assert_eq!(edits.mutate_node(id, |node| node.id = 2), None);
        assert_eq!(edits.mutate_node(id, |node| node.scale[0] = 0.0), None);
        assert_eq!(edits.mutate_node(id, |node| node.asset_key = Some("../asset".into())), None);
        assert_eq!(edits.version, V1);
        assert_eq!(edits.node(id).unwrap().position, [3.0, 2.0, 1.0]);
        assert_eq!(edits.node(id).unwrap().scale, UNIT_SCALE);
        assert_eq!(edits.mutate_node(id, |node| node.rotation[1] = 0.5), Some(()));
        assert_eq!(edits.version, V2);
        assert_eq!(edits.remove_node(id).unwrap().id, id);
        assert_eq!(edits.move_node(id, [0.0; 3]), None);
        assert_eq!(edits.remove_node(id), None);
        assert_eq!(edits.place_block([0.0; 3]), Some(2));
    }

    #[test]
    fn checks_portal_data_without_rewriting_exact_references() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let mut portal = PropNode::new(PropKind::Portal, [0.0; 3]);
        portal.destination_node_id = Some(12);
        assert_eq!(edits.add_node(portal.clone()), None);
        portal.destination_dir = Some("D:/Host/Level".into());
        assert_eq!(edits.add_node(portal.clone()), None);
        portal.destination_dir = Some("Prairie/Data/Levels/Village".into());
        portal.asset_key = Some("SkyGate".into());
        assert_eq!(edits.add_node(portal.clone()), Some(1));
        portal.id = 1;
        assert_eq!(edits.node(1), Some(&portal));
        assert_eq!(edits.version, V2);
    }

    #[test]
    fn animation_tracks_validate_targets_and_follow_node_lifecycle() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let mut asset = PropNode::new(PropKind::Asset, [0.0; 3]);
        asset.asset_key = Some("mesh".into());
        let id = edits.add_node(asset).unwrap();
        let track = ObjectAnimation { target: AnimationTarget::Node(id), points: vec![[0.0; 3], [3.0, 0.0, 0.0]],
            keyframes: vec![], duration: 5.0, looping: true, orient: false, enabled: true };
        let mut invalid = track.clone(); invalid.duration = f32::NAN;
        assert_eq!(edits.upsert_animation(invalid), None);
        let mut invalid = track.clone(); invalid.points[1] = [0.0; 3];
        assert_eq!(edits.upsert_animation(invalid), None);
        let mut invalid = track.clone(); invalid.target = AnimationTarget::Node(99);
        assert_eq!(edits.upsert_animation(invalid), None);
        assert_eq!(edits.upsert_animation(track.clone()), Some(()));
        assert_eq!(edits.version, V5);
        assert!(edits.matches("library", "level"));
        assert_eq!(edits.animation(track.target), Some(&track));
        let mut wire = SceneEditsWire { version: V4, library: edits.library.clone(), level: edits.level.clone(),
            next_id: edits.next_id, nodes: edits.nodes.clone(), terrain_stamps: vec![], clay_stamps: vec![],
            original_edits: vec![], animations: vec![track], imported_models: vec![] };
        assert!(SceneEdits::try_from(wire).is_err());
        wire = SceneEditsWire { version: V5, library: edits.library.clone(), level: edits.level.clone(),
            next_id: edits.next_id, nodes: edits.nodes.clone(), terrain_stamps: vec![], clay_stamps: vec![],
            original_edits: vec![], animations: edits.animations.clone(), imported_models: vec![] };
        assert!(SceneEdits::try_from(wire).is_ok());
        edits.remove_node(id).unwrap(); assert!(edits.animations().is_empty());
    }

    #[test]
    fn transform_keys_accept_stationary_motion_and_validate_times_and_trs() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let a = ObjectKeyframe { time: 0.0, position: [2.0; 3], rotation: [0.0; 3], scale: [1.0; 3] };
        let b = ObjectKeyframe { time: 2.0, rotation: [0.2, 0.3, -0.5], scale: [2.0, 3.0, 4.0], ..a };
        let target = AnimationTarget::OriginalInstance(4);
        let track = ObjectAnimation { target, points: vec![], keyframes: vec![a, b], duration: 2.0,
            looping: false, orient: false, enabled: true };
        assert_eq!(edits.upsert_animation(track.clone()), Some(()));
        assert_eq!(edits.version, V6);
        assert!(edits.matches("library", "level"));
        for bad in [vec![b], vec![b, a], vec![a, a, b], vec![a, ObjectKeyframe { time: 1.0, ..b }],
            vec![a, ObjectKeyframe { scale: [0.0; 3], ..b }], vec![a, ObjectKeyframe { rotation: [f32::NAN; 3], ..b }]] {
            assert!(edits.upsert_animation(ObjectAnimation { keyframes: bad, ..track.clone() }).is_none());
        }
        assert_eq!(edits.animation(target), Some(&track));
        edits.version = V5;
        assert!(!edits.matches("library", "level"));
        edits.version = V6;
        assert_eq!(edits.remove_animation(target), Some(track));
        assert_eq!(edits.version, V5);
    }

    #[test]
    fn rejects_invalid_versions_and_allocator_state() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        edits.place_block([0.0; 3]).unwrap();
        edits.version = V5 + 1;
        assert!(!edits.matches("library", "level"));
        edits.version = V1;
        edits.next_id = 1;
        assert!(!edits.matches("library", "level"));
        edits.next_id = u32::MAX;
        assert_eq!(edits.place_block([0.0; 3]), None);
        let duplicate = edits.nodes[0].clone();
        edits.nodes.push(duplicate);
        assert!(!edits.matches("library", "level"));
    }

    #[test]
    fn validates_terrain_and_preserves_v3_when_editing_props() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let stamp = TerrainStamp { smooth: 0.0,  center: [0.0; 3], radius: 12.0, height: -2.0, slope: [0.6, 0.0], flatten: 0.0 };
        assert_eq!(edits.add_terrain_stamp(TerrainStamp { radius: f32::NAN, ..stamp }), None);
        assert_eq!(edits.version, V1);
        let original = edits.clone();
        assert_eq!(edits.add_terrain_stamp(stamp), Some(()));
        assert_eq!(edits.add_node(PropNode::new(PropKind::Ground, [0.0; 3])), Some(1));
        assert_eq!(edits.version, V3);
        assert!(edits.matches("library", "level"));
        assert_eq!(edits.terrain_stamps(), &[stamp]);
        assert!(original.terrain_stamps().is_empty());
        assert!(SceneEdits::try_from(SceneEditsWire {
            version: V2,
            library: edits.library.clone(),
            level: edits.level.clone(),
            next_id: edits.next_id,
            nodes: edits.nodes.clone(),
            terrain_stamps: vec![stamp],
            clay_stamps: Vec::new(),
            original_edits: Vec::new(),
            animations: Vec::new(),
            imported_models: Vec::new(),
        }).is_err());
        edits.clear_terrain_stamps();
        assert!(edits.terrain_stamps().is_empty());
        assert_eq!(edits.nodes().len(), 1);
    }

    #[test]
    fn ground_v8_preserves_legacy_defaults_and_rejects_mixed_smooth_operations() {
        let old: ClayStamp = serde_json::from_str(r#"{"center":[0,0,0],"radius":1,"height":1,"subtract":false}"#).unwrap();
        assert_eq!(old.shape, ClayShape::Round);
        let old_terrain: TerrainStamp = serde_json::from_str(r#"{"center":[0,0,0],"radius":1,"height":1,"slope":[0,0]}"#).unwrap();
        assert_eq!(old_terrain.smooth, 0.0);
        let smooth = TerrainStamp { height: 0.0, smooth: 0.5, ..old_terrain };
        for value in [-0.1, 1.1, f32::NAN] { assert!(!TerrainStamp { smooth: value, ..smooth }.is_valid()); }
        assert!(!TerrainStamp { height: 1.0, ..smooth }.is_valid());
        let mut edits = SceneEdits::new("library".into(), "level".into());
        assert_eq!(edits.add_terrain_stamp(smooth), Some(()));
        assert_eq!(edits.add_clay_stamp(ClayStamp { shape: ClayShape::Dune, ..old }), Some(()));
        assert_eq!(edits.version, V8);
        let json = serde_json::to_value(&edits).unwrap();
        let restored: SceneEdits = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(restored, edits);
        let mut bad = json; bad["version"] = serde_json::json!(7);
        assert!(serde_json::from_value::<SceneEdits>(bad).is_err());
    }

    #[test]
    fn replaces_terrain_strokes_in_place_and_rejects_invalid_data() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let stamp = TerrainStamp { smooth: 0.0, 
            center: [0.0; 3], radius: 2.0, height: 0.0, slope: [0.0; 2], flatten: 1.0,
        };
        let moved = TerrainStamp { center: [5.0, 3.0, 1.0], ..stamp };
        assert_eq!(edits.add_terrain_stamp(stamp), Some(()));
        assert_eq!(edits.add_terrain_stamp(stamp), Some(()));
        assert_eq!(edits.replace_terrain_stamp(0, moved), Some(()));
        assert_eq!(edits.replace_terrain_stamp(2, stamp), None);
        for flatten in [-0.1, 1.1, f32::NAN, f32::INFINITY, 0.0] {
            assert_eq!(edits.replace_terrain_stamp(0, TerrainStamp { flatten, ..stamp }), None);
        }
        assert_eq!(edits.terrain_stamps(), &[moved, stamp]);
    }

    #[test]
    fn source_instance_requires_exact_identity_and_asset_kind() {
        let mut node = PropNode::new(PropKind::Asset, [0.0; 3]);
        assert!(node.source_instance.is_none());
        node.asset_key = Some("initial/data/meshes/bin/seat.mesh".into());
        node.source_instance = Some(SourceInstance { library: "library".into(), level: "level".into(), index: 4,
            object_name: "Seat.001".into(), resource: "Seat".into(),
            transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0] });
        assert!(node.has_valid_data());
        node.kind = PropKind::Block; assert!(!node.has_valid_data()); node.kind = PropKind::Asset;
        node.source_instance.as_mut().unwrap().resource = "../Seat".into(); assert!(!node.has_valid_data());
        node.source_instance.as_mut().unwrap().resource = "Seat".into();
        node.source_instance.as_mut().unwrap().transform[0] = f32::NAN; assert!(!node.has_valid_data());
    }

    #[test]
    fn rejected_placement_at_capacity_keeps_allocator() {
        let mut edits = SceneEdits::new("library".into(), "level".into());
        for id in 1..=MAX_NODES as u32 {
            assert_eq!(edits.place_block([0.0; 3]), Some(id));
        }
        assert_eq!(edits.place_block([0.0; 3]), None);
        assert!(edits.remove_node(1).is_some());
        assert_eq!(edits.place_block([0.0; 3]), Some(MAX_NODES as u32 + 1));
    }
}


#[cfg(test)]
mod material_override_tests {
    use super::*;

    #[test]
    fn instance_material_roundtrips_and_rejects_invalid_values() {
        let mut edits = SceneEdits::new("assets".into(), "initial/Data/Levels/Test".into());
        let mut node = PropNode::new(PropKind::Asset, [0.0; 3]);
        node.asset_key = Some("initial/Mesh.mesh".into());
        node.material_override = Some(MaterialOverride { roughness: Some(0.2), emissive: Some([0.1, 0.4, 0.8]), emissive_strength: 2.0 });
        let id = edits.add_node(node).unwrap();
        let restored: SceneEdits = serde_json::from_str(&serde_json::to_string(&edits).unwrap()).unwrap();
        assert_eq!(restored.nodes(), edits.nodes());
        assert_eq!(restored.nodes()[0].material_override.unwrap().smoothness(), Some(0.8));
        assert!(edits.mutate_node(id, |node| node.material_override.as_mut().unwrap().roughness = Some(f32::NAN)).is_none());
        assert!(edits.mutate_node(id, |node| node.material_override.as_mut().unwrap().emissive_strength = 101.0).is_none());
        assert_eq!(edits, restored);
        let copy = edits.nodes()[0].clone();
        let copied_id = edits.add_node(copy).unwrap();
        assert_eq!(edits.nodes().iter().find(|node| node.id == copied_id).unwrap().material_override, restored.nodes()[0].material_override);
        let old: PropNode = serde_json::from_str(r#"{"id":1,"kind":"asset","position":[0,0,0],"asset_key":"mesh"}"#).unwrap();
        assert_eq!(old.material_override, None);
    }
}

#[cfg(test)]
mod wall_light_tests {
    use super::*;
    #[test]
    fn light_and_wall_roundtrip_and_atomic_validation() {
        let mut scene = SceneEdits::new("lib".into(), "level".into());
        let wall = scene.add_node(PropNode::new(PropKind::Barrier, [0.0;3])).unwrap();
        let light = scene.add_node(PropNode::new(PropKind::Light, [1.0,2.0,3.0])).unwrap();
        assert_eq!(scene.version,V9);
        let encoded = serde_json::to_string(&scene).unwrap();
        assert_eq!(serde_json::from_str::<SceneEdits>(&encoded).unwrap(),scene);
        let old = scene.clone();
        assert!(scene.mutate_node(light, |n| n.light.as_mut().unwrap().radius = f32::NAN).is_none());
        assert!(scene.mutate_node(wall, |n| n.light = Some(PointLight::default())).is_none());
        assert_eq!(old,scene);
        let mut json=serde_json::to_value(&scene).unwrap(); json["version"]=8.into();
        assert!(serde_json::from_value::<SceneEdits>(json).is_err());
        for _ in 1..MAX_POINT_LIGHTS { scene.add_node(PropNode::new(PropKind::Light,[0.;3])).unwrap(); }
        let old=scene.clone();
        assert!(scene.add_node(PropNode::new(PropKind::Light,[0.;3])).is_none());
        assert_eq!(old,scene);
    }
}
