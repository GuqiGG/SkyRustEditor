//! Scatter grass on baked terrain and project authored FlowerPatch volumes onto it.
use std::collections::BTreeMap;

use glam::{Mat4, Quat, Vec3, Vec4};
use sky_formats::{baked::TERRAIN_STRIDE, level::LevelMaterial, Tgcl};
use sky_render::{
    official,
    payload::{TerrainData, VegetationData, VegetationTile},
};

const TILE: f32 = 24.0;
const MAX_BLADES: usize = 220_000;
const MAX_FLOWERS: usize = 80_000;

struct Patch {
    seed: u32,
    material: u8,
    inverse: Mat4,
    min: Vec3,
    max: Vec3,
    shape: u32,
    density: f32,
    noise: f32,
    height: [f32; 2],
    size: [f32; 2],
    colors: [Vec3; 2],
}

fn patches(bin: &Tgcl) -> Vec<Patch> {
    bin.objects_of("FlowerPatch").filter_map(|node| {
        if !node.bool("enabled").unwrap_or(true) { return None; }
        let center = Vec3::from_array(node.floats("pos")?);
        let scale = Vec3::from_array(node.floats("scale")?).abs();
        let rotation = Quat::from_array(node.floats("quat").unwrap_or([0.0, 0.0, 0.0, 1.0]));
        if !center.is_finite() || !scale.is_finite() || scale.min_element() < 0.001 || !rotation.is_finite() {
            return None;
        }
        let rotation = if rotation.length_squared() > 1e-6 { rotation.normalize() } else { Quat::IDENTITY };
        let transform = Mat4::from_scale_rotation_translation(scale, rotation, center);
        let extent = transform.x_axis.truncate().abs() + transform.y_axis.truncate().abs() + transform.z_axis.truncate().abs();
        let field = |name, fallback| node.f32(name).filter(|v| v.is_finite()).unwrap_or(fallback);
        let density = field("density", 0.0).clamp(0.0, 40.0)
            * field("growPercentage", 1.0).clamp(0.0, 1.0);
        if density == 0.0 { return None; }
        let tint = |key| Vec4::from_array(node.floats(key).unwrap_or([0.3, 0.5, 0.7, 1.0]))
            .truncate().clamp(Vec3::ZERO, Vec3::ONE);
        Some(Patch {
            seed: node.obj.name.bytes().fold(2166136261u32, |acc, b| (acc ^ u32::from(b)).wrapping_mul(16777619)),
            material: *node.pod("material")?.first()?,
            inverse: transform.inverse(),
            min: center - extent, max: center + extent,
            shape: node.u32("shape").unwrap_or(0),
            density, noise: field("noisiness", 0.0).clamp(0.0, 1.0),
            height: [field("heightMin", 0.1), field("heightMax", 0.2)],
            size: [field("sizeMin", 0.1), field("sizeMax", 0.2)],
            colors: [tint("colorMin"), tint("colorMax")],
        })
    }).collect()
}

fn random(mut bits: u32) -> f32 {
    bits ^= bits >> 16;
    bits = bits.wrapping_mul(0x7feb352d);
    bits ^= bits >> 15;
    bits = bits.wrapping_mul(0x846ca68b);
    bits ^= bits >> 16;
    (bits >> 8) as f32 * (1.0 / 16777216.0)
}

fn weights(seed: u32) -> Vec3 {
    let x = random(seed).sqrt();
    let y = random(seed ^ 0x9e3779b9);
    Vec3::new(1.0-x, x*(1.0-y), x*y)
}

fn tile(tiles: &mut BTreeMap<[i32; 2], VegetationTile>, p: Vec3) -> &mut VegetationTile {
    let key = [(p.x/TILE).floor() as i32, (p.z/TILE).floor() as i32];
    let t = tiles.entry(key).or_insert_with(|| VegetationTile {
        min: p.to_array(), max: p.to_array(), grass: Vec::new(), flowers: Vec::new(),
    });
    t.min = p.min(Vec3::from_array(t.min)).to_array();
    t.max = p.max(Vec3::from_array(t.max)).to_array();
    t
}

fn unpack_position(v: &[u8]) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| f32::from_le_bytes(v[4*i..4*i+4].try_into().unwrap())))
}

fn blend(weights: Vec3, values: [Vec3; 3]) -> Vec3 {
    values[0] * weights.x + values[1] * weights.y + values[2] * weights.z
}

fn material_weight(v: &[u8], matches: impl Fn(u8) -> bool) -> f32 {
    v[16..20].iter().zip(&v[20..24])
        .filter(|(id, _)| matches(**id)).map(|(_, w)| f32::from(*w) / 255.0).sum::<f32>().min(1.0)
}

fn pack(v: f32) -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 }

fn light(v: [&[u8]; 3], w: Vec3) -> [u8; 8] {
    let to_float = |p: &[u8], i| f32::from(p[i]) / 255.0;
    let average = |f: &dyn Fn(&[u8]) -> f32| Vec3::from_array(v.map(f)).dot(w);
    let linear = |p: &[u8], i| to_float(p, i).powi(2) / to_float(p, 27).max(1.0/255.0);
    let rgb = [24, 25, 26].map(|i| average(&|p| linear(p, i)));
    let scale = pack(rgb.iter().copied().fold(1.0, f32::max).recip()).max(1);
    let point = average(&|p| to_float(p, 31) * 2.0f32.powi(i32::from(p[30]) - 128));
    let exponent = point.max(f32::MIN_POSITIVE).log2().ceil().clamp(-128.0, 127.0) as i32;
    let rgb = rgb.map(|c| pack((c * (f32::from(scale)/255.0)).sqrt()));
    [rgb[0], rgb[1], rgb[2], scale, pack(average(&|p| to_float(p, 28))),
        pack(average(&|p| to_float(p, 29).powi(2)).sqrt()), (128 + exponent) as u8,
        pack(point / 2.0f32.powi(exponent))]
}

fn write_floats(bytes: &mut Vec<u8>, values: &[f32]) {
    for &v in values { bytes.extend(v.to_le_bytes()); }
}

pub fn scatter(bin: &Tgcl, terrain: &TerrainData, materials: &[LevelMaterial]) -> VegetationData {
    let patches = patches(bin);
    let sem = official::semantics();
    let grass: [bool; 256] = std::array::from_fn(|id| official::material_entry(&sem, id as u8)["shader"].as_str() == Some("GrassSh"));
    let colors: [Vec3; 256] = std::array::from_fn(|id| {
        if !grass[id] { return Vec3::ZERO; }
        Vec3::from_array(official::material_color(&sem, id as u8, materials.iter().find(|m| m.material == id as u8)))
    });
    let mut tiles = BTreeMap::new();
    let mut blades = 0;
    let mut flowers = 0;
    let mut flower_patches = 0;
    let mut placed = vec![false; patches.len()];
    for chunk in terrain.chunks.iter().filter(|c| !c.extra) {
        let lo = Vec3::from_array(chunk.min);
        let hi = Vec3::from_array(chunk.max);
        let candidates: Vec<_> = patches.iter().enumerate()
            .filter(|(_, p)| lo.cmple(p.max).all() && hi.cmpge(p.min).all()).collect();
        let start = chunk.index_start as usize;
        for (i, tri) in terrain.indices[start..start + chunk.index_count as usize].chunks_exact(3).enumerate() {
            let vertex = |i: usize| {
                let start = tri[i] as usize * TERRAIN_STRIDE;
                &terrain.vertices[start..start + TERRAIN_STRIDE]
            };
            let v = [vertex(0), vertex(1), vertex(2)];
            let p = v.map(unpack_position);
            let cross = (p[1]-p[0]).cross(p[2]-p[0]);
            let area = cross.y.abs() * 0.5;
            if area <= 0.0001 || !area.is_finite() { continue; }
            let normals = v.map(|b| Vec3::new(b[12] as i8 as f32, b[13] as i8 as f32, b[14] as i8 as f32) / 127.0);
            let slope = (normals[0].y + normals[1].y + normals[2].y) / 3.0;
            if slope < 0.30 { continue; }
            let seed = (start as u32).wrapping_add((i as u32).wrapping_mul(3)).wrapping_mul(0x85ebca6b);
            let grass_weights = Vec3::from_array(v.map(|b| material_weight(b, |id| grass[id as usize])));
            let count = (area * 12.0 * grass_weights.element_sum() / 3.0 + random(seed)).min(96.0) as usize;
            let grass_colors = v.map(|b| b[16..20].iter().zip(&b[20..24])
                .map(|(&id, &weight)| colors[id as usize] * (f32::from(weight) / 255.0)).sum::<Vec3>());
            for n in 0..count.min(MAX_BLADES - blades) {
                let key = seed ^ (n as u32).wrapping_mul(0xc2b2ae35);
                let w = weights(key);
                let weight = grass_weights.dot(w);
                if weight < 0.2 || blend(w, normals).y < 0.48 { continue; }
                let pos = blend(w, p) + Vec3::Y * 0.006;
                let color = blend(w, grass_colors) / weight;
                let bytes = &mut tile(&mut tiles, pos).grass;
                write_floats(bytes, &pos.to_array());
                bytes.extend([pack(color.x.sqrt()), pack(color.y.sqrt()), pack(color.z.sqrt()), 255]);
                bytes.extend(light(v, w));
                blades += 1;
            }
            let tri_min = p[0].min(p[1]).min(p[2]);
            let tri_max = p[0].max(p[1]).max(p[2]);
            for &(index, patch) in &candidates {
                if !tri_min.cmple(patch.max).all() || !tri_max.cmpge(patch.min).all() { continue; }
                let mat = Vec3::from_array(v.map(|b| material_weight(b, |id| id == patch.material)));
                if mat.max_element() < 0.25 { continue; }
                let seed = seed ^ patch.seed;
                let count = (area * patch.density * mat.element_sum() / 3.0 + random(seed)).min(64.0) as usize;
                for n in 0..count.min(MAX_FLOWERS - flowers) {
                    let key = seed ^ (n as u32).wrapping_mul(0x27d4eb2d);
                    let w = weights(key);
                    if mat.dot(w) < 0.4 { continue; }
                    let pos = blend(w, p);
                    let local = patch.inverse.transform_point3(pos);
                    let within = match patch.shape {
                        1 => local.length_squared() <= 1.0,
                        2 => local.x*local.x + local.z*local.z <= 1.0 && local.y.abs() <= 1.0,
                        _ => local.abs().max_element() <= 1.0,
                    };
                    if !within || random(key ^ 3) < patch.noise * 0.17 { continue; }
                    let range = |[a,b]: [f32;2], salt| (a + (b-a)*random(key ^ salt)).clamp(0.0, 8.0);
                    let height = range(patch.height, 5);
                    let size = range(patch.size, 7);
                    if size < 0.001 { continue; }
                    let c = patch.colors[0].lerp(patch.colors[1], random(key ^ 11));
                    let norm = blend(w, normals).normalize_or_zero();
                    let light = light(v, w);
                    let bytes = &mut tile(&mut tiles, pos).flowers;
                    for (h, radius, stem) in [(height, size, 0.0), (height * 0.4, height, 1.0)] {
                        write_floats(bytes, &pos.to_array());
                        write_floats(bytes, &[0.0, h, radius, stem]);
                        let col = if stem == 0.0 { c } else { Vec3::splat(0.075) };
                        bytes.extend([pack(col.x), pack(col.y), pack(col.z), 255]);
                        bytes.extend(norm.to_array().map(|x| (x * 127.0).round() as i8 as u8));
                        bytes.push(0);
                        bytes.extend(light);
                    }
                    flowers += 1;
                    if !placed[index] {
                        placed[index] = true;
                        flower_patches += 1;
                    }
                }
            }
        }
    }
    let wind_regions = bin.objects_of("Wind").filter_map(|wind| {
        if !wind.bool("enabled").unwrap_or(true) { return None; }
        let transform = wind.floats::<16>("transform")?;
        let intensity = wind.floats::<1>("intensity")?[0];
        let falloff = wind.floats::<1>("fadeDist").map_or(0.0, |v| v[0]);
        if !intensity.is_finite() || intensity <= 0.0 || !falloff.is_finite() { return None; }
        Some(sky_render::payload::WindRegion { transform, intensity, falloff })
    }).collect();
    VegetationData { tiles: tiles.into_values().collect(), flower_patches, wind_regions }
}
