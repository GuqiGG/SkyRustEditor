use super::{defs, fs, set, ExportPlatform, FieldKind, Path, PropNode, Result, Tgcl, Value, OBJECTS};

// Empirical Steam safety budget: stock 10 + 5 new crashed with ObjectPool capacity 13.
// Count all native records, including disabled portals, because allocation happens first.
pub(super) const STEAM_PORTAL_BUDGET: usize = 13;
pub(super) fn check_budget(platform: ExportPlatform, current: usize) -> Result<()> {
    if platform == ExportPlatform::Steam && current >= STEAM_PORTAL_BUDGET {
        return Err(format!("传送门原生数量已达 {current}，超过安全容量 {}；此门不写入游戏，编辑器节点仍保留", STEAM_PORTAL_BUDGET).into());
    }
    Ok(())
}

const DONOR_NAME: &str = "BstNode_610472871";
const DONOR_GUID: u32 = 610472871;
const CUSTOM: u32 = 10;
const COMMON_FIELDS: &[(&str, FieldKind)] = &[
    ("tryToResume", FieldKind::Pod(1)), ("customHintText", FieldKind::Str),
    ("resourceBundle", FieldKind::Str), ("customColor", FieldKind::Pod(16)),
    ("flipY", FieldKind::Pod(1)), ("customLevelName", FieldKind::Str),
    ("bstGuid", FieldKind::Pod(4)), ("enabled", FieldKind::Pod(1)),
    ("customSoundName", FieldKind::Str), ("flipX", FieldKind::Pod(1)),
    ("visualOnly", FieldKind::Pod(1)), ("uvBounds", FieldKind::Pod(16)),
    ("transform", FieldKind::Pod(64)), ("texture", FieldKind::Str),
    ("portalType", FieldKind::Pod(4)),
];
const EXTENDED_FIELDS: &[(&str, FieldKind)] = &[
    ("pulseIntensity", FieldKind::Pod(4)), ("groundReflectionVerticalOffset", FieldKind::Pod(4)),
    ("textureBrightness", FieldKind::Pod(4)), ("addGroundReflection", FieldKind::Pod(1)),
    ("hightlightIntensity", FieldKind::Pod(4)),
];

fn destination(assets: &Path, level: &Path, node: &PropNode, platform: ExportPlatform) -> Result<String> {
    if node.destination_node_id.is_some() {
        return Err("原生传送门不支持编辑器自定义落点，请选择默认落点".into());
    }
    let dir = node.destination_dir.as_deref().ok_or("请为传送门选择目标地图")?;
    if !super::super::valid_level(dir) || (platform == ExportPlatform::Android && !dir.split('/').next().is_some_and(|name| name.eq_ignore_ascii_case("initial"))) {
        return Err("目标必须是当前游戏版本内的原版地图目录".into());
    }
    let target = assets.join(dir).canonicalize().map_err(|_| "当前游戏资源中找不到目标地图")?;
    if target == level {
        return Err("原生传送门仅支持跨地图，当前地图内的传送请在编辑器使用".into());
    }
    let objects = target.join(OBJECTS).canonicalize().map_err(|_| "目标缺少原版地图对象文件")?;
    if !target.starts_with(assets) || !objects.starts_with(&target) || !objects.is_file() {
        return Err("目标地图对象文件不在原版资源目录内".into());
    }
    let name = target.file_name().and_then(|name| name.to_str()).ok_or("无效的原版地图名称")?;
    if !dir.rsplit('/').next().is_some_and(|part| name.eq_ignore_ascii_case(part)) || name.len() >= 32 {
        return Err("目标目录与原版地图名称不一致或名称过长".into());
    }
    if platform == ExportPlatform::Steam {
        let mut matches = 0;
        for bundle in fs::read_dir(assets)? {
            let bundle = bundle?;
            if bundle.file_name().eq_ignore_ascii_case("zlegacy") { continue; }
            if bundle.path().join("Data/Levels").join(name).join(OBJECTS).is_file() { matches += 1; }
        }
        if matches != 1 { return Err("原生传送门使用地图名称，目标名称在当前资源中不唯一".into()); }
    }
    Ok(name.to_owned())
}

pub(super) fn binding(assets: &Path, level: &Path, tgcl: &Tgcl, node: &PropNode, platform: ExportPlatform) -> Result<(u32, Vec<Value>)> {
    if node.material_override.is_some() || node.scale.iter().any(|&s| s <= 0.0) {
        return Err("原生传送门要求正缩放，使用原版材质".into());
    }
    let ty = tgcl.type_index("Portal").ok_or("当前地图没有原生 Portal 数据结构")?;
    let schema = &tgcl.types[ty as usize];
    let known_fields: Vec<_> = if schema.fields.len() == COMMON_FIELDS.len() {
        COMMON_FIELDS.iter().collect()
    } else {
        COMMON_FIELDS.iter().chain(EXTENDED_FIELDS).collect()
    };
    if schema.fields.len() != known_fields.len() || !known_fields.iter().all(|(name, kind)| {
        schema.fields.iter().filter(|f| f.name == *name && f.kind == *kind).count() == 1
    }) {
        return Err("当前地图的原生 Portal 字段布局尚未验证".into());
    }
    let name = destination(assets, level, node, platform)?;
    let resources = assets.join("initial/Data/Resources");
    if !defs(&resources.join("Persistent.lua"))?.iter().any(|def| def.kind == "ImageRegion" && def.name == "PortalWhite" && def.get("image") == Some("Portal")) {
        return Err("当前版本缺少原版 PortalWhite 贴图区域")?;
    }
    // shortcut: one stock custom portal donor, expand only with verified schemas and donor data.
    let donor_dir = assets.join(match platform {
        ExportPlatform::Steam => "dawn/Data/Levels/MainStreet",
        ExportPlatform::Android => "initial/Data/Levels/MainStreet",
    });
    let loaded;
    let donors = if donor_dir.canonicalize().is_ok_and(|path| path == level) { tgcl } else {
        let file = donor_dir.join(OBJECTS).canonicalize().map_err(|_| "缺少当前游戏版本的 MainStreet 原版传送门模板")?;
        if !file.starts_with(assets) { return Err("原版传送门模板不在当前资源目录内".into()); }
        loaded = Tgcl::parse(&fs::read(file)?)?;
        &loaded
    };
    let donor = donors.objects_of("Portal").find(|o| o.obj.name == DONOR_NAME && o.u32("bstGuid") == Some(DONOR_GUID)
        && o.u32("portalType") == Some(CUSTOM) && o.str("customLevelName") == Some("MainStreet_Soundbath")
        && o.str("texture") == Some("PortalWhite") && o.str("resourceBundle") == Some("")
        && o.bool("visualOnly") == Some(false) && o.bool("tryToResume") == Some(false))
        .ok_or("当前版本缺少已核对的原版跨地图传送门模板")?;
    let donor_schema = &donors.types[donor.obj.ty as usize];
    let mut values = schema.fields.iter().map(|field| {
        donor_schema.fields.iter().position(|f| f.name == field.name && f.kind == field.kind)
            .and_then(|i| donor.obj.values.get(i)).cloned().ok_or_else(|| format!("原版传送门模板缺少字段 {}", field.name))
    }).collect::<std::result::Result<Vec<_>, _>>()?;
    set(schema, &mut values, "customLevelName", Value::Str(name))?;
    set(schema, &mut values, "customHintText", Value::Str(String::new()))?;
    Ok((ty, values))
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn steam_budget_allows_up_to_thirteen_total_portals() {
        // Stock 10 + new: indices 10, 11, 12 pass; the 4th new portal (count 13) is refused.
        for current in 0..STEAM_PORTAL_BUDGET { assert!(check_budget(ExportPlatform::Steam, current).is_ok()); }
        assert!(check_budget(ExportPlatform::Steam, 13).is_err());
        assert!(check_budget(ExportPlatform::Steam, 15).is_err());
    }

    #[test]
    fn android_is_not_limited_by_steam_budget() {
        assert!(check_budget(ExportPlatform::Android, 20).is_ok());
    }
}
