//! Replay legacy stamps and resolve references to the original baked terrain.

use std::borrow::Cow;

use glam::{Vec2, Vec3, Vec4};
use sky_core::scene_edits::{TerrainCopy, TerrainStamp};
use sky_formats::baked::TERRAIN_STRIDE;

use crate::payload::{ChunkBounds, TerrainData};

#[path = "terrain_clay.rs"]
mod terrain_clay;
pub use terrain_clay::{TerrainClayCache, TerrainClayMesh, build_terrain_clay, is_grass_material, grass_sample_position};

pub(crate) fn vertex_y(vertex: &[u8]) -> f32 {
    f32::from_le_bytes(vertex[4..8].try_into().unwrap())
}

pub(crate) fn chunk_indices<'a>(terrain: &'a TerrainData, chunk: &ChunkBounds) -> &'a [u32] {
    let start = chunk.index_start as usize;
    terrain.indices.get(start..start.saturating_add(chunk.index_count as usize)).unwrap_or_default()
}

pub(crate) fn baked_vertex(terrain: &TerrainData, index: u32) -> Option<&[u8]> {
    let start = (index as usize).checked_mul(TERRAIN_STRIDE)?;
    terrain.vertices.get(start..start.checked_add(TERRAIN_STRIDE)?)
}

pub(crate) fn baked_position(vertex: &[u8]) -> Vec3 {
    Vec3::from_array([0, 4, 8].map(|i| f32::from_le_bytes(vertex[i..i + 4].try_into().unwrap())))
}

pub(crate) fn baked_materials(vertex: &[u8]) -> impl Iterator<Item = u8> + '_ {
    (0..4).filter(|&i| vertex[20 + i] > 0).map(|i| vertex[16 + i])
}

/// Solid triangles in an authored chunk, in its original order and indexing.
pub fn terrain_copy_indices(terrain: &TerrainData, chunk: u32) -> impl Iterator<Item = [u32; 3]> + '_ {
    terrain.chunks.get(chunk as usize).filter(|chunk| !chunk.extra)
        .map(|chunk| chunk_indices(terrain, chunk)).unwrap_or_default()
        .chunks_exact(3).filter_map(|indices| {
            let tri = [indices[0], indices[1], indices[2]];
            let [a, b, c] = tri.map(|i| baked_vertex(terrain, i));
            [a?, b?, c?].into_iter()
                .flat_map(baked_materials).any(|mat| mat != crate::clouds::CLOUD_MATERIAL)
                .then_some(tri)
        })
}

/// Scale and offset from baked positions to world space, anchored at the chunk's bottom center.
pub fn terrain_copy_transform(terrain: &TerrainData, copy: &TerrainCopy) -> Option<Vec4> {
    let chunk = terrain.chunks.get(copy.chunk as usize).filter(|chunk| !chunk.extra)?;
    let [min, max] = [chunk.min, chunk.max].map(Vec3::from_array);
    let center = min * 0.5 + max * 0.5;
    let anchor = Vec3::new(center.x, min.y, center.z);
    let transform = (Vec3::from_array(copy.position) - anchor * copy.scale).extend(copy.scale);
    (copy.scale > 0.0 && transform.is_finite()).then_some(transform)
}

/// Collision uses the same authored triangles and transform as the stock terrain passes.
pub fn terrain_copy_triangles<'a>(terrain: &'a TerrainData, copy: &TerrainCopy) -> impl Iterator<Item = [Vec3; 3]> + 'a {
    let transform = terrain_copy_transform(terrain, copy);
    terrain_copy_indices(terrain, copy.chunk).filter_map(move |tri| {
        let transform = transform?;
        Some(tri.map(|i| baked_position(baked_vertex(terrain, i).unwrap()) * transform.w + transform.truncate()))
    })
}

/// Supplies the same world-space positions to rendering and triangle collision.
/// Only the non-extra terrain chunks receive stamps.
// shortcut: brushes sample existing vertices; add tessellation if sub-triangle features are needed.
pub fn deform_terrain<'a>(terrain: &'a TerrainData, stamps: &[TerrainStamp]) -> Cow<'a, [u8]> {
    if stamps.iter().any(|s| s.is_valid() && s.smooth > 0.0) {
        let mut current = terrain.clone();
        let mut start = 0;
        for (at, stamp) in stamps.iter().enumerate().filter(|(_, s)| s.is_valid() && s.smooth > 0.0) {
            current.vertices = deform_terrain(&current, &stamps[start..at]).into_owned();
            smooth_vertices(&mut current, stamp);
            start = at + 1;
        }
        return Cow::Owned(deform_terrain(&current, &stamps[start..]).into_owned());
    }
    let mut result = Cow::Borrowed(terrain.vertices.as_slice());
    let stamps: Vec<_> = stamps.iter().filter(|stamp| stamp.is_valid()).collect();
    if stamps.is_empty() {
        return result;
    }

    let mut visited = vec![false; terrain.vertices.len() / TERRAIN_STRIDE];
    let mut candidates: Vec<&TerrainStamp> = Vec::new();
    for chunk in terrain.chunks.iter().filter(|chunk| !chunk.extra) {
        candidates.clear();
        candidates.extend(stamps.iter().copied().filter(|stamp| {
            // Compare offsets to avoid rounding away the radius at large world coordinates.
            [0, 2].into_iter().all(|axis| {
                chunk.min[axis] - stamp.center[axis] < stamp.radius
                    && stamp.center[axis] - chunk.max[axis] < stamp.radius
            })
        }));
        if candidates.is_empty() {
            continue;
        }
        for &index in chunk_indices(terrain, chunk) {
            let index = index as usize;
            let Some(visited) = visited.get_mut(index) else { continue };
            if *visited {
                continue;
            }
            *visited = true;
            let start = index * TERRAIN_STRIDE;
            let vertex = &terrain.vertices[start..start + TERRAIN_STRIDE];
            let x = f32::from_le_bytes(vertex[0..4].try_into().unwrap());
            let z = f32::from_le_bytes(vertex[8..12].try_into().unwrap());
            // Only resolve the base Y early if a flatten stroke needs the current height.
            let mut flattened_y = None;
            let mut vertical_scale = 1.0;
            let mut height = 0.0;
            let mut gradient = Vec2::ZERO;
            for stamp in &candidates {
                let offset = Vec2::new(x - stamp.center[0], z - stamp.center[2]);
                let radius_sq = stamp.radius * stamp.radius;
                let falloff = 1.0 - offset.length_squared() / radius_sq;
                if falloff > 0.0 {
                    let weight = falloff * falloff;
                    if stamp.flatten == 0.0 {
                        let slope = Vec2::from_array(stamp.slope);
                        let plane = stamp.height + slope.dot(offset);
                        height += plane * weight;
                        gradient += slope * weight - offset * (4.0 * plane * falloff / radius_sq);
                    } else {
                        let y = flattened_y.unwrap_or_else(|| vertex_y(vertex)) + height;
                        let blend = weight * stamp.flatten;
                        let remaining = 1.0 - blend;
                        let target = stamp.center[1];
                        flattened_y = Some(y * remaining + target * blend);
                        height = 0.0;
                        vertical_scale *= remaining;
                        gradient = gradient * remaining
                            - offset * (4.0 * (target - y) * stamp.flatten * falloff / radius_sq);
                    }
                }
            }
            let changed_normal = gradient != Vec2::ZERO || vertical_scale != 1.0;
            if flattened_y.is_some() || height != 0.0 || changed_normal {
                let vertex = &mut result.to_mut()[start..start + TERRAIN_STRIDE];
                let y = flattened_y.unwrap_or_else(|| vertex_y(vertex)) + height;
                vertex[4..8].copy_from_slice(&y.to_le_bytes());
                if changed_normal {
                    // Transform the authored normal with the cofactor so full flattening can reach zero scale.
                    let [nx, ny, nz] = [vertex[12], vertex[13], vertex[14]].map(|v| v as i8 as f32);
                    let normal = Vec3::new(
                        nx * vertical_scale - ny * gradient.x,
                        ny,
                        nz * vertical_scale - ny * gradient.y,
                    ).normalize_or_zero();
                    for (channel, value) in vertex[12..15].iter_mut().zip(normal.to_array()) {
                        *channel = (value * 127.0).round() as i8 as u8;
                    }
                }
            }
        }
    }
    result
}

pub(super) fn smooth_vertices(terrain: &mut TerrainData, stamp: &TerrainStamp) {
    let count = terrain.vertices.len() / TERRAIN_STRIDE;
    let mut neighbors = vec![Vec::<usize>::new(); count];
    for chunk in terrain.chunks.iter().filter(|c| !c.extra) {
        for tri in chunk_indices(terrain, chunk).chunks_exact(3) {
            let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            if ids.iter().any(|&i| i >= count) { continue; }
            for (a, b) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
                if a != b { neighbors[a].push(b); neighbors[b].push(a); }
            }
        }
    }
    let positions: Vec<_> = terrain.vertices.chunks_exact(TERRAIN_STRIDE).map(|v| Vec3::new(
        f32::from_le_bytes(v[0..4].try_into().unwrap()), vertex_y(v), f32::from_le_bytes(v[8..12].try_into().unwrap()),
    )).collect();
    let mut changed = vec![false; count];
    for (i, ring) in neighbors.iter_mut().enumerate() {
        ring.sort_unstable(); ring.dedup();
        let p = positions[i];
        let offset = Vec2::new(p.x - stamp.center[0], p.z - stamp.center[2]);
        let falloff = 1.0 - offset.length_squared() / (stamp.radius * stamp.radius);
        if falloff <= 0.0 || ring.is_empty() { continue; }
        let average = ring.iter().map(|&j| positions[j].y).sum::<f32>() / ring.len() as f32;
        let y = p.y + (average - p.y) * stamp.smooth * falloff * falloff;
        if !y.is_finite() || y == p.y { continue; }
        terrain.vertices[i * TERRAIN_STRIDE + 4..i * TERRAIN_STRIDE + 8].copy_from_slice(&y.to_le_bytes());
        changed[i] = true;
    }
    let mut normals = vec![Vec3::ZERO; count];
    for chunk in terrain.chunks.iter().filter(|c| !c.extra) {
        for tri in chunk_indices(terrain, chunk).chunks_exact(3) {
            let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            if ids.iter().any(|&i| i >= count) { continue; }
            let p = ids.map(|i| { let mut p = positions[i]; p.y = vertex_y(&terrain.vertices[i * TERRAIN_STRIDE..]); p });
            let normal = (p[1] - p[0]).cross(p[2] - p[0]);
            for i in ids { normals[i] += normal; }
        }
    }
    for i in 0..count {
        if !changed[i] { continue; }
        let normal = normals[i].normalize_or_zero();
        if normal == Vec3::ZERO { continue; }
        for (channel, value) in terrain.vertices[i * TERRAIN_STRIDE + 12..i * TERRAIN_STRIDE + 15].iter_mut().zip(normal.to_array()) {
            *channel = (value * 127.0).round() as i8 as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn smoothing_reduces_peak_without_rewriting_topology_or_baked_channels() {
        let mut terrain = test_terrain();
        terrain.vertices[4..8].copy_from_slice(&9.0f32.to_le_bytes());
        let original = terrain.clone();
        let stamp = TerrainStamp { center: [0.0, 9.0, 0.0], radius: 4.0, height: 0.0, slope: [0.0; 2], flatten: 0.0, smooth: 0.75 };
        let result = deform_terrain(&terrain, &[stamp]);
        assert!(vertex_y(&result[..]) < 9.0);
        for (before, after) in original.vertices.chunks_exact(TERRAIN_STRIDE).zip(result.chunks_exact(TERRAIN_STRIDE)) {
            assert_eq!(&before[16..], &after[16..]);
            assert_eq!(&before[0..4], &after[0..4]);
            assert_eq!(&before[8..12], &after[8..12]);
        }
        assert_eq!(&result[3 * TERRAIN_STRIDE..], &original.vertices[3 * TERRAIN_STRIDE..]);
        let raise = TerrainStamp { smooth: 0.0, height: 2.0, ..stamp };
        assert_ne!(deform_terrain(&terrain, &[raise, stamp]), deform_terrain(&terrain, &[stamp, raise]));
    }
    use super::*;

    fn test_terrain() -> TerrainData {
        let original = [[0.0_f32, 3.0, 0.0], [1.0, 3.0, 0.0], [2.0, 3.0, 0.0], [0.0, 5.0, 0.0]];
        let mut terrain = TerrainData {
            vertex_count: 4,
            vertices: vec![23; 4 * TERRAIN_STRIDE],
            indices: vec![0, 1, 2, 3, 3, 3],
            chunks: vec![
                ChunkBounds { index_start: 0, index_count: 3, min: [0.0, 3.0, 0.0], max: [2.0, 3.0, 0.0], extra: false },
                ChunkBounds { index_start: 3, index_count: 3, min: original[3], max: original[3], extra: true },
            ],
            ..Default::default()
        };
        for (vertex, position) in terrain.vertices.chunks_exact_mut(TERRAIN_STRIDE).zip(original) {
            for (bytes, axis) in vertex[..12].chunks_exact_mut(4).zip(position) {
                bytes.copy_from_slice(&axis.to_le_bytes());
            }
            vertex[12..15].copy_from_slice(&[0, 127, 0]);
        }
        terrain
    }

    #[test]
    fn replays_height_and_slope_without_touching_extra_or_baked_channels() {
        let terrain = test_terrain();
        let base = terrain.vertices.clone();
        let stamp = TerrainStamp { smooth: 0.0,  center: [0.0, 3.0, 0.0], radius: 2.0, height: 2.0, slope: [1.0, 0.0], flatten: 0.0 };
        let edited = deform_terrain(&terrain, &[stamp]);
        let mut vertices = edited.chunks_exact(TERRAIN_STRIDE);
        let center = vertices.next().unwrap();
        let mut expected = base.clone();
        expected[4..8].copy_from_slice(&5.0_f32.to_le_bytes());
        expected[12..15].copy_from_slice(&[(-90_i8) as u8, 90, 0]);
        expected[TERRAIN_STRIDE + 4..TERRAIN_STRIDE + 8].copy_from_slice(&4.6875_f32.to_le_bytes());
        expected[TERRAIN_STRIDE + 12..TERRAIN_STRIDE + 15].copy_from_slice(&[109, 65, 0]);
        assert_eq!(edited.as_ref(), expected.as_slice());
        assert_eq!(vertex_y(center), 5.0);
        assert_eq!(vertex_y(vertices.next().unwrap()), 4.6875);
        assert_eq!(vertices.next().unwrap(), &base[2 * TERRAIN_STRIDE..3 * TERRAIN_STRIDE]);
        assert_eq!(vertices.next().unwrap(), &base[3 * TERRAIN_STRIDE..]);
        assert_eq!(terrain.vertices, base);
        assert!(matches!(deform_terrain(&terrain, &[]), Cow::Borrowed(_)));
        let inverse = TerrainStamp { height: -2.0, slope: [-1.0, 0.0], ..stamp };
        assert_eq!(deform_terrain(&terrain, &[stamp, inverse]).as_ref(), base.as_slice());
    }

    #[test]
    fn blends_toward_target_in_stroke_order_and_flattens_the_center_normal() {
        let mut terrain = test_terrain();
        terrain.vertices[12..15].copy_from_slice(&[90, 90, 0]);
        let flatten = TerrainStamp { smooth: 0.0, 
            center: [0.0, 7.0, 0.0], radius: 2.0, height: 0.0, slope: [0.0; 2], flatten: 1.0,
        };
        let raised = TerrainStamp { height: 2.0, flatten: 0.0, ..flatten };
        let result = deform_terrain(&terrain, &[raised, flatten]);
        let vertices: Vec<_> = result.chunks_exact(TERRAIN_STRIDE).collect();
        assert_eq!(vertex_y(vertices[0]), 7.0);
        assert_eq!(&vertices[0][12..15], &[0, 127, 0]);
        assert_eq!(vertices[0][15..], terrain.vertices[15..TERRAIN_STRIDE]);
        assert_eq!(vertex_y(vertices[1]), 5.7421875);
        assert_eq!(vertices[2], &terrain.vertices[2 * TERRAIN_STRIDE..3 * TERRAIN_STRIDE]);
        assert_eq!(vertices[3], &terrain.vertices[3 * TERRAIN_STRIDE..]);
        assert_eq!(vertex_y(&deform_terrain(&terrain, &[flatten, raised])), 9.0);
        let half = TerrainStamp { flatten: 0.5, ..flatten };
        assert_eq!(vertex_y(&deform_terrain(&terrain, &[half])), 5.0);
    }

    #[test]
    fn round_trips_legacy_scene_bytes_and_serializes_nonzero_flatten() {
        use sky_core::scene_edits::SceneEdits;

        let legacy = r#"{"version":3,"library":"library","level":"level","next_id":1,"nodes":[],"terrain_stamps":[{"center":[0.0,3.0,0.0],"radius":2.0,"height":2.0,"slope":[1.0,0.0]}]}"#;
        let mut edits: SceneEdits = serde_json::from_str(legacy).unwrap();
        assert_eq!(edits.terrain_stamps()[0].flatten, 0.0);
        assert_eq!(serde_json::to_string(&edits).unwrap(), legacy);
        let flatten = TerrainStamp { flatten: 0.75, ..edits.terrain_stamps()[0] };
        assert_eq!(edits.replace_terrain_stamp(0, flatten), Some(()));
        let encoded = serde_json::to_string(&edits).unwrap();
        assert!(encoded.contains(r#""flatten":0.75"#));
        assert_eq!(serde_json::from_str::<SceneEdits>(&encoded).unwrap(), edits);
    }
}
