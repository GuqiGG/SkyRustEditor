//! meshoptimizer vertex buffer codec (format version 0, header byte `0xA0`),
//! used by `BstBaked.meshes` `GEO0`.

use sky_core::{Error, Result};

const BLOCK_MAX: usize = 256;

fn block_size(stride: usize) -> usize {
    ((8192 / stride) & !15).min(BLOCK_MAX)
}

fn decode_group(data: &[u8], mut p: usize, out: &mut [u8; 16], bits: u8) -> Result<usize> {
    let err = || Error::truncated("meshopt byte group");
    match bits {
        0 => {
            *out = [0; 16];
            Ok(p)
        }
        3 => {
            out.copy_from_slice(data.get(p..p + 16).ok_or_else(err)?);
            Ok(p + 16)
        }
        _ => {
            let nb = if bits == 1 { 2 } else { 4 };
            let nbytes = if bits == 1 { 4 } else { 8 };
            let sentinel = (1u8 << nb) - 1;
            let mut dv = p + nbytes;
            let mut o = 0;
            for k in 0..nbytes {
                let byte = *data.get(p + k).ok_or_else(err)?;
                for j in 0..(8 / nb) {
                    let enc = (byte >> (8 - nb * (j + 1))) & sentinel;
                    out[o] = if enc == sentinel {
                        let v = *data.get(dv).ok_or_else(err)?;
                        dv += 1;
                        v
                    } else {
                        enc
                    };
                    o += 1;
                }
            }
            p = dv;
            Ok(p)
        }
    }
}

/// Decode `count` vertices of `stride` bytes. Returns the decoded buffer and
/// the number of input bytes consumed (excluding the trailing base vertex).
pub fn decode_vertex_buffer(data: &[u8], count: usize, stride: usize) -> Result<(Vec<u8>, usize)> {
    if stride == 0 || stride > 256 || stride % 4 != 0 {
        return Err(Error::invalid(format!("bad meshopt stride {stride}")));
    }
    if data.len() < 1 + stride || data[0] & 0xf0 != 0xa0 {
        return Err(Error::bad_magic("meshopt vertex header 0xA?", format_args!("{:#04x}", data.first().copied().unwrap_or(0))));
    }
    if data[0] & 0x0f != 0 {
        return Err(Error::unsupported(format!("meshopt vertex codec version {}", data[0] & 0x0f)));
    }
    let tail = data.len() - stride;
    let mut last = data[tail..].to_vec();
    let mut dst = vec![0u8; count * stride];
    let bs = block_size(stride);
    let mut p = 1usize;
    let mut bytes = vec![0u8; BLOCK_MAX];
    let mut group = [0u8; 16];
    let mut vo = 0;
    while vo < count {
        let bc = bs.min(count - vo);
        let aligned = (bc + 15) & !15;
        for k in 0..stride {
            let header_size = (aligned / 16).div_ceil(4);
            let header = data.get(p..p + header_size).ok_or_else(|| Error::truncated("meshopt header"))?;
            let header: Vec<u8> = header.to_vec();
            p += header_size;
            for g in 0..aligned / 16 {
                let bits = (header[g / 4] >> ((g % 4) * 2)) & 3;
                p = decode_group(data, p, &mut group, bits)?;
                bytes[g * 16..g * 16 + 16].copy_from_slice(&group);
            }
            if p > tail {
                return Err(Error::invalid("meshopt stream overran its tail"));
            }
            let mut pv = last[k];
            for i in 0..bc {
                let x = bytes[i];
                let v = ((0u8.wrapping_sub(x & 1)) ^ (x >> 1)).wrapping_add(pv);
                dst[(vo + i) * stride + k] = v;
                pv = v;
            }
            last[k] = pv;
        }
        vo += bc;
    }
    Ok((dst, p))
}

/// Find the stride that makes the stream end exactly at its tail.
pub fn detect_stride(data: &[u8], count: usize, candidates: &[usize]) -> Option<usize> {
    candidates.iter().copied().find(|&s| matches!(decode_vertex_buffer(data, count, s), Ok((_, used)) if used == data.len() - s))
}
