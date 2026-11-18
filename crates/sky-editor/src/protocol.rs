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
    LoadLevel(LevelEntry),
    LoadMesh { key: String, path: String },
    LoadTexture { name: String, path: String },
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
    Index { index: Box<AssetIndex>, root: String, titles: Vec<(String, String)> },
    Level(Box<LevelPayload>),
    Mesh(Box<MeshData>),
    Texture(Box<TextureData>),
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
