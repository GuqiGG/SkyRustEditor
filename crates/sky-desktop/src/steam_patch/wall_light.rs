use super::*;

// The native collision cube is hidden by render=false, not by changing its shader.
pub(super) fn barrier_binding(assets: &Path, local: &[Def], level_defs: &[Def], target: &Tgcl, platform: ExportPlatform) -> Result<(u32, Vec<Value>, String)> {
    let ty = target.type_index("LevelMesh").ok_or("空气墙：目标地图缺少 LevelMesh schema")?;
    let source = assets.join("initial/Data/Levels/CandleSpace");
    let bytes = fs::read(source.join(OBJECTS))?;
    let native = Tgcl::parse(&bytes)?;
    let donor = native.objects_of("LevelMesh").find(|donor| barrier_donor(*donor).is_ok())
        .ok_or("空气墙：原版中没有经过验证的启用隐藏碰撞 Cube")?;
    let resources = defs(&source.join("Resources.lua"))?;
    let resource = resources.iter().find(|resource| resource.kind == "Mesh" && resource.name == "Cube")
        .ok_or("空气墙：原版 Cube 未注册")?;
    check_cube_resource(resource)?;
    let mesh = load_mesh(assets, BLOCK)?;
    if mesh.skinned || mesh.lods.iter().any(|lod| lod.normals_stripped) { return Err("空气墙：原版碰撞 Cube 网格不兼容".into()); }
    if platform == ExportPlatform::Steam { super::super::native_resources::verify_existing(assets, BLOCK)?; }
    // Stock invisible walls reference the level's own "Cube" registration. A second Mesh alias of
    // the same collision source is not something the stock data ever does (suspected load crash),
    // so reuse the level registration whenever it is identical; alias only as a fallback.
    let (name, registration) = if level_defs.iter().any(|d| d.kind == "Mesh" && d.name == resource.name && d.fields == resource.fields) {
        (resource.name.clone(), String::new())
    } else {
        native_alias(local, resource, BLOCK)?
    };
    let mut values = donor_values(target, ty, donor)?;
    set(&target.types[ty as usize], &mut values, "resourceName", Value::Str(name))?;
    configure_barrier(&target.types[ty as usize], &mut values)?;
    Ok((ty, values, registration))
}

pub(super) fn check_cube_resource(resource: &Def) -> Result<()> {
    if resource.source_stem().as_deref() != Some("Cube") || resource.get("registerCollision") != Some("true") {
        return Err("空气墙：原版 Cube 碰撞注册未验证".into());
    }
    for field in ["computeOcclusions", "computeEdges", "computeAdjacency", "compressPositions", "compressUvs", "stripUv13", "stripNormals", "forceIndex32", "stripAnimation"] {
        if resource.get(field) != Some("false") { return Err(format!("空气墙：Cube 处理参数 {field} 未验证").into()); }
    }
    Ok(())
}

pub(super) fn barrier_donor(donor: ObjView<'_>) -> Result<()> {
    if donor.type_name() != "LevelMesh" || donor.str("resourceName") != Some("Cube") { return Err("not a native Cube collider".into()); }
    for (field, required) in [("enabled", true), ("collision", true), ("render", false), ("passthrough", false),
        ("isInvisibleColliderOnly", false), ("isTransformOnly", false), ("animated", false), ("spriteRendering", false),
        ("vertSprings", false), ("preprocessVerts", false), ("networked", false), ("floppySpine", false), ("jumpGuardOnly", false)] {
        if donor.bool(field) != Some(required) { return Err(format!("unverified native collider field {field}").into()); }
    }
    if donor.floats::<16>("transform").is_none() || donor.u32("bstGuid").is_none() { return Err("native collider identity is incomplete".into()); }
    for (field, value) in donor.tgcl.types[donor.obj.ty as usize].fields.iter().zip(&donor.obj.values) {
        if matches!(value, Value::Ref(_) | Value::Refs(_)) || matches!(value, Value::Structs(_)) && field.name != "shaderParams" {
            return Err(format!("native collider has unverified reference field {}", field.name).into());
        }
    }
    Ok(())
}

pub(super) fn configure_barrier(def: &TypeDef, values: &mut [Value]) -> Result<()> {
    for (field, enabled) in [("render", false), ("collision", true), ("enabled", true), ("baked", false),
        ("passthrough", false), ("isInvisibleColliderOnly", false), ("isTransformOnly", false),
        ("occludeCamera", false), ("jumpable", false), ("jumpAuto", false), ("jumpGuardOnly", false),
        ("playSoundIfRepulsion", false), ("castShadow", false), ("networked", false),
        ("animationPlayDefault", false), ("animationRandomStartFrame", false), ("motionBlur", false)] {
        let field_def = def.fields.iter().find(|candidate| candidate.name == field)
            .ok_or_else(|| format!("空气墙：缺少原生字段 {field}"))?;
        if field_def.kind != FieldKind::Pod(1) { return Err(format!("空气墙：原生字段 {field} 类型不兼容").into()); }
        set(def, values, field, Value::Pod(vec![u8::from(enabled)]))?;
    }
    Ok(())
}

pub(super) fn light_binding(target: &Tgcl) -> Result<(u32, Vec<Value>, Option<String>, Dependencies)> {
    if target.type_index("PointLight").is_some_and(|ty| {
        let fields = &target.types[ty as usize].fields;
        fields.len() == 1 && fields[0].name == "transform" && fields[0].kind == FieldKind::Pod(64)
    }) {
        return Err("原版 PointLight 只有 transform，未发现对应颜色／强度／半径的原生字段；为避免丢失打光参数，此灯仅保留在编辑器预览，不写入游戏".into());
    }
    Err("此地图没有已验证的颜色／强度／半径点光 schema；此灯仅保留在编辑器预览，不写入游戏".into())
}
