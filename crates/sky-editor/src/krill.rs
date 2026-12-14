//! DarkCreature (krill) payload: params, rails, rest bone positions.
use glam::Mat4;
use sky_formats::tgcl::Tgcl;
use sky_render::payload::{DarkCreatureData, RailData};

pub const MESH: &str = "meshes/Data/Meshes/Bin/CharDarkCreatureAnim.mesh";
/// DarkCreature.Load bone handles at +0x208..+0x228, in order.
pub const BONES: [&str; 5] = ["M_head_Con", "M_belly_Sim", "M_tail4_Sim", "M_tail7_Sim", "M_eye"];

fn rail(tg: &Tgcl, index: Option<u32>) -> RailData {
    index.and_then(|r| sky_formats::motion::rail_points(tg, r))
        .map(|(points, looped)| RailData { points, looped }).unwrap_or_default()
}

pub fn creatures(tg: &Tgcl, bones: [[f32; 3]; 5]) -> Vec<DarkCreatureData> {
    tg.objects_of("DarkCreature").filter_map(|o| {
        let params = tg.view(o.reference("params")?)?;
        let data = DarkCreatureData {
            object: o.index,
            transform: o.floats::<16>("transform")?,
            start_in_rest: params.bool("startInRest").unwrap_or(false),
            can_move_backwards: params.bool("canMoveBackwardsAlongRail").unwrap_or(false),
            cooldown_time: params.f32("cooldownTime").unwrap_or(0.0),
            wait_before_eye_open: params.f32("waitBeforeEyeOpenTime").unwrap_or(0.0),
            patrol: rail(tg, params.reference("patrolRail")),
            cooldown: rail(tg, params.reference("cooldownRail")),
            bones,
        };
        // Load asserts both rails exist.
        (data.patrol.points.len() >= 2 && data.cooldown.points.len() >= 2
            && data.transform.iter().all(|v| v.is_finite())).then_some(data)
    }).collect()
}

/// Rest-pose model-space bone positions (inverse of each inverse bind matrix).
pub fn bones(bytes: &[u8]) -> Option<[[f32; 3]; 5]> {
    let m = sky_formats::mesh::Mesh::parse(bytes).ok()?;
    let s = m.skeleton?;
    let mut out = [[0.0; 3]; 5];
    for (slot, name) in BONES.iter().enumerate() {
        let b = s.bones.iter().find(|b| b.name.trim_start_matches("Rig:") == *name)?;
        out[slot] = Mat4::from_cols_array(&b.inv_bind).inverse().w_axis.truncate().to_array();
    }
    Some(out)
}

/// Console debug: every dark creature's state.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_krill() -> String {
    let a = crate::app::app();
    let a = a.borrow();
    a.krill.iter().map(|(c, b, e)| format!("{} body {:?} eye {:?}", c.debug(), b, e)).collect::<Vec<_>>().join("\n")
}
