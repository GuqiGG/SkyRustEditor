//! Non-destructive overlays of authored terrain. Chunk IDs always index the source chunk table.
use std::collections::{BTreeMap, HashMap};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use sky_core::scene_edits::{OriginalEdit, OriginalTarget, TerrainStamp};
use sky_formats::baked::TERRAIN_STRIDE;
use crate::payload::{TerrainData, TerrainMaterialDraw};
use crate::terrain_edits::{baked_position, baked_vertex, chunk_indices, deform_terrain};

/// Editor scale controls are magnitudes; retain the source instance's handedness.
pub fn source_instance_transform(source: &[f32; 16], edit: &OriginalEdit) -> Mat4 {
    let (source_scale, _, _) = Mat4::from_cols_array(source).to_scale_rotation_translation();
    let signs = Vec3::new(if source_scale.x < 0.0 { -1.0 } else { 1.0 }, if source_scale.y < 0.0 { -1.0 } else { 1.0 }, if source_scale.z < 0.0 { -1.0 } else { 1.0 });
    Mat4::from_scale_rotation_translation(Vec3::from_array(edit.scale) * signs,
        Quat::from_euler(EulerRot::XYZ, edit.rotation[0], edit.rotation[1], edit.rotation[2]), Vec3::from_array(edit.position))
}

pub fn source_terrain_anchor(source: &TerrainData, chunk: u32) -> Option<Vec3> {
    let chunk = source.chunks.get(chunk as usize).filter(|c| !c.extra)?;
    Some(Vec3::new(chunk.min[0] * 0.5 + chunk.max[0] * 0.5, chunk.min[1], chunk.min[2] * 0.5 + chunk.max[2] * 0.5))
}

fn refresh_bounds(terrain: &mut TerrainData) {
    let mut world_min = Vec3::splat(f32::INFINITY);
    let mut world_max = Vec3::splat(f32::NEG_INFINITY);
    for chunk in &mut terrain.chunks {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for &index in terrain.indices.get(chunk.index_start as usize..chunk.index_start as usize + chunk.index_count as usize).unwrap_or_default() {
            let start = index as usize * TERRAIN_STRIDE;
            if let Some(vertex) = terrain.vertices.get(start..start + TERRAIN_STRIDE) {
                let p = baked_position(vertex); lo = lo.min(p); hi = hi.max(p);
            }
        }
        if lo.is_finite() && hi.is_finite() {
            chunk.min = lo.to_array(); chunk.max = hi.to_array();
            world_min = world_min.min(lo); world_max = world_max.max(hi);
        }
    }
    if world_min.is_finite() && world_max.is_finite() { terrain.bounds_min = world_min.to_array(); terrain.bounds_max = world_max.to_array(); }
}

pub fn source_terrain_transform(source: &TerrainData, edit: &OriginalEdit) -> Option<Mat4> {
    let OriginalTarget::TerrainChunk(chunk) = edit.target else { return None };
    let anchor = source_terrain_anchor(source, chunk)?;
    let scale = Vec3::from_array(edit.scale);
    let rotation = Vec3::from_array(edit.rotation);
    let position = Vec3::from_array(edit.position);
    if !scale.is_finite() || scale.min_element() <= 0.0 || !rotation.is_finite() || !position.is_finite() { return None; }
    let matrix = Mat4::from_scale_rotation_translation(scale, Quat::from_euler(EulerRot::XYZ, rotation.x, rotation.y, rotation.z), position)
        * Mat4::from_translation(-anchor);
    matrix.is_finite().then_some(matrix)
}

/// Apply absolute chunk TRS, then replay world-space sculpting. No source bytes are mutated.
/// Each chunk gets private vertices, so a shared border never moves its neighbour.
/// Deleted chunks keep their ID/table row but have no indices in any draw or collision pass.
pub fn edit_source_terrain(source: &TerrainData, stamps: &[TerrainStamp], edits: &[OriginalEdit]) -> TerrainData {
    let mut result = source.clone();
    if !edits.iter().any(|edit| matches!(edit.target, OriginalTarget::TerrainChunk(_))) {
        if let std::borrow::Cow::Owned(vertices) = deform_terrain(source, stamps) {
            result.vertices = vertices;
            for material in &mut result.materials {
                for (i, (normal, vertex)) in material.normals.chunks_exact_mut(4).zip(result.vertices.chunks_exact(TERRAIN_STRIDE)).enumerate() {
                    let start = i * TERRAIN_STRIDE;
                    if source.vertices[start..start + 15] != vertex[..15] { normal[..3].copy_from_slice(&vertex[12..15]); }
                }
            }
        }
        if !stamps.is_empty() { refresh_bounds(&mut result); }
        return result;
    }
    result.vertices.clear();
    result.indices.clear();
    let mut source_vertices = Vec::new();
    let mut normal_matrices = Vec::new();
    let membership: Vec<HashMap<[u32; 3], usize>> = source.materials.iter().map(|m| {
        let mut triangles = HashMap::new();
        for tri in m.indices.chunks_exact(3) { *triangles.entry([tri[0], tri[1], tri[2]]).or_insert(0) += 1; }
        triangles
    }).collect();
    let mut remaining = membership;
    let mut material_indices: BTreeMap<u8, Vec<u32>> = source.materials.iter().map(|m| (m.material, Vec::new())).collect();
    let mut world_min = Vec3::splat(f32::INFINITY);
    let mut world_max = Vec3::splat(f32::NEG_INFINITY);
    for (id, chunk) in source.chunks.iter().enumerate() {
        let edit = edits.iter().rev().find(|e| e.target == OriginalTarget::TerrainChunk(id as u32));
        let matrix = edit.and_then(|e| source_terrain_transform(source, e)).unwrap_or(Mat4::IDENTITY);
        let normal_matrix = Mat3::from_mat4(matrix).inverse().transpose();
        let output = &mut result.chunks[id];
        output.index_start = result.indices.len() as u32;
        output.index_count = 0;
        if !chunk.extra && edit.is_some_and(|e| e.deleted) {
            for tri in chunk_indices(source, chunk).chunks_exact(3) {
                for triangles in &mut remaining {
                    if let Some(count) = triangles.get_mut(&[tri[0], tri[1], tri[2]]) { *count = count.saturating_sub(1); }
                }
            }
            continue;
        }
        let mut remap = HashMap::new();
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for tri in chunk_indices(source, chunk).chunks_exact(3) {
            if tri.iter().any(|&i| baked_vertex(source, i).is_none()) { continue; }
            let mut mapped = [0; 3];

            for (slot, &index) in tri.iter().enumerate() {
                mapped[slot] = *remap.entry(index).or_insert_with(|| {
                    let start = index as usize * TERRAIN_STRIDE;
                    let mut vertex = source.vertices[start..start + TERRAIN_STRIDE].to_vec();
                    let point = matrix.transform_point3(baked_position(&vertex));
                    for (bytes, value) in vertex[..12].chunks_exact_mut(4).zip(point.to_array()) { bytes.copy_from_slice(&value.to_le_bytes()); }
                    if matrix != Mat4::IDENTITY {
                        let normal = (normal_matrix * Vec3::from_array([vertex[12], vertex[13], vertex[14]].map(|v| v as i8 as f32))).normalize_or_zero();
                        for (channel, value) in vertex[12..15].iter_mut().zip(normal.to_array()) { *channel = (value * 127.0).round() as i8 as u8; }
                    }
                    lo = lo.min(point); hi = hi.max(point);
                    let new_index = source_vertices.len() as u32;
                    source_vertices.push(index);
                    normal_matrices.push(normal_matrix);
                    result.vertices.extend_from_slice(&vertex);
                    new_index
                });
            }
            result.indices.extend_from_slice(&mapped);
            for (material, triangles) in source.materials.iter().zip(&mut remaining) {
                if let Some(count) = triangles.get_mut(&[tri[0], tri[1], tri[2]]) {
                    if *count > 0 {
                        *count -= 1;
                        material_indices.get_mut(&material.material).unwrap().extend_from_slice(&mapped);
                    }
                }
            }
        }
        output.index_count = result.indices.len() as u32 - output.index_start;
        if output.index_count > 0 {
            output.min = lo.to_array(); output.max = hi.to_array();
            world_min = world_min.min(lo); world_max = world_max.max(hi);
        }
    }
    result.vertex_count = source_vertices.len() as u32;
    result.materials = source.materials.iter().map(|material| {
        let normals = source_vertices.iter().enumerate().flat_map(|(i, &original)| {
            let mut normal = [0; 4];
            if let Some(bytes) = material.normals.get(original as usize * 4..original as usize * 4 + 4) { normal.copy_from_slice(bytes); }
            if normal_matrices[i] != Mat3::IDENTITY {
                let n = (normal_matrices[i] * Vec3::from_array([normal[0], normal[1], normal[2]].map(|v| v as i8 as f32))).normalize_or_zero();
                for (channel, value) in normal[..3].iter_mut().zip(n.to_array()) { *channel = (value * 127.0).round() as i8 as u8; }
            }
            normal
        }).collect();
        TerrainMaterialDraw { material: material.material, indices: material_indices.remove(&material.material).unwrap_or_default(), normals }
    }).collect();
    if world_min.is_finite() && world_max.is_finite() { result.bounds_min = world_min.to_array(); result.bounds_max = world_max.to_array(); }
    if !stamps.is_empty() {
        let before = result.vertices.clone();
        result.vertices = deform_terrain(&result, stamps).into_owned();
        for material in &mut result.materials {
            for (i, normal) in material.normals.chunks_exact_mut(4).enumerate() {
                let start = i * TERRAIN_STRIDE;
                if before[start..start + 15] != result.vertices[start..start + 15] {
                    normal[..3].copy_from_slice(&result.vertices[start + 12..start + 15]);
                }
            }
        }
        refresh_bounds(&mut result);
    }
    result
}


/// Move existing plant roots with their supporting source triangle and preserve packed lighting.
/// GrassBlade's stock shader keeps blade facing upright; roots still follow full chunk TRS.
pub fn edit_source_vegetation(source: &TerrainData, effective: &TerrainData, data: &crate::payload::VegetationData, stamps: &[TerrainStamp], edits: &[OriginalEdit]) -> crate::payload::VegetationData {
    use crate::payload::VegetationTile;
    if stamps.is_empty() && !edits.iter().any(|e| matches!(e.target, OriginalTarget::TerrainChunk(_))) { return data.clone(); }
    // Fine support buckets avoid testing every blade vertex against an entire 24 m render tile.
    const SUPPORT_CELL: f32 = 2.0;
    let mut grid: HashMap<[i32; 2], Vec<(u32, usize, [u32; 3])>> = HashMap::new();
    for tile in &data.tiles {
        for (bytes, stride) in [(&tile.grass, 24), (&tile.flowers, 44)] {
            for vertex in bytes.chunks_exact(stride) {
                let p = baked_position(vertex);
                grid.entry([(p.x / SUPPORT_CELL).floor() as i32, (p.z / SUPPORT_CELL).floor() as i32]).or_default();
            }
        }
    }
    if grid.is_empty() { return data.clone(); }
    let occupied: Vec<_> = grid.keys().copied().collect();
    for (id, chunk) in source.chunks.iter().enumerate().filter(|(_, c)| !c.extra) {
        for (ordinal, tri) in chunk_indices(source, chunk).chunks_exact(3).enumerate() {
            let indices = [tri[0], tri[1], tri[2]];
            let [Some(a), Some(b), Some(c)] = indices.map(|i| baked_vertex(source, i).map(baked_position)) else { continue };
            let lo = a.min(b).min(c); let hi = a.max(b).max(c);
            if !lo.is_finite() || !hi.is_finite() { continue; }
            let cells_x = ((hi.x / SUPPORT_CELL).floor() as i64 - (lo.x / SUPPORT_CELL).floor() as i64).saturating_add(1);
            let cells_z = ((hi.z / SUPPORT_CELL).floor() as i64 - (lo.z / SUPPORT_CELL).floor() as i64).saturating_add(1);
            let min = [(lo.x / SUPPORT_CELL).floor() as i32, (lo.z / SUPPORT_CELL).floor() as i32];
            let max = [(hi.x / SUPPORT_CELL).floor() as i32, (hi.z / SUPPORT_CELL).floor() as i32];
            if cells_x.saturating_mul(cells_z) > occupied.len() as i64 {
                for &key in &occupied {
                    if key[0] >= min[0] && key[0] <= max[0] && key[1] >= min[1] && key[1] <= max[1] {
                        grid.get_mut(&key).unwrap().push((id as u32, ordinal, indices));
                    }
                }
            } else {
                for x in min[0]..=max[0] {
                    for z in min[1]..=max[1] {
                        if let Some(cell) = grid.get_mut(&[x, z]) { cell.push((id as u32, ordinal, indices)); }
                    }
                }
            }
        }
    }
    let mut tiles = BTreeMap::<[i32; 2], VegetationTile>::new();
    for tile in &data.tiles {
        for (bytes, stride, flower) in [(&tile.grass, 24, false), (&tile.flowers, 44, true)] {
            for original in bytes.chunks_exact(stride) {
                let p = baked_position(original);
                let key = [(p.x / SUPPORT_CELL).floor() as i32, (p.z / SUPPORT_CELL).floor() as i32];
                let mut support = None;
                let mut nearest = 1.0_f32;
                for &(id, ordinal, indices) in grid.get(&key).into_iter().flatten() {
                    let [a, b, c] = indices.map(|i| baked_position(baked_vertex(source, i).unwrap()));
                    let edge = b - a; let other = c - a; let delta = p - a;
                    let det = edge.x * other.z - edge.z * other.x;
                    if det.abs() < 1e-8 { continue; }
                    let u = (delta.x * other.z - delta.z * other.x) / det;
                    let v = (edge.x * delta.z - edge.z * delta.x) / det;
                    if u < -1e-4 || v < -1e-4 || u + v > 1.0001 { continue; }
                    let base = a + edge * u + other * v;
                    let distance = (base.y - p.y).abs();
                    if distance < nearest { nearest = distance; support = Some((id, ordinal, u, v, base)); }
                }
                let mut vertex = original.to_vec();
                let mut point = p;
                if let Some((id, ordinal, u, v, base)) = support {
                    let edit = edits.iter().rev().find(|e| e.target == OriginalTarget::TerrainChunk(id));
                    if edit.is_some_and(|e| e.deleted) { continue; }
                    let matrix = edit.and_then(|e| source_terrain_transform(source, e)).unwrap_or(Mat4::IDENTITY);
                    let chunk = &effective.chunks[id as usize];
                    let start = chunk.index_start as usize + ordinal * 3;
                    let Some(indices) = effective.indices.get(start..start + 3) else { continue };
                    let [a, b, c] = [indices[0], indices[1], indices[2]].map(|i| baked_position(baked_vertex(effective, i).unwrap()));
                    point = a + (b - a) * u + (c - a) * v + matrix.transform_vector3(p - base);
                    if flower && (matrix != Mat4::IDENTITY || !stamps.is_empty()) {
                        let normal = if stamps.is_empty() {
                            let normal = Vec3::from_array([vertex[32], vertex[33], vertex[34]].map(|n| n as i8 as f32));
                            (Mat3::from_mat4(matrix).inverse().transpose() * normal).normalize_or_zero()
                        } else {
                            let normals = [indices[0], indices[1], indices[2]].map(|i| {
                                let v = baked_vertex(effective, i).unwrap();
                                Vec3::from_array([v[12], v[13], v[14]].map(|n| n as i8 as f32))
                            });
                            (normals[0] * (1.0 - u - v) + normals[1] * u + normals[2] * v).normalize_or_zero()
                        };
                        for (channel, value) in vertex[32..35].iter_mut().zip(normal.to_array()) { *channel = (value * 127.0).round() as i8 as u8; }
                    }
                }
                for (bytes, value) in vertex[..12].chunks_exact_mut(4).zip(point.to_array()) { bytes.copy_from_slice(&value.to_le_bytes()); }
                let key = [(point.x / 24.0).floor() as i32, (point.z / 24.0).floor() as i32];
                let tile = tiles.entry(key).or_insert_with(|| VegetationTile { min: point.to_array(), max: point.to_array(), grass: Vec::new(), flowers: Vec::new() });
                tile.min = Vec3::from_array(tile.min).min(point).to_array(); tile.max = Vec3::from_array(tile.max).max(point).to_array();
                if flower { tile.flowers.extend(vertex); } else { tile.grass.extend(vertex); }
            }
        }
    }
    crate::payload::VegetationData { tiles: tiles.into_values().collect(), flower_patches: data.flower_patches, wind_regions: data.wind_regions.clone(), patches: data.patches.clone() }
}

/// Two-sided exact triangle ray hit. Returns stable source chunk index and ray parameter t.
/// Pass the overlaid TerrainData so selection, rendering and collision use the same surface.
pub fn pick_source_terrain(terrain: &TerrainData, origin: Vec3, dir: Vec3) -> Option<(u32, f32)> {
    if !origin.is_finite() || !dir.is_finite() || dir.length_squared() < 1e-12 { return None; }
    let mut hit = None;
    for (id, chunk) in terrain.chunks.iter().enumerate().filter(|(_, c)| !c.extra) {
        let lo = Vec3::from_array(chunk.min) - Vec3::splat(0.001);
        let hi = Vec3::from_array(chunk.max) + Vec3::splat(0.001);
        let mut near = 0.0_f32;
        let mut far = hit.map_or(f32::INFINITY, |(_, t)| t);
        for axis in 0..3 {
            if dir[axis].abs() < 1e-12 {
                if origin[axis] < lo[axis] || origin[axis] > hi[axis] { far = -1.0; break; }
            } else {
                let a = (lo[axis] - origin[axis]) / dir[axis];
                let b = (hi[axis] - origin[axis]) / dir[axis];
                near = near.max(a.min(b)); far = far.min(a.max(b));
            }
        }
        if far < near { continue; }
        for tri in chunk_indices(terrain, chunk).chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] = [tri[0], tri[1], tri[2]].map(|i| baked_vertex(terrain, i).map(baked_position)) else { continue };
            let edge = b - a; let other = c - a;
            let cross = dir.cross(other); let det = edge.dot(cross);
            if det.abs() < 1e-8 { continue; }
            let offset = origin - a; let u = offset.dot(cross) / det;
            if !(0.0..=1.0).contains(&u) { continue; }
            let q = offset.cross(edge); let v = dir.dot(q) / det;
            if v < 0.0 || u + v > 1.0 { continue; }
            let t = other.dot(q) / det;
            if t.is_finite() && t >= 0.0 && hit.is_none_or(|(_, nearest)| t < nearest) { hit = Some((id as u32, t)); }
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::ChunkBounds;
    #[test]
    fn moving_mirrored_source_keeps_handedness() {
        let rotation = Quat::from_euler(EulerRot::XYZ, 0.2, -0.4, 0.6);
        let source = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 4.0), rotation, Vec3::new(1.0, 2.0, 3.0));
        let (scale, rotation, _) = source.to_scale_rotation_translation();
        let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
        let edit = OriginalEdit { target: OriginalTarget::Instance(0), position: [5.0, 6.0, 7.0], rotation: [x, y, z], scale: scale.abs().to_array(), deleted: false };
        let actual = source_instance_transform(&source.to_cols_array(), &edit);
        for point in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z] {
            let expected = source.transform_point3(point) + Vec3::splat(4.0);
            assert!((actual.transform_point3(point) - expected).length() < 0.0001);
        }
        assert!(actual.determinant() < 0.0);
    }
    fn terrain() -> TerrainData {
        let points = [[0.0_f32, 0.0, 0.0], [0.0, 0.0, 2.0], [2.0, 0.0, 0.0], [2.0, 0.0, 2.0]];
        let mut vertices = vec![37; 4 * TERRAIN_STRIDE];
        for (vertex, point) in vertices.chunks_exact_mut(TERRAIN_STRIDE).zip(points) {
            for (bytes, axis) in vertex[..12].chunks_exact_mut(4).zip(point) { bytes.copy_from_slice(&axis.to_le_bytes()); }
            vertex[12..16].copy_from_slice(&[0, 127, 0, 73]);
            vertex[16..24].copy_from_slice(&[1, 1, 1, 1, 255, 0, 0, 0]);
        }
        TerrainData { vertex_count: 4, vertices, indices: vec![0, 1, 2, 2, 1, 3],
            chunks: vec![ChunkBounds { index_start: 0, index_count: 3, min: [0.0; 3], max: [2.0, 0.0, 2.0], extra: false },
                ChunkBounds { index_start: 3, index_count: 3, min: [0.0; 3], max: [2.0, 0.0, 2.0], extra: false }],
            materials: vec![TerrainMaterialDraw { material: 1, indices: vec![0, 1, 2], normals: [127, 0, 0, 89].repeat(4) },
                TerrainMaterialDraw { material: 2, indices: vec![2, 1, 3], normals: [0, 0, 127, 91].repeat(4) }],
            ..Default::default() }
    }
    fn moved(source: &TerrainData) -> OriginalEdit {
        OriginalEdit { target: OriginalTarget::TerrainChunk(0), position: (source_terrain_anchor(source, 0).unwrap() + Vec3::new(10.0, 3.0, 0.0)).to_array(), rotation: [0.0; 3], scale: [1.0; 3], deleted: false }
    }
    #[test]
    fn move_delete_restore_preserves_shared_neighbour_and_authored_materials() {
        let source = terrain(); let edit = moved(&source);
        let output = edit_source_terrain(&source, &[], &[edit.clone()]);
        assert_eq!(pick_source_terrain(&output, Vec3::new(10.25, 10.0, 0.25), -Vec3::Y), Some((0, 7.0)));
        assert_eq!(pick_source_terrain(&output, Vec3::new(1.75, 10.0, 1.75), -Vec3::Y), Some((1, 10.0)));
        assert!(pick_source_terrain(&output, Vec3::new(0.25, 10.0, 0.25), -Vec3::Y).is_none());
        assert_eq!(output.materials[0].indices, output.indices[..3]);
        assert_eq!(output.materials[1].indices, output.indices[3..]);
        assert_eq!(&output.materials[0].normals[..4], &[127, 0, 0, 89]);
        for (new, old) in output.vertices.chunks_exact(TERRAIN_STRIDE).zip([0, 1, 2, 2, 1, 3]) {
            assert_eq!(&new[15..], &source.vertices[old * TERRAIN_STRIDE + 15..(old + 1) * TERRAIN_STRIDE]);
        }
        let deleted = edit_source_terrain(&source, &[], &[OriginalEdit { deleted: true, ..edit }]);
        assert_eq!(deleted.chunks[0].index_count, 0);
        assert_eq!(deleted.materials[0].indices.len(), 0);
        assert_eq!((0..deleted.chunks.len() as u32).flat_map(|id| crate::terrain_edits::terrain_copy_indices(&deleted, id)).count(), 1);
        assert!(pick_source_terrain(&deleted, Vec3::new(0.25, 10.0, 0.25), -Vec3::Y).is_none());
        let restored = edit_source_terrain(&source, &[], &[]);
        assert_eq!(restored.vertices, source.vertices); assert_eq!(restored.indices, source.indices);
        assert_eq!(restored.materials[0].normals, source.materials[0].normals);
    }
    #[test]
    fn rotation_transforms_each_material_normal_and_preserves_baked_w() {
        let source = terrain();
        let edit = OriginalEdit { rotation: [0.0, std::f32::consts::FRAC_PI_2, 0.0], scale: [2.0, 1.0, 3.0], ..moved(&source) };
        let output = edit_source_terrain(&source, &[], &[edit]);
        let normal = &output.materials[0].normals[..4];
        assert!(normal[0] as i8 <= 1 && normal[0] as i8 >= -1);
        assert_eq!(normal[2] as i8, -127); assert_eq!(normal[3], 89);
        assert_eq!(&output.materials[1].normals[3 * 4..4 * 4], &[0, 0, 127, 91]);
    }
    #[test]
    fn sculpt_targets_moved_world_space_and_plants_follow_delete_restore() {
        let source = terrain(); let edit = moved(&source);
        let stamp = TerrainStamp { smooth: 0.0,  center: [10.0, 3.0, 0.0], radius: 2.0, height: 2.0, slope: [0.0; 2], flatten: 0.0 };
        let output = edit_source_terrain(&source, &[stamp], &[edit.clone()]);
        assert_eq!(baked_position(&output.vertices).y, 5.0);
        let mut root = vec![71; 24];
        for (bytes, axis) in root[..12].chunks_exact_mut(4).zip([0.25_f32, 0.0, 0.25]) { bytes.copy_from_slice(&axis.to_le_bytes()); }
        let data = crate::payload::VegetationData { tiles: vec![crate::payload::VegetationTile { min: [0.0; 3], max: [2.0; 3], grass: root.clone(), flowers: Vec::new() }], ..Default::default() };
        let plants = edit_source_vegetation(&source, &output, &data, &[stamp], &[edit.clone()]);
        let p = baked_position(&plants.tiles[0].grass); assert_eq!(p.x, 10.25); assert!(p.y > 3.0);
        assert_eq!(&plants.tiles[0].grass[12..], &root[12..]);
        let deleted = [OriginalEdit { deleted: true, ..edit }];
        let output = edit_source_terrain(&source, &[], &deleted);
        assert!(edit_source_vegetation(&source, &output, &data, &[], &deleted).tiles.is_empty());
        assert_eq!(edit_source_vegetation(&source, &source, &data, &[], &[]).tiles[0].grass, root);
    }
}

