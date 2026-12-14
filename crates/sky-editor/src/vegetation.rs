//! FlowerPatch volumes for the official FlowerBarn (grass blades and flower heads).
//!
//! The PC game draws no carpet grass: Sky.exe never names the GrassBlade program,
//! every blade and flower is grown by FlowerBarn from FlowerPatch objects
//! (port: sky_render::flowers, after 县小威's Sky_Map_Editor_0318).
use glam::{EulerRot, Quat, Vec4};
use sky_core::scene_edits::{PropKind, PropNode};
use sky_formats::Tgcl;
use sky_render::payload::{FlowerPatchData, VegetationData};

use crate::app::App;

/// Every FlowerPatch in object order; `FlowerBarn` grows them at runtime.
fn patches(bin: &Tgcl) -> Vec<FlowerPatchData> {
    bin.objects_of("FlowerPatch").map(|node| {
        let field = |name, fallback: f32| node.f32(name).filter(|v| v.is_finite()).unwrap_or(fallback);
        let rgb = |key| Vec4::from_array(node.floats(key).unwrap_or([0.3, 0.5, 0.7, 1.0])).truncate().to_array();
        let v3 = |key, fallback: [f32; 3]| node.floats::<4>(key).map_or(fallback, |v| [v[0], v[1], v[2]]);
        let pos = v3("pos", [0.0; 3]);
        let scale = v3("scale", [1.0; 3]);
        let quat = node.floats("quat").unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let usable = pos.iter().chain(&scale).chain(&quat).all(|v| v.is_finite());
        let enabled = usable && node.bool("enabled").unwrap_or(true);
        let density = field("density", 0.0).max(0.0);
        FlowerPatchData {
            pos, quat, scale,
            color_min: rgb("colorMin"), color_max: rgb("colorMax"),
            size: [field("sizeMin", 0.1), field("sizeMax", 0.2)],
            height: [field("heightMin", 0.1), field("heightMax", 0.2)],
            density,
            noisiness: field("noisiness", 0.0).max(0.0),
            enabled,
            shape: node.u32("shape").unwrap_or(0),
            blade: node.u32("type").unwrap_or(0) != 0,
            material: node.pod("material").and_then(|m| m.first().copied()).unwrap_or(0),
            grow: node.f32("growPercentage").filter(|v| v.is_finite()).unwrap_or(1.0).max(0.0),
            // Same donor rule as the Steam/APK exporter (steam_patch::objects::plant).
            donor: node.bool("enabled") == Some(true) && node.bool("mysticalSpherePatch") == Some(false)
                && node.f32("growPercentage").is_some_and(|v| v > 0.0) && density > 0.0 && density.is_finite(),
        }
    }).collect()
}

pub fn scatter(bin: &Tgcl) -> VegetationData {
    let patches = patches(bin);
    let wind_regions = bin.objects_of("Wind").filter_map(|wind| {
        if !wind.bool("enabled").unwrap_or(true) { return None; }
        let transform = wind.floats::<16>("transform")?;
        let intensity = wind.floats::<1>("intensity")?[0];
        let falloff = wind.floats::<1>("fadeDist").map_or(0.0, |v| v[0]);
        if !intensity.is_finite() || intensity <= 0.0 || !falloff.is_finite() { return None; }
        Some(sky_render::payload::WindRegion { transform, intensity, falloff })
    }).collect();
    let flower_patches = patches.iter().filter(|p| p.enabled && p.density > 0.0).count() as u32;
    VegetationData { tiles: Vec::new(), flower_patches, wind_regions, patches }
}

/// Brush grass / flower nodes as the FlowerPatch records the exporter writes:
/// the level's first matching donor, with the node's pos / scale / XYZ-Euler quat.
pub fn placed_patches(level: &[FlowerPatchData], nodes: &[PropNode]) -> Vec<FlowerPatchData> {
    let donor = |blade: bool| level.iter().find(|p| p.donor && p.blade == blade);
    nodes.iter().filter_map(|node| {
        let blade = match node.kind { PropKind::Grass => true, PropKind::Flower => false, _ => return None };
        let [x, y, z] = node.rotation;
        Some(FlowerPatchData {
            pos: node.position, scale: node.scale,
            quat: Quat::from_euler(EulerRot::XYZ, x, y, z).to_array(),
            ..donor(blade)?.clone()
        })
    }).collect()
}

/// Key of everything the barn depends on besides terrain (which invalidates explicitly).
fn plant_key(nodes: &[PropNode]) -> Vec<[f32; 10]> {
    nodes.iter().filter(|n| matches!(n.kind, PropKind::Grass | PropKind::Flower)).map(|n| {
        let [a, b, c] = n.position; let [d, e, f] = n.rotation; let [g, h, i] = n.scale;
        [a, b, c, d, e, f, g, h, i, f32::from(u8::from(n.kind == PropKind::Grass))]
    }).collect()
}

/// Rebuild the FlowerBarn when committed plants or the edited terrain changed.
pub fn sync(a: &mut App) {
    let key = plant_key(a.placement.nodes());
    if a.vegetation_key.as_ref() == Some(&key) { return; }
    let App { payload, placement, vegetation, gl, programs, vegetation_key, .. } = a;
    let Some(p) = payload.clone() else { return };
    let edited = placement.source_terrain(&p.terrain);
    let terrain = edited.as_deref().unwrap_or(&p.terrain);
    let mut data = edited.as_deref().map_or_else(|| p.vegetation.clone(), |effective| sky_render::source_edits::edit_source_vegetation(
        &p.terrain, effective, &p.vegetation, placement.terrain_stamps(), placement.original_edits()));
    data.patches.extend(placed_patches(&p.vegetation.patches, placement.nodes()));
    if let Some(old) = vegetation.take() { old.free(gl); }
    match sky_render::vegetation::Vegetation::build(gl, &data, programs, Some(terrain)) {
        Ok(next) => *vegetation = next,
        Err(error) => crate::dom::log(&format!("vegetation: {error}")),
    }
    *vegetation_key = Some(key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_formats::Baked;
    use glam::Vec3;
    use sky_render::payload::{ChunkBounds, TerrainData};

    /// Real-level smoke test of the ported FlowerBarn (skipped without the game install).
    #[test]
    fn flower_barn_on_real_levels() {
        let root = std::path::Path::new("D:/Steam/steamapps/common/Sky Children of the Light/data/assets");
        for (pack, name) in [("dawn", "Dawn"), ("prairie", "Prairie_ButterflyFields")] {
            let dir = root.join(pack).join("Data/Levels").join(name);
            let (Ok(obj), Ok(baked)) = (std::fs::read(dir.join("Objects.level.bin")), std::fs::read(dir.join("BstBaked.meshes"))) else { continue };
            let tg = Tgcl::parse(&obj).unwrap();
            let t = Baked::parse(&baked).unwrap().terrain;
            let chunks = t.chunks.iter().map(|c| ChunkBounds { index_start: c.index_start, index_count: c.index_count, min: [0.0; 3], max: [0.0; 3], extra: c.extra }).collect();
            let terrain = TerrainData { vertex_count: t.vertex_count, vertices: t.vertices, indices: t.indices, chunks, bounds_min: t.bounds_min, bounds_max: t.bounds_max, materials: Vec::new() };
            let started = std::time::Instant::now();
            let data = scatter(&tg);
            let mut barn = sky_render::flowers::FlowerBarn::build(&terrain, &data.patches).expect("flowers");
            let built = started.elapsed();
            let center = data.patches.iter().find(|p| p.enabled).unwrap().pos;
            let eye = Vec3::from_array(center) + Vec3::new(0.0, 3.0, 8.0);
            let everything = [glam::Vec4::new(0.0, 0.0, 0.0, 1.0); 6];
            let mut drawn = 0;
            let started = std::time::Instant::now();
            for _ in 0..60 { drawn = barn.update(eye, Vec3::NEG_Z, &everything).len() / sky_render::flowers::STRIDE; }
            println!("{name}: {}", barn.stats());
            println!("{name}: {} patches, {} initial points, build {built:?}, 60 updates {:?}, drawn {drawn}",
                data.patches.len(), barn.point_count(), started.elapsed());
            assert!(drawn > 0, "{name}: nothing drawn");
        }
    }
}
