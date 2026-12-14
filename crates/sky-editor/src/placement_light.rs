//! Point light inspector: color / intensity / radius. Lights are editor preview only (no native export).
use super::*;
use sky_core::scene_edits::PointLight;

fn selected(a: &App) -> Option<&PropNode> {
    let id = a.placement.selected?;
    a.placement.nodes().iter().find(|n| n.id == id && n.kind == PropKind::Light)
}

fn to_srgb(v: f32) -> f32 { if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } }
fn to_linear(v: f32) -> f32 { if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }

pub(super) fn hex(color: [f32; 3]) -> String {
    let [r, g, b] = color.map(|v| (to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(super) fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let text = text.strip_prefix('#')?;
    if text.len() != 6 { return None; }
    let byte = |i: usize| u8::from_str_radix(text.get(i..i + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?].map(|v| to_linear(v as f32 / 255.0)))
}

pub(super) fn workspace(a: &App) {
    let node = selected(a);
    by_id("edit-light-panel").set_hidden(node.is_none());
    let Some(light) = node.and_then(|n| n.light) else { return };
    input("edit-light-color").set_value(&hex(light.color));
    input("edit-light-intensity").set_value_as_number(light.intensity as f64);
    input("edit-light-radius").set_value_as_number(light.radius as f64);
    set_text("edit-light-values", &format!("强度 {:.1} · 范围 {:.1} 米", light.intensity, light.radius));
}

fn save(a: &mut App) {
    let Some(id) = selected(a).map(|n| n.id) else { return };
    let Some(color) = parse_hex(&input("edit-light-color").value()) else { return };
    let light = PointLight {
        color,
        intensity: (input("edit-light-intensity").value_as_number() as f32).clamp(0.0, 100.0),
        radius: (input("edit-light-radius").value_as_number() as f32).clamp(0.1, 100.0),
    };
    let Some(mut next) = a.placement.edits.clone() else { return };
    if next.mutate_node(id, |n| n.light = Some(light)).is_some() { apply(a, next, true); }
    else { set_text("edit-status", "灯光参数无效"); }
}

pub(super) fn wire() {
    let host = el("fieldset", "edit-light-panel");
    host.set_id("edit-light-panel");
    host.set_hidden(true);
    let _ = host.append_child(&el_text("legend", "", "点光源"));
    for (id, label, kind, lo, hi, step) in [
        ("edit-light-color", "颜色", "color", "", "", ""),
        ("edit-light-intensity", "强度", "range", "0", "100", "0.1"),
        ("edit-light-radius", "范围（米）", "range", "0.1", "100", "0.1"),
    ] {
        let row = el("label", "edit-row caption");
        let _ = row.append_child(&el_text("span", "", label));
        let field = el("input", "input");
        field.set_id(id);
        let _ = field.set_attribute("type", kind);
        if !lo.is_empty() { let _ = field.set_attribute("min", lo); let _ = field.set_attribute("max", hi); let _ = field.set_attribute("step", step); }
        let _ = row.append_child(&field);
        let _ = host.append_child(&row);
    }
    let values = el("p", "caption"); values.set_id("edit-light-values");
    let _ = host.append_child(&values);
    let _ = host.append_child(&el_text("p", "caption", "灯光仅在编辑器预览中照亮场景；原版 PointLight 没有颜色/强度/范围字段，应用到游戏时会列入遗漏。"));
    let old = input("edit-destination").parent_element().unwrap();
    let _ = old.parent_node().unwrap().insert_before(&host, Some(&old));
    for id in ["edit-light-color", "edit-light-intensity", "edit-light-radius"] {
        // "change" fires once per gesture, so one drag is one undo step.
        on(&input(id), "change", |_: web_sys::Event| { let state = app(); let mut a = state.borrow_mut(); save(&mut a); });
        on(&input(id), "input", |_: web_sys::Event| {
            set_text("edit-light-values", &format!("强度 {:.1} · 范围 {:.1} 米",
                input("edit-light-intensity").value_as_number(), input("edit-light-radius").value_as_number()));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_round_trips_through_srgb_hex() {
        assert_eq!(hex([1.0; 3]), "#ffffff");
        assert_eq!(hex([0.0; 3]), "#000000");
        let c = parse_hex("#ff8040").unwrap();
        assert_eq!(hex(c), "#ff8040");
        assert!(parse_hex("ff8040").is_none() && parse_hex("#ff80").is_none() && parse_hex("#gg0000").is_none());
    }
}
