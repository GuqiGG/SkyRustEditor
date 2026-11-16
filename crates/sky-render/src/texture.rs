//! KTX → WebGL texture upload. Compressed formats go straight to the GPU when
//! the matching extension exists; otherwise the texture is reported as
//! unsupported so the worker can CPU-decode it (see `TextureData::rgba`).

use serde::{Deserialize, Serialize};
use web_sys::{WebGl2RenderingContext as GL, WebGlTexture};

use crate::gl::*;

/// Texture payload as it crosses from worker to main thread.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextureData {
    pub name: String,
    pub internal_format: u32,
    pub compressed: bool,
    pub cube: bool,
    pub width: u32,
    pub height: u32,
    /// (level, face, w, h, bytes)
    pub levels: Vec<(u32, u32, u32, u32, Vec<u8>)>,
}

pub fn supported(caps: &Caps, internal_format: u32) -> bool {
    match internal_format {
        COMPRESSED_RGBA_BPTC_UNORM | COMPRESSED_SRGB_ALPHA_BPTC_UNORM => caps.bptc,
        COMPRESSED_RED_RGTC1 | COMPRESSED_SIGNED_RED_RGTC1 | COMPRESSED_RG_RGTC2 => caps.rgtc,
        0x83F1 | 0x83F3 => caps.s3tc,
        GL::RGBA8 | GL::SRGB8_ALPHA8 => true,
        _ => false,
    }
}

pub fn upload(gl: &GL, caps: &Caps, t: &TextureData) -> Result<WebGlTexture, String> {
    if !supported(caps, t.internal_format) {
        return Err(format!("{}: GPU lacks format {:#x}", t.name, t.internal_format));
    }
    let tex = gl.create_texture().ok_or("create_texture failed")?;
    let target = if t.cube { GL::TEXTURE_CUBE_MAP } else { GL::TEXTURE_2D };
    gl.bind_texture(target, Some(&tex));
    gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
    let max_level = t.levels.iter().map(|l| l.0).max().unwrap_or(0);
    for (level, face, w, h, bytes) in &t.levels {
        let tgt = if t.cube { GL::TEXTURE_CUBE_MAP_POSITIVE_X + face } else { GL::TEXTURE_2D };
        if t.compressed {
            gl.compressed_tex_image_2d_with_u8_array(tgt, *level as i32, t.internal_format, *w as i32, *h as i32, 0, bytes);
        } else {
            let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
                tgt,
                *level as i32,
                t.internal_format as i32,
                *w as i32,
                *h as i32,
                0,
                GL::RGBA,
                GL::UNSIGNED_BYTE,
                Some(bytes),
            );
        }
    }
    gl.tex_parameteri(target, GL::TEXTURE_MAX_LEVEL, max_level as i32);
    gl.tex_parameteri(target, GL::TEXTURE_MIN_FILTER, if max_level > 0 { GL::LINEAR_MIPMAP_LINEAR } else { GL::LINEAR } as i32);
    gl.tex_parameteri(target, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
    let wrap = if t.cube { GL::CLAMP_TO_EDGE } else { GL::REPEAT };
    gl.tex_parameteri(target, GL::TEXTURE_WRAP_S, wrap as i32);
    gl.tex_parameteri(target, GL::TEXTURE_WRAP_T, wrap as i32);
    if let Some(a) = caps.anisotropy {
        gl.tex_parameterf(target, TEXTURE_MAX_ANISOTROPY, a.min(8.0));
    }
    Ok(tex)
}

/// 1×1 texture of a solid colour (fallback for missing / pending textures).
pub fn solid(gl: &GL, rgba: [u8; 4]) -> WebGlTexture {
    let tex = gl.create_texture().expect("create_texture");
    gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
    let _ = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
        GL::TEXTURE_2D,
        0,
        GL::RGBA8 as i32,
        1,
        1,
        0,
        GL::RGBA,
        GL::UNSIGNED_BYTE,
        Some(&rgba),
    );
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
    tex
}

/// Bytes a texture occupies on the GPU (for the memory budget display).
pub fn gpu_bytes(t: &TextureData) -> u64 {
    t.levels.iter().map(|l| l.4.len() as u64).sum()
}
