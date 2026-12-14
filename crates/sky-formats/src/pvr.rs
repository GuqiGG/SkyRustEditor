//! PVR v3 textures from legacy mobile packages. Decode to RGBA8 for the
//! existing texture uploader, which does not require PVRTC support on the GPU.

use sky_core::{Error, Reader, Result};
use texture2ddecoder::{decode_etc2_rgba8, decode_pvrtc};

pub const IDENT: [u8; 4] = *b"PVR\x03";

pub struct Pvr {
    pub width: u32,
    pub height: u32,
    pub srgb: bool,
    pub levels: Vec<PvrLevel>,
}

pub struct PvrLevel {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pvr {
    pub fn decode(data: &[u8]) -> Result<Self> {
        if !data.starts_with(&IDENT) {
            return Err(Error::bad_magic("PVR v3 identifier", "something else"));
        }
        let mut reader = Reader::at(data, IDENT.len());
        let flags = reader.u32()?;
        let format = reader.u64()?;
        let color_space = reader.u32()?;
        let channel_type = reader.u32()?;
        let height = reader.u32()?;
        let width = reader.u32()?;
        let depth = reader.u32()?;
        let surfaces = reader.u32()?;
        let faces = reader.u32()?;
        let mip_count = reader.u32()?;
        let metadata_len = reader.u32()?;
        if flags != 0 || color_space > 1 || channel_type != 0 || (depth, surfaces, faces) != (1, 1, 1) {
            return Err(Error::unsupported("PVR layout (expected straight-alpha 2D UNORM texture)"));
        }
        if !matches!(format, 1 | 3 | 23) {
            return Err(Error::unsupported(format!("PVR pixel format {format}")));
        }
        // Bound decoded memory in the worker and avoid invalid mip shifts.
        if !(1..=4096).contains(&width) || !(1..=4096).contains(&height)
            || !(1..=width.max(height).ilog2() + 1).contains(&mip_count)
        {
            return Err(Error::invalid("PVR dimensions or mip count"));
        }
        if format != 23 && (!width.is_power_of_two() || !height.is_power_of_two()) {
            return Err(Error::unsupported("non-power-of-two PVRTC1 texture"));
        }
        // The supplied packages store pixels in the default PVR orientation.
        reader.skip(metadata_len as usize)?;
        let mut levels = Vec::with_capacity(mip_count as usize);
        for mip in 0..mip_count {
            let w = (width >> mip).max(1) as usize;
            let h = (height >> mip).max(1) as usize;
            let rgba = decode_level(&mut reader, format, w, h)?;
            levels.push(PvrLevel { width: w as u32, height: h as u32, rgba });
        }
        if reader.remaining() != 0 {
            return Err(Error::invalid("unexpected bytes after PVR mip chain"));
        }
        Ok(Self { width, height, srgb: color_space == 1, levels })
    }
}

fn decode_level(reader: &mut Reader<'_>, format: u64, w: usize, h: usize) -> Result<Vec<u8>> {
    let (decode_w, decode_h, len) = if format == 23 {
        (w, h, w.div_ceil(4) * h.div_ceil(4) * 16)
    } else {
        // PVRTC1 stores at least a 2x2 block image even for a 1x1 mip.
        let block_w = if format == 1 { 8 } else { 4 };
        let dw = w.max(block_w * 2);
        let dh = h.max(8);
        (dw, dh, (dw / block_w) * (dh / 4) * 8)
    };
    let bytes = reader.bytes(len)?;
    let mut pixels = vec![0; decode_w * decode_h];
    let decoded = if format == 23 {
        decode_etc2_rgba8(bytes, decode_w, decode_h, &mut pixels)
    } else {
        decode_pvrtc(bytes, decode_w, decode_h, &mut pixels, format == 1)
    };
    decoded.map_err(Error::invalid)?;

    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in pixels.chunks_exact(decode_w).take(h) {
        for pixel in &row[..w] {
            let [b, g, r, a] = pixel.to_le_bytes();
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(format: u32, size: u32, mips: u32) -> Vec<u8> {
        let mut bytes = IDENT.to_vec();
        for word in [0, format, 0, 0, 0, size, size, 1, 1, 1, mips, 15] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&IDENT);
        bytes.extend_from_slice(&[3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    #[test]
    fn etc2_mips_keep_red_and_alpha_in_rgba_order() {
        let mut bytes = header(23, 2, 2);
        let block = [128, 0, 0, 0, 0, 0, 0, 0, 0xff, 0, 0, 0, 0, 0, 0, 0];
        bytes.extend_from_slice(&block.repeat(2));
        let tex = Pvr::decode(&bytes).unwrap();
        assert_eq!((tex.width, tex.height, tex.levels.len()), (2, 2, 2));
        assert_eq!(tex.levels[0].rgba, [255, 2, 2, 128].repeat(4));
        assert_eq!(tex.levels[1].rgba, [255, 2, 2, 128]);
        bytes.pop();
        assert!(Pvr::decode(&bytes).is_err());
    }

    #[test]
    fn pvrtc_crops_padded_mips_to_authored_dimensions() {
        for format in [1, 3] {
            let mut bytes = header(format, 1, 1);
            let red_block = [0, 0, 0, 0, 0, 0xfc, 0, 0xfc];
            bytes.extend_from_slice(&red_block.repeat(4));
            let tex = Pvr::decode(&bytes).unwrap();
            assert_eq!((tex.levels[0].width, tex.levels[0].height), (1, 1));
            assert_eq!(tex.levels[0].rgba, [255, 0, 0, 255]);
        }
    }
}
