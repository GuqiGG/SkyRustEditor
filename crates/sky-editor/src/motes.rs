//! SpawnMotes / MoteParams → butterfly payload (see sky_render::motes).
use glam::{Quat, Vec3};
use sky_formats::tgcl::Tgcl;
use sky_render::payload::{MoteData, MoteSpawner};

pub const MESH: &str = "initial/Data/Meshes/Bin/CharFlyBeingMiniAAnim.mesh";

/// Marker world OBB: normalised quaternion axes × scale × 0.5, centred on `pos`.
fn marker_obb(tg: &Tgcl, index: u32) -> Option<[f32; 16]> {
    let m = tg.view(index).filter(|m| m.type_name() == "Marker")?;
    let pos = m.floats::<4>("pos")?;
    let q = m.floats::<4>("quat")?;
    let s = m.floats::<4>("scale")?;
    let rot = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|a| (rot * a).normalize_or_zero());
    let mut out = [0.0; 16];
    for i in 0..3 {
        let a = axes[i] * s[i] * 0.5;
        out[i * 4..i * 4 + 3].copy_from_slice(&a.to_array());
    }
    out[12..15].copy_from_slice(&pos[..3]);
    out[15] = 1.0;
    out.iter().all(|v| v.is_finite()).then_some(out)
}

pub fn spawners(tg: &Tgcl) -> Vec<MoteSpawner> {
    tg.objects_of("SpawnMotes").filter_map(|o| {
        let params = tg.view(o.reference("params")?).filter(|p| p.type_name() == "MoteParams")?;
        if params.bool("enabled") == Some(false) { return None; }
        let transform = o.floats::<16>("transform")?;
        Some(MoteSpawner {
            transform,
            number: o.u32("number").unwrap_or(0),
            duration: o.f32("time").unwrap_or(0.0),
            speed: o.f32("vel").unwrap_or(0.0),
            auto_start: o.bool("autoStart").unwrap_or(false),
            radius: params.f32("radius").unwrap_or(1.0),
            sadness: params.f32("sadness").unwrap_or(0.0),
            use_light_house: params.bool("useLightHouse").unwrap_or(false),
            region: params.reference("wanderRegion").and_then(|r| marker_obb(tg, r)),
        }).filter(|s| s.transform.iter().all(|v| v.is_finite()))
    }).collect()
}

/// Mesh LOD 0 as positions / colours / uv0 / indices.
pub fn mesh(bytes: &[u8], data: &mut MoteData) -> sky_core::Result<()> {
    let m = sky_formats::mesh::Mesh::parse(bytes)?;
    let Some(l) = m.lods.first() else { return Ok(()) };
    let n = l.vertex_count as usize;
    if l.positions.len() < n * 16 || l.uvs.len() < n * 16 { return Ok(()); }
    for i in 0..n {
        let p = &l.positions[i * 16..i * 16 + 16];
        let f = |k: usize| f32::from_le_bytes(p[k * 4..k * 4 + 4].try_into().unwrap());
        data.positions.push([f(0), f(1), f(2)]);
        data.colors.push([p[12], p[13], p[14], p[15]]);
        let uv = &l.uvs[i * 16..i * 16 + 4];
        let h = |k: usize| half(u16::from_le_bytes([uv[k * 2], uv[k * 2 + 1]]));
        data.uvs.push([h(0), h(1)]);
    }
    data.indices = l.indices.clone();
    Ok(())
}

fn half(bits: u16) -> f32 {
    let e = i32::from((bits >> 10) & 31);
    let m = f32::from(bits & 1023);
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    sign * match e {
        0 => m * (1.0 / 16_777_216.0),
        31 => 0.0,
        _ => (1.0 + m / 1024.0) * 2.0f32.powi(e - 15),
    }
}

/// Console debug: butterfly count and positions.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_motes() -> String {
    let a = crate::app::app();
    let a = a.borrow();
    a.motes.as_ref().map_or("none".into(), |m| format!("{:?}", m.debug()))
}
