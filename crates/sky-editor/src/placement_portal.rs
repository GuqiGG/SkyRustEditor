//! Authored portal controls; project links use exact indexed directories, not ambiguous names.
use super::*;
use crate::edit_travel;

pub(super) fn resolve_level<'a>(levels: &'a [sky_assets::LevelEntry], text: &str) -> Option<&'a sky_assets::LevelEntry> {
    let text = text.trim();
    if let Some(exact) = levels.iter().find(|e| e.objects.is_some() && e.dir.eq_ignore_ascii_case(text)) { return Some(exact); }
    let mut named = levels.iter().filter(|e| e.objects.is_some() && e.name.eq_ignore_ascii_case(text));
    let first = named.next()?;
    named.next().is_none().then_some(first)
}

fn selected(a: &App) -> Option<&PropNode> {
    let id = a.placement.selected?;
    a.placement.nodes().iter().find(|n| n.id == id && n.kind == PropKind::Portal)
}

fn destination_nodes(a: &App, dir: &str) -> Vec<PropNode> {
    if a.level_entry.as_ref().is_some_and(|e| e.dir == dir) { return a.placement.nodes().to_vec(); }
    let Some(index) = &a.index else { return Vec::new() };
    let project = js_sys::Reflect::get(&window(), &"skyProjectId".into()).ok().and_then(|v| v.as_string());
    Placement::load(&index.fingerprint, dir, project.as_deref()).nodes().to_vec()
}

pub(super) fn workspace(a: &App) {
    let destination = select("edit-portal-map");
    let checkpoint = select("edit-portal-checkpoint");
    let node = selected(a);
    by_id("edit-portal-settings").set_hidden(node.is_none());
    if node.is_none() { return; }
    let node = node.unwrap();
    clear(&destination);
    option(&destination, "", "请选择目的地图");
    if let Some(index) = &a.index {
        let mut levels: Vec<_> = index.levels.iter().filter(|e| e.objects.is_some()).collect();
        levels.sort_by(|a,b| a.name.cmp(&b.name).then(a.dir.cmp(&b.dir)));
        for level in levels {
            option(&destination, &level.dir, &format!("{} · {}", level.name, level.region));
            if let Some(el) = destination.last_element_child() { let _ = el.set_attribute("title", &level.dir); }
        }
    }
    let dir = node.destination_dir.as_deref().unwrap_or("");
    destination.set_value(dir);
    clear(&checkpoint);
    option(&checkpoint, "", "原版出生点 / 默认存档点");
    for point in destination_nodes(a, dir).iter().filter(|n| n.kind == PropKind::Checkpoint) {
        option(&checkpoint, &point.id.to_string(), &format!("存档点 #{} · {:.1}, {:.1}, {:.1}", point.id, point.position[0], point.position[1], point.position[2]));
    }
    if let Some(id) = node.destination_node_id {
        if !destination_nodes(a, dir).iter().any(|n| n.id == id && n.kind == PropKind::Checkpoint) {
            option(&checkpoint, &id.to_string(), &format!("存档点 #{id}（已不存在）"));
        }
        checkpoint.set_value(&id.to_string());
    }
    by_id("edit-portal-travel").unchecked_into::<HtmlButtonElement>().set_disabled(dir.is_empty());
}

fn save_destination(a: &mut App, dir: &str, checkpoint: Option<u32>) {
    let Some(id) = selected(a).map(|n| n.id) else { return };
    let dest = if dir.trim().is_empty() && checkpoint.is_none() { None } else {
        let Some(level) = a.index.as_ref().and_then(|idx| resolve_level(&idx.levels, dir)) else {
            set_text("edit-status", "目的地图不存在或名称不唯一，请从地图列表选择"); return;
        };
        Some(level.dir.clone())
    };
    if let (Some(dir), Some(cp)) = (dest.as_deref(), checkpoint) {
        if !destination_nodes(a, dir).iter().any(|n| n.id == cp && n.kind == PropKind::Checkpoint) {
            set_text("edit-status", "目标存档点不存在；请先在目标地图放置存档点"); return;
        }
    }
    let Some(mut next) = a.placement.edits.clone() else { return };
    if next.mutate_node(id, |n| { n.destination_dir = dest; n.destination_node_id = checkpoint; }).is_some() {
        apply(a, next, true);
    }
}

pub(super) fn wire() {
    let host = el("fieldset", "edit-portal-panel");
    host.set_id("edit-portal-panel");
    let _ = host.append_child(&el_text("legend", "", "跨地图传送器"));
    let place = el_text("button", "btn", "放置传送器");
    place.set_id("edit-place-portal");
    let _ = place.set_attribute("type", "button");
    let _ = host.append_child(&place);
    let settings = el("div", ""); settings.set_id("edit-portal-settings"); settings.set_hidden(true);
    for (id, label) in [("edit-portal-map", "目标地图"), ("edit-portal-checkpoint", "落点")] {
        let row = el("label", "edit-row caption");
        let _ = row.append_child(&el_text("span", "", label));
        let field = el("select", "input"); field.set_id(id);
        let _ = row.append_child(&field); let _ = settings.append_child(&row);
    }
    let travel = el_text("button", "btn", "测试传送（保留编辑模式）"); travel.set_id("edit-portal-travel");
    let _ = travel.set_attribute("type", "button"); let _ = settings.append_child(&travel);
    let _ = settings.append_child(&el_text("p", "caption", "退出编辑后可步行穿过传送门。要应用到游戏，请选择跨地图和默认落点；应用前会检查原版地图是否支持。"));
    let _ = host.append_child(&settings);
    let old = input("edit-destination").parent_element().unwrap();
    let _ = old.parent_node().unwrap().insert_before(&host, Some(&old));
    old.set_attribute("title", "高级目的地：精确地图目录#存档点ID").ok();
    on(&place, "click", |_: MouseEvent| {
        let state = app(); let mut a = state.borrow_mut();
        select("edit-asset").set_value("portal");
        sync_tiles("edit-asset-grid", "portal");
        change_tool(&mut a, Tool::Place);
        set_text("edit-status", "点击地面放置传送器，再选择目的地图；用 G/R/S 调整范围");
    });
    on(&select("edit-portal-map"), "change", |_: web_sys::Event| {
        let state = app(); let mut a = state.borrow_mut();
        save_destination(&mut a, &select("edit-portal-map").value(), None);
    });
    on(&select("edit-portal-checkpoint"), "change", |_: web_sys::Event| {
        let state = app(); let mut a = state.borrow_mut();
        let value = select("edit-portal-checkpoint").value();
        let checkpoint = if value.is_empty() { None } else { let Ok(id) = value.parse() else { return }; Some(id) };
        save_destination(&mut a, &select("edit-portal-map").value(), checkpoint);
    });
    on(&travel, "click", |_: MouseEvent| {
        let travel = {
            let state = app(); let a = state.borrow();
            selected(&a).and_then(|node| edit_travel::portal_travel(a.index.as_ref()?, a.level_entry.as_ref()?, a.placement.nodes(), node,
                || edit_travel::arrival(&a.placement, None).or(a.payload.as_ref()?.spawn)))
        };
        if let Some(travel) = travel { crate::app::preview_edit_travel(travel); }
        else { set_text("edit-status", "无法传送：请检查目标地图与存档点"); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_map_names_require_exact_directory() {
        let level = |dir: &str| sky_assets::LevelEntry { name: "Home".into(), region: "home".into(), dir: dir.into(), objects: Some("Objects.bin".into()), baked: None, resources: None, bytes: 0 };
        let levels = [level("initial/Data/Levels/Home"), level("zlegacy/Data/Levels/Home")];
        assert!(resolve_level(&levels, "Home").is_none());
        assert_eq!(resolve_level(&levels, "ZLEGACY/data/levels/home").unwrap().dir, levels[1].dir);
        assert!(resolve_level(&levels, "missing").is_none());
    }
}
