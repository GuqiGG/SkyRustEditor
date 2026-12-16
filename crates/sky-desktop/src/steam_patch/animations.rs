use anyhow::{anyhow, bail, Context, Result};
use sky_core::scene_edits::{AnimationTarget, ObjectAnimation, PropKind, SceneEdits};
use sky_core::Reader;
use sky_formats::{level, tgcl::{FieldKind, Object, Tgcl, TypeDef, Value, NULL_REF}};
use std::{collections::{BTreeMap, HashMap, HashSet}, fs, path::Path};

#[cfg(test)]
#[path = "animations_tests.rs"]
mod tests;

#[path = "animation_keys.rs"]
mod keys;

const TEMPLATE_LEVEL: &str = "initial/Data/Levels/CandleSpace/Objects.level.bin";
const ANIMATION_TYPES: [&str; 4] = ["Marker", "Rail", "Clump", "MoveObjectAlongRail"];

fn word(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(data.get(offset..offset + 4).ok_or_else(|| anyhow!("truncated TGCL header"))?.try_into()?))
}

fn put_word(data: &mut [u8], offset: usize, value: u32) -> Result<()> {
    data.get_mut(offset..offset + 4).ok_or_else(|| anyhow!("truncated TGCL header"))?.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn field_index(ty: &TypeDef, name: &str) -> Result<usize> {
    ty.fields.iter().position(|field| field.name == name).ok_or_else(|| anyhow!("missing {} field {name}", ty.name))
}

fn put_value(ty: &TypeDef, values: &mut [Value], name: &str, value: Value) -> Result<()> {
    let index = field_index(ty, name)?;
    if !matches!((&ty.fields[index].kind, &value), (FieldKind::Pod(n), Value::Pod(b)) if *n as usize == b.len())
        && !matches!((&ty.fields[index].kind, &value), (FieldKind::Ref, Value::Ref(_)) | (FieldKind::RefArray, Value::Refs(_)))
    {
        bail!("incompatible {}.{name} schema", ty.name);
    }
    values[index] = value;
    Ok(())
}

fn pod(values: impl IntoIterator<Item = f32>) -> Value {
    Value::Pod(values.into_iter().flat_map(f32::to_le_bytes).collect())
}

fn same_schema(a: &TypeDef, b: &TypeDef) -> bool {
    a.fields.len() == b.fields.len() && a.fields.iter().zip(&b.fields).all(|(x, y)| {
        x.name == y.name && match (x.kind, y.kind) {
            (FieldKind::StructArray(x), FieldKind::StructArray(y)) => x == y,
            (a, b) => a == b,
        }
    })
}

fn defaults(types: &[TypeDef], ty: u32, template_types: &[TypeDef], template: &Object) -> Result<Vec<Value>> {
    let def = types.get(ty as usize).ok_or_else(|| anyhow!("animation type index out of range"))?;
    let donor_def = template_types.get(template.ty as usize).ok_or_else(|| anyhow!("animation template type index out of range"))?;
    let same_fields = def.fields.len() == donor_def.fields.len() && def.fields.iter().zip(&donor_def.fields).all(|(a, b)| a.name == b.name && match (a.kind, b.kind) {
        (FieldKind::StructArray(_), FieldKind::StructArray(_)) => true,
        (x, y) => x == y,
    });
    if template.values.len() != def.fields.len() || !same_fields {
        bail!("animation template schema mismatch for {}", def.name);
    }
    Ok(def.fields.iter().zip(&template.values).map(|(field, value)| match field.kind {
        FieldKind::Ref => Value::Ref(NULL_REF),
        FieldKind::RefArray => Value::Refs(Vec::new()),
        FieldKind::StructArray(_) => Value::Structs(Vec::new()),
        _ => value.clone(),
    }).collect())
}

fn references(value: &Value, slots: &mut u64) -> Result<()> {
    match value {
        Value::Ref(_) => *slots = slots.checked_add(1).ok_or_else(|| anyhow!("TGCL reference slot count overflow"))?,
        Value::Refs(items) => *slots = slots.checked_add(items.len() as u64).ok_or_else(|| anyhow!("TGCL reference slot count overflow"))?,
        Value::Structs(items) => for item in items { for value in item { references(value, slots)?; } },
        _ => {}
    }
    Ok(())
}

fn ref_slot_count(tgcl: &Tgcl) -> Result<u32> {
    let mut count = 0u64;
    for object in &tgcl.objects { for value in &object.values { references(value, &mut count)?; } }
    u32::try_from(count).context("TGCL reference slot count exceeds u32")
}

fn refs(object: &sky_formats::tgcl::ObjView<'_>, field: &str) -> Vec<u32> {
    match object.get(field) {
        Some(Value::Ref(index)) if *index != NULL_REF => vec![*index],
        Some(Value::Refs(indices)) => indices.iter().copied().filter(|i| *i != NULL_REF).collect(),
        _ => Vec::new(),
    }
}

fn leaves(tgcl: &Tgcl, field: &str, root: sky_formats::tgcl::ObjView<'_>) -> Vec<u32> {
    let mut pending: Vec<_> = refs(&root, field).into_iter().rev().collect();
    let mut visited = HashSet::new();
    let mut result = Vec::new();
    while let Some(index) = pending.pop() {
        if !visited.insert(index) { continue; }
        let Some(object) = tgcl.view(index) else { continue };
        if object.type_name() == "Clump" { pending.extend(refs(&object, "data").into_iter().rev()); }
        else { result.push(index); }
    }
    result
}

fn check_mesh_target(tgcl: &Tgcl, ordinal: u32, label: &str) -> Result<()> {
    let object = tgcl.view(ordinal).ok_or_else(|| anyhow!("{label} does not resolve to a native object"))?;
    if object.type_name() != "LevelMesh" || object.str("resourceName").is_none_or(str::is_empty)
        || object.bool("render") == Some(false)
    {
        bail!("{label} is not an exportable LevelMesh");
    }
    Ok(())
}

fn resolve_targets(tgcl: &Tgcl, scene: &SceneEdits, node_objects: &HashMap<u32, u32>) -> Result<BTreeMap<AnimationTarget, u32>> {
    let mut instances = level::mesh_instances(tgcl);
    instances.extend(level::beamo_instances(tgcl, &level::materials(tgcl)));
    let node_ordinals: HashSet<_> = node_objects.values().copied().collect();
    let original_instances: Vec<_> = instances.into_iter().filter(|instance| !node_ordinals.contains(&instance.object)).collect();
    let mut resolved = std::collections::BTreeMap::new();
    for animation in scene.animations() {
        let target = match animation.target {
            AnimationTarget::Node(id) => {
                if scene.node(id).is_none_or(|node| node.kind != PropKind::Asset) { bail!("animation node #{id} is not an exported asset"); }
                *node_objects.get(&id).ok_or_else(|| anyhow!("animation node #{id} was not exported as a native mesh"))?
            }
            AnimationTarget::OriginalInstance(index) => original_instances.get(index as usize)
                .ok_or_else(|| anyhow!("original mesh #{index} is missing or is not an exportable mesh"))?.object,
        };
        check_mesh_target(tgcl, target, &format!("animation target {:?}", animation.target))?;
        resolved.insert(animation.target, target);
    }
    Ok(resolved)
}

fn reject_parent_overlap(tgcl: &Tgcl, target: u32) -> Result<()> {
    for parent in tgcl.objects_of("Parent").filter(|p| p.bool("enabled").unwrap_or(true)) {
        if leaves(tgcl, "children", parent).contains(&target) || leaves(tgcl, "parent", parent).contains(&target) {
            bail!("animation target #{target} participates in a native Parent relationship; exporting this path could affect inherited motion");
        }
    }
    Ok(())
}

fn references_object(value: &Value, target: u32) -> bool {
    match value {
        Value::Ref(index) => *index == target,
        Value::Refs(indices) => indices.contains(&target),
        Value::Structs(items) => items.iter().flatten().any(|value| references_object(value, target)),
        _ => false,
    }
}

fn safe_existing_drivers(tgcl: &Tgcl, target: u32) -> Result<Vec<u32>> {
    let mut stop = Vec::new();
    for kind in ["MoveObjectAlongRail", "RotateObject", "TransformObject"] {
        for driver in tgcl.objects_of(kind) {
            if !leaves(tgcl, "objects", driver).contains(&target) { continue; }
            let closure = leaves(tgcl, "objects", driver);
            if closure.len() != 1 || closure[0] != target {
                bail!("animation target #{target} shares a native {kind} controller with other objects");
            }
            if tgcl.objects.iter().any(|object| object.values.iter().any(|value| references_object(value, driver.index))) {
                bail!("animation target #{target} has an externally referenced {kind} controller; refusing to leave a trigger that could restart it");
            }
            if driver.bool("enabled").unwrap_or(true) && driver.bool("autoStart").unwrap_or(false) {
                stop.push(driver.index);
            } else {
                bail!("animation target #{target} has a native {kind} controller that may start later; refusing ambiguous replacement");
            }
        }
    }
    Ok(stop)
}

fn skip_fields(reader: &mut Reader<'_>, types: &[TypeDef], ty: u32, depth: u32) -> Result<()> {
    if depth > 8 { bail!("TGCL struct nesting too deep"); }
    let def = types.get(ty as usize).ok_or_else(|| anyhow!("TGCL type index out of range"))?;
    for field in &def.fields {
        match field.kind {
            FieldKind::Pod(size) => reader.skip(size as usize)?,
            FieldKind::Str => { reader.cstr()?; }
            FieldKind::Ref => reader.skip(4)?,
            FieldKind::RefArray => { let count = reader.u32()? as usize; reader.skip(count.checked_mul(4).ok_or_else(|| anyhow!("TGCL reference array overflow"))?)?; }
            FieldKind::StructArray(child) => { let count = reader.u32()?; for _ in 0..count { skip_fields(reader, types, child, depth + 1)?; } }
        }
    }
    Ok(())
}

fn deactivate(bytes: &mut [u8], tgcl: &Tgcl, driver_ids: &HashSet<u32>) -> Result<()> {
    if driver_ids.is_empty() { return Ok(()); }
    let data_offset = word(bytes, 36)? as usize;
    let mut reader = Reader::at(bytes, data_offset);
    let mut offsets = Vec::new();
    for (ordinal, object) in tgcl.objects.iter().enumerate() {
        let ty = reader.u32()?;
        if ty != object.ty || reader.cstr()? != object.name { bail!("TGCL object byte offsets do not match parsed records"); }
        let mut auto_start = None;
        let fields = &tgcl.types[ty as usize].fields;
        for field in fields {
            let offset = reader.pos();
            if field.name == "autoStart" { auto_start = Some(offset); }
            skip_one(&mut reader, &tgcl.types, &field.kind, 0)?;
        }
        if driver_ids.contains(&(ordinal as u32)) {
            let offset = auto_start.ok_or_else(|| anyhow!("native controller has no autoStart field"))?;
            if bytes.get(offset) != Some(&1) { bail!("native controller autoStart field has an unsupported encoding"); }
            offsets.push(offset);
        }
    }
    if reader.remaining() != 0 { bail!("TGCL trailing bytes after object records"); }
    for offset in offsets { bytes[offset] = 0; }
    Ok(())
}

fn skip_one(reader: &mut Reader<'_>, types: &[TypeDef], kind: &FieldKind, depth: u32) -> Result<()> {
    match *kind {
        FieldKind::Pod(size) => reader.skip(size as usize)?,
        FieldKind::Str => { reader.cstr()?; }
        FieldKind::Ref => reader.skip(4)?,
        FieldKind::RefArray => { let count = reader.u32()? as usize; reader.skip(count.checked_mul(4).ok_or_else(|| anyhow!("TGCL reference array overflow"))?)?; }
        FieldKind::StructArray(ty) => { let count = reader.u32()?; for _ in 0..count { skip_fields(reader, types, ty, depth + 1)?; } }
    }
    Ok(())
}

fn serialize_fields(types: &[TypeDef], ty: u32, values: &[Value], out: &mut Vec<u8>, depth: u32) -> Result<()> {
    if depth > 8 { bail!("TGCL struct nesting too deep"); }
    let def = types.get(ty as usize).ok_or_else(|| anyhow!("TGCL type index out of range"))?;
    if def.fields.len() != values.len() { bail!("invalid {} field count", def.name); }
    for (field, value) in def.fields.iter().zip(values) {
        match (field.kind, value) {
            (FieldKind::Pod(size), Value::Pod(bytes)) if size as usize == bytes.len() => out.extend_from_slice(bytes),
            (FieldKind::Str, Value::Str(value)) => { if value.as_bytes().contains(&0) { bail!("embedded NUL in TGCL string"); } out.extend_from_slice(value.as_bytes()); out.push(0); }
            (FieldKind::Ref, Value::Ref(index)) => out.extend_from_slice(&index.to_le_bytes()),
            (FieldKind::RefArray, Value::Refs(items)) => { out.extend_from_slice(&u32::try_from(items.len())?.to_le_bytes()); for index in items { out.extend_from_slice(&index.to_le_bytes()); } }
            (FieldKind::StructArray(child), Value::Structs(items)) => { out.extend_from_slice(&u32::try_from(items.len())?.to_le_bytes()); for item in items { serialize_fields(types, child, item, out, depth + 1)?; } }
            _ => bail!("incompatible {}.{} TGCL value", def.name, field.name),
        }
    }
    Ok(())
}

fn write_object(types: &[TypeDef], ty: u32, name: &str, values: &[Value], out: &mut Vec<u8>) -> Result<()> {
    if name.as_bytes().contains(&0) { bail!("embedded NUL in TGCL object name"); }
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    serialize_fields(types, ty, values, out, 0)
}

fn animation_types(current: &Tgcl, template: &Tgcl) -> Result<HashMap<String, u32>> {
    let mut indices = HashMap::new();
    for name in ANIMATION_TYPES {
        let current_index = current.type_index(name).ok_or_else(|| anyhow!("missing native animation schema type {name}; export is unsupported for this level"))?;
        let template_index = template.type_index(name).ok_or_else(|| anyhow!("missing animation template type {name}"))?;
        let current_type = &current.types[current_index as usize];
        let template_type = &template.types[template_index as usize];
        if !same_schema(current_type, template_type) {
            bail!("incompatible native {name} schema; refusing to change existing TGCL metadata");
        }
        indices.insert(name.to_owned(), current_index);
    }
    Ok(indices)
}

fn template_object<'a>(template: &'a Tgcl, name: &str) -> Result<&'a Object> {
    template.objects.iter().find(|object| template.types[object.ty as usize].name == name)
        .ok_or_else(|| anyhow!("missing animation object template for {name}"))
}

fn unique_name(names: &mut HashSet<String>, track: usize, ordinal: usize, kind: &str) -> String {
    let base = format!("SkyRustAnimation_{track}_{ordinal}_{kind}");
    let mut name = base.clone();
    let mut suffix = 0u32;
    while !names.insert(name.clone()) { suffix += 1; name = format!("{base}_{suffix}"); }
    name
}

fn build_track(types: &[TypeDef], template_types: &[TypeDef], indices: &HashMap<String, u32>, templates: &HashMap<String, &Object>, track: &ObjectAnimation,
    track_index: usize, target: u32, first_ordinal: usize, names: &mut HashSet<String>, out: &mut Vec<u8>) -> Result<usize> {
    let marker_ty = indices["Marker"];
    let rail_ty = indices["Rail"];
    let clump_ty = indices["Clump"];
    let driver_ty = indices["MoveObjectAlongRail"];
    let mut marker_ids = Vec::new();
    for point in &track.points {
        let ordinal = first_ordinal.checked_add(marker_ids.len()).ok_or_else(|| anyhow!("TGCL object count overflow"))?;
        let mut values = defaults(types, marker_ty, template_types, templates["Marker"])?;
        put_value(&types[marker_ty as usize], &mut values, "enabled", Value::Pod(vec![1]))?;
        put_value(&types[marker_ty as usize], &mut values, "scale", pod([1.0, 1.0, 1.0, 0.0]))?;
        put_value(&types[marker_ty as usize], &mut values, "quat", pod([0.0, 0.0, 0.0, 1.0]))?;
        put_value(&types[marker_ty as usize], &mut values, "pos", pod([point[0], point[1], point[2], 0.0]))?;
        write_object(types, marker_ty, &unique_name(names, track_index, ordinal, "Marker"), &values, out)?;
        marker_ids.push(u32::try_from(ordinal)?);
    }
    let rail_id = u32::try_from(first_ordinal.checked_add(marker_ids.len()).ok_or_else(|| anyhow!("TGCL object count overflow"))?)?;
    let mut rail = defaults(types, rail_ty, template_types, templates["Rail"])?;
    put_value(&types[rail_ty as usize], &mut rail, "transform", pod([1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 0.0,0.0,0.0,1.0]))?;
    put_value(&types[rail_ty as usize], &mut rail, "enabled", Value::Pod(vec![1]))?;
    put_value(&types[rail_ty as usize], &mut rail, "dataPoints", Value::Refs(marker_ids))?;
    put_value(&types[rail_ty as usize], &mut rail, "looped", Value::Pod(vec![u8::from(track.looping)]))?;
    write_object(types, rail_ty, &unique_name(names, track_index, rail_id as usize, "Rail"), &rail, out)?;

    let clump_id = rail_id.checked_add(1).ok_or_else(|| anyhow!("TGCL object count overflow"))?;
    let mut clump = defaults(types, clump_ty, template_types, templates["Clump"])?;
    put_value(&types[clump_ty as usize], &mut clump, "data", Value::Refs(vec![target]))?;
    write_object(types, clump_ty, &unique_name(names, track_index, clump_id as usize, "Clump"), &clump, out)?;

    let driver_id = clump_id.checked_add(1).ok_or_else(|| anyhow!("TGCL object count overflow"))?;
    let mut driver = defaults(types, driver_ty, template_types, templates["MoveObjectAlongRail"])?;
    let def = &types[driver_ty as usize];
    for (name, value) in [
        ("autoStart", Value::Pod(vec![1])), ("rail", Value::Ref(rail_id)), ("objects", Value::Ref(clump_id)),
        ("orientationUpdate", Value::Pod(vec![u8::from(track.orient)])), ("wrapToBegining", Value::Pod(vec![u8::from(track.looping)])),
        ("useSpeed", Value::Pod(vec![0])), ("time", pod([track.duration])), ("setXPos", Value::Pod(vec![1])),
        ("setYPos", Value::Pod(vec![1])), ("setZPos", Value::Pod(vec![1])),
    ] { put_value(def, &mut driver, name, value)?; }
    for name in ["randomSwayLocalX", "randomSwayLocalY", "networked", "startOnClosestPoint", "trackAvatarProgress", "startOffset"] {
        if let Some(index) = def.fields.iter().position(|field| field.name == name) {
            if let FieldKind::Pod(size) = def.fields[index].kind { driver[index] = Value::Pod(vec![0; size as usize]); }
        }
    }
    if let Some(index) = def.fields.iter().position(|field| field.name == "enabled") {
        if let FieldKind::Pod(size) = def.fields[index].kind { driver[index] = Value::Pod(vec![1; size as usize]); }
    }
    write_object(types, driver_ty, &unique_name(names, track_index, driver_id as usize, "MoveObjectAlongRail"), &driver, out)?;
    Ok(usize::try_from(driver_id - u32::try_from(first_ordinal)? + 1)?)
}

fn update_ref_count(bytes: &mut Vec<u8>) -> Result<()> {
    let tgcl = Tgcl::parse(bytes).context("animation output did not parse as TGCL")?;
    let count = ref_slot_count(&tgcl)?;
    put_word(bytes, 20, count)?;
    let size = u32::try_from(bytes.len())?;
    put_word(bytes, 40, size)?;
    Ok(())
}

pub(super) fn append(assets: &Path, _level: &Path, bytes: &mut Vec<u8>, scene: &SceneEdits, node_objects: &HashMap<u32, u32>) -> Result<usize> {
    if word(bytes, 40)? as usize != bytes.len() { bail!("TGCL size mismatch before animation export"); }
    let current = Tgcl::parse(bytes).context("cannot parse TGCL before animation export")?;
    if scene.animations().is_empty() {
        update_ref_count(bytes)?;
        return Ok(0);
    }
    let targets = resolve_targets(&current, scene, node_objects)?;
    let mut stopped = HashSet::new();
    let mut active_tracks = Vec::new();
    for (index, animation) in scene.animations().iter().enumerate() {
        let target = targets[&animation.target];
        reject_parent_overlap(&current, target)?;
        stopped.extend(safe_existing_drivers(&current, target)?);
        if animation.enabled { active_tracks.push((index, animation, target)); }
    }
    let mut patched = bytes.clone();
    deactivate(&mut patched, &current, &stopped)?;
    if active_tracks.is_empty() {
        *bytes = patched;
        update_ref_count(bytes)?;
        return Ok(0);
    }
    let template_path = assets.join(TEMPLATE_LEVEL);
    let template_bytes = fs::read(&template_path).with_context(|| format!("missing animation schema/object templates: {}", template_path.display()))?;
    let template = Tgcl::parse(&template_bytes).with_context(|| format!("invalid animation template level: {}", template_path.display()))?;
    let indices = animation_types(&current, &template)?;
    let mut templates = HashMap::new();
    for name in ANIMATION_TYPES { templates.insert(name.to_owned(), template_object(&template, name)?); }
    for name in ANIMATION_TYPES {
        let ty = &current.types[indices[name] as usize];
        let donor = templates[name];
        if donor.values.len() != ty.fields.len() { bail!("missing compatible animation object template for {name}"); }
    }
    let mut names: HashSet<_> = current.objects.iter().map(|object| object.name.clone()).collect();
    let mut added_data = Vec::new();
    let mut object_count = current.objects.len();
    let mut added = 0usize;
    for (track_index, animation, target) in active_tracks {
        let delta = if animation.keyframes.is_empty() {
            build_track(&current.types, &template.types, &indices, &templates, animation, track_index, target, object_count, &mut names, &mut added_data)?
        } else {
            keys::build_track(&current, animation, track_index, target, object_count, &mut names, &mut added_data)?
        };
        added += delta;
        object_count = object_count.checked_add(delta).ok_or_else(|| anyhow!("TGCL object count overflow"))?;
    }
    patched.extend_from_slice(&added_data);
    let mut result = patched;
    put_word(&mut result, 16, u32::try_from(object_count)?)?;
    let size = u32::try_from(result.len())?;
    put_word(&mut result, 40, size)?;
    update_ref_count(&mut result)?;
    *bytes = result;
    Ok(added)
}

const SEAMLESS_TYPES: [&str; 4] = ["Marker", "Clump", "OnRegion", "AvatarSetPos"];

fn flag(def: &TypeDef, values: &mut [Value], name: &str, on: bool) -> Result<()> {
    put_value(def, values, name, Value::Pod(vec![u8::from(on)]))
}

/// Seamless in-level portals: for every linked direction append
/// entry Marker, exit Marker, Clump(entry), Clump(AvatarSetPos), OnRegion and AvatarSetPos.
/// OnRegion (autoStart, onEnter, local avatar) enables the AvatarSetPos on the entry
/// edge; AvatarSetPos with relMarker moves the avatar by exit · entry⁻¹ and keeps
/// its momentum (killMomentum 0) and air state (onGround 0).
pub(super) fn append_seamless(assets: &Path, bytes: &mut Vec<u8>, scene: &SceneEdits) -> Result<usize> {
    let hops = sky_core::seamless::hops(scene.nodes());
    let unpaired = scene.nodes().iter().filter(|n| n.kind == PropKind::SeamlessPortal).count() - hops.len();
    if unpaired > 0 { bail!("有 {unpaired} 个无缝传送门没有配对，请成对放置后再应用；本次未写入游戏文件"); }
    if hops.is_empty() { return Ok(0); }
    if word(bytes, 40)? as usize != bytes.len() { bail!("TGCL size mismatch before seamless portal export"); }
    let current = Tgcl::parse(bytes).context("cannot parse TGCL before seamless portal export")?;
    let template_path = assets.join(TEMPLATE_LEVEL);
    let template = Tgcl::parse(&fs::read(&template_path).with_context(|| format!("missing seamless portal templates: {}", template_path.display()))?)?;
    let mut indices = HashMap::new();
    let mut templates = HashMap::new();
    for name in SEAMLESS_TYPES {
        let ci = current.type_index(name).ok_or_else(|| anyhow!("当前地图没有原生 {name} 结构，无缝传送门无法写入此地图"))?;
        let ti = template.type_index(name).ok_or_else(|| anyhow!("模板缺少 {name}"))?;
        if !same_schema(&current.types[ci as usize], &template.types[ti as usize]) {
            bail!("当前地图的 {name} 字段布局与已核对模板不同，拒绝写入");
        }
        indices.insert(name, ci);
        templates.insert(name, template_object(&template, name)?);
    }
    let types = &current.types;
    let mut names: HashSet<_> = current.objects.iter().map(|o| o.name.clone()).collect();
    let mut guids: HashSet<u32> = (0..current.objects.len() as u32).filter_map(|i| current.view(i)?.u32("bstGuid")).collect();
    let mut out = Vec::new();
    let mut next = current.objects.len();
    let marker = |values: &mut Vec<Value>, pos: glam::Vec3, quat: glam::Quat, size: glam::Vec3| -> Result<()> {
        let def = &types[indices["Marker"] as usize];
        flag(def, values, "enabled", true)?;
        put_value(def, values, "pos", pod([pos.x, pos.y, pos.z, 0.0]))?;
        put_value(def, values, "quat", pod(quat.to_array()))?;
        put_value(def, values, "scale", pod([size.x, size.y, size.z, 0.0]))
    };
    for (k, hop) in hops.iter().enumerate() {
        let base = u32::try_from(next)?;
        let (entry, exit, markers, events, region, setpos) = (base, base + 1, base + 2, base + 3, base + 4, base + 5);
        let name = |names: &mut HashSet<String>, kind: &str| {
            let mut n = format!("SkyRustSeamless_{}_{}_{kind}", hop.from, hop.to);
            while !names.insert(n.clone()) { n.push('_'); }
            n
        };
        let mut v = defaults(types, indices["Marker"], &template.types, templates["Marker"])?;
        marker(&mut v, hop.entry_pos, hop.rotation, hop.size)?;
        write_object(types, indices["Marker"], &name(&mut names, "Entry"), &v, &mut out)?;
        let mut v = defaults(types, indices["Marker"], &template.types, templates["Marker"])?;
        marker(&mut v, hop.exit_pos, hop.rotation, hop.size)?;
        write_object(types, indices["Marker"], &name(&mut names, "Exit"), &v, &mut out)?;
        for (target, kind) in [(entry, "Region"), (setpos, "Events")] {
            let mut v = defaults(types, indices["Clump"], &template.types, templates["Clump"])?;
            put_value(&types[indices["Clump"] as usize], &mut v, "data", Value::Refs(vec![target]))?;
            write_object(types, indices["Clump"], &name(&mut names, kind), &v, &mut out)?;
        }
        let def = &types[indices["OnRegion"] as usize];
        let mut v = defaults(types, indices["OnRegion"], &template.types, templates["OnRegion"])?;
        for (field, on) in [("autoStart", true), ("onEnter", true), ("useLocal", true), ("useRemote", false), ("fireEveryFrame", false),
            ("fireOnce", false), ("toggleEnabled", false), ("requireAllRegions", false), ("requireAllAvatars", false),
            ("requireMinimum", false), ("useCameraPos", false), ("triggerableByLeader", false), ("ignoreHeldItems", false)] {
            flag(def, &mut v, field, on)?;
        }
        put_value(def, &mut v, "markers", Value::Ref(markers))?;
        put_value(def, &mut v, "events", Value::Ref(events))?;
        write_object(types, indices["OnRegion"], &name(&mut names, "OnRegion"), &v, &mut out)?;
        let def = &types[indices["AvatarSetPos"] as usize];
        let mut v = defaults(types, indices["AvatarSetPos"], &template.types, templates["AvatarSetPos"])?;
        for (field, on) in [("autoStart", false), ("randomGroundInMarker", false), ("setLevelStartPosition", false),
            ("onGround", false), ("breakHandHold", false), ("killMomentum", false)] {
            flag(def, &mut v, field, on)?;
        }
        put_value(def, &mut v, "marker", Value::Ref(exit))?;
        put_value(def, &mut v, "relMarker", Value::Ref(entry))?;
        let mut guid = 4_100_000_000u32.checked_add(u32::try_from(k)?).ok_or_else(|| anyhow!("GUID overflow"))?;
        while !guids.insert(guid) { guid = guid.checked_add(1).ok_or_else(|| anyhow!("no free GUID"))?; }
        put_value(def, &mut v, "bstGuid", Value::Pod(guid.to_le_bytes().to_vec()))?;
        write_object(types, indices["AvatarSetPos"], &name(&mut names, "SetPos"), &v, &mut out)?;
        next += 6;
    }
    let added = next - current.objects.len();
    bytes.extend_from_slice(&out);
    put_word(bytes, 16, u32::try_from(next)?)?;
    let size = u32::try_from(bytes.len())?;
    put_word(bytes, 40, size)?;
    update_ref_count(bytes)?;
    Ok(added)
}
