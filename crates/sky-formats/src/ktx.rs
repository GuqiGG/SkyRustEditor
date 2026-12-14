//! KTX 1.1 container (`*.ktx`). Only the header and mip level table are parsed
//! here; decoding of compressed blocks lives in `texdecode` so it can run in a
//! worker only when the GPU lacks the matching extension.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

pub const IDENT: [u8; 12] = [0xAB, b'K', b'T', b'X', b' ', b'1', b'1', 0xBB, b'\r', b'\n', 0x1A, b'\n'];

// GL internal formats seen in the game data.
pub const GL_RGBA8: u32 = 0x8058;

/// Encode one uncompressed 2D RGBA8 mip level in a KTX 1.1 container.
/// Pixel row order is preserved; the importer owns UV/image orientation.
pub fn write_rgba8(width: u32, height: u32, rgba: &[u8], srgb: bool) -> Result<Vec<u8>> {
    let size = width.checked_mul(height).and_then(|n| n.checked_mul(4))
        .filter(|_| width > 0 && height > 0)
        .ok_or_else(|| Error::invalid("invalid RGBA8 texture dimensions"))?;
    if rgba.len() != size as usize {
        return Err(Error::invalid("RGBA8 texture byte count does not match dimensions"));
    }
    // Shipped Steam and current Android RGBA8 KTX files retain these Kram hints. Keep the
    // standard GL_RGBA external format while declaring the exact Vk/Metal view.
    let mut metadata = Vec::new();
    for (key,value) in [
        ("KramVulkanFormat", if srgb { "43" } else { "37" }),
        ("KramMetalFormat", if srgb { "71" } else { "70" }),
        ("KramChannels", "Alb.r,Alb.g,Alb.b,Alb.a"),
        ("KramAddress", "Rep,Rep,X"),
        ("KramFilter", "Lin,Lin,X"),
    ] {
        let len = key.len() + value.len() + 2;
        metadata.extend_from_slice(&(len as u32).to_le_bytes());
        metadata.extend_from_slice(key.as_bytes()); metadata.push(0);
        metadata.extend_from_slice(value.as_bytes()); metadata.push(0);
        while metadata.len() % 4 != 0 { metadata.push(0); }
    }
    let mut bytes = Vec::with_capacity(68 + metadata.len() + rgba.len());
    bytes.extend_from_slice(&IDENT);
    for word in [0x04030201, 0x1401, 1, 0x1908,
        if srgb { GL_SRGB8_ALPHA8 } else { GL_RGBA8 }, 0x1908,
        width, height, 0, 0, 1, 1, metadata.len() as u32]
    {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(&metadata);
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(rgba);
    Ok(bytes)
}
pub const GL_SRGB8_ALPHA8: u32 = 0x8C43;
pub const GL_COMPRESSED_RGBA_BPTC_UNORM: u32 = 0x8E8C;
pub const GL_COMPRESSED_SRGB_ALPHA_BPTC_UNORM: u32 = 0x8E8D;
pub const GL_COMPRESSED_RED_RGTC1: u32 = 0x8DBB;
pub const GL_COMPRESSED_SIGNED_RED_RGTC1: u32 = 0x8DBC;
pub const GL_COMPRESSED_RG_RGTC2: u32 = 0x8DBD;
pub const GL_COMPRESSED_RGBA_S3TC_DXT1: u32 = 0x83F1;
pub const GL_COMPRESSED_RGBA_S3TC_DXT5: u32 = 0x83F3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KtxHeader {
    pub gl_type: u32,
    pub gl_type_size: u32,
    pub gl_format: u32,
    pub gl_internal_format: u32,
    pub gl_base_internal_format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub array_elements: u32,
    pub faces: u32,
    pub mip_levels: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KtxLevel {
    pub level: u32,
    pub face: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// Byte range into the source buffer.
    pub offset: usize,
    pub len: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ktx {
    pub header: KtxHeader,
    pub levels: Vec<KtxLevel>,
}

impl Ktx {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 64 || data[..12] != IDENT {
            return Err(Error::bad_magic("KTX 1.1 identifier", "something else"));
        }
        let mut r = Reader::at(data, 12);
        if r.u32()? != 0x04030201 {
            return Err(Error::unsupported("big-endian KTX"));
        }
        let header = KtxHeader {
            gl_type: r.u32()?,
            gl_type_size: r.u32()?,
            gl_format: r.u32()?,
            gl_internal_format: r.u32()?,
            gl_base_internal_format: r.u32()?,
            width: r.u32()?,
            height: r.u32()?.max(1),
            depth: r.u32()?.max(1),
            array_elements: r.u32()?,
            faces: r.u32()?.max(1),
            mip_levels: r.u32()?.max(1),
        };
        let kv = r.u32()? as usize;
        r.skip(kv)?;
        let mut levels = Vec::new();
        for level in 0..header.mip_levels {
            let image_size = r.u32()? as usize;
            let (w, h, d) = (
                (header.width >> level).max(1),
                (header.height >> level).max(1),
                (header.depth >> level).max(1),
            );
            // For non-array cubemaps imageSize is the size of one face.
            let cube_single = header.faces == 6 && header.array_elements == 0;
            let face_size = if cube_single { image_size } else { image_size / header.faces as usize };
            for face in 0..header.faces {
                let offset = r.pos();
                r.skip(face_size)?;
                levels.push(KtxLevel { level, face, width: w, height: h, depth: d, offset, len: face_size });
                if cube_single {
                    r.align(4)?;
                }
            }
            r.align(4)?;
        }
        Ok(Self { header, levels })
    }

    pub fn is_compressed(&self) -> bool {
        self.header.gl_type == 0
    }

    pub fn is_cube(&self) -> bool {
        self.header.faces == 6
    }

    pub fn is_srgb(&self) -> bool {
        matches!(self.header.gl_internal_format, GL_SRGB8_ALPHA8 | GL_COMPRESSED_SRGB_ALPHA_BPTC_UNORM)
    }

    pub fn format_name(&self) -> &'static str {
        match self.header.gl_internal_format {
            GL_RGBA8 => "RGBA8",
            GL_SRGB8_ALPHA8 => "SRGB8_A8",
            GL_COMPRESSED_RGBA_BPTC_UNORM => "BC7",
            GL_COMPRESSED_SRGB_ALPHA_BPTC_UNORM => "BC7 sRGB",
            GL_COMPRESSED_RED_RGTC1 => "BC4",
            GL_COMPRESSED_SIGNED_RED_RGTC1 => "BC4 signed",
            GL_COMPRESSED_RG_RGTC2 => "BC5",
            GL_COMPRESSED_RGBA_S3TC_DXT1 => "BC1",
            GL_COMPRESSED_RGBA_S3TC_DXT5 => "BC3",
            _ => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rgba8_writer_roundtrips_header_and_pixels() {
        for srgb in [false, true] {
            let pixels = [1,2,3,4, 5,6,7,8];
            let bytes = write_rgba8(2,1,&pixels,srgb).unwrap();
            let ktx = Ktx::parse(&bytes).unwrap();
            assert_eq!(ktx.header.width,2);
            assert_eq!(ktx.header.height,1);
            assert_eq!(ktx.header.gl_type,0x1401);
            assert_eq!(ktx.header.gl_format,0x1908);
            assert_eq!(ktx.header.gl_base_internal_format,0x1908);
            assert!(!ktx.is_compressed());
            assert_eq!(ktx.is_srgb(),srgb);
            assert_eq!(ktx.levels.len(),1);
            let level = &ktx.levels[0];
            assert_eq!(&bytes[level.offset..level.offset+level.len], &pixels);
            let metadata_len = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
            assert_eq!(metadata_len,148);
            assert_eq!(bytes.len(),76+metadata_len);
            assert!(bytes[64..64+metadata_len].windows(16).any(|w|w==b"KramVulkanFormat"));
        }
    }
    #[test]
    fn rgba8_writer_rejects_empty_overflow_and_wrong_size() {
        assert!(write_rgba8(0,1,&[],false).is_err());
        assert!(write_rgba8(u32::MAX,2,&[],false).is_err());
        assert!(write_rgba8(1,1,&[0;3],false).is_err());
    }
}
