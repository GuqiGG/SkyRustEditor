//! Static previews for WingBuff placements without an authored mesh link.

use glam::{Mat4, Vec3};
use sky_formats::level::{MeshInstance, ParamValue, ShaderParam};
use sky_formats::tgcl::Tgcl;
use sky_render::models::WING_HALO;

/// Append these to the normal level instances before binding motion and events.
/// Placements with a mesh link already have authored LevelMesh instances.
pub(crate) fn instances(tgcl: &Tgcl) -> Vec<MeshInstance> {
    tgcl.objects_of("WingBuff")
        .filter(|obj| obj.reference("meshes").is_none())
        .filter_map(|obj| {
            let body = MeshInstance {
                object: obj.index,
                name: obj.obj.name.clone(),
                resource: "WingBuffChild_05".into(),
                shader: "UnlitAlphaColor".into(),
                transform: obj.floats::<16>("transform")?,
                enabled: obj.bool("enabled").unwrap_or(true),
                render: true,
                material: 16,
                params: preview_params(),
                events: Vec::new(),
                motion: Vec::new(),
                lod: Default::default(),
            };
            Some([wing_halo(&body), body])
        })
        .flatten()
        .collect()
}

fn wing_halo(body: &MeshInstance) -> MeshInstance {
    let source = Mat4::from_cols_array(&body.transform);
    // The installed child mesh spans local Y=0..1.46. Center the halo at the torso.
    let center = source.transform_point3(Vec3::Y * 0.86);
    let size = source.y_axis.truncate().length() * 3.4;
    let transform =
        Mat4::from_scale_rotation_translation(Vec3::splat(size), glam::Quat::IDENTITY, center);
    let mut halo = body.clone();
    halo.name.push_str(" (Glow)");
    halo.resource = "UnitPlane".into();
    halo.transform = transform.to_cols_array();
    // The installed glow texture provides a soft halo even with scene bloom disabled.
    halo.params = [
        (WING_HALO, [1.0; 4]),
        ("u_uvScale", [0.0; 4]),
        ("u_selfLit", [1.0, 1.5, 0.0, 0.0]),
        ("u_diffuseColor", [1.0, 0.62, 0.19, 0.0]),
        ("u_alphaFade", [0.65, 0.0, 0.0, 0.0]),
    ]
    .into_iter()
    .map(|(uniform, value)| ShaderParam {
        uniform: uniform.into(),
        value: ParamValue::Vec4(value),
    })
    .collect();
    halo.params.push(ShaderParam {
        uniform: "u_texture".into(),
        value: ParamValue::Texture("UIStarGlow".into()),
    });
    halo
}

fn preview_params() -> Vec<ShaderParam> {
    // Rain_BlueBirdTheater: WingBuff #1402 -> Clump #2120 -> LevelMesh #1991.
    // With threshold 1, UnlitAlphaColor adds base × luma × strength × (1 + boost).
    let mut params: Vec<_> = [
        ("u_lumGlowAdapt", [0.0; 4]),
        ("u_selfLit", [1.0, 4.0, 1.0, 0.0]),
        ("u_diffuseColor", [1.0, 0.66, 0.23, 0.0]),
        ("u_uvScale", [0.0; 4]),
        ("u_alphaFade", [0.0; 4]),
        ("u_uvOffset", [0.0; 4]),
        ("u_uvScroll", [0.0; 4]),
        ("u_starDepth", [0.0; 4]),
        ("u_scatter", [0.0; 4]),
    ]
    .into_iter()
    .map(|(uniform, value)| ShaderParam {
        uniform: uniform.into(),
        value: ParamValue::Vec4(value),
    })
    .collect();
    // The authored atlas has colored patches; use the installed white texture for a uniform silhouette.
    params.push(ShaderParam {
        uniform: "u_texture".into(),
        value: ParamValue::Texture("White".into()),
    });
    params
}
