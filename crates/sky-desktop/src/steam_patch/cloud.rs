use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use glam::{EulerRot, IVec3, Mat4, Quat, Vec3};
use sky_core::{scene_edits::{PropKind, SceneEdits}, Reader};
use sky_formats::{clouds::{CloudGrid, BIN_SIZE}, lz4};
use sky_render::clouds::NativeCloudBrush;

const LOD0_MAX: usize = 12 << 20;
const MAX_BINS: usize = 1 << 20;
const MAX_VOXELS: usize = 16 << 20;

fn chunk_boundaries(bytes: &[u8]) -> Result<(usize, usize)> {
    let mut r = Reader::new(bytes);
    // shortcut: require the contiguous Steam v61 layout until other chunk tables are verified.
    ensure!(r.bytes(4)? == b"LVL0" && r.u32()? == 61 && r.u32()? == 3, "unsupported cloud LVL0 header");
    ensure!(r.bytes(4)? == b"GEO0" && r.u32()? == 136, "unexpected cloud GEO0 header");
    let geo_size = r.u32()? as usize;
    ensure!(r.bytes(4)? == b"LOD0", "missing LOD0");
    let lod = r.u32()? as usize;
    let lod_size = r.u32()? as usize;
    ensure!(r.bytes(4)? == b"METR", "missing METR");
    let metr = r.u32()? as usize;
    let metr_size = r.u32()? as usize;
    ensure!(lod == 136 + geo_size && metr == lod + lod_size && metr + metr_size == bytes.len(),
        "invalid cloud LVL0 chunk boundaries");
    Ok((lod, metr))
}

fn cloud_offset(raw: &[u8]) -> Result<usize> {
    let mut r = Reader::new(raw);
    for _ in 0..r.u32()? {
        let name_len = r.u32()? as usize;
        r.skip(name_len + 4)?;
        let parts = r.u32()?;
        let shared = r.u8()? != 0;
        for _ in 0..parts {
            let vertices = r.u32()? as usize;
            let faces = r.u32()? as usize;
            r.skip(if shared { 12 } else { 12 * vertices })?;
            r.skip(faces)?;
        }
    }
    Ok(r.pos())
}

fn cell([x, y, z]: [i32; 3], [w, h, _]: [i32; 3]) -> usize {
    (x + w * (y + h * z)) as usize
}

fn dimensions(lo: IVec3, hi: IVec3) -> Result<([i32; 3], usize)> {
    let dims = (hi - lo + IVec3::ONE).to_array();
    ensure!(dims.iter().all(|&d| (1..=4096).contains(&d)), "cloud grid exceeds native dimensions");
    let cells = dims.iter().map(|&d| d as usize).product();
    ensure!(cells <= MAX_BINS, "cloud grid exceeds export cell budget");
    Ok((dims, cells))
}

// LZ4 permits a single final literal sequence. The export ZIP compresses these bytes again.
fn literal_block(raw: &[u8]) -> Vec<u8> {
    let n = raw.len();
    let mut out = Vec::with_capacity(n + n / 255 + 2);
    out.push((n.min(15) as u8) << 4);
    if n >= 15 {
        let extra = n - 15;
        out.resize(out.len() + extra / 255, 255);
        out.push((extra % 255) as u8);
    }
    out.extend_from_slice(raw);
    out
}

fn put_words<const N: usize>(out: &mut Vec<u8>, words: [i32; N]) {
    for word in words { out.extend(word.to_le_bytes()); }
}

fn voxel_position(bin: IVec3, res: usize, index: usize) -> Vec3 {
    let local = Vec3::new((index % res) as f32, (index / res % res) as f32, (index / res / res) as f32);
    bin.as_vec3() * BIN_SIZE + (local + Vec3::splat(0.5)) * (BIN_SIZE / res as f32)
}

pub(super) fn bake(original: &[u8], edits: &SceneEdits) -> Result<Vec<u8>> {
    let transforms: Vec<_> = edits.nodes().iter().filter(|node| node.kind == PropKind::Cloud).map(|node| {
        let [x, y, z] = node.rotation;
        Mat4::from_scale_rotation_translation(node.scale.into(), Quat::from_euler(EulerRot::XYZ, x, y, z), node.position.into())
    }).collect();
    if transforms.is_empty() { return Ok(original.to_vec()); }

    let (lod, metr) = chunk_boundaries(original)?;
    let raw = lz4::decompress_block_max(&original[lod..metr], LOD0_MAX)?;
    let start = cloud_offset(&raw)?;
    let mut r = Reader::at(&raw, start);
    // shortcut: levels without a usable stock grid need a verified lighting source and native loader path.
    ensure!(r.u32()? == 1, "this level has no native volumetric cloud grid");
    let stock_min = IVec3::new(r.i32()?, r.i32()?, r.i32()?);
    ensure!(stock_min.to_array().iter().all(|v| (-1_000_000..=1_000_000).contains(v)), "invalid stock cloud origin");
    let stock_dims = [r.i32()?, r.i32()?, r.i32()?];
    ensure!(stock_dims.iter().all(|&d| (1..=4096).contains(&d)), "invalid stock cloud dimensions");
    let stock_max = stock_min + IVec3::from_array(stock_dims) - IVec3::ONE;
    let (_, stock_cells) = dimensions(stock_min, stock_max)?;
    let stock_count = r.u32()? as usize;
    ensure!((1..=65535).contains(&stock_count) && stock_count <= stock_cells, "invalid stock cloud bin count");
    let mut coords = Vec::with_capacity(stock_count);
    let mut stock_index = BTreeMap::new();
    for i in 0..stock_count {
        let rel = IVec3::new(r.i16()?.into(), r.i16()?.into(), r.i16()?.into());
        ensure!(rel.cmpge(IVec3::ZERO).all() && rel.cmplt(IVec3::from_array(stock_dims)).all(), "stock cloud coordinate outside grid");
        let world = (stock_min + rel).to_array();
        ensure!(stock_index.insert(world, i).is_none(), "duplicate stock cloud coordinate");
        coords.push(world);
    }
    let sizes = [r.u32()?, r.u32()?, r.u32()?, r.u32()?].map(|n| n as usize);
    let blobs = [r.bytes(sizes[0])?, r.bytes(sizes[1])?, r.bytes(sizes[2])?, r.bytes(sizes[3])?];
    let params = r.bytes(12)?;
    let mut p = Reader::new(params);
    let density = p.f32()?;
    let res = p.u32()? as usize;
    let ambient = p.u32()? as usize;
    ensure!(density.is_finite() && density > 0.0 && (2..=16).contains(&res) && (1..=8).contains(&ambient), "unsupported cloud density or resolution");
    ensure!(stock_count * (res + 1).pow(3) <= MAX_VOXELS && stock_count * (ambient + 1).pow(3) <= MAX_VOXELS / 4, "stock cloud atlas exceeds export budget");
    let mut dist = lz4::decompress_block(blobs[0], stock_count * res.pow(3))?;
    let mut amb01 = lz4::decompress_block(blobs[1], stock_count * ambient.pow(3) * 8)?;
    let mut amb2 = lz4::decompress_block(blobs[2], stock_count * ambient.pow(3))?;
    let stock_sparse = lz4::decompress_block(blobs[3], stock_cells * 2)?;
    let stock = CloudGrid::from_baked(original)?.context("stock cloud grid missing")?.build()?;
    let brush = NativeCloudBrush::new(&stock, &transforms).context("no usable stock cloud brush or invalid cloud transform")?;
    let mut candidates: BTreeMap<[i32; 3], Vec<usize>> = BTreeMap::new();
    let mut candidate_count = 0;
    for (i, (lo, hi)) in brush.bounds().enumerate() {
        let lo = (lo / BIN_SIZE).floor().as_ivec3();
        let hi = (hi / BIN_SIZE).floor().as_ivec3();
        candidate_count += dimensions(lo, hi)?.1;
        ensure!(candidate_count <= MAX_BINS && candidate_count * res.pow(3) <= 8 * MAX_VOXELS, "authored clouds exceed export sample budget");
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x { candidates.entry([x, y, z]).or_default().push(i); }
            }
        }
    }

    let samples = res.pow(3);
    let ambient_samples = ambient.pow(3);
    let light = brush.light();
    let mut edited = Vec::new();
    let mut min = stock_min;
    let mut max = stock_max;
    for (bin, ids) in candidates {
        let world = IVec3::from_array(bin);
        let values: Vec<_> = (0..samples).map(|i| brush.sample(voxel_position(world, res, i), &ids)).collect();
        // Include the near field so the atlas reconstructs the surface at bin boundaries.
        if values.iter().all(|&v| v >= 63) { continue; }
        if let Some(&tile) = stock_index.get(&bin) {
            let out = &mut dist[tile * samples..(tile + 1) * samples];
            if !out.iter().zip(&values).any(|(&a, &b)| b < a as i8) { continue; }
            for (a, b) in out.iter_mut().zip(values) { *a = (*a as i8).min(b) as u8; }
        } else {
            ensure!(coords.len() < 65535 && (coords.len() + 1) * (res + 1).pow(3) <= MAX_VOXELS
                && (coords.len() + 1) * (ambient + 1).pow(3) <= MAX_VOXELS / 4, "authored clouds exceed native atlas budget");
            let side = ((coords.len() + 2) as f32).sqrt().ceil() as usize;
            ensure!(side * (res.max(ambient) + 1) <= 2048, "authored clouds exceed Steam atlas edge limit");
            coords.push(bin);
            dist.extend(values.iter().map(|&v| v as u8));
            for _ in 0..ambient_samples { amb01.extend_from_slice(&light[..8]); }
            amb2.resize(amb2.len() + ambient_samples, light[8]);
            min = min.min(world);
            max = max.max(world);
        }
        edited.push(bin);
    }
    ensure!(!edited.is_empty(), "cloud dabs are smaller than the native grid or fully inside stock clouds");
    let (dims, cells) = dimensions(min, max)?;

    let mut sparse = vec![0x7c00; cells];
    for z in 0..stock_dims[2] {
        for y in 0..stock_dims[1] {
            for x in 0..stock_dims[0] {
                let rel = [x, y, z];
                let i = cell(rel, stock_dims) * 2;
                let bits = u16::from_le_bytes(stock_sparse[i..i + 2].try_into().unwrap());
                let j = cell((stock_min - min + IVec3::from_array(rel)).to_array(), dims);
                sparse[j] = bits;
            }
        }
    }
    // Lower only the skip distances affected by authored bins. The distance to
    // their box is conservative under trilinear interpolation of bin centers.
    ensure!(cells * edited.len() <= 32 * MAX_BINS, "authored clouds exceed skip distance budget");
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let rel = IVec3::new(x, y, z);
                let i = cell(rel.to_array(), dims);
                let original_distance = half_to_float(sparse[i]);
                if original_distance <= 2.0 { continue; }
                let mut best = original_distance;
                let world = min + rel;
                for &bin in &edited {
                    let delta = (world - IVec3::from_array(bin)).as_vec3().abs() * BIN_SIZE;
                    let distance = ((delta - Vec3::splat(BIN_SIZE * 0.5)).max(Vec3::ZERO).length() - BIN_SIZE).max(2.0);
                    best = best.min(distance);
                }
                if best < original_distance { sparse[i] = positive_half_floor(best); }
            }
        }
    }
    let sparse: Vec<u8> = sparse.into_iter().flat_map(u16::to_le_bytes).collect();
    let blobs = [dist, amb01, amb2, sparse].map(|blob| literal_block(&blob));
    let mut out = raw[..start].to_vec();
    put_words(&mut out, [1]);
    put_words(&mut out, min.to_array());
    put_words(&mut out, dims);
    put_words(&mut out, [coords.len() as i32]);
    for coord in &coords {
        for axis in (IVec3::from_array(*coord) - min).to_array() { out.extend((axis as i16).to_le_bytes()); }
    }
    put_words(&mut out, blobs.each_ref().map(|blob| blob.len() as i32));
    for blob in &blobs { out.extend_from_slice(blob); }
    out.extend_from_slice(params);
    out.extend_from_slice(&raw[r.pos()..]);
    // Preserve the original LOD0 block's size modulo eight. Any padding goes
    // in the final LZ4 literal so it remains part of the valid block.
    let compressed = loop {
        ensure!(out.len() <= LOD0_MAX, "cloud LOD0 exceeds the game's 12 MiB buffer");
        let n = out.len();
        if (n + (n - 15) / 255 + 2) % 8 == (metr - lod) % 8 { break literal_block(&out); }
        out.push(0);
    };
    let mut patched = original[..lod].to_vec();
    patched[32..36].copy_from_slice(&u32::try_from(compressed.len())?.to_le_bytes());
    patched[40..44].copy_from_slice(&u32::try_from(lod + compressed.len())?.to_le_bytes());
    patched.extend_from_slice(&compressed);
    patched.extend_from_slice(&original[metr..]);
    let grid = CloudGrid::from_baked(&patched)?.context("cloud grid missing on native decoder readback")?;
    ensure!(grid.min_bin == min.to_array() && grid.dims == dims.map(|v| v as u32) && grid.coords.len() == coords.len(), "cloud grid readback mismatch");
    Ok(patched)
}

fn half_to_float(bits: u16) -> f32 {
    let e = i32::from((bits >> 10) & 31);
    let m = f32::from(bits & 1023);
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    sign * match e {
        0 => m * (1.0 / 16777216.0),
        31 if m == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + m / 1024.0) * 2.0f32.powi(e - 15),
    }
}

fn positive_half_floor(value: f32) -> u16 {
    let bits = value.clamp(2.0, 65504.0).to_bits();
    ((((bits >> 23) & 255) - 112) << 10 | ((bits >> 13) & 1023)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock_file() -> Vec<u8> {
        let mut raw = Vec::new();
        put_words(&mut raw, [0, 1, 0, 0, 0, 1, 1, 1, 1]);
        raw.extend([0; 6]);
        let blobs = [literal_block(&[127, 128, 127, 128, 127, 128, 127, 128]), literal_block(&[128; 8]), literal_block(&[128]), literal_block(&[0, 64])];
        put_words(&mut raw, blobs.each_ref().map(|b| b.len() as i32));
        for blob in blobs { raw.extend(blob); }
        raw.extend(0.01f32.to_le_bytes());
        put_words(&mut raw, [2, 1]);
        raw.extend(b"unchanged LOD0 suffix");
        while literal_block(&raw).len() % 8 != 0 { raw.push(0); }
        let lod = literal_block(&raw);
        let mut file = Vec::new();
        file.extend(b"LVL0");
        put_words(&mut file, [61, 3]);
        file.extend(b"GEO0");
        put_words(&mut file, [136, 0]);
        file.extend(b"LOD0");
        put_words(&mut file, [136, lod.len() as i32]);
        file.extend(b"METR");
        put_words(&mut file, [136 + lod.len() as i32, 8]);
        file.resize(136, 0);
        file.extend(lod);
        file.extend(b"METRdata");
        file
    }

    #[test]
    fn authored_cloud_extends_stock_grid_and_keeps_other_data() {
        let original = stock_file();
        let edits: SceneEdits = serde_json::from_str(r#"{"version":3,"library":"lib","level":"level","next_id":2,"nodes":[{"id":1,"kind":"cloud","position":[-12,0,-12],"scale":[16,12,16]}]}"#).unwrap();
        let patched = bake(&original, &edits).unwrap();
        let before = CloudGrid::from_baked(&original).unwrap().unwrap();
        let after = CloudGrid::from_baked(&patched).unwrap().unwrap();
        assert_eq!(before.coords.len(), 1);
        assert!(after.coords.len() > 1 && after.min_bin[0] < 0 && after.min_bin[2] < 0);
        assert_eq!(after.coords[0].map(i32::from), after.min_bin.map(|o| -o));
        let tiles = after.build().unwrap();
        assert!(tiles.dist.iter().filter(|&&v| v >= 128).count() > 4);
        assert_eq!(&patched[patched.len() - 8..], b"METRdata");
        let (lod, metr) = chunk_boundaries(&patched).unwrap();
        let raw = lz4::decompress_block_max(&patched[lod..metr], LOD0_MAX).unwrap();
        assert!(raw.windows(21).any(|s| s == b"unchanged LOD0 suffix"));
    }

    #[test]
    #[ignore = "requires local CandleSpace assets and current project snapshot"]
    fn current_candlespace_clouds_round_trip() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let asset_root = std::env::var_os("SKY_TEST_ASSETS").unwrap();
        let original = std::fs::read(std::path::PathBuf::from(asset_root).join("Initial/Data/Levels/CandleSpace/BstBaked.meshes")).unwrap();
        let scene = std::fs::read_to_string(root.join("target/current-steam-project.scene.json")).unwrap();
        let edits: SceneEdits = serde_json::from_str(scene.trim_start_matches('\u{feff}')).unwrap();
        let patched = bake(&original, &edits).unwrap();
        let before = CloudGrid::from_baked(&original).unwrap().unwrap();
        let after = CloudGrid::from_baked(&patched).unwrap().unwrap();
        let atlas = after.build().unwrap();
        assert!(after.coords.len() > before.coords.len());
        let [x, y, z] = after.min_bin;
        let hits = after.coords[before.coords.len()..].iter().enumerate().filter(|(i, bin)| {
            let tile = (*i + before.coords.len() + 1) as u32;
            let edge = after.dist_res + 1;
            (0..after.dist_res).any(|z| (0..after.dist_res).any(|y| (0..after.dist_res).any(|x| {
                let at = x + edge * (tile % atlas.atlas + atlas.atlas * (y + edge * (tile / atlas.atlas + atlas.atlas * z)));
                atlas.dist[at as usize] >= 128
            }))) && bin[1] as i32 + y <= 1
        }).count();
        let (old_lod, old_metr) = chunk_boundaries(&original).unwrap();
        let (new_lod, new_metr) = chunk_boundaries(&patched).unwrap();
        assert_eq!(&original[136..old_lod], &patched[136..new_lod]);
        assert_eq!(&original[old_metr..], &patched[new_metr..]);
        assert!(hits > 0);
        println!("CandleSpace native cloud grid {:?} -> {:?}, origin {:?} -> [{x}, {y}, {z}], occupied {} -> {}, new near-ground bins with negative voxels {hits}, bytes {} -> {}",
            before.dims, after.dims, before.min_bin, before.coords.len(), after.coords.len(), original.len(), patched.len());
    }
}
