//! Main thread ⇄ worker messages, encoded with postcard and sent as
//! transferable `Uint8Array`s. The directory source (a JS object) travels
//! alongside in the same `postMessage` envelope.

use serde::{Deserialize, Serialize};
use sky_assets::{AssetIndex, LevelEntry};
use sky_core::Error;
use sky_render::payload::{LevelPayload, MeshData};
use sky_render::texture::TextureData;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u32,
    pub body: RequestBody,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum RequestBody {
    /// Attach the directory source sent in the envelope. Replies `Ready`.
    SetSource,
    /// Walk the source, detect the assets root and build the index.
    BuildIndex,
    ScanEditMaterials(Box<AssetIndex>),
    LoadLevel(LevelEntry),
    LoadMesh { key: String, path: String },
    LoadEditMesh { key: String, path: String, binding: Option<crate::edit_material::MaterialBinding> },
    LoadTexture { name: String, path: String },
    /// Assemble a Sky Kid: `data_dir` is the bundle's `…/Data/` path; `items` OutfitDefs names (empty = defaults).
    LoadAvatar { data_dir: String, items: Vec<String>, transform: [f32; 16] },
    /// Decode one action pack (`…/Meshes/Bin/<name>.animpack`).
    LoadAnimPack { path: String },
    /// Stances + emotes with icons (JSON), from UIPackedAtlas.lua + AnimationList.dat.
    LoadActionBar { data_dir: String },
    /// Translate an official shader program (`<name>-<variant>.win.{vs,fs}.spv` + `.ref`).
    TranslateProgram { name: String, vs: String, fs: String, reflection: Option<String> },
    /// Build the engine's `CloudNoise3D` (u_cloudNoise3D) from `CloudFluffy.vol`.
    BuildCloudNoise { path: String },
    /// Expand a level's baked cloud grid (`BstBaked.meshes` → LOD0).
    BuildClouds { path: String },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u32,
    pub body: ResponseBody,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum ResponseBody {
    Ready,
    /// Intermediate progress for a request; the request stays open.
    Progress { stage: Stage, done: u32, total: u32 },
    /// `titles`: lowercase level name → localized (zh-Hans) title, when the
    /// game's string table is reachable.
    Index {
        index: Box<AssetIndex>, root: String, titles: Vec<(String, String)>,
        placeables: Vec<(String, crate::edit_material::MaterialBinding)>,
    },
    EditMaterials(Vec<(String, crate::edit_material::MaterialBinding)>),
    Level(Box<LevelPayload>),
    Mesh(Box<MeshData>),
    EditMesh(Box<crate::edit_material::EditMesh>),
    Texture(Box<TextureData>),
    Avatar(Box<sky_render::payload::AvatarData>),
    AnimPack(Box<sky_formats::animpack::AnimPack>),
    Json(String),
    Program { name: String, program: Box<sky_spirv::Program> },
    Volume { size: u32, voxels: Vec<u8> },
    /// `None` when the level has no cloud grid.
    Clouds(Option<Box<sky_formats::clouds::CloudTextures>>),
    Failed(Error),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Stage {
    Listing,
    Indexing,
    Parsing,
}

impl ResponseBody {
    pub fn is_final(&self) -> bool {
        !matches!(self, ResponseBody::Progress { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit_material::MaterialBinding;

    #[test]
    fn region_shapes_round_trip_with_worker_postcard_codec() {
        use sky_render::payload::{RegionData, RegionShape};
        let regions: Vec<_> = [RegionShape::Point { position: [1.0, 2.0, 3.0] },
            RegionShape::Box { transform: glam::Mat4::IDENTITY.to_cols_array() },
            RegionShape::MeshBounds { object: 57 }].into_iter().enumerate().map(|(index, shape)| RegionData {
                object: index as u32, geometry_object: 57, category: "trigger".into(),
                ty: "OnRegion".into(), name: "region".into(), target: "map".into(),
                enabled: None, shape, note: "bounds only".into(),
            }).collect();
        let bytes = postcard::to_allocvec(&regions).unwrap();
        let decoded: Vec<RegionData> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), serde_json::to_value(regions).unwrap());
    }

    #[test]
    fn edit_mesh_request_preserves_texture_slots() {
        let binding = MaterialBinding {
            tint: None,
            textures: [None, Some("Textures/leaves.ktx".into())],
            scale: 1.0,
            offset: [0.0; 2],
            cutout: 0.5,
            foliage: true,
        };
        let req = Request {
            id: 1,
            body: RequestBody::LoadEditMesh {
                key: "meshes/tree.mesh".into(),
                path: "Meshes/Tree.mesh".into(),
                binding: Some(binding.clone()),
            },
        };
        let bytes = postcard::to_allocvec(&req).unwrap();
        let decoded: Request = postcard::from_bytes(&bytes).unwrap();
        let RequestBody::LoadEditMesh { binding: actual, .. } = decoded.body else {
            panic!("expected edit mesh request");
        };
        assert_eq!(actual, Some(binding));
    }
}
