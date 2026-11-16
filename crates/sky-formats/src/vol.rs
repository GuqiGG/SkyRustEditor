//! `initial/Data/Tex3D/*.vol` — 3D noise volumes.
//!
//! ```text
//! 0x000 "VOLU"  u32 version (4)  char source_name[...]
//! 0x10C u32 size N (cube)        0x110 u32 1   0x114 u32 1
//! 0x1000 N³ × u8 voxels
//! ```
//! The engine's volume loader (Sky.exe sub_140E5F530) reads N from 0x10C and
//! voxels from 0x1000, converting each byte to `f = b / 255 · 2 − 1`.

use sky_core::{Error, Reader, Result};

#[derive(Debug, Clone)]
pub struct Volume {
    pub size: u32,
    pub voxels: Vec<u8>,
}

impl Volume {
    pub fn parse(data: &[u8]) -> Result<Volume> {
        if data.len() < 0x1000 || &data[..4] != b"VOLU" {
            return Err(Error::bad_magic("VOLU", String::from_utf8_lossy(&data[..data.len().min(4)])));
        }
        let mut r = Reader::at(data, 0x10C);
        let size = r.u32()?;
        if size == 0 || size > 512 {
            return Err(Error::invalid(format!("implausible volume size {size}")));
        }
        let n = (size as usize).pow(3);
        let voxels = data.get(0x1000..0x1000 + n).ok_or_else(|| Error::truncated("volume voxels"))?.to_vec();
        Ok(Volume { size, voxels })
    }
}

/// The engine's `CloudNoise3D` texture (bound as `u_cloudNoise3D`), built at
/// runtime by the CloudBarn system (Sky.exe sub_141492020) from
/// `CloudFluffy.vol` (volume slot 17):
///
/// - loader: `f = b/255·2 − 1` (f32 via f64 FMA)
/// - CloudBarn: `g = f·0.5 + 0.5`, track min/max over the volume
/// - if `max − min ≤ 1e-5` every voxel is 255
/// - else `byte = trunc(clamp((g − min)/(max − min), 0, 1) · 255.99)`
/// - written transposed: texel (x, y, z) of the 64³ texture = source voxel
///   at slice x, row y, column z.
pub fn cloud_noise_3d(v: &Volume) -> Vec<u8> {
    let n = v.size as usize;
    let to_f = |b: u8| -> f32 { ((b as f32 / 255.0) as f64 * 2.0 + -1.0) as f32 };
    let remap = |f: f32| -> f32 { (f as f64 * 0.5 + 0.5) as f32 };
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &b in &v.voxels {
        let g = remap(to_f(b));
        lo = lo.min(g);
        hi = hi.max(g);
    }
    let range = hi - lo;
    let mut out = vec![255u8; n * n * n];
    if range.abs() <= 1e-5 {
        return out;
    }
    for slice in 0..n {
        for row in 0..n {
            for col in 0..n {
                let g = remap(to_f(v.voxels[slice * n * n + row * n + col]));
                let t = ((g - lo) / range).clamp(0.0, 1.0);
                out[col * n * n + row * n + slice] = (t * 255.99) as u8;
            }
        }
    }
    out
}
