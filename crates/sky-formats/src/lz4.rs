//! LZ4 block format decoder (no frame header), used by `.mesh` payloads.

use sky_core::{Error, Result};

pub fn decompress_block(src: &[u8], out_size: usize) -> Result<Vec<u8>> {
    let dst = decompress_block_max(src, out_size)?;
    if dst.len() != out_size {
        return Err(Error::invalid(format!("LZ4 produced {} bytes, expected {out_size}", dst.len())));
    }
    Ok(dst)
}

/// Decode a block whose decompressed size is only bounded (engine buffers).
pub fn decompress_block_max(src: &[u8], out_size: usize) -> Result<Vec<u8>> {
    let mut dst: Vec<u8> = Vec::with_capacity(out_size);
    let mut i = 0usize;
    let err = || Error::invalid("corrupt LZ4 block");
    while i < src.len() {
        let token = src[i];
        i += 1;
        let mut lit = (token >> 4) as usize;
        if lit == 15 {
            loop {
                let b = *src.get(i).ok_or_else(err)?;
                i += 1;
                lit += b as usize;
                if b != 255 {
                    break;
                }
            }
        }
        let lit_end = i.checked_add(lit).filter(|&e| e <= src.len()).ok_or_else(err)?;
        dst.extend_from_slice(&src[i..lit_end]);
        i = lit_end;
        if i >= src.len() {
            break;
        }
        if i + 2 > src.len() {
            return Err(err());
        }
        let offset = src[i] as usize | ((src[i + 1] as usize) << 8);
        i += 2;
        let mut mlen = (token & 15) as usize;
        if mlen == 15 {
            loop {
                let b = *src.get(i).ok_or_else(err)?;
                i += 1;
                mlen += b as usize;
                if b != 255 {
                    break;
                }
            }
        }
        mlen += 4;
        if offset == 0 || offset > dst.len() {
            return Err(err());
        }
        let start = dst.len() - offset;
        if offset >= mlen {
            dst.extend_from_within(start..start + mlen);
        } else {
            for k in 0..mlen {
                let b = dst[start + k];
                dst.push(b);
            }
        }
    }
    if dst.len() > out_size {
        return Err(Error::invalid(format!("LZ4 produced {} bytes, more than {out_size}", dst.len())));
    }
    Ok(dst)
}
