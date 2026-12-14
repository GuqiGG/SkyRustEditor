//! Portable user geometry/materials, retained verbatim for native export.
//! Texture coordinates use glTF's top-left image convention; matrices are column-major.
use serde::{Deserialize, Serialize};

pub const MAX_IMPORTED_MODELS: usize = 128;
pub const MAX_IMPORTED_VERTICES: usize = 1_000_000;
pub const MAX_IMPORTED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedImage {
    pub name: String,
    pub mime_type: String,
    /// Original PNG/JPEG bytes. Exporters must not replace these with preview pixels.
    pub bytes: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Optional browser-decoded preview cache; not part of the content identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgba8: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedMaterial {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub base_color_texture: Option<u32>,
    pub metallic_roughness_texture: Option<u32>,
    pub emissive_texture: Option<u32>,
    pub alpha_mode: String,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedPrimitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub material: Option<u32>,
    /// Original node world matrix. Keep for export, including reflections and shear.
    pub transform: [f32; 16],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedModel {
    pub version: u32,
    /// model-<64 lowercase SHA-256 hex digits>, computed before optional RGBA decode.
    pub id: String,
    pub name: String,
    pub primitives: Vec<ImportedPrimitive>,
    pub materials: Vec<ImportedMaterial>,
    pub images: Vec<ImportedImage>,
}

fn name_valid(name: &str) -> bool {
    name.len() <= 2048 && !name.chars().any(char::is_control)
}
fn unit(v: f32) -> bool { v.is_finite() && (0.0..=1.0).contains(&v) }
fn nonsingular(m: &[f32; 16]) -> bool {
    let m = m.map(f64::from);
    let det = m[0]*(m[5]*m[10]-m[9]*m[6])-m[4]*(m[1]*m[10]-m[9]*m[2])+m[8]*(m[1]*m[6]-m[5]*m[2]);
    det.is_finite() && det.abs() > 1e-12
}

impl ImportedModel {
    pub fn asset_key(&self) -> String { format!("imported/{}", self.id) }

    /// Validate the untrusted project/JS bridge boundary without approximating material semantics.
    pub fn is_valid(&self) -> bool {
        self.version == 1 && self.id.len() == 70 && self.id.starts_with("model-")
            && self.id[6..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && name_valid(&self.name) && !self.name.is_empty()
            && !self.primitives.is_empty() && self.primitives.len() <= 4096
            && self.materials.len() <= 4096 && self.images.len() <= 1024
            && self.images.iter().map(|image| image.bytes.len()).sum::<usize>() <= MAX_IMPORTED_BYTES
            && self.images.iter().filter_map(|image| image.rgba8.as_ref()).map(Vec::len).sum::<usize>() <= MAX_IMPORTED_BYTES
            && self.images.iter().all(|image| {
                let magic = if image.mime_type == "image/png" { image.bytes.starts_with(b"\x89PNG\r\n\x1a\n") }
                    else if image.mime_type == "image/jpeg" { image.bytes.starts_with(&[0xff, 0xd8, 0xff]) }
                    else { false };
                magic && name_valid(&image.name) && match (&image.width, &image.height, &image.rgba8) {
                    (None, None, None) => true,
                    (Some(w), Some(h), Some(rgba)) => *w > 0 && *h > 0 && *w <= 8192 && *h <= 8192
                        && (*w as usize).checked_mul(*h as usize).and_then(|n| n.checked_mul(4)) == Some(rgba.len())
                        && rgba.len() <= MAX_IMPORTED_BYTES,
                    _ => false,
                }
            })
            && self.materials.iter().all(|m| name_valid(&m.name)
                && m.base_color.into_iter().all(unit) && unit(m.metallic) && unit(m.roughness)
                && m.emissive.into_iter().all(unit) && m.alpha_mode == "OPAQUE" && unit(m.alpha_cutoff)
                && [m.base_color_texture, m.metallic_roughness_texture, m.emissive_texture].into_iter()
                    .all(|image| image.is_none_or(|i| (i as usize) < self.images.len())))
            && self.primitives.iter().map(|p| p.positions.len()).sum::<usize>() <= MAX_IMPORTED_VERTICES
            && self.primitives.iter().all(|p| !p.positions.is_empty()
                && p.positions.len() == p.normals.len() && p.positions.len() == p.uvs.len()
                && !p.indices.is_empty() && p.indices.len() % 3 == 0 && p.indices.len() <= MAX_IMPORTED_VERTICES * 3
                && p.indices.iter().all(|i| (*i as usize) < p.positions.len())
                && p.positions.iter().flatten().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
                && p.normals.iter().all(|n| n.iter().all(|v| v.is_finite())
                    && n.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() > 1e-16)
                && p.uvs.iter().flatten().all(|v| v.is_finite())
                && p.transform.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
                && p.transform[3] == 0.0 && p.transform[7] == 0.0 && p.transform[11] == 0.0 && p.transform[15] == 1.0
                && nonsingular(&p.transform)
                && p.material.is_none_or(|i| (i as usize) < self.materials.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn triangle() -> ImportedModel {
        ImportedModel { version: 1, id: format!("model-{}", "a".repeat(64)), name: "triangle.obj".into(),
            primitives: vec![ImportedPrimitive { positions: vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]], normals: vec![[0.,0.,1.];3],
                uvs: vec![[0.,0.];3], indices: vec![0,1,2], material: None,
                transform: [1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.] }], materials: vec![], images: vec![] }
    }
    #[test]
    fn validates_geometry_and_material_references_without_dropping_data() {
        let mut model=triangle(); assert!(model.is_valid());
        model.primitives[0].indices[2]=3; assert!(!model.is_valid());
        model.primitives[0].indices[2]=2; model.primitives[0].material=Some(0); assert!(!model.is_valid());
        model.primitives[0].material=None; model.primitives[0].positions[0][0]=f32::NAN; assert!(!model.is_valid());
        let mut model=triangle(); model.primitives[0].normals[0]=[0.;3]; assert!(!model.is_valid());
        let mut model=triangle(); model.primitives[0].transform[0]=0.; assert!(!model.is_valid());
    }
    #[test]
    fn decoded_pixels_must_match_dimensions_and_encoded_format() {
        let mut model=triangle(); model.images.push(ImportedImage { name: "image.png".into(),mime_type:"image/png".into(),
            bytes:b"\x89PNG\r\n\x1a\n".to_vec(),width:Some(1),height:Some(1),rgba8:Some(vec![255;4]) });
        assert!(model.is_valid()); model.images[0].rgba8=Some(vec![0;3]); assert!(!model.is_valid());
    }
}
