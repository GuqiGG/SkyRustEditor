//! A sparse implicit clay volume, emitted in the original terrain vertex layout.

use std::collections::{BTreeMap, HashMap};

use glam::{IVec3, Vec3};
use sky_core::scene_edits::{ClayShape, ClayStamp};
use sky_formats::baked::TERRAIN_STRIDE;

use super::{baked_position, baked_vertex, chunk_indices};
use crate::clouds::CLOUD_MATERIAL;
use crate::payload::TerrainData;

#[derive(Debug, Default)]
pub struct TerrainClayMesh {
    pub(crate) vertices: Vec<u8>,
    pub(crate) indices: Vec<u32>,
    pub(crate) materials: BTreeMap<u8, Vec<u32>>,
}

impl TerrainClayMesh {
    /// Interleaved GEO0 vertices and global triangle indices used by the editor.
    pub fn baked_geometry(&self) -> (&[u8], &[u32]) {
        (&self.vertices, &self.indices)
    }

    /// Uses the exact vertex stream and triangle order submitted to the depth pass.
    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.indices.chunks_exact(3).map(|tri| {
            std::array::from_fn(|i| {
                let at = tri[i] as usize * TERRAIN_STRIDE;
                baked_position(&self.vertices[at..at + TERRAIN_STRIDE])
            })
        })
    }

    pub(crate) fn normals(&self, material: u8) -> Vec<u8> {
        self.vertices.chunks_exact(TERRAIN_STRIDE).flat_map(|v| {
            let weight: u32 = (0..4).filter(|&i| v[16 + i] == material)
                .map(|i| u32::from(v[20 + i])).sum();
            [v[12], v[13], v[14], ((weight as f32 / 255.0 * 2.0 - 1.0) * 127.0).round() as i8 as u8]
        }).collect()
    }

    fn add_triangle(&mut self, tri: [u32; 3]) {
        self.indices.extend(tri);
        let mut seen = [false; 256];
        for index in tri {
            let at = index as usize * TERRAIN_STRIDE;
            for (i, &weight) in self.vertices[at + 20..at + 24].iter().enumerate() {
                let mat = self.vertices[at + 16 + i];
                if weight != 0 && !seen[mat as usize] {
                    seen[mat as usize] = true;
                    self.materials.entry(mat).or_default().extend(tri);
                }
            }
        }
    }
}

struct Dab {
    center: Vec3,
    size: Vec3,
    subtract: bool,
    shape: ClayShape,
    inputs: Option<BakedInputs>,
}

impl Dab {
    fn intersects(&self, other: &Self) -> bool {
        // Include the falloff so separately meshed groups cannot blend across a seam.
        (self.center - other.center).abs().cmple((self.size + other.size) * 1.5).all()
    }

    fn field(&self, p: Vec3) -> f32 {
        let q = (p - self.center) / self.size;
        let distance = match self.shape {
            ClayShape::Round => q.length() - 1.0,
            ClayShape::Plateau => { let a = q.abs() - Vec3::new(0.8, 0.65, 0.8); a.max(Vec3::ZERO).length() + a.max_element().min(0.0) - 0.15 },
            ClayShape::Ridge => Vec3::new(q.x, q.y, q.z * 2.4).length() - 1.0,
            ClayShape::Dune => { let tilted = Vec3::new(q.x, q.y + q.x * 0.3, q.z * 1.25); tilted.length() - 0.85 },
        };
        distance * self.size.min_element()
    }
}

pub fn is_grass_material(id: u8) -> bool { (48..=51).contains(&id) }

pub fn grass_sample_position(source: &TerrainData) -> Option<Vec3> {
    source.chunks.iter().filter(|chunk| !chunk.extra).find_map(|chunk| {
        chunk_indices(source, chunk).iter().filter_map(|&i| baked_vertex(source, i)).find_map(|v| {
            (0..4).any(|i| v[20 + i] > 0 && is_grass_material(v[16 + i])).then(|| baked_position(v))
        })
    })
}

/// Retains the extracted mesh of each unchanged connected clay component.
/// Baked material/light samples are part of the key, so source edits invalidate
/// precisely the components whose generated vertices would change.
#[derive(Default)]
pub struct TerrainClayCache {
    groups: HashMap<Vec<u32>, TerrainClayMesh>,
    #[cfg(test)]
    rebuilt_groups: usize,
}

impl TerrainClayCache {
    pub fn build(&mut self, source: &TerrainData, stamps: &[ClayStamp]) -> TerrainClayMesh {
        let dabs = clay_dabs(source, stamps);
        let mut previous = std::mem::take(&mut self.groups);
        let mut mesh = TerrainClayMesh::default();
        for component in clay_components(&dabs) {
            let group: Vec<_> = component.into_iter().map(|i| &dabs[i]).collect();
            if !group.iter().any(|d| !d.subtract) { continue; }
            let key = clay_group_key(&group);
            let part = previous.remove(&key).unwrap_or_else(|| {
                #[cfg(test)]
                { self.rebuilt_groups += 1; }
                let mut part = TerrainClayMesh::default();
                extract(&mut part, &group);
                part
            });
            let base = (mesh.vertices.len() / TERRAIN_STRIDE) as u32;
            mesh.vertices.extend_from_slice(&part.vertices);
            mesh.indices.extend(part.indices.iter().map(|i| i + base));
            for (&material, indices) in &part.materials {
                mesh.materials.entry(material).or_default().extend(indices.iter().map(|i| i + base));
            }
            self.groups.insert(key, part);
        }
        mesh
    }
}

fn clay_group_key(group: &[&Dab]) -> Vec<u32> {
    let mut key = Vec::new();
    for dab in group {
        key.extend(dab.center.to_array().map(f32::to_bits));
        key.extend(dab.size.to_array().map(f32::to_bits));
        key.push(dab.shape as u32);
        key.push(u32::from(dab.subtract));
        if let Some(inputs) = &dab.inputs {
            key.push(1);
            key.extend(inputs.lights.map(f32::to_bits));
            key.push(inputs.weights.len() as u32);
            for &(material, weight) in &inputs.weights {
                key.extend([u32::from(material), weight.to_bits()]);
            }
        } else {
            key.push(0);
        }
    }
    key
}

pub fn build_terrain_clay(source: &TerrainData, stamps: &[ClayStamp]) -> TerrainClayMesh {
    let dabs = clay_dabs(source, stamps);
    let mut mesh = TerrainClayMesh::default();
    for component in clay_components(&dabs) {
        let group: Vec<_> = component.into_iter().map(|i| &dabs[i]).collect();
        if group.iter().any(|d| !d.subtract) { extract(&mut mesh, &group); }
    }
    mesh
}

fn clay_dabs(source: &TerrainData, stamps: &[ClayStamp]) -> Vec<Dab> {
    let mut dabs = Vec::new();
    for stamp in stamps {
        let center = Vec3::from(stamp.center);
        if !center.is_finite() || center.abs().max_element() > 1.0e6
            || !(0.25..=32.0).contains(&stamp.radius) || !(0.1..=32.0).contains(&stamp.height)
        {
            continue;
        }
        let inputs = if stamp.subtract { None } else { sample_baked(source, center, stamp.grass) };
        if stamp.subtract || inputs.is_some() {
            dabs.push(Dab { shape: stamp.shape, center, size: Vec3::new(stamp.radius, stamp.height, stamp.radius), subtract: stamp.subtract, inputs });
        }
    }

    dabs
}

fn clay_components(dabs: &[Dab]) -> Vec<Vec<usize>> {
    let mut components = Vec::new();
    let mut grouped = vec![false; dabs.len()];
    for first in 0..dabs.len() {
        if grouped[first] { continue; }
        grouped[first] = true;
        let mut component = vec![first];
        let mut next = 0;
        while next < component.len() {
            for (i, dab) in dabs.iter().enumerate() {
                if !grouped[i] && dabs[component[next]].intersects(dab) {
                    grouped[i] = true;
                    component.push(i);
                }
            }
            next += 1;
        }
        component.sort_unstable(); // A later positive dab can refill a cut.
        components.push(component);
    }
    components
}

const TILE: i32 = 8;
// shortcut: use a coarser lattice for unusually large edits, upgrade to adaptive meshing if fine detail must survive there.
const MAX_TILES: usize = 1024;
const CORNERS: [IVec3; 8] = [
    IVec3::ZERO, IVec3::X, IVec3::Y, IVec3::new(1, 1, 0),
    IVec3::Z, IVec3::new(1, 0, 1), IVec3::new(0, 1, 1), IVec3::ONE,
];
// Consistent diagonals on shared cube faces keep adjoining cells watertight.
const TETS: [[usize; 4]; 6] = [[0, 1, 3, 7], [0, 3, 2, 7], [0, 2, 6, 7], [0, 6, 4, 7], [0, 4, 5, 7], [0, 5, 1, 7]];

fn extract(mesh: &mut TerrainClayMesh, group: &[&Dab]) {
    let origin = group[0].center;
    let min_size = group.iter().map(|d| d.size).fold(Vec3::splat(f32::INFINITY), Vec3::min);
    let smooth = min_size.min_element() * 0.3;
    let mut step = (min_size / 8.0).max(Vec3::splat(0.125));
    let tiles = loop {
        if let Some(tiles) = active_tiles(group, origin, step, smooth) { break tiles; }
        step *= 1.5;
    };

    let position = |grid: IVec3| origin + grid.as_vec3() * step;
    let mut edges = HashMap::new();
    for (tile, dabs) in tiles {
        let base = IVec3::from_array(tile) * TILE;
        let mut samples = [0.0; ((TILE + 1) * (TILE + 1) * (TILE + 1)) as usize];
        let index = |p: IVec3| (p.x + (TILE + 1) * (p.y + (TILE + 1) * p.z)) as usize;
        for local in grid_box(IVec3::ZERO, IVec3::splat(TILE)) {
            let value = field(position(base + local), &dabs, smooth);
            // Keep a zero crossing just off the lattice vertex to avoid degenerate triangles.
            samples[index(local)] = if value.abs() < 1e-5 { 1e-5 } else { value };
        }
        for local in grid_box(IVec3::ZERO, IVec3::splat(TILE - 1)) {
            let values = CORNERS.map(|offset| samples[index(local + offset)]);
            if values.iter().all(|v| *v >= 0.0) || values.iter().all(|v| *v < 0.0) { continue; }
            let grid = CORNERS.map(|offset| base + local + offset);
            for tet in TETS {
                // Partition into the negative and positive sides of the isosurface.
                let mut order = tet;
                order.sort_by_key(|&i| values[i] >= 0.0);
                let inside = order.iter().take_while(|&&i| values[i] < 0.0).count();
                if inside == 0 || inside == 4 { continue; }
                let [a, b, c, d] = order;
                let outward = (grid[order[inside]] - grid[a]).as_vec3() * step;
                let mut crossing = |i: usize, j: usize| {
                    let (i, j) = if grid[i].to_array() < grid[j].to_array() { (i, j) } else { (j, i) };
                    let t = values[i] / (values[i] - values[j]);
                    let key = (grid[i], grid[j]);
                    let p = position(grid[i]) + (grid[j] - grid[i]).as_vec3() * (step * t);
                    let id = *edges.entry(key).or_insert_with(|| {
                        let epsilon = step * 0.1;
                        let derivative = |axis| {
                            let delta = Vec3::AXES[axis] * epsilon[axis];
                            (field(p + delta, &dabs, smooth) - field(p - delta, &dabs, smooth)) / epsilon[axis]
                        };
                        let normal = Vec3::new(derivative(0), derivative(1), derivative(2)).normalize_or_zero();
                        write_vertex(mesh, p, normal, group)
                    });
                    (id, p)
                };
                let emit = |mesh: &mut TerrainClayMesh, a: (u32, Vec3), b: (u32, Vec3), c: (u32, Vec3)| {
                    let face = (b.1 - a.1).cross(c.1 - a.1);
                    if face.length_squared() == 0.0 { return; }
                    if face.dot(outward) < 0.0 {
                        mesh.add_triangle([a.0, c.0, b.0]);
                    } else {
                        mesh.add_triangle([a.0, b.0, c.0]);
                    }
                };
                match inside {
                    1 => {
                        let (ab, ac, ad) = (crossing(a, b), crossing(a, c), crossing(a, d));
                        emit(mesh, ab, ac, ad);
                    }
                    2 => {
                        let (ac, ad, bc, bd) = (crossing(a, c), crossing(a, d), crossing(b, c), crossing(b, d));
                        emit(mesh, ac, ad, bd);
                        emit(mesh, ac, bd, bc);
                    }
                    _ => {
                        let (ad, bd, cd) = (crossing(a, d), crossing(b, d), crossing(c, d));
                        emit(mesh, ad, bd, cd);
                    }
                }
            }
        }
    }
}

fn grid_box(lo: IVec3, hi: IVec3) -> impl Iterator<Item = IVec3> {
    (lo.z..=hi.z).flat_map(move |z| (lo.y..=hi.y).flat_map(move |y| (lo.x..=hi.x).map(move |x| IVec3::new(x, y, z))))
}

fn active_tiles<'a>(group: &[&'a Dab], origin: Vec3, step: Vec3, smooth: f32) -> Option<BTreeMap<[i32; 3], Vec<&'a Dab>>> {
    let tile_size = step * TILE as f32;
    let tiles_for = |dab: &Dab| {
        // At min-distance > smooth, an operation has no influence on a zero crossing.
        let extent = dab.size * (1.0 + smooth * 2.0 / dab.size.min_element()) + step;
        let delta = dab.center - origin;
        grid_box(((delta - extent) / tile_size).floor().as_ivec3(), ((delta + extent) / tile_size).floor().as_ivec3())
    };
    let mut tiles = BTreeMap::new();
    for dab in group.iter().filter(|d| !d.subtract) {
        for key in tiles_for(dab) {
            tiles.entry(key.to_array()).or_insert_with(Vec::new);
            if tiles.len() > MAX_TILES { return None; }
        }
    }
    for &dab in group {
        let extent = dab.size * (1.0 + smooth * 2.0 / dab.size.min_element()) + step;
        let delta = dab.center - origin;
        for (&key, candidates) in &mut tiles {
            let min = IVec3::from_array(key).as_vec3() * tile_size;
            if (min - delta).cmple(extent).all() && (delta - min - tile_size).cmple(extent).all() {
                candidates.push(dab);
            }
        }
    }
    Some(tiles)
}

fn field(p: Vec3, dabs: &[&Dab], smooth: f32) -> f32 {
    let blend = |a: f32, b: f32| {
        let h = (smooth - (a - b).abs()).max(0.0) / smooth;
        a.min(b) - h * h * smooth * 0.25
    };
    let mut result = smooth;
    for dab in dabs {
        let value = dab.field(p);
        if value >= smooth * 2.0 { continue; }
        result = (if dab.subtract { -blend(-result, value) } else { blend(result, value) }).clamp(-smooth, smooth);
    }
    result
}

#[derive(Default)]
struct BakedInputs {
    lights: [f32; 12],
    weights: Vec<(u8, f32)>,
}

fn sample_baked(source: &TerrainData, p: Vec3, grass: bool) -> Option<BakedInputs> {
    let mut chunks: Vec<_> = source.chunks.iter().filter(|chunk| !chunk.extra).map(|chunk| {
        let delta = (Vec3::from(chunk.min) - p).max(p - Vec3::from(chunk.max)).max(Vec3::ZERO);
        (delta.length_squared(), chunk)
    }).collect();
    chunks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut nearest = None;
    let mut closest_dist = f32::INFINITY;
    for (dist, chunk) in chunks {
        if dist > closest_dist { break; }
        for tri in chunk_indices(source, chunk).chunks_exact(3) {
            let [Some(a), Some(b), Some(c)] = [tri[0], tri[1], tri[2]].map(|i| baked_vertex(source, i)) else { continue };
            let vertices = [a, b, c];
            let accepts = |id| if grass { is_grass_material(id) } else { id != CLOUD_MATERIAL };
            if !vertices.iter().any(|v| (0..4).any(|i| v[20 + i] > 0 && accepts(v[16 + i]))) { continue; }
            let [a, b, c] = vertices.map(baked_position);
            let (dist, bary) = nearest_barycentrics(p, a, b, c);
            if dist < closest_dist {
                let mut sample = BakedInputs::default();
                for (v, mix) in vertices.into_iter().zip(bary.to_array()) {
                    for (light, &channel) in sample.lights.iter_mut().zip(&v[24..]) {
                        *light += mix * f32::from(channel);
                    }
                    for i in 0..4 {
                        let (material, weight) = (v[16 + i], mix * f32::from(v[20 + i]));
                        if accepts(material) && weight > 0.0 { sample.weights.push((material, weight)); }
                    }
                }
                if !sample.weights.is_empty() {
                    closest_dist = dist;
                    nearest = Some(sample);
                }
            }
        }
    }
    nearest
}

fn nearest_barycentrics(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (f32, Vec3) {
    let (ab, ac, d) = (b - a, c - a, p - a);
    let n = ab.cross(ac);
    let n2 = n.length_squared();
    if n2 > 0.0 {
        let v = d.cross(ac).dot(n) / n2;
        let w = ab.cross(d).dot(n) / n2;
        if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
            return (d.dot(n).powi(2) / n2, Vec3::new(1.0 - v - w, v, w));
        }
    }
    [(a, b, Vec3::X, Vec3::Y), (b, c, Vec3::Y, Vec3::Z), (c, a, Vec3::Z, Vec3::X)].into_iter()
        .map(|(start, end, u, v)| {
            let edge = end - start;
            let t = ((p - start).dot(edge) / edge.length_squared().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
            (p.distance_squared(start + edge * t), u.lerp(v, t))
        }).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
}

fn write_vertex(mesh: &mut TerrainClayMesh, p: Vec3, normal: Vec3, group: &[&Dab]) -> u32 {
    let id = (mesh.vertices.len() / TERRAIN_STRIDE) as u32;
    for axis in p.to_array() { mesh.vertices.extend(axis.to_le_bytes()); }
    mesh.vertices.extend(normal.to_array().map(|v| (v * 127.0).round() as i8 as u8));
    mesh.vertices.push(0);
    let mut weights = [0.0; 256];
    let mut lights = [0.0; 12];
    let mut sum = 0.0;
    let mut nearest = None;
    let mut best = f32::INFINITY;
    for dab in group {
        let Some(sample) = &dab.inputs else { continue; };
        let distance = ((p - dab.center) / dab.size).length();
        if distance < best {
            best = distance;
            nearest = Some(sample);
        }
        let mix = (1.5 - distance).max(0.0).powi(2);
        if mix == 0.0 { continue; }
        sum += mix;
        for &(mat, weight) in &sample.weights { weights[mat as usize] += weight * mix; }
        for (light, value) in lights.iter_mut().zip(sample.lights) { *light += value * mix; }
    }
    if sum == 0.0 {
        let sample = nearest.unwrap();
        sum = 1.0;
        for &(mat, weight) in &sample.weights { weights[mat as usize] += weight; }
        lights = sample.lights;
    }
    let mut top = [(0, 0.0f32); 4];
    for (mat, weight) in weights.into_iter().enumerate() {
        if let Some(slot) = top.iter().position(|&(_, w)| weight > w) {
            top[slot..].rotate_right(1);
            top[slot] = (mat as u8, weight);
        }
    }
    let total = top.iter().map(|&(_, w)| f64::from(w)).sum::<f64>();
    let mut packed = top.map(|(_, w)| (f64::from(w) / total * 255.0).floor() as u8);
    packed[0] += 255 - packed.iter().copied().sum::<u8>();
    mesh.vertices.extend(top.map(|(mat, _)| mat));
    mesh.vertices.extend(packed);
    mesh.vertices.extend(lights.map(|value| (value / sum).round() as u8));
    id
}

#[cfg(test)]
mod tests {
    #[test]
    fn ground_shapes_are_distinct_and_cached_by_shape() {
        let terrain = test_terrain();
        let mut cache = TerrainClayCache::default();
        let mut signatures = Vec::new();
        for shape in [ClayShape::Round, ClayShape::Plateau, ClayShape::Ridge, ClayShape::Dune] {
            let stamp = ClayStamp { shape, center: [0.0, 0.5, 0.0], radius: 2.0, height: 0.8, subtract: false, grass: false };
            let full = build_terrain_clay(&terrain, &[stamp]);
            let cached = cache.build(&terrain, &[stamp]);
            assert!(!full.indices.is_empty());
            assert_eq!(full.vertices, cached.vertices);
            assert_eq!(full.indices, cached.indices);
            signatures.push((full.vertices, full.indices));
        }
        for a in 0..signatures.len() { for b in a + 1..signatures.len() { assert_ne!(signatures[a], signatures[b]); } }
    }
    use super::*;
    use crate::payload::ChunkBounds;

    fn test_terrain() -> TerrainData {
        let positions = [[-10.0f32, 0.0, -10.0], [10.0, 0.0, -10.0], [0.0, 0.0, 10.0]];
        let mut terrain = TerrainData {
            vertices: vec![0; 3 * TERRAIN_STRIDE],
            indices: vec![0, 1, 2],
            chunks: vec![ChunkBounds { index_start: 0, index_count: 3, min: positions[0], max: [10.0, 0.0, 10.0], extra: false }],
            ..Default::default()
        };
        for (v, p) in terrain.vertices.chunks_exact_mut(TERRAIN_STRIDE).zip(positions) {
            for (bytes, axis) in v[..12].chunks_exact_mut(4).zip(p) {
                bytes.copy_from_slice(&axis.to_le_bytes());
            }
            v[16..19].copy_from_slice(&[6, 8, CLOUD_MATERIAL]);
            v[20..23].copy_from_slice(&[128, 64, 63]);
            v[24..].copy_from_slice(&[13, 34, 8, 29, 42, 255, 12, 44, 124, 85, 0, 61]);
        }
        terrain
    }

    fn assert_cached_matches(cache: &mut TerrainClayCache, terrain: &TerrainData, stamps: &[ClayStamp]) {
        let actual = cache.build(terrain, stamps);
        let expected = build_terrain_clay(terrain, stamps);
        assert_eq!(actual.vertices, expected.vertices);
        assert_eq!(actual.indices, expected.indices);
        assert_eq!(actual.materials, expected.materials);
    }

    #[test]
    fn component_cache_extracts_only_one_new_group_after_32_independent_groups() {
        let terrain = test_terrain();
        let at = |i| ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [i as f32 * 8.0, 0.5, 0.0], radius: 1.0, height: 1.0, subtract: false, grass: false };
        let mut stamps: Vec<_> = (0..32).map(at).collect();
        let mut cache = TerrainClayCache::default();
        cache.build(&terrain, &stamps);
        let before = cache.rebuilt_groups;
        assert_eq!(before, 32);
        stamps.push(at(32));
        assert_cached_matches(&mut cache, &terrain, &stamps);
        let new_extractions = cache.rebuilt_groups - before;
        assert_eq!(cache.groups.len(), 33);
        assert_eq!(new_extractions, 1);
        println!("clay component cache: 32 existing + 1 new = {} total groups; extracted {new_extractions}, reused {}", cache.groups.len(), cache.groups.len() - new_extractions);
    }

    #[test]
    fn component_cache_reuses_distant_mesh_and_invalidates_baked_inputs() {
        let mut terrain = test_terrain();
        let a = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [0.0, 0.5, 0.0], radius: 1.0, height: 1.0, subtract: false, grass: false };
        let b = ClayStamp { center: [8.0, 0.5, 0.0], ..a };
        let mut cache = TerrainClayCache::default();
        assert_cached_matches(&mut cache, &terrain, &[a]);
        assert_eq!(cache.rebuilt_groups, 1);
        assert_cached_matches(&mut cache, &terrain, &[a, b]);
        assert_eq!(cache.rebuilt_groups, 2, "a distant dab must only extract its new component");
        assert_cached_matches(&mut cache, &terrain, &[b, a]);
        assert_eq!(cache.rebuilt_groups, 2, "component output order must not prevent reuse");
        for vertex in terrain.vertices.chunks_exact_mut(TERRAIN_STRIDE) { vertex[24] += 1; }
        assert_cached_matches(&mut cache, &terrain, &[b, a]);
        assert_eq!(cache.rebuilt_groups, 4, "changed baked channels must invalidate both components");
        assert_cached_matches(&mut cache, &terrain, &[]);
        assert!(cache.groups.is_empty());
    }

    #[test]
    fn component_cache_matches_cut_refill_merge_split_and_invalid_stamps() {
        let terrain = test_terrain();
        let a = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [0.0, 0.5, 0.0], radius: 1.0, height: 1.0, subtract: false, grass: false };
        let b = ClayStamp { center: [8.0, 0.5, 0.0], ..a };
        let cut = ClayStamp { radius: 0.6, height: 0.6, subtract: true, ..a };
        let bridge = ClayStamp { center: [4.0, 0.5, 0.0], radius: 2.0, ..a };
        let invalid = ClayStamp { radius: f32::NAN, ..a };
        let grass_without_sample = ClayStamp { grass: true, ..a };
        let mut cache = TerrainClayCache::default();
        for stamps in [vec![a, b], vec![a, b, cut], vec![a, b, cut, a], vec![a, b, bridge], vec![a, b], vec![b, invalid, a, grass_without_sample], vec![cut], vec![]] {
            assert_cached_matches(&mut cache, &terrain, &stamps);
        }
    }

    #[test]
    fn overlapping_terrain_clay_forms_one_closed_surface_with_baked_inputs() {
        let terrain = test_terrain();
        let a = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [0.0, 0.5, 0.0], radius: 2.0, height: 1.5, subtract: false, grass: false };
        let b = ClayStamp { center: [2.5, 0.6, 0.1], ..a };
        let mesh = build_terrain_clay(&terrain, &[a, b]);
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices, mesh.materials[&6]);
        assert_eq!(mesh.indices, mesh.materials[&8]);
        assert!(!mesh.materials.contains_key(&CLOUD_MATERIAL));
        assert_eq!(mesh.triangles().count() * 3, mesh.indices.len());
        let mut edges = HashMap::new();
        let mut neighbors = vec![Vec::new(); mesh.vertices.len() / TERRAIN_STRIDE];
        for (tri, [p, q, r]) in mesh.indices.chunks_exact(3).zip(mesh.triangles()) {
            assert!((q - p).cross(r - p).length_squared() > 0.0);
            for (u, v) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let count = edges.entry((u.min(v), u.max(v))).or_insert((0, 0));
                count.0 += 1;
                count.1 += if u < v { 1 } else { -1 };
                neighbors[u as usize].push(v as usize);
            }
        }
        assert!(edges.values().all(|&count| count == (2, 0)));
        let mut seen = vec![false; neighbors.len()];
        let mut frontier = vec![mesh.indices[0] as usize];
        while let Some(i) = frontier.pop() {
            if !seen[i] {
                seen[i] = true;
                frontier.extend(&neighbors[i]);
            }
        }
        assert!(seen.into_iter().all(|v| v));
        for v in mesh.vertices.chunks_exact(TERRAIN_STRIDE) {
            assert_eq!(&v[16..18], &[6, 8]);
            assert_eq!(&v[20..24], &[170, 85, 0, 0]);
            assert_eq!(&v[24..36], &terrain.vertices[24..36]);
            let normal = Vec3::from_array([v[12], v[13], v[14]].map(|x| x as i8 as f32 / 127.0));
            assert!((0.98..1.02).contains(&normal.length()));
        }
        let another = build_terrain_clay(&terrain, &[a, b]);
        assert_eq!(another.vertices, mesh.vertices);
        assert_eq!(another.indices, mesh.indices);
    }

    #[test]
    fn replays_more_than_256_height_and_clay_stamps_after_save() {
        use sky_core::scene_edits::{SceneEdits, TerrainStamp};

        let terrain = test_terrain();
        let mut edits = SceneEdits::new("library".into(), "level".into());
        let height = TerrainStamp { smooth: 0.0, 
            center: [-10.0, 0.0, -10.0],
            radius: 1.0,
            height: 1.0,
            slope: [0.0; 2],
            flatten: 0.0,
        };
        let cut = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [0.0; 3], radius: 1.3, height: 1.3, subtract: true, grass: false };
        for _ in 0..256 {
            edits.add_terrain_stamp(height).unwrap();
            edits.add_clay_stamp(cut).unwrap();
        }
        edits.add_terrain_stamp(TerrainStamp { height: 2.0, ..height }).unwrap();
        edits.add_clay_stamp(ClayStamp { subtract: false, ..cut }).unwrap();

        let json = serde_json::to_string(&edits).unwrap();
        let restored: SceneEdits = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, edits);
        assert!(restored.matches("library", "level"));
        let vertices = super::super::deform_terrain(&terrain, restored.terrain_stamps());
        assert_eq!(baked_position(&vertices[..TERRAIN_STRIDE]).y, 258.0);
        assert!(!build_terrain_clay(&terrain, restored.clay_stamps()).indices.is_empty());
    }

    #[test]
    fn grass_flag_preserves_legacy_clay_json() {
        let legacy = r#"{"center":[0.0,1.0,2.0],"radius":4.0,"height":0.5,"subtract":false}"#;
        let mut stamp: ClayStamp = serde_json::from_str(legacy).unwrap();
        assert!(!stamp.grass);
        assert_eq!(serde_json::to_string(&stamp).unwrap(), legacy);
        stamp.grass = true;
        let encoded = serde_json::to_string(&stamp).unwrap();
        assert!(encoded.contains("\"grass\":true"));
        assert_eq!(serde_json::from_str::<ClayStamp>(&encoded).unwrap(), stamp);
    }

    #[test]
    fn grass_stamp_requires_grass_material_and_preserves_baked_channels() {
        let mut terrain = test_terrain();
        for v in terrain.vertices.chunks_exact_mut(TERRAIN_STRIDE) {
            v[16..20].copy_from_slice(&[48, 1, CLOUD_MATERIAL, 0]);
            v[20..24].copy_from_slice(&[200, 55, 0, 0]);
        }
        let stamp = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [0.0, 0.5, 0.0], radius: 2.0, height: 0.8, subtract: false, grass: true };
        let mesh = build_terrain_clay(&terrain, &[stamp]);
        assert!(!mesh.indices.is_empty());
        assert_eq!(&mesh.vertices[16..20], &[48, 0, 0, 0]);
        assert_eq!(&mesh.vertices[20..24], &[255, 0, 0, 0]);
        let mut no_grass = terrain.clone();
        for v in no_grass.vertices.chunks_exact_mut(TERRAIN_STRIDE) { v[16] = 7; }
        assert!(build_terrain_clay(&no_grass, &[stamp]).indices.is_empty());
    }

    #[test]
    fn terrain_clay_replays_subtraction_and_addition_in_order() {
        let terrain = test_terrain();
        let a = ClayStamp { shape: sky_core::scene_edits::ClayShape::Round,  center: [1.0, 0.0, 0.0], radius: 1.0, height: 1.0, subtract: false, grass: false };
        let cut = ClayStamp { radius: 1.3, height: 1.3, subtract: true, ..a };
        assert!(build_terrain_clay(&terrain, &[cut]).indices.is_empty());
        assert!(build_terrain_clay(&terrain, &[a, cut]).indices.is_empty());
        assert!(!build_terrain_clay(&terrain, &[cut, a]).indices.is_empty());
        assert!(!build_terrain_clay(&terrain, &[a, cut, a]).indices.is_empty());
    }
}
