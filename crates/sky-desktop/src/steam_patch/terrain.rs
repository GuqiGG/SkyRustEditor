use std::{error::Error, io};

use glam::{Mat3, Vec3};
use sky_core::scene_edits::{OriginalTarget, PropKind, SceneEdits, TerrainCopy};
use sky_formats::baked::{Baked, TERRAIN_STRIDE};
use sky_render::{
    payload::{ChunkBounds, TerrainData},
    source_edits::source_terrain_transform,
    terrain_edits::{build_terrain_clay, deform_terrain, terrain_copy_indices, terrain_copy_transform},
};

mod clay;
use clay::AREA_STRIDE;

const GEO_HEADER: usize = 24;
const PATCH_STRIDE: usize = 56;
const BLOCK_VERTICES: usize = (8192 / TERRAIN_STRIDE) & !15;
const LEVEL_HEADER: usize = 136;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize
}

fn put_word(bytes: &mut [u8], offset: usize, value: usize) -> Result<(), Box<dyn Error>> {
    bytes[offset..offset + 4].copy_from_slice(&u32::try_from(value)?.to_le_bytes());
    Ok(())
}

fn float(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn put_float(bytes: &mut [u8], offset: usize, value: f32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn encode_vertices(vertices: &[u8]) -> Vec<u8> {
    // meshoptimizer v0: byte planes, zigzag deltas and 16-byte groups.
    let mut encoded = vec![0xa0];
    let mut last = [0; TERRAIN_STRIDE];
    last.copy_from_slice(&vertices[..TERRAIN_STRIDE]);
    for block in vertices.chunks(BLOCK_VERTICES * TERRAIN_STRIDE) {
        let groups = (block.len() / TERRAIN_STRIDE).div_ceil(16);
        for (channel, previous) in last.iter_mut().enumerate() {
            let header = encoded.len();
            encoded.resize(header + groups.div_ceil(4), 0);
            let mut deltas = [0; BLOCK_VERTICES];
            for (delta, vertex) in deltas.iter_mut().zip(block.chunks_exact(TERRAIN_STRIDE)) {
                let value = vertex[channel];
                let difference = value.wrapping_sub(*previous) as i8;
                *delta = ((difference as u8) << 1) ^ ((difference >> 7) as u8);
                *previous = value;
            }
            for (index, group) in deltas[..groups * 16].chunks_exact(16).enumerate() {
                let mode = if group.iter().all(|&x| x == 0) {
                    0
                } else {
                    let two = 4 + group.iter().filter(|&&x| x >= 3).count();
                    let four = 8 + group.iter().filter(|&&x| x >= 15).count();
                    if two <= four && two < 16 { 1 } else if four < 16 { 2 } else { 3 }
                };
                encoded[header + index / 4] |= mode << (2 * (index % 4));
                if mode == 3 {
                    encoded.extend_from_slice(group);
                } else if mode != 0 {
                    let bits = 1 << mode;
                    let sentinel = (1 << bits) - 1;
                    for lanes in group.chunks_exact(8 / bits) {
                        let mut packed = 0;
                        for &value in lanes {
                            packed = (packed << bits) | value.min(sentinel);
                        }
                        encoded.push(packed);
                    }
                    encoded.extend(group.iter().copied().filter(|&x| x >= sentinel));
                }
            }
        }
    }
    encoded.extend_from_slice(&vertices[..TERRAIN_STRIDE]);
    encoded
}

pub(super) fn bake(original: &[u8], scene: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let edits: SceneEdits = serde_json::from_str(scene.trim_start_matches('\u{feff}'))?;
    if edits.terrain_stamps().is_empty() && edits.clay_stamps().is_empty()
        && !edits.original_edits().iter().any(|edit| matches!(edit.target, OriginalTarget::TerrainChunk(_)))
        && !edits.nodes().iter().any(|node| node.kind == PropKind::Ground && node.terrain_chunk.is_some())
    {
        return Ok(original.to_vec());
    }

    // shortcut: support the contiguous Steam LVL0 v61 chunk table.
    if original.len() < LEVEL_HEADER
        || &original[..4] != b"LVL0"
        || word(original, 4) != 61
        || word(original, 8) != 3
        || &original[12..16] != b"GEO0"
        || &original[24..28] != b"LOD0"
        || &original[36..40] != b"METR"
        || word(original, 16) != LEVEL_HEADER
    {
        return Err(invalid("unsupported Steam terrain header").into());
    }
    let lod = word(original, 28);
    let metr = word(original, 40);
    if lod != LEVEL_HEADER + word(original, 20)
        || metr != lod + word(original, 32)
        || original.len() != metr + word(original, 44)
        || lod < LEVEL_HEADER + GEO_HEADER
    {
        return Err(invalid("invalid LVL0 section boundaries").into());
    }
    let geo = &original[LEVEL_HEADER..lod];
    let index_count = word(geo, 0);
    let vertex_count = word(geo, 4);
    let terrain_patch_count = word(geo, 8);
    let patch_count = terrain_patch_count + word(geo, 12);
    let area_count = word(geo, 16);
    let encoded_size = word(geo, 20);
    let tail_start = GEO_HEADER + encoded_size;
    let tail_end = tail_start + index_count + patch_count * PATCH_STRIDE + area_count * AREA_STRIDE;
    if encoded_size <= TERRAIN_STRIDE
        || vertex_count == 0
        || vertex_count.div_ceil(64) * TERRAIN_STRIDE > encoded_size
        || vertex_count > patch_count * 255
        || tail_end > geo.len()
    {
        return Err(invalid("invalid GEO0 vertex stream").into());
    }
    let trailer = &geo[tail_end..];
    // Steam maps can carry a versioned table of 20-byte records after material areas.
    let known_trailer = (trailer.len() < 8 && trailer.iter().all(|&byte| byte == 0))
        || (trailer.len() >= 8 && word(trailer, 0) == 1
            && word(trailer, 4).checked_mul(20).and_then(|size| size.checked_add(8)) == Some(trailer.len()));
    if !known_trailer {
        return Err(invalid("unsupported GEO0 trailer").into());
    }

    let stock = Baked::parse(original)?.terrain;
    if stock.chunks.len() != patch_count
        || stock.chunks.last().map(|c| (c.vertex_start + c.vertex_count) as usize) != Some(vertex_count)
    {
        return Err(invalid("GEO0 patches do not partition the vertex buffer").into());
    }
    let mut chunks = Vec::with_capacity(patch_count);
    for chunk in &stock.chunks {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let start = chunk.vertex_start as usize * TERRAIN_STRIDE;
        let end = start + chunk.vertex_count as usize * TERRAIN_STRIDE;
        for vertex in stock.vertices[start..end].chunks_exact(TERRAIN_STRIDE) {
            for axis in 0..3 {
                let value = float(vertex, 4 * axis);
                if !value.is_finite() {
                    return Err(invalid("non-finite original terrain position").into());
                }
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        chunks.push(ChunkBounds { index_start: chunk.index_start, index_count: chunk.index_count, min, max, extra: chunk.extra });
    }
    let terrain = TerrainData {
        vertex_count: stock.vertex_count,
        vertices: stock.vertices.clone(),
        indices: stock.indices,
        chunks,
        ..Default::default()
    };
    let clay = build_terrain_clay(&terrain, edits.clay_stamps());
    let (clay_vertices, clay_indices) = clay.baked_geometry();
    let mut added_vertices = clay_vertices.to_vec();
    let mut added_indices = clay_indices.to_vec();
    for node in edits.nodes().iter().filter(|node| node.kind == PropKind::Ground) {
        let Some(chunk) = node.terrain_chunk else { continue };
        let copy = TerrainCopy { chunk, position: node.position, scale: node.scale[0] };
        let transform = terrain_copy_transform(&terrain, &copy).ok_or_else(|| invalid("invalid terrain copy target"))?;
        let stock_chunk = &stock.chunks[chunk as usize];
        let base = u32::try_from(added_vertices.len() / TERRAIN_STRIDE)?;
        let mut triangles = terrain_copy_indices(&terrain, chunk).flatten().peekable();
        if triangles.peek().is_none() { return Err(invalid("terrain copy has no solid triangles").into()); }
        added_indices.extend(triangles.map(|index| base + index - stock_chunk.vertex_start));
        let start = stock_chunk.vertex_start as usize * TERRAIN_STRIDE;
        let end = start + stock_chunk.vertex_count as usize * TERRAIN_STRIDE;
        let offset = added_vertices.len();
        added_vertices.extend_from_slice(&terrain.vertices[start..end]);
        for vertex in added_vertices[offset..].chunks_exact_mut(TERRAIN_STRIDE) {
            for axis in 0..3 {
                let at = axis * 4;
                put_float(vertex, at, float(vertex, at) * transform.w + transform[axis]);
            }
        }
    }
    let mut terrain = terrain;
    let mut deleted = Vec::new();
    for edit in edits.original_edits() {
        let OriginalTarget::TerrainChunk(id) = edit.target else { continue };
        if edit.deleted {
            let bounds = terrain.chunks.get_mut(id as usize).filter(|chunk| !chunk.extra)
                .ok_or_else(|| invalid("invalid original terrain deletion target"))?;
            let start = bounds.index_start as usize;
            let end = start + bounds.index_count as usize;
            deleted.push(start..end);
            bounds.index_count = 0;
            continue;
        }
        let matrix = source_terrain_transform(&terrain, edit).ok_or_else(|| invalid("invalid original terrain target"))?;
        let normal_matrix = Mat3::from_mat4(matrix).inverse().transpose();
        let chunk = &stock.chunks[id as usize];
        let start = chunk.vertex_start as usize * TERRAIN_STRIDE;
        let end = start + chunk.vertex_count as usize * TERRAIN_STRIDE;
        let bounds = &mut terrain.chunks[id as usize];
        bounds.min = [f32::INFINITY; 3];
        bounds.max = [f32::NEG_INFINITY; 3];
        for vertex in terrain.vertices[start..end].chunks_exact_mut(TERRAIN_STRIDE) {
            let position = matrix.transform_point3(Vec3::from_array([0, 4, 8].map(|at| float(vertex, at))));
            for axis in 0..3 {
                put_float(vertex, axis * 4, position[axis]);
                bounds.min[axis] = bounds.min[axis].min(position[axis]);
                bounds.max[axis] = bounds.max[axis].max(position[axis]);
            }
            let n = Vec3::from_array([vertex[12], vertex[13], vertex[14]].map(|v| v as i8 as f32));
            let n = (normal_matrix * n).normalize_or_zero();
            for (byte, value) in vertex[12..15].iter_mut().zip(n.to_array()) {
                *byte = (127.0 * value).round() as i8 as u8;
            }
        }
    }
    let replay = deform_terrain(&terrain, edits.terrain_stamps());
    if replay.as_ref() == stock.vertices && added_indices.is_empty() && deleted.is_empty() {
        return Ok(original.to_vec());
    }

    let mut tail = geo[tail_start..tail_end].to_vec();
    let areas_at = index_count + patch_count * PATCH_STRIDE;
    let mut header = original[..LEVEL_HEADER].to_vec();
    let mut global_min = [112, 116, 120].map(|offset| float(&header, offset));
    let mut global_max = [124, 128, 132].map(|offset| float(&header, offset));
    for (index, chunk) in stock.chunks.iter().enumerate().filter(|(_, c)| !c.extra) {
        let patch = index_count + index * PATCH_STRIDE;
        for axis in 0..3 {
            let min_at = patch + 16 + axis * 4;
            let max_at = patch + 28 + axis * 4;
            let mut min = float(&tail, min_at);
            let mut max = float(&tail, max_at);
            for vertex in chunk.vertex_start..chunk.vertex_start + chunk.vertex_count {
                let offset = vertex as usize * TERRAIN_STRIDE + axis * 4;
                let value = float(&replay, offset);
                if !value.is_finite() { return Err(invalid("non-finite edited terrain position").into()); }
                if value.to_bits() != float(&stock.vertices, offset).to_bits() {
                    min = min.min(value);
                    max = max.max(value);
                    global_min[axis] = global_min[axis].min(value);
                    global_max[axis] = global_max[axis].max(value);
                }
            }
            put_float(&mut tail, min_at, min);
            put_float(&mut tail, max_at, max);
        }
    }

    let mut vertices = replay.into_owned();
    let mut indices = terrain.indices;
    // Keep patch offsets stable because the opaque native trailer may reference them.
    for range in deleted {
        for (local, global) in tail[range.clone()].chunks_exact_mut(3).zip(indices[range].chunks_exact_mut(3)) {
            local.fill(local[0]);
            global.fill(global[0]);
        }
    }
    let mut added_patches = 0;
    let mut added_areas = 0;
    if !added_indices.is_empty() {
        // Insert before the stock extra group and shift its offsets without changing its geometry.
        let stock_extra = stock.chunks.get(terrain_patch_count);
        let index_at = stock_extra.map_or(index_count, |chunk| chunk.index_start as usize);
        let vertex_at = stock_extra.map_or(vertex_count, |chunk| chunk.vertex_start as usize);
        let area_at = stock_extra.map_or(area_count, |chunk| chunk.id as usize);
        if area_at > area_count || stock.chunks.iter().enumerate().any(|(index, chunk)| {
            let start = chunk.id as usize;
            let end = start + chunk.flags as usize;
            if index < terrain_patch_count { end > area_at } else { start < area_at || end > area_count }
        }) {
            return Err(invalid("invalid GEO0 material area ranges").into());
        }
        let patches = clay::Patches::build((&added_vertices, &added_indices), vertex_at, index_at, area_at)?;
        added_patches = patches.records.len() / PATCH_STRIDE;
        added_areas = patches.areas.len() / AREA_STRIDE;
        let added_vertices = patches.vertices.len() / TERRAIN_STRIDE;
        for (index, chunk) in stock.chunks.iter().enumerate().skip(terrain_patch_count) {
            let patch = index_count + index * PATCH_STRIDE;
            put_word(&mut tail, patch, chunk.index_start as usize + patches.indices.len())?;
            put_word(&mut tail, patch + 4, chunk.vertex_start as usize + added_vertices)?;
            put_word(&mut tail, patch + 8, chunk.id as usize + added_areas)?;
        }
        for patch in patches.records.chunks_exact(PATCH_STRIDE) {
            for axis in 0..3 {
                global_min[axis] = global_min[axis].min(float(patch, 16 + axis * 4));
                global_max[axis] = global_max[axis].max(float(patch, 28 + axis * 4));
            }
        }
        let clay_indices = patches.records.chunks_exact(PATCH_STRIDE).flat_map(|patch| {
            let start = word(patch, 0) - index_at;
            let end = start + u16::from_le_bytes([patch[12], patch[13]]) as usize;
            let base = word(patch, 4) as u32;
            patches.indices[start..end].iter().map(move |&local| base + u32::from(local))
        });
        let added_vertices = u32::try_from(added_vertices)?;
        for index in &mut indices[index_at..] {
            *index = index.checked_add(added_vertices).ok_or_else(|| invalid("too many terrain vertices"))?;
        }
        indices.splice(index_at..index_at, clay_indices);
        let vertex_at = vertex_at * TERRAIN_STRIDE;
        vertices.splice(vertex_at..vertex_at, patches.vertices);
        let patch_at = index_count + terrain_patch_count * PATCH_STRIDE;
        let area_at = areas_at + area_at * AREA_STRIDE;
        tail.splice(area_at..area_at, patches.areas);
        tail.splice(patch_at..patch_at, patches.records);
        tail.splice(index_at..index_at, patches.indices);
    }
    let encoded = encode_vertices(&vertices);
    let mut geo_size = GEO_HEADER + encoded.len() + tail.len() + trailer.len();
    if trailer.len() < 8 && lod % 8 == 0 && metr % 8 == 0 {
        geo_size = (geo_size - trailer.len()).next_multiple_of(8);
    }
    let new_lod = LEVEL_HEADER + geo_size;
    put_word(&mut header, 20, geo_size)?;
    put_word(&mut header, 28, new_lod)?;
    put_word(&mut header, 40, new_lod + (metr - lod))?;
    for axis in 0..3 {
        put_float(&mut header, 112 + axis * 4, global_min[axis]);
        put_float(&mut header, 124 + axis * 4, global_max[axis]);
    }
    let mut output = header;
    output.extend_from_slice(&geo[..GEO_HEADER]);
    put_word(&mut output, LEVEL_HEADER, indices.len())?;
    put_word(&mut output, LEVEL_HEADER + 4, vertices.len() / TERRAIN_STRIDE)?;
    put_word(&mut output, LEVEL_HEADER + 8, terrain_patch_count + added_patches)?;
    put_word(&mut output, LEVEL_HEADER + 16, area_count + added_areas)?;
    put_word(&mut output, LEVEL_HEADER + 20, encoded.len())?;
    output.extend_from_slice(&encoded);
    output.extend_from_slice(&tail);
    if trailer.len() >= 8 {
        output.extend_from_slice(trailer);
    }
    output.resize(new_lod, 0);
    output.extend_from_slice(&original[lod..]);

    let check = Baked::parse(&output)?.terrain;
    if check.vertices != vertices
        || check.indices != indices
        || check.chunks.len() != patch_count + added_patches
    {
        return Err(invalid("terrain readback differs from editor replay").into());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_formats::meshopt::decode_vertex_buffer;

    #[test]
    #[ignore = "requires a local Steam installation and clay scene"]
    fn bakes_current_clay_snapshot() -> Result<(), Box<dyn Error>> {
        use std::{env, fs, path::Path};
        let assets = env::var("SKY_PATCH_TEST_ASSETS")?;
        let scene = fs::read_to_string(env::var("SKY_PATCH_TEST_SCENE")?)?;
        let edits: SceneEdits = serde_json::from_str(scene.trim_start_matches('\u{feff}'))?;
        assert!(!edits.clay_stamps().is_empty());
        let original = fs::read(Path::new(&assets).join(&edits.level).join("BstBaked.meshes"))?;
        let output = bake(&original, &scene)?;
        let stock_terrain_count = word(&original, LEVEL_HEADER + 8);
        let patched_terrain_count = word(&output, LEVEL_HEADER + 8);
        assert!(patched_terrain_count > stock_terrain_count);
        assert_eq!(&original[word(&original, 28)..], &output[word(&output, 28)..]);
        let stock = Baked::parse(&original)?.terrain;
        let patched = Baked::parse(&output)?.terrain;
        // The stock material areas provide a known-good check for the field formulas.
        let stock_indices = LEVEL_HEADER + GEO_HEADER + word(&original, LEVEL_HEADER + 20);
        let stock_areas = stock_indices + stock.indices.len() + stock.chunks.len() * PATCH_STRIDE;
        for patch in &stock.chunks[..stock_terrain_count] {
            let vertex_at = patch.vertex_start as usize * TERRAIN_STRIDE;
            let index_at = stock_indices + patch.index_start as usize;
            let expected = clay::material_areas(
                &stock.vertices[vertex_at..],
                &original[index_at..index_at + patch.index_count as usize],
            );
            assert_eq!(expected.len(), patch.flags as usize);
            for area in expected {
                let start = stock_areas + patch.id as usize * AREA_STRIDE;
                let end = start + patch.flags as usize * AREA_STRIDE;
                assert!(original[start..end].chunks_exact(AREA_STRIDE).any(|stock| stock == area));
            }
        }
        let extra_before = &stock.chunks[stock_terrain_count..];
        let extra_after = &patched.chunks[patched_terrain_count..];
        assert_eq!(extra_before.len(), extra_after.len());
        for (before, after) in extra_before.iter().zip(extra_after) {
            assert!(before.extra && after.extra);
            assert_eq!(before.index_count, after.index_count);
            assert_eq!(before.vertex_count, after.vertex_count);
            let start_before = before.vertex_start as usize * TERRAIN_STRIDE;
            let start_after = after.vertex_start as usize * TERRAIN_STRIDE;
            let size = before.vertex_count as usize * TERRAIN_STRIDE;
            assert_eq!(&stock.vertices[start_before..start_before + size], &patched.vertices[start_after..start_after + size]);
        }
        let area_count = word(&output, LEVEL_HEADER + 16);
        let area_start = LEVEL_HEADER + GEO_HEADER + word(&output, LEVEL_HEADER + 20)
            + patched.indices.len() + patched.chunks.len() * PATCH_STRIDE;
        let mut next_area = stock.chunks.get(stock_terrain_count).map_or(word(&original, LEVEL_HEADER + 16), |c| c.id as usize);
        for patch in &patched.chunks[stock_terrain_count..patched_terrain_count] {
            assert!(!patch.extra);
            assert_eq!(patch.id as usize, next_area);
            assert!(patch.flags > 0);
            next_area += patch.flags as usize;
            assert!(next_area <= area_count);
            let start = patch.index_start as usize;
            let end = start + patch.index_count as usize;
            let mut expected = std::collections::BTreeMap::<u8, Vec<usize>>::new();
            for (triangle, indices) in patched.indices[start..end].chunks_exact(3).enumerate() {
                for &index in indices {
                    let vertex = &patched.vertices[index as usize * TERRAIN_STRIDE..];
                    for slot in 0..4 {
                        if vertex[20 + slot] == 0 { continue; }
                        let triangles = expected.entry(vertex[16 + slot]).or_default();
                        if triangles.last() != Some(&triangle) { triangles.push(triangle); }
                    }
                }
            }
            assert_eq!(expected.len(), patch.flags as usize);
            for area in patch.id as usize..next_area {
                let at = area_start + area * AREA_STRIDE;
                let area = &output[at..at + AREA_STRIDE];
                let triangles = &expected[&area[0]];
                assert_eq!(area[1] as usize, triangles.len());
                assert_eq!(area[3] as usize, triangles[0]);
                assert_eq!(Some(&(area[4] as usize)), triangles.last());
            }
        }
        assert_eq!(extra_after.first().map_or(area_count, |c| c.id as usize), next_area);
        println!("{} clay stamps emitted {} terrain patches, {} vertices, {} triangles and {} material areas",
            edits.clay_stamps().len(), patched_terrain_count - stock_terrain_count,
            patched.vertex_count - stock.vertex_count, (patched.indices.len() - stock.indices.len()) / 3,
            area_count - word(&original, LEVEL_HEADER + 16));
        Ok(())
    }

    #[test]
    #[ignore = "requires local Steam CandleSpace assets"]
    fn original_terrain_transforms_deletes_and_copies_round_trip() -> anyhow::Result<()> {
        use sky_core::scene_edits::{OriginalEdit, PropNode};
        let assets = std::env::var("SKY_PATCH_TEST_ASSETS")?;
        let level = "initial/Data/Levels/CandleSpace";
        let bytes = std::fs::read(std::path::Path::new(&assets).join(level).join("BstBaked.meshes"))?;
        let stock = Baked::parse(&bytes)?.terrain;
        let (id, chunk) = stock.chunks.iter().enumerate().find(|(_, chunk)| !chunk.extra && chunk.index_count >= 3).unwrap();
        let (deleted_id, deleted) = stock.chunks.iter().enumerate().find(|(i, chunk)| *i != id && !chunk.extra && chunk.index_count >= 3).unwrap();
        let start = chunk.vertex_start as usize * TERRAIN_STRIDE;
        let end = start + chunk.vertex_count as usize * TERRAIN_STRIDE;
        let (min, max) = stock.vertices[start..end].chunks_exact(TERRAIN_STRIDE).fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(min,max), v| {
                let p = Vec3::from_array([0,4,8].map(|at| float(v, at)));
                (min.min(p), max.max(p))
            });
        let anchor = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
        let offset = Vec3::new(3., 2., -5.);
        let mut scene = SceneEdits::new("fixture".into(), level.to_ascii_lowercase());
        scene.upsert_original(OriginalEdit { target: OriginalTarget::TerrainChunk(id as u32), position: (anchor + offset).to_array(), rotation: [0.; 3], scale: [1.; 3], deleted: false }).unwrap();
        scene.upsert_original(OriginalEdit { target: OriginalTarget::TerrainChunk(deleted_id as u32), position: [0.; 3], rotation: [0.; 3], scale: [1.; 3], deleted: true }).unwrap();
        let mut copy = PropNode::new(PropKind::Ground, (anchor + 20. * Vec3::Y).to_array());
        copy.terrain_chunk = Some(id as u32);
        scene.add_node(copy).unwrap();
        let patched = bake(&bytes, &serde_json::to_string(&scene)?).map_err(|err| anyhow::anyhow!("{err}"))?;
        let decoded = Baked::parse(&patched)?.terrain;
        assert!(decoded.chunks.len() > stock.chunks.len());
        for (a,b) in decoded.vertices[start..end].chunks_exact(TERRAIN_STRIDE).zip(stock.vertices[start..end].chunks_exact(TERRAIN_STRIDE)) {
            assert!(Vec3::from_array([0,4,8].map(|at| float(a, at) - float(b, at))).abs_diff_eq(offset, 0.001));
        }
        let at = deleted.index_start as usize;
        assert!(decoded.indices[at..at + deleted.index_count as usize].chunks_exact(3).all(|tri| tri[0] == tri[1] && tri[1] == tri[2]));
        assert_eq!(&bytes[word(&bytes, 28)..], &patched[word(&patched, 28)..]);
        Ok(())
    }

    #[test]
    #[ignore = "requires local Steam MainStreet assets"]
    fn main_street_terrain_and_cloud_round_trip() -> anyhow::Result<()> {
        let assets = std::env::var("SKY_PATCH_TEST_ASSETS")?;
        let level = "dawn/Data/Levels/MainStreet";
        let original = std::fs::read(std::path::Path::new(&assets).join(level).join("BstBaked.meshes"))?;
        let stock = Baked::parse(&original)?.terrain;
        let i = stock.indices[0] as usize * TERRAIN_STRIDE;
        let center = [i, i + 4, i + 8].map(|at| float(&stock.vertices, at));
        let scene = serde_json::json!({"version":3,"level":level.to_ascii_lowercase(),"library":"fixture","next_id":2,
            "nodes":[{"id":1,"kind":"cloud","position":center,"scale":[16,12,16]}],
            "terrain_stamps":[{"center":center,"radius":8,"height":2,"slope":[0,0]}],
            "clay_stamps":[{"center":center,"radius":2,"height":2,"subtract":false}]});
        let patched = bake(&original, &scene.to_string()).map_err(|err| anyhow::anyhow!("{err}"))?;
        let decoded = Baked::parse(&patched)?.terrain;
        assert!(decoded.vertex_count > stock.vertex_count);
        let old_lod = word(&original, 28);
        let new_lod = word(&patched, 28);
        let trailer_len = 108_028;
        assert_eq!(&original[old_lod-trailer_len..old_lod], &patched[new_lod-trailer_len..new_lod]);
        assert_eq!(&original[old_lod..], &patched[new_lod..]);
        let cloud = super::super::cloud::bake(&patched, &serde_json::from_value(scene)?)?;
        assert_eq!(&patched[LEVEL_HEADER..new_lod], &cloud[LEVEL_HEADER..new_lod]);
        assert_eq!(&original[word(&original, 40)..], &cloud[word(&cloud, 40)..]);
        println!("MainStreet vertices {} -> {}, GEO0 trailer {trailer_len} bytes preserved", stock.vertex_count, decoded.vertex_count);
        Ok(())
    }

    #[test]
    #[ignore = "requires local Steam CandleSpace assets"]
    fn smooth_and_all_ground_forms_round_trip() -> anyhow::Result<()> {
        use sky_core::scene_edits::{ClayShape, ClayStamp, TerrainStamp};
        let assets = std::env::var("SKY_PATCH_TEST_ASSETS")?;
        let path = std::path::Path::new(&assets).join("initial/Data/Levels/CandleSpace/BstBaked.meshes");
        let original = std::fs::read(&path)?;
        let stock = Baked::parse(&original)?.terrain;
        let index = stock.indices[0] as usize * TERRAIN_STRIDE;
        let center = [index, index + 4, index + 8].map(|at| float(&stock.vertices, at));
        for shape in [ClayShape::Round, ClayShape::Plateau, ClayShape::Ridge, ClayShape::Dune] {
            let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
            scene.add_terrain_stamp(TerrainStamp { center, radius: 3.0, height: 1.0, slope: [0.0; 2], flatten: 0.0, smooth: 0.0 }).unwrap();
            scene.add_terrain_stamp(TerrainStamp { center, radius: 3.0, height: 0.0, slope: [0.0; 2], flatten: 0.0, smooth: 0.7 }).unwrap();
            scene.add_clay_stamp(ClayStamp { shape, center: [center[0], center[1] + 1.0, center[2]], radius: 1.0, height: 0.5, subtract: false, grass: false }).unwrap();
            let chunks = stock.chunks.iter().map(|c| {
                let vertices = &stock.vertices[c.vertex_start as usize * TERRAIN_STRIDE..(c.vertex_start + c.vertex_count) as usize * TERRAIN_STRIDE];
                let (min, max) = vertices.chunks_exact(TERRAIN_STRIDE).fold((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(min,max), v| { let p = Vec3::from_array([0,4,8].map(|at| float(v,at))); (min.min(p),max.max(p)) });
                ChunkBounds { index_start: c.index_start, index_count: c.index_count, min: min.to_array(), max: max.to_array(), extra: c.extra }
            }).collect();
            let terrain = TerrainData { vertex_count: stock.vertex_count, vertices: stock.vertices.clone(), indices: stock.indices.clone(), chunks, ..Default::default() };
            let expected = deform_terrain(&terrain, scene.terrain_stamps());
            let out = bake(&original, &serde_json::to_string(&scene)?).map_err(|e| anyhow::anyhow!("{e}"))?;
            let decoded = Baked::parse(&out)?.terrain;
            let solid_bytes = stock.chunks.iter().find(|c| c.extra).map_or(stock.vertices.len(), |c| c.vertex_start as usize * TERRAIN_STRIDE);
            let mismatch = decoded.vertices[..solid_bytes].iter().zip(expected[..solid_bytes].iter()).position(|(a,b)| a != b);
            assert!(mismatch.is_none(), "native/preview mismatch at byte {mismatch:?} for {shape:?}");
            if let (Some(before), Some(after)) = (stock.chunks.iter().find(|c| c.extra), decoded.chunks.iter().find(|c| c.extra)) {
                assert_eq!(&stock.vertices[before.vertex_start as usize * TERRAIN_STRIDE..], &decoded.vertices[after.vertex_start as usize * TERRAIN_STRIDE..]);
            }
            assert!(decoded.vertex_count > stock.vertex_count);
            assert_eq!(&original[word(&original, 28)..], &out[word(&out, 28)..]);
        }
        assert_eq!(std::fs::read(&path)?, original);
        Ok(())
    }

    #[test]
    fn vertex_encoder_round_trips_across_group_and_block_boundaries() {
        let count = BLOCK_VERTICES * 2 + 9;
        let mut state = 0x83a9_afa5u32;
        let mut vertices = Vec::new();
        for i in 0..count {
            for channel in 0..TERRAIN_STRIDE {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                vertices.push(match channel % 4 {
                    0 => 55,
                    1 => i as u8,
                    2 => (i as u8).wrapping_mul(7),
                    _ => (state >> 24) as u8,
                });
            }
        }
        let encoded = encode_vertices(&vertices);
        let (decoded, used) = decode_vertex_buffer(&encoded, count, TERRAIN_STRIDE).unwrap();
        assert_eq!(decoded, vertices);
        assert_eq!(used + TERRAIN_STRIDE, encoded.len());
    }
}
