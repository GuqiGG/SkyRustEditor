use glam::{Mat4, Vec3};
use sky_formats::{level::{MeshInstance, ParamValue, ShaderParam}, Tgcl};

// shortcut: the BIN stores numeric kinds and no runtime mesh/tint table.
// These preview assignments use the installed MeshDefs resources until the
// runtime bindings can be verified. Heights are measured from the mesh LOD0.
fn candle(kind: u8) -> Option<(&'static str, f32, [f32; 4])> {
    const WHITE: [f32; 4] = [1.0; 4];
    const RED: [f32; 4] = [0.58, 0.043, 0.03, 1.0];
    const GOLD: [f32; 4] = [0.92, 0.44, 0.065, 1.0];
    Some(match kind {
        0 => ("CandleDefault", 0.311, RED),
        1 => ("CandleAncestor", 0.256, RED),
        2 => ("CandlePlayer", 0.217, WHITE),
        3 => ("CandleHeart", 0.195, RED),
        4 | 6 => ("SeasonCandle", 0.424, GOLD),
        5 => ("CandleDefault", 0.311, WHITE),
        8 => ("CandleTreasure_01", 0.538, RED),
        9 | 10 => ("CandleTreasure_02", 0.851, RED),
        _ => return None,
    })
}

pub fn placements(tg: &Tgcl) -> (Vec<MeshInstance>, Vec<[f32; 5]>) {
    let mut bodies = Vec::new();
    let mut flames = Vec::new();
    for row in tg.objects_of("CandleObject") {
        let Some(transform) = row.floats::<16>("transform").filter(valid) else { continue };
        let Some((resource, wick_y, color)) = row.u8("meshType").and_then(candle) else { continue };
        flames.push(wick(&transform, wick_y, true));
        bodies.push(MeshInstance {
            object: row.index,
            name: row.obj.name.clone(),
            resource: resource.into(),
            shader: "Candle".into(),
            transform,
            // Show every authored placement as lit in the offline preview.
            enabled: true,
            render: true,
            material: 0,
            params: vec![ShaderParam { uniform: "u_color".into(), value: ParamValue::Vec4(color) }],
            events: Vec::new(),
            motion: Vec::new(),
            lod: Default::default(),
        });
    }
    flames.extend(tg.objects_of("Flame").filter_map(|row| {
        if row.bool("shouldRender") == Some(false) { return None; }
        let transform = row.floats::<16>("transform").filter(valid)?;
        Some(wick(&transform, 0.0, false))
    }));
    (bodies, flames)
}

fn valid(transform: &[f32; 16]) -> bool {
    transform.iter().all(|v| v.is_finite()) && transform[15] != 0.0
}

fn wick(transform: &[f32; 16], height: f32, candle: bool) -> [f32; 5] {
    let matrix = Mat4::from_cols_array(transform);
    let position = matrix.transform_point3(Vec3::Y * height);
    let scale = matrix.y_axis.truncate().length().clamp(0.06, 8.0);
    [position.x, position.y, position.z, scale, f32::from(u8::from(candle))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wick_uses_authored_position_and_scale() {
        let matrix = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::IDENTITY, Vec3::ONE);
        assert_eq!(wick(&matrix.to_cols_array(), 0.25, true), [1.0, 1.5, 1.0, 2.0, 1.0]);
        assert!([0, 1, 2, 3, 4, 5, 6, 8, 9, 10].into_iter().all(|kind| candle(kind).is_some()));
    }
}
