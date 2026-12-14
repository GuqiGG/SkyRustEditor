use super::*;
use sky_core::scene_edits::MaterialOverride;

fn selected_asset(a: &App) -> Option<&PropNode> {
    let id = a.placement.selected.filter(|_| a.placement.multi.len() <= 1)?;
    a.placement.nodes().iter().find(|node| node.id == id && node.kind == PropKind::Asset)
}

pub(super) fn workspace(a: &App) {
    if document().get_element_by_id("edit-material-properties").is_none() { mount(); }
    let node = selected_asset(a);
    by_id("edit-material-properties").set_hidden(node.is_none());
    let Some(node) = node else { return };
    let material = node.material_override.unwrap_or_default();
    set_range("roughness", material.roughness);
    set_range("smoothness", material.smoothness());
    let rgb = material.emissive.unwrap_or([1.0; 3]);
    input("edit-material-emissive").set_value(&format!("#{:02x}{:02x}{:02x}", (rgb[0] * 255.0).round() as u8, (rgb[1] * 255.0).round() as u8, (rgb[2] * 255.0).round() as u8));
    set_range("strength", Some(material.emissive_strength));
}

fn set_range(field: &str, value: Option<f32>) {
    let slider = input(&format!("edit-material-{field}"));
    slider.set_value(&format!("{:.2}", value.unwrap_or(0.5)));
    show_range_value(field, value);
}

fn show_range_value(field: &str, value: Option<f32>) {
    let text = value.map(|value| format!("{value:.2}")).unwrap_or_else(|| "原材质".into());
    set_text(&format!("edit-material-{field}-value"), &text);
    let _ = input(&format!("edit-material-{field}")).set_attribute("aria-valuetext", &text);
}

fn mount() {
    let panel = el("div", ""); panel.set_id("edit-material-properties");
    let _ = panel.append_child(&el_text("strong", "", "物体材质"));
    for (id, title, kind, max) in [
        ("roughness", "粗糙度", "range", "1"),
        ("smoothness", "光滑度", "range", "1"),
        ("emissive", "自发光颜色", "color", ""),
        ("strength", "自发光强度", "range", "100"),
    ] {
        let row = el("div", "edit-material-row");
        let label = el_text("label", "", title);
        let field = el("input", ""); field.set_id(&format!("edit-material-{id}"));
        let _ = label.set_attribute("for", &field.id());
        let _ = field.set_attribute("type", kind);
        let _ = row.append_child(&label);
        let _ = row.append_child(&field);
        if kind == "range" {
            let _ = field.set_attribute("min", "0");
            let _ = field.set_attribute("max", max);
            let _ = field.set_attribute("step", "0.01");
            let output = el("output", "");
            output.set_id(&format!("edit-material-{id}-value"));
            let _ = output.set_attribute("for", &field.id());
            let _ = output.set_attribute("aria-hidden", "true");
            let _ = row.append_child(&output);
            // Update the readouts during movement. Native change commits only the released value.
            on(&field, "input", move |_: web_sys::Event| {
                let value = input(&format!("edit-material-{id}")).value_as_number() as f32;
                show_range_value(id, Some(value));
                match id {
                    "roughness" => set_range("smoothness", Some(1.0 - value)),
                    "smoothness" => set_range("roughness", Some(1.0 - value)),
                    _ => {}
                }
            });
            on(&field, "pointercancel", |_: web_sys::Event| workspace(&app().borrow()));
        }
        on(&field, "change", move |_: web_sys::Event| change(id));
        let _ = panel.append_child(&row);
    }
    let reset = el_text("button", "btn", "恢复原材质"); reset.set_id("edit-material-reset");
    let _ = reset.set_attribute("type", "button");
    on(&reset, "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        let Some(node) = selected_asset(&a).filter(|node| node.material_override.is_some()) else { return };
        let id = node.id;
        let Some(mut edits) = a.placement.edits.clone() else { return };
        if edits.mutate_node(id, |node| node.material_override = None).is_some() { apply(&mut a, edits, true); }
    });
    let _ = panel.append_child(&reset);
    let _ = panel.append_child(&el_text("small", "", "编辑器近似预览。原版导出仅支持已验证的 shader 字段；不支持时会阻止导出并说明原因。原生自发光可受贴图调制。"));
    let anchor = by_id("edit-transform");
    if let Some(parent) = anchor.parent_element() {
        let _ = parent.insert_before(&panel, anchor.next_sibling().as_ref());
    }
}

fn change(field: &str) {
    let state = app(); let mut a = state.borrow_mut();
    let Some(node) = selected_asset(&a) else { return };
    let id = node.id;
    let previous = node.material_override;
    let mut material = previous.unwrap_or_default();
    match field {
        "roughness" | "smoothness" => {
            let value = input(&format!("edit-material-{field}")).value_as_number() as f32;
            material.roughness = Some(if field == "smoothness" { 1.0 - value } else { value });
        }
        "emissive" => {
            let color = input("edit-material-emissive").value();
            let Ok(color) = u32::from_str_radix(color.trim_start_matches('#'), 16) else { workspace(&a); return };
            material.emissive = Some([((color >> 16) & 255) as f32 / 255.0, ((color >> 8) & 255) as f32 / 255.0, (color & 255) as f32 / 255.0]);
        }
        "strength" => {
            material.emissive_strength = input("edit-material-strength").value_as_number() as f32;
            if material.emissive_strength > 0.0 && material.emissive.is_none() { material.emissive = Some([1.0; 3]); }
        }
        _ => return,
    }
    if !material.is_valid() { workspace(&a); return; }
    let value = (material != MaterialOverride::default()).then_some(material);
    if value == previous { workspace(&a); return; }
    let Some(mut edits) = a.placement.edits.clone() else { return };
    if edits.mutate_node(id, |node| node.material_override = value).is_some() { apply(&mut a, edits, true); }
}
