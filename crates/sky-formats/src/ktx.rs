//! KTX 1.1 container (`*.ktx`). Only the header and mip level table are parsed
//! here; decoding of compressed blocks lives in `texdecode` so it can run in a
//! worker only when the GPU lacks the matching extension.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

pub const IDENT: [u8; 12] = [0xAB, b'K', b'T', b'X', b' ', b'1', b'1', 0xBB, b'\r', b'\n', 0x1A, b'\n'];

// GL internal formats seen in the game data.
pub const GL_RGBA8: u32 = 0x8058;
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
