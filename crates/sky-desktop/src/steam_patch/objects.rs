use glam::{EulerRot, Mat4, Quat, Vec3};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use sky_core::{scene_edits::{OriginalEdit, OriginalTarget, PropKind, PropNode, SceneEdits}, Reader};
use sky_formats::level;
use sky_formats::{luadefs::{self, Def}, shader_ref::StageKind, tgcl::{FieldKind, ObjView, TypeDef, Value}, Mesh, ShaderRef, Tgcl};
use std::{collections::{BTreeSet, HashMap, HashSet}, error::Error, fs, path::{Component, Path}};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const OBJECTS: &str = "Objects.level.bin";
const BLOCK: &str = "initial/data/meshes/bin/cube.mesh";
const STAIRS: &str = "meshes/data/meshes/bin/ap24houseinterior_stairs.mesh";
#[path = "portal.rs"]
mod portal;
#[path = "wall_light.rs"]
mod wall_light;
#[cfg(test)]
#[path = "wall_light_tests.rs"]
mod wall_light_tests;
#[cfg(test)]
#[path = "stairs_tests.rs"]
mod stairs_tests;
// Conservative export policy, not the undocumented engine kMaxFlowerPatches constant.
// Native levels can instantiate additional patches from prefabs at load time.
const FLOWER_PATCH_EXPORT_BUDGET: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportPlatform { Steam, Android }
impl ExportPlatform {
    pub(super) fn shader_variants(self) -> &'static [&'static str] {match self {Self::Steam=>&["12f","13f","13h"],Self::Android=>&["10f","11f","11h","13f","13h"]}}
    pub(super) fn shader_suffix(self) -> &'static str {match self {Self::Steam=>"win",Self::Android=>"android"}}
    pub(super) fn texture_format(self) -> &'static str {match self {Self::Steam=>"BC",Self::Android=>"ETC2"}}
}

fn check_flower_budget(existing: usize, additions: usize) -> Result<()> {
    if additions > 0 && existing.saturating_add(additions) > FLOWER_PATCH_EXPORT_BUDGET {
        return Err(format!("Steam 草花数量超过保守导出预算：原版 {existing} + 新增 {additions}，合计最多允许 {FLOWER_PATCH_EXPORT_BUDGET} 个 FlowerPatch。草地和花朵共用此预算，请减少数量后再应用；本次未写入 Steam 文件。").into());
    }
    Ok(())
}

fn defs(path: &Path) -> Result<Vec<Def>> {
    Ok(luadefs::parse(&fs::read_to_string(path)?))
}

fn stem(def: &Def) -> Option<String> {
    // shortcut: only the plain and occlusion-only mesh variants are verified.
    for flag in ["compressPositions", "compressUvs", "stripUv13", "stripNormals", "computeEdges", "stripAnimation"] {
        if def.get(flag).is_some_and(|value| value != "false") {
            return None;
        }
    }
    let mut stem = def.source_stem()?.to_ascii_lowercase();
    if def.get("computeOcclusions") == Some("true") {
        stem.push_str("_compocc");
    }
    Some(stem)
}

pub(super) fn check_shader(assets: &Path, shader: &str, mesh: &Mesh) -> Result<()> {check_shader_for_platform(assets,shader,mesh,ExportPlatform::Steam)}

pub(super) fn check_shader_for_platform(assets: &Path, shader: &str, mesh: &Mesh, platform: ExportPlatform) -> Result<()> {
    if shader.is_empty() || !shader.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err("invalid shader name".into());
    }
    let path = assets.join("initial/Data/Shaders/Bin");
    for variant in platform.shader_variants() {
        let base = format!("{shader}-{variant}.{}",platform.shader_suffix());
        let refl = ShaderRef::parse(&fs::read(path.join(format!("{base}.ref")))?)?;
        let vertex = refl.stage(StageKind::Vertex).ok_or("missing vertex reflection")?;
        for input in &vertex.inputs {
            let available = match (input.semantic, input.name.as_str()) {
                (1, "a_position") | (2, "a_color") | (5, "a_uv0") | (6, "a_uv1") => true,
                (3, "a_normal") => mesh.lods.iter().all(|lod| !lod.normals_stripped),
                _ => false,
            };
            if !available {
                return Err(format!("{shader} requires unavailable vertex input {}", input.name).into());
            }
        }
        for stage in ["vs", "fs"] {
            if !path.join(format!("{base}.{stage}.spv")).is_file() {
                return Err(format!("missing shader stage {base}.{stage}").into());
            }
        }
    }
    Ok(())
}

pub(super) fn check_texture(assets: &Path, defs: &[Def], texture: &str) -> Result<()> {check_texture_for_platform(assets,defs,texture,ExportPlatform::Steam)}

pub(super) fn check_texture_for_platform(assets: &Path, defs: &[Def], texture: &str, platform: ExportPlatform) -> Result<()> {
    let source = defs.iter().find(|d| d.kind == "Image" && d.name == texture)
        .and_then(Def::source_stem).ok_or_else(|| format!("image {texture} is not registered"))?;
    if !["initial", "images"].iter().any(|region| assets.join(region).join("Data/Images/Bin").join(platform.texture_format()).join(format!("{source}.ktx")).is_file()) {
        return Err(format!("missing installed texture {texture}").into());
    }
    Ok(())
}

pub(super) fn check_material(assets: &Path, defs: &[Def], donor: ObjView<'_>, mesh: &Mesh, shader_override: Option<&str>) -> Result<()> {check_material_for_platform(assets,defs,donor,mesh,shader_override,ExportPlatform::Steam)}

pub(super) fn check_material_for_platform(assets: &Path, defs: &[Def], donor: ObjView<'_>, mesh: &Mesh, shader_override: Option<&str>, platform: ExportPlatform) -> Result<()> {
    check_material_shape(donor)?;
    let shader = shader_override.or_else(|| donor.str("shaderName")).ok_or("missing authored shader")?;
    if !defs.iter().any(|d| d.kind == "Shader" && d.name == shader) {
        return Err(format!("shader {shader} is not registered").into());
    }
    check_shader_for_platform(assets, shader, mesh, platform)?;
    check_material_textures(assets, defs, donor, platform)
}

fn check_material_shape(donor: ObjView<'_>) -> Result<()> {
    if donor.bool("useCustomShader") != Some(true) { return Err("no authored custom shader".into()); }
    if ["animated", "vertSprings", "isCloud", "spriteRendering", "preprocessVerts", "computeAdjacency", "reflected"]
        .iter().any(|field| donor.bool(field) == Some(true)) {
        return Err("authored material uses unsupported special mesh processing".into());
    }
    if ["charAnimPack1", "charAnimPack2", "preprocessAnimation", "preprocessAnimationFile", "spriteTextureRegion"]
        .iter().any(|field| donor.str(field).is_some_and(|value| !value.is_empty())) {
        return Err("source material has unexported animation or sprite dependencies".into());
    }
    Ok(())
}

fn check_material_textures(assets: &Path, defs: &[Def], donor: ObjView<'_>, platform: ExportPlatform) -> Result<()> {
    for params in donor.structs("shaderParams") {
        for (field, value) in params {
            let ("texValue", Value::Str(texture)) = (field, value) else { continue };
            if texture.is_empty() { continue; }
            check_texture_for_platform(assets, defs, texture, platform)?;
        }
    }
    Ok(())
}

pub(super) fn donor_values(dst: &Tgcl, ty: u32, donor: ObjView<'_>) -> Result<Vec<Value>> {
    let src = &donor.tgcl.types[donor.obj.ty as usize];
    dst.types[ty as usize].fields.iter().map(|field| {
        let Some(i) = src.fields.iter().position(|f| f.name == field.name) else {
            if field.kind == FieldKind::Pod(1) && matches!(field.name.as_str(), "computeAdjacency" | "reflected") {
                return Ok(Value::Pod(vec![0]));
            }
            // These are renderer settings absent from older native LevelMesh schemas.
            // Reuse the target level's authored defaults, never invent unknown fields.
            if src.name == "LevelMesh" && dst.types[ty as usize].name == "LevelMesh"
                && matches!(field.name.as_str(), "frustrumCulling" | "lodPercents") {
                let expected = if field.name == "frustrumCulling" { 1 } else { 16 };
                if field.kind == FieldKind::Pod(expected) {
                    let index = dst.types[ty as usize].fields.iter().position(|f| f.name == field.name).unwrap();
                    if let Some(Value::Pod(bytes)) = dst.objects.iter().find(|o| o.ty == ty).and_then(|o| o.values.get(index)) {
                        if bytes.len() == expected as usize { return Ok(Value::Pod(bytes.clone())); }
                    }
                }
            }
            return Err(format!("different LevelMesh schema: missing {}", field.name).into());
        };
        let value = &donor.obj.values[i];
        match (field.kind, src.fields[i].kind) {
            (FieldKind::Pod(a), FieldKind::Pod(b)) if a == b => Ok(value.clone()),
            (FieldKind::Str, FieldKind::Str) => Ok(value.clone()),
            (FieldKind::StructArray(a), FieldKind::StructArray(b)) if field.name == "shaderParams" => {
                let a = &dst.types[a as usize].fields;
                let b = &donor.tgcl.types[b as usize].fields;
                if a.len() != b.len() || a.iter().any(|x| !matches!(x.kind, FieldKind::Pod(_) | FieldKind::Str)
                    || b.iter().filter(|y| y.name == x.name && y.kind == x.kind).count() != 1) {
                    return Err("different shader parameter schema".into());
                }
                let Value::Structs(rows) = value else { return Err("invalid shader parameter values".into()); };
                let projected = rows.iter().map(|row| {
                    if row.len() != b.len() { return Err("invalid shader parameter row".into()); }
                    Ok(a.iter().map(|field| row[b.iter().position(|f| f.name == field.name).unwrap()].clone()).collect())
                }).collect::<Result<Vec<_>>>()?;
                Ok(Value::Structs(projected))
            }
            _ => Err(format!("unsupported LevelMesh field {}", field.name).into()),
        }
    }).collect()
}

fn load_mesh(assets: &Path, key: &str) -> Result<Mesh> {
    let path = Path::new(key);
    if path.components().any(|c| !matches!(c, Component::Normal(_))) || path.extension().and_then(|s| s.to_str()) != Some("mesh") {
        return Err("invalid mesh key".into());
    }
    let mesh_path = assets.join(path).canonicalize()?;
    if !mesh_path.starts_with(assets) { return Err("mesh is outside assets".into()); }
    let data = fs::read(&mesh_path)?;
    if word(&data, 0)? != sky_formats::mesh::VERSION {
        return Err("mesh is not the Steam format".into());
    }
    let mesh = Mesh::parse(&data)?;
    if mesh.skinned || mesh.lods.is_empty() || mesh.lods.len() != word(&data, 68)? as usize || mesh.lods.iter().any(|lod| lod.vertex_count == 0 || lod.indices.is_empty()) {
        return Err("mesh is skinned or has incomplete LOD data".into());
    }
    Ok(mesh)
}

fn block_basis(assets: &Path) -> Result<Mat4> {
    let mesh = load_mesh(assets, BLOCK)?;
    let lod = mesh.lods.first().ok_or("missing cube LOD")?;
    let min = Vec3::from_array(lod.bounds_min);
    let max = Vec3::from_array(lod.bounds_max);
    let span = max - min;
    if !min.is_finite() || !max.is_finite() || span.min_element() <= 0.0 {
        return Err("invalid cube bounds".into());
    }
    // Normalize the installed cube to the editor's bottom-center origin and unit extents.
    let origin = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
    Ok(Mat4::from_scale(span.recip()) * Mat4::from_translation(-origin))
}

type Dependencies = Vec<(String, Vec<u8>)>;
type Binding = (Vec<Value>, Option<String>, Dependencies);

// Mesh resource names resolve inside the active bundle. Merely removing the initial-only
// guard produces a valid TGCL reference to a file the target level cannot load. Import the
// exact installed bytes into initial under a content-addressed name instead.
fn imported_mesh(level: &str, data: Vec<u8>) -> (String, String, Vec<u8>) {
    let level_hash = format!("{:x}", Sha256::digest(level.as_bytes()));
    let name = format!("SkyRust_{}_{:x}", &level_hash[..16], Sha256::digest(&data));
    (format!("initial/Data/Meshes/Bin/{name}.mesh"), name, data)
}

// Compiled shader names are filenames, so preserve them. The unbaked counterpart must
// have identical authored fields except for removing exactly the BAKED define.
fn portable_shader<'a>(defs: &'a [Def], name: &str, baked: bool) -> Result<&'a Def> {
    let source = defs.iter().find(|d| d.kind == "Shader" && d.name == name)
        .ok_or_else(|| format!("shader {name} is not registered"))?;
    if !baked || !source.get("defines").unwrap_or("").split_whitespace().any(|v| v == "BAKED") { return Ok(source); }
    // Same source and every other field; defines equal as a set once BAKED is removed.
    let define_set = |text: &str| -> std::collections::BTreeSet<String> { text.split_whitespace().filter(|v| *v != "BAKED").map(str::to_owned).collect() };
    let wanted = define_set(source.get("defines").unwrap_or(""));
    let others = |d: &Def| { let mut f = d.fields.clone(); f.remove("defines"); f };
    let source_others = others(source);
    defs.iter().find(|d| d.kind == "Shader" && others(d) == source_others
        && !d.get("defines").unwrap_or("").split_whitespace().any(|v| v == "BAKED")
        && define_set(d.get("defines").unwrap_or("")) == wanted)
        .ok_or_else(|| format!("baked shader {name} has no exact installed unbaked counterpart").into())
}

fn definition(def: &Def, name: &str, source: Option<&str>) -> Result<String> {
    let mut fields = def.fields.clone();
    if let Some(source) = source { fields.insert("source".into(), source.into()); }
    let mut text = format!("resource {} {} {{ ", serde_json::to_string(&def.kind)?, serde_json::to_string(name)?);
    for (key,value) in fields {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { return Err("invalid resource field".into()); }
        let value = if value == "true" || value == "false" || value.parse::<f64>().is_ok_and(f64::is_finite) { value } else { serde_json::to_string(&value)? };
        text.push_str(&format!("{key} = {value}, "));
    }
    text.push('}'); Ok(text)
}

fn native_alias(local: &[Def], def: &Def, key: &str) -> Result<(String, String)> {
    // MeshDefs is an authoring registry, not proof that a level preloads the mesh.
    // Always emit a full alias for meshes, retaining the existing source/processing.
    if def.kind != "Mesh" && local.iter().find(|d| d.kind == def.kind && d.name.eq_ignore_ascii_case(&def.name))
        .is_some_and(|d| d.name == def.name && d.fields == def.fields) {
        return Ok((def.name.clone(), String::new()));
    }
    let hash = Sha256::digest(serde_json::to_vec(&(key.to_ascii_lowercase(), &def.kind, &def.name, &def.fields))?);
    // Keep the alias plus NUL within 32 bytes for native fixed-size names.
    // Registration collision checks reject conflicting definitions instead of overwriting.
    let name = format!("SkyRust_Native_{}", &format!("{hash:x}")[..16]);
    if local.iter().any(|d| d.kind == def.kind && d.name.eq_ignore_ascii_case(&name)) {
        return Err(format!("native {} alias {name} is already registered", def.kind).into());
    }
    let registration = format!("{}\n", definition(def, &name, None)?);
    Ok((name, registration))
}

fn existing_image(assets: &Path, local: &[Def], def: &Def, registration: &mut String) -> Result<String> {
    let stem = def.source_stem().ok_or("image has no source")?;
    if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return Err("invalid source image filename".into());
    }
    let key = super::native_resources::resolve_existing(assets, &format!("Data/Images/Bin/BC/{stem}.ktx"))?;
    let (name, text) = native_alias(local, def, &key)?;
    if !registration.contains(&text) { registration.push_str(&text); }
    Ok(name)
}

fn portable_material(assets: &Path, local: &[Def], source: &[Def], donor: ObjView<'_>, mesh: &Mesh, level: &str, platform: ExportPlatform) -> Result<(String, HashMap<String,String>, String, Dependencies)> {
    check_material_shape(donor)?;
    let mut available = source.to_vec(); available.extend_from_slice(local);
    let shader = portable_shader(&available, donor.str("shaderName").ok_or("missing authored shader")?, donor.bool("baked") == Some(true))?;
    check_shader_for_platform(assets, &shader.name, mesh, platform)?;
    let mut registrations = String::new();
    let target = local.iter().find(|d| d.kind == "Shader" && d.name == shader.name)
        .ok_or_else(|| format!("shader {} is missing from the installed shader registry", shader.name))?;
    if target.fields != shader.fields {
        return Err(format!("shader {} has conflicting source and target definitions", shader.name).into());
    }
    let mut textures = HashMap::new(); let mut files = Vec::new();
    for params in donor.structs("shaderParams") {
        for (field,value) in params {
            let ("texValue",Value::Str(name)) = (field,value) else {continue};
            if name.is_empty() || textures.contains_key(name) {continue;}
            let def = available.iter().find(|d| d.kind == "Image" && d.name == *name).ok_or_else(||format!("image {name} is not registered in source"))?;
            if platform == ExportPlatform::Steam {
                textures.insert(name.clone(), existing_image(assets, local, def, &mut registrations)?);
                continue;
            }
            if local.iter().find(|d|d.kind == "Image" && d.name == *name).is_some_and(|target|target.fields == def.fields) && check_texture_for_platform(assets,local,name,platform).is_ok() { textures.insert(name.clone(),name.clone()); continue; }
            let stem = def.source_stem().ok_or("image has no source")?;
            if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {return Err("invalid source image filename".into());}
            let mut candidates = Vec::new();
            for bundle in fs::read_dir(assets)? {
                let path = bundle?.path().join("Data/Images/Bin").join(platform.texture_format()).join(format!("{stem}.ktx"));
                if path.is_file() { let data=fs::read(path)?; if !candidates.contains(&data) {candidates.push(data);} }
            }
            if candidates.len()!=1 {return Err(format!("image {name} resolves to {} distinct installed BC payloads",candidates.len()).into());}
            let data=candidates.pop().unwrap(); sky_formats::ktx::Ktx::parse(&data)?;
            let (_,imported,_) = imported_mesh(level,data.clone());
            let path = format!("initial/Data/Images/Bin/{}/{imported}.ktx",platform.texture_format());
            registrations.push_str(&definition(def,&imported,Some(&format!("{imported}.png")))?); registrations.push('\n');
            textures.insert(name.clone(),imported); files.push((path,data));
        }
    }
    Ok((shader.name.clone(),textures,registrations,files))
}

fn check_stairs_collision(resource: &Def, donor: ObjView<'_>, mesh: &Mesh) -> Result<()> {
    if resource.source_stem() != Some("AP24HouseInterior_Stairs") || resource.get("registerCollision") != Some("true")
        || ["computeOcclusions", "computeEdges", "computeAdjacency", "compressPositions", "compressUvs", "stripUv13", "stripNormals", "forceIndex32", "stripAnimation"]
            .iter().any(|flag| resource.get(flag) != Some("false"))
        || mesh.name != "AP24HouseInterior_Stairs" || mesh.skinned || mesh.lods.iter().any(|lod| lod.normals_stripped)
        || donor.bool("collision") != Some(true) || donor.bool("enabled") != Some(true)
        || ["passthrough", "jumpGuardOnly", "isInvisibleColliderOnly", "isTransformOnly", "floppySpine", "simpleBake", "networked"]
            .iter().any(|flag| donor.bool(flag) != Some(false))
        || donor.tgcl.types[donor.obj.ty as usize].fields.iter().any(|field| match field.kind {
            FieldKind::Pod(_) | FieldKind::Str => false,
            FieldKind::StructArray(_) if field.name == "shaderParams" => false,
            _ => true,
        })
    {
        return Err("installed stair collision layout or processing changed".into());
    }
    Ok(())
}

fn foreign_binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, key: &str, mesh: &Mesh, level: &str, platform: ExportPlatform) -> Result<Binding> {
    let stairs_collision = platform == ExportPlatform::Steam && key == STAIRS;
    let parts: Vec<_> = key.split('/').collect();
    if parts.len() != 5 || !parts[1].eq_ignore_ascii_case("data") || !parts[2].eq_ignore_ascii_case("meshes") || !parts[3].eq_ignore_ascii_case("bin") {
        return Err("mesh key does not identify an installed content bundle".into());
    }
    let want = Path::new(key).file_stem().and_then(|s| s.to_str()).ok_or("invalid mesh stem")?.to_ascii_lowercase();
    let mut bundles = vec![assets.join(parts[0])];
    // Shared geometry can be registered in a level belonging to another bundle.
    if matches!(parts[0], "initial" | "meshes") {
        let mut others: Vec<_> = fs::read_dir(assets)?.filter_map(|entry|entry.ok().map(|e|e.path()))
            .filter(|path|path.file_name().and_then(|n|n.to_str())!=Some(parts[0]) && path.is_dir()).collect();
        others.sort(); bundles.extend(others);
    }
    let mut levels = Vec::new();
    for bundle in bundles {
        let dir=bundle.join("Data/Levels"); if !dir.is_dir() {continue;}
        let mut dirs:Vec<_>=fs::read_dir(dir)?.filter_map(|entry|entry.ok().map(|e|e.path())).filter(|p|p.is_dir()).collect();
        dirs.sort(); levels.extend(dirs);
    }
    let mut error = "no exact compatible authored material in source content bundle".to_string();
    for dir in levels {
        let resource_path = dir.join("Resources.lua");
        let objects_path = dir.join(OBJECTS);
        if !resource_path.is_file() || !objects_path.is_file() { continue; }
        let mut source_defs = defs(&resource_path)?;
        for name in ["ShaderDefs.lua","ImageDefs.lua","MeshDefs.lua"] { source_defs.extend(defs(&assets.join("initial/Data/Resources").join(name))?); }
        let resources: Vec<_> = source_defs.iter().filter(|d| d.kind == "Mesh" && stem(d).as_deref() == Some(want.as_str()))
            .filter(|d|source_defs.iter().find(|first|first.kind=="Mesh" && first.name.eq_ignore_ascii_case(&d.name)).is_some_and(|first|std::ptr::eq(first,*d))).collect();
        if resources.is_empty() { continue; }
        let donors = Tgcl::parse(&fs::read(objects_path)?)?;
        for resource in resources {
            for donor in donors.objects_of("LevelMesh").filter(|o| o.str("resourceName") == Some(resource.name.as_str()) && o.bool("render") == Some(true)
                && (!stairs_collision || o.bool("collision") == Some(true))) {
                let result = (|| -> Result<Binding> {
                    if stairs_collision { check_stairs_collision(resource, donor, mesh)?; }
                    let (shader,textures,mut registration,mut files) = portable_material(assets,local,&source_defs,donor,mesh,level,platform)?;
                    let mut values = donor_values(tgcl, ty, donor)?;
                    let schema = &tgcl.types[ty as usize];
                    set(schema,&mut values,"shaderName",Value::Str(shader))?;
                    let params = schema.fields.iter().position(|f|f.name=="shaderParams").ok_or("missing shaderParams")?;
                    let FieldKind::StructArray(param_ty) = schema.fields[params].kind else {return Err("invalid shaderParams".into());};
                    let texture_field = tgcl.types[param_ty as usize].fields.iter().position(|f|f.name=="texValue").ok_or("missing texValue")?;
                    if let Value::Structs(params) = &mut values[params] {
                        for param in params { if let Value::Str(name) = &mut param[texture_field] { if let Some(mapped)=textures.get(name) { *name=mapped.clone(); } } }
                    }
                    if platform == ExportPlatform::Steam {
                        super::native_resources::verify_existing(assets, key)?;
                        let (name, mesh_registration) = native_alias(local, resource, key)?;
                        set(schema, &mut values, "resourceName", Value::Str(name))?;
                        registration.push_str(&mesh_registration);
                        return Ok((values, (!registration.is_empty()).then_some(registration), files));
                    }
                    let (path, name, data) = imported_mesh(level, fs::read(assets.join(key))?);
                    if local.iter().any(|d| d.kind == "Mesh" && d.name.eq_ignore_ascii_case(&name)) { return Err("imported mesh resource name already exists".into()); }
                    set(&tgcl.types[ty as usize], &mut values, "resourceName", Value::Str(name.clone()))?;
                    registration.push_str(&format!(r#"resource "Mesh" "{name}" {{ source = "{name}.fbx", computeOcclusions = false, computeEdges = false, computeAdjacency = false, compressPositions = false, compressUvs = false, stripUv13 = false, stripNormals = false, forceIndex32 = false, registerCollision = false, stripAnimation = false }}"#));
                    files.push((path,data));
                    Ok((values, Some(registration), files))
                })();
                match result { Ok(binding) => return Ok(binding), Err(e) => error = e.to_string() }
            }
        }
    }
    Err(error.into())
}

fn binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, key: &str, level: &str, platform: ExportPlatform) -> Result<Binding> {
    let mesh = load_mesh(assets, key)?;
    let want = Path::new(key).file_stem().and_then(|s| s.to_str()).ok_or("invalid mesh stem")?;
    if platform == ExportPlatform::Steam {
        if let Some(binding) = placeable_binding(assets, local, tgcl, ty, key, &mesh)? {
            return Ok(binding);
        }
    }
    if !key.starts_with("initial/data/meshes/bin/") {
        return foreign_binding(assets, local, tgcl, ty, key, &mesh, level, platform);
    }
    let want = want.to_ascii_lowercase();
    let matching = |d: &Def| d.kind == "Mesh" && stem(d).as_deref() == Some(want.as_str());
    let resources: Vec<_> = local.iter().filter(|d| matching(d))
        .filter(|d| local.iter().find(|e| e.kind == "Mesh" && e.name.eq_ignore_ascii_case(&d.name)).is_some_and(|e| std::ptr::eq(e, *d)))
        .collect();
    let material = |donor| check_material_for_platform(assets, local, donor, &mesh, None, platform).and_then(|_| donor_values(tgcl, ty, donor));
    let mut error = "no exact compatible authored material for this mesh".into();
    for resource in resources.iter().filter(|_| key != BLOCK) {
        for donor in tgcl.objects_of("LevelMesh").filter(|o| o.str("resourceName") == Some(resource.name.as_str()) && o.bool("render") == Some(true)) {
            match material(donor) {
                Ok(values) => return Ok((values, None, Vec::new())),
                Err(e) => error = e,
            }
        }
    }
    let donor = match key {
        "initial/data/meshes/bin/mapshrinesymbol_01.mesh" => Some(("MapShrineSymbol_01", "dawn/Data/Levels/Dawn", "MapShrineSymbol_01", 1573, None)),
        "initial/data/meshes/bin/ap24foliagetree_02.mesh" => Some(("AP24Tree_02_Canopy", "dusk/Data/Levels/Dusk_HiddenTemple", "AP24FoliageTree_02", 52, None)),
        // The pine canopy uses the same AP24 tint UVs and selects the lower region of Leaves.
        // shortcut: use the authored AP24 canopy material until an exact pine canopy donor is available.
        "initial/data/meshes/bin/ap24foliagepinetree_01.mesh" => Some(("AP24PineTree_01_Canopy", "dusk/Data/Levels/Dusk_HiddenTemple", "AP24FoliageTree_02", 52, None)),
        "initial/data/meshes/bin/af_s27_civiliantent_04.mesh" => Some(("AF_S27_CivilianTent_04", "dusk/Data/Levels/Dusk_Triangle", "AF_S27_CivilianTent_04", 343, Some("Mesh"))),
        "initial/data/meshes/bin/meditationalter_01.mesh" => Some(("MeditationAlter_01", "dawn/Data/Levels/Dawn", "MeditationAlter_01", 10130, Some("Mesh"))),
        _ => None,
    };
    if donor.is_none() && key != BLOCK && !matches!(key, "initial/data/meshes/bin/cshrinecivilian_01.mesh" | "initial/data/meshes/bin/propap02shrinetop_compocc.mesh") {
        if want.strip_suffix("_compocc_zippos_zipuvs_stripuv13_stripnorm")
            .is_some_and(|stem| mesh.name.eq_ignore_ascii_case(stem) && stem.starts_with("charskykid_prop_"))
        {
            return outfit_binding(assets, local, tgcl, ty, &mesh, level, platform);
        }
        return foreign_binding(assets,local,tgcl,ty,key,&mesh,level,platform);
    }
    if let Some((target, dir, source, index, unbaked_shader)) = donor {
        let dir = assets.join(dir);
        let donor_stem = if target == "AP24PineTree_01_Canopy" { "ap24foliagetree_02" } else { &want };
        if !defs(&dir.join("Resources.lua"))?.iter().any(|d| d.kind == "Mesh" && d.name == source && stem(d).as_deref() == Some(donor_stem)) {
            return Err("donor resource layout changed".into());
        }
        let registration = if resources.iter().any(|d| d.name == target) {
            None
        } else if target == "MeditationAlter_01" && !local.iter().any(|d| d.kind == "Mesh" && d.name.eq_ignore_ascii_case(target)) {
            Some(format!(r#"resource "Mesh" "{target}" {{ source = "{target}.fbx", registerCollision = false }}"#))
        } else {
            return Err(error);
        };
        let donors = Tgcl::parse(&fs::read(dir.join(OBJECTS))?)?;
        let donor = donors.view(index).filter(|o| o.type_name() == "LevelMesh" && o.str("resourceName") == Some(source) && o.bool("render") == Some(true))
            .ok_or("authored donor record changed")?;
        // Mesh is the unbaked counterpart of MeshSh with the same samplers.
        if unbaked_shader.is_some() && donor.str("shaderName") != Some("MeshSh") {
            return Err("authored baked shader changed".into());
        }
        check_material_for_platform(assets, local, donor, &mesh, unbaked_shader, platform)?;
        let mut values = donor_values(tgcl, ty, donor)?;
        let ty = &tgcl.types[ty as usize];
        set(ty, &mut values, "resourceName", Value::Str(target.into()))?;
        if let Some(shader) = unbaked_shader {
            set(ty, &mut values, "shaderName", Value::Str(shader.into()))?;
        }
        return Ok((values, registration, Vec::new()));
    }
    // Stock Cube donors include transparent effect volumes and baked occluders.
    // shortcut: use the installed opaque shader with neutral textures for these static meshes.
    let (diffuse, ramp, normal) = match key {
        BLOCK | "initial/data/meshes/bin/cshrinecivilian_01.mesh" => ("White", "White", "UpNormal"),
        "initial/data/meshes/bin/propap02shrinetop_compocc.mesh" => ("StoneBase", "StoneRamp", "StoneBaseSh"),
        _ => return Err(error),
    };
    let resource = resources.first().ok_or("mesh has no verified target-level registration")?.name.as_str();
    let values = static_binding(assets, local, tgcl, ty, &mesh, platform, resource, [diffuse, ramp, normal])?;
    Ok((values, None, Vec::new()))
}

fn placeable_binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, key: &str, mesh: &Mesh) -> Result<Option<Binding>> {
    let resource_dir = assets.join("initial/Data/Resources");
    let meshes = defs(&resource_dir.join("MeshDefs.lua"))?;
    let (_, relative) = key.split_once('/').ok_or("mesh key lacks content bundle")?;
    let want = Path::new(key).file_stem().and_then(|s| s.to_str()).ok_or("invalid mesh stem")?;
    if !relative.starts_with("data/meshes/bin/") { return Ok(None); }
    let resources: HashMap<_, _> = meshes.iter()
        .filter(|d| d.kind == "Mesh" && stem(d).as_deref() == Some(want))
        .map(|d| (d.name.to_ascii_lowercase(), d)).collect();
    if resources.is_empty() { return Ok(None); }
    let registry = fs::read_to_string(resource_dir.join("PlaceableDefs.json"))?;
    let rows: Vec<Json> = serde_json::from_str(registry.trim_start_matches('\u{feff}'))?;
    let mut matches = rows.iter().filter_map(|r| Some((r, *resources.get(&r["mesh"].as_str()?.to_ascii_lowercase())?)));
    let Some((row, resource)) = matches.next() else { return Ok(None); };
    // The Placeable route is one of several; when it does not apply, let the authored-donor and
    // cross-level material routes try instead of rejecting the asset outright.
    if matches.next().is_some() { return Ok(None); }
    if mesh.lods.iter().any(|lod| lod.normals_stripped) { return Ok(None); }
    super::native_resources::verify_existing(assets, key)?;
    let shader = row["shader"].as_str().ok_or("missing Placeable shader")?;
    if shader != "MeshSlNoShadows" || ["attribTex", "emission_scale", "attribute_override_amount"].iter().any(|field| !row[*field].is_null()) {
        return Ok(None);
    }
    let (name, mut registration) = native_alias(local, resource, key)?;
    let texture = |field: &str| row[field].as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("missing Placeable {field}"));
    let scale = |field: &str| -> Result<f32> {
        let value = row[field].as_f64().ok_or_else(|| format!("missing Placeable {field}"))? as f32;
        if !value.is_finite() || value <= 0.0 { return Err(format!("invalid Placeable {field}").into()); }
        Ok(value)
    };
    let mut params = vec![
        ("u_diffuse1Tex".into(), texture("diffuse1Tex")?.into(), [0.0; 4], 2),
        ("u_diffuse2Tex".into(), texture("diffuse2Tex")?.into(), [0.0; 4], 2),
        ("u_normTex".into(), row["normTex"].as_str().unwrap_or("UpNormal").into(), [0.0; 4], 2),
        ("u_lightTex".into(), "White".into(), [0.0; 4], 2),
        ("u_diffuseColor".into(), String::new(), placeable_vector(&row["base_rgba"], 4)?.unwrap_or([1.0; 4]), 1),
        ("u_diffuse1TexScale".into(), String::new(), [scale("diffuse1_scale")?; 4], 0),
        ("u_normTexScale".into(), String::new(), [scale("normal_scale")?; 4], 0),
        ("u_diffuse2TexOffset".into(), String::new(), [0.0; 4], 1),
    ];
    if let Some(value) = placeable_vector(&row["selfLit"], 3)? {
        params.push(("u_selfLit".into(), String::new(), value, 1));
    }
    apply_placeable_params(&row["shader_params"], &mut params)?;
    let images = defs(&resource_dir.join("ImageDefs.lua"))?;
    for (_, texture, _, kind) in &mut params {
        if *kind != 2 { continue; }
        let image = images.iter().find(|d| d.kind == "Image" && d.name == *texture).ok_or_else(|| format!("Placeable image {texture} has no global definition"))?;
        *texture = existing_image(assets, local, image, &mut registration)?;
    }
    let values = material_binding(assets, local, tgcl, ty, mesh, ExportPlatform::Steam, &name, shader, &params)?;
    Ok(Some((values, (!registration.is_empty()).then_some(registration), Vec::new())))
}

fn placeable_vector(value: &Json, len: usize) -> Result<Option<[f32; 4]>> {
    if value.is_null() { return Ok(None); }
    let values = value.as_array().filter(|v| v.len() == len).ok_or("invalid Placeable vector size")?;
    let mut out = [0.0; 4];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = value.as_f64().ok_or("invalid Placeable vector value")? as f32;
        if !slot.is_finite() { return Err("nonfinite Placeable vector value".into()); }
    }
    Ok(Some(out))
}

type MaterialParam = (String, String, [f32; 4], u32);

fn apply_placeable_params(value: &Json, params: &mut Vec<MaterialParam>) -> Result<()> {
    if value.is_null() { return Ok(()); }
    for (group, rows) in value.as_object().ok_or("invalid Placeable shader_params")? {
        for row in rows.as_array().ok_or("invalid Placeable shader parameter list")? {
            let name = row["shader_param_name"].as_str().filter(|s| !s.is_empty()).ok_or("missing Placeable parameter name")?;
            let param = match group.as_str() {
                "textures" => (name.into(), row["texture_name"].as_str().ok_or("missing Placeable texture override")?.into(), [0.0; 4], 2),
                "floats" => {
                    let x = row["value"].as_f64().ok_or("invalid Placeable float")? as f32;
                    (name.into(), String::new(), [x; 4], 0)
                }
                "colors" | "vector4s" => {
                    let text = row["value"].as_str().ok_or("invalid Placeable vector")?;
                    let text = text.strip_prefix('(').and_then(|s| s.strip_suffix(')')).ok_or("invalid Placeable vector delimiters")?;
                    let vector: [f32; 4] = text.split(',').map(|s| s.trim().parse()).collect::<std::result::Result<Vec<_>, _>>()?.try_into().map_err(|_| "invalid Placeable vector length")?;
                    (name.into(), String::new(), vector, 1)
                }
                _ => return Err(format!("unsupported Placeable shader parameter group {group}").into()),
            };
            if param.2.iter().any(|v| !v.is_finite()) { return Err("nonfinite Placeable shader parameter".into()); }
            if let Some(old) = params.iter_mut().find(|p| p.0 == name) {
                if old.3 != param.3 { return Err(format!("incompatible Placeable shader parameter {name}").into()); }
                *old = param;
            } else { params.push(param); }
        }
    }
    Ok(())
}

fn static_binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, mesh: &Mesh, platform: ExportPlatform, resource: &str, [diffuse, ramp, normal]: [&str; 3]) -> Result<Vec<Value>> {
    let params = [
        ("u_diffuse1Tex", diffuse, [0.0; 4], 2u32),
        ("u_diffuse2Tex", ramp, [0.0; 4], 2),
        ("u_normTex", normal, [0.0; 4], 2),
        ("u_lightTex", "White", [0.0; 4], 2),
        ("u_diffuseColor", "", [1.0; 4], 1),
        ("u_diffuse1TexScale", "", [1.0; 4], 0),
        ("u_normTexScale", "", [1.0; 4], 0),
        ("u_diffuse2TexOffset", "", [0.0; 4], 1),
    ];
    for (_, texture, _, _) in params {
        if !texture.is_empty() { check_texture_for_platform(assets, local, texture, platform)?; }
    }
    let params = params.map(|(name, texture, value, kind)| (name.into(), texture.into(), value, kind));
    material_binding(assets, local, tgcl, ty, mesh, platform, resource, "MeshSlNoShadows", &params)
}

fn material_binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, mesh: &Mesh, platform: ExportPlatform, resource: &str, shader: &str, bindings: &[MaterialParam]) -> Result<Vec<Value>> {
    check_shader_for_platform(assets, shader, mesh, platform)?;
    if !local.iter().any(|d| d.kind == "Shader" && d.name == shader) { return Err("static shader is not registered".into()); }
    let donor = tgcl.objects_of("LevelMesh").find(|o| o.bool("baked") == Some(false) && o.bool("render") == Some(true)
            && o.bool("enabled") == Some(true) && check_material_for_platform(assets, local, *o, &mesh, None, platform).is_ok())
        .ok_or("no native unbaked LevelMesh template in target level")?;
    let mut values = donor_values(tgcl, ty, donor)?;
    let ty = &tgcl.types[ty as usize];
    set(ty, &mut values, "resourceName", Value::Str(resource.into()))?;
    set(ty, &mut values, "shaderName", Value::Str(shader.into()))?;
    set(ty, &mut values, "useCustomShader", Value::Pod(vec![1]))?;
    let param = ty.fields.iter().find_map(|f| match f.kind {
        FieldKind::StructArray(p) if f.name == "shaderParams" => tgcl.types.get(p as usize),
        _ => None,
    }).ok_or("missing shader parameter schema")?;
    let mut params = Vec::new();
    for (uniform, texture, vector, kind) in bindings {
        let mut fields = vec![Value::Pod(Vec::new()); param.fields.len()];
        set(param, &mut fields, "uniformName", Value::Str(uniform.clone()))?;
        set(param, &mut fields, "texValue", Value::Str(texture.clone()))?;
        set(param, &mut fields, "vecValue", floats(*vector))?;
        set(param, &mut fields, "valueType", Value::Pod(kind.to_le_bytes().to_vec()))?;
        params.push(fields);
    }
    set(ty, &mut values, "shaderParams", Value::Structs(params))?;
    Ok(values)
}

fn outfit_binding(assets: &Path, local: &[Def], tgcl: &Tgcl, ty: u32, mesh: &Mesh, level: &str, platform: ExportPlatform) -> Result<Binding> {
    use sky_formats::mesh_write::{write_static_mesh, StaticMeshInput, StaticMeshTarget};

    let registry = fs::read_to_string(assets.join("initial/Data/Resources/OutfitDefs.json"))?;
    let rows: Vec<Json> = serde_json::from_str(registry.trim_start_matches('\u{feff}'))?;
    let mut matches = rows.iter().filter(|row| row["mesh"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&mesh.name)));
    let row = matches.next().ok_or("missing authored Outfit material")?;
    if matches.next().is_some() || row["shader"] != "Avatar" || row["type"] != "prop" || mesh.skinned || mesh.lods.len() != 1 {
        return Err("Outfit material or static geometry changed".into());
    }
    let diffuse = row["diffuseTex"].as_str().filter(|name| !name.is_empty()).ok_or("missing authored Outfit diffuse texture")?;
    let lod = mesh.lods.first().ok_or("Outfit mesh is missing LOD0")?;
    let positions: Vec<[f32; 3]> = lod.positions.chunks_exact(16).map(|p| {
        std::array::from_fn(|axis| f32::from_le_bytes(p[axis * 4..axis * 4 + 4].try_into().unwrap()))
    }).collect();
    let uvs: Vec<[f32; 2]> = lod.uvs.chunks_exact(16).map(|uv| {
        std::array::from_fn(|axis| {
            let bits = u16::from_le_bytes([uv[axis * 2], uv[axis * 2 + 1]]);
            let fraction = f32::from(bits & 1023);
            let exponent = i32::from((bits >> 10) & 31);
            let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
            sign * match exponent {
                0 => fraction * 2.0f32.powi(-24),
                31 => f32::NAN,
                _ => (1.0 + fraction / 1024.0) * 2.0f32.powi(exponent - 15),
            }
        })
    }).collect();
    let mut normals = vec![Vec3::ZERO; positions.len()];
    if !lod.normals_stripped {
        return Err("expected an Outfit mesh with stripped normals".into());
    }
    if lod.indices.len() % 3 != 0 || lod.indices.iter().any(|&i| i as usize >= positions.len()) {
        return Err("invalid Outfit triangle indices".into());
    }
    for triangle in lod.indices.chunks_exact(3) {
        let [a, b, c] = [triangle[0] as usize, triangle[1] as usize, triangle[2] as usize];
        let [pa, pb, pc] = [a, b, c].map(|i| Vec3::from_array(positions[i]));
        let normal = (pb - pa).cross(pc - pa);
        for i in [a, b, c] { normals[i] += normal; }
    }
    let normals: Vec<_> = normals.into_iter().map(|n| n.try_normalize().unwrap_or(Vec3::Y).to_array()).collect();
    let target = match platform {
        ExportPlatform::Steam => StaticMeshTarget::SteamV32,
        ExportPlatform::Android => StaticMeshTarget::AndroidV32,
    };
    let data = write_static_mesh(&StaticMeshInput { name: &mesh.name, positions: &positions, normals: &normals, uvs: &uvs, indices: &lod.indices }, target)?;
    let static_mesh = Mesh::parse(&data)?;
    let (path, name, data) = imported_mesh(level, data);
    let values = static_binding(assets, local, tgcl, ty, &static_mesh, platform, &name, [diffuse, "White", "UpNormal"])?;
    let registration = format!(r#"resource "Mesh" "{name}" {{ source = "{name}.fbx", registerCollision = false }}"#);
    Ok((values, Some(registration), vec![(path, data)]))
}

fn plant(tgcl: &Tgcl, kind: PropKind) -> Result<(u32, Vec<Value>)> {
    // Native patches scatter only where the installed donor's terrain material matches.
    let plant_type = u32::from(kind == PropKind::Grass);
    let donor = tgcl.objects_of("FlowerPatch").find(|o| {
        o.u32("type") == Some(plant_type)
            && o.bool("enabled") == Some(true)
            && o.bool("mysticalSpherePatch") == Some(false)
            && o.f32("growPercentage").is_some_and(|v| v > 0.0)
            && o.f32("density").is_some_and(|v| v.is_finite() && v > 0.0)
    }).ok_or("no matching active native FlowerPatch in target level")?;
    let ty = donor.obj.ty;
    let values = donor_values(tgcl, ty, donor)?;
    for field in ["pos", "scale", "quat"] {
        if donor.floats::<4>(field).is_none() {
            return Err(format!("incompatible FlowerPatch field {field}").into());
        }
    }
    Ok((ty, values))
}

pub(super) fn floats<const N: usize>(values: [f32; N]) -> Value {
    Value::Pod(values.into_iter().flat_map(f32::to_le_bytes).collect())
}

pub(super) fn set(def: &TypeDef, values: &mut [Value], name: &str, value: Value) -> Result<()> {
    let i = def.fields.iter().position(|f| f.name == name).ok_or_else(|| format!("missing {} field {name}", def.name))?;
    values[i] = value;
    Ok(())
}

fn cstr(out: &mut Vec<u8>, value: &str) -> Result<()> {
    if value.as_bytes().contains(&0) { return Err("embedded NUL in TGCL string".into()); }
    out.extend_from_slice(value.as_bytes());
    out.push(0);
    Ok(())
}

fn serialize(types: &[TypeDef], ty: u32, values: &[Value], out: &mut Vec<u8>) -> Result<()> {
    let def = &types[ty as usize];
    if def.fields.len() != values.len() { return Err("invalid TGCL field count".into()); }
    for (field, value) in def.fields.iter().zip(values) {
        match (field.kind, value) {
            (FieldKind::Pod(n), Value::Pod(bytes)) if bytes.len() == n as usize => out.extend_from_slice(bytes),
            (FieldKind::Str, Value::Str(s)) => cstr(out, s)?,
            (FieldKind::StructArray(t), Value::Structs(items)) if field.name == "shaderParams" => {
                out.extend_from_slice(&u32::try_from(items.len())?.to_le_bytes());
                for item in items { serialize(types, t, item, out)?; }
            }
            _ => return Err(format!("cannot append TGCL field {}", field.name).into()),
        }
    }
    Ok(())
}

fn append(tgcl: &Tgcl, ty: u32, name: &str, guid: u32, values: &mut [Value], node: &PropNode, block_basis: Mat4, platform: ExportPlatform, out: &mut Vec<u8>) -> Result<()> {
    let def = &tgcl.types[ty as usize];
    let stairs_collision = platform == ExportPlatform::Steam && node.asset_key.as_deref() == Some(STAIRS)
        && def.name == "LevelMesh" && def.fields.iter().position(|field| field.name == "collision")
            .and_then(|index| values.get(index)).is_some_and(|value| matches!(value, Value::Pod(bytes) if bytes.as_slice() == [1]));
    let [x, y, z] = node.rotation;
    let rotation = Quat::from_euler(EulerRot::XYZ, x, y, z);
    if def.name == "FlowerPatch" {
        let [x, y, z] = node.position;
        set(def, values, "pos", floats([x, y, z, 0.0]))?;
        let [x, y, z] = node.scale;
        set(def, values, "scale", floats([x, y, z, 0.0]))?;
        set(def, values, "quat", floats(rotation.to_array()))?;
    } else {
        let transform = Mat4::from_scale_rotation_translation(Vec3::from_array(node.scale), rotation, Vec3::from_array(node.position));
        let transform = if matches!(node.kind, PropKind::Block | PropKind::Barrier) {
            transform * block_basis
        } else {
            transform
        };
        set(def, values, "transform", floats(transform.to_cols_array()))?;
        set(def, values, "bstGuid", Value::Pod(guid.to_le_bytes().to_vec()))?;
        if def.name == "Portal" {
            set(def, values, "enabled", Value::Pod(vec![1]))?;
        } else if node.kind == PropKind::Barrier {
            wall_light::configure_barrier(def, values)?;
        } else {
            for flag in ["baked", "collision", "occludeCamera", "jumpable", "jumpAuto", "playSoundIfRepulsion", "addSkirt", "castShadow", "blurLighting", "selfShadow", "networked", "isInvisibleColliderOnly", "isTransformOnly", "animationPlayDefault", "animationRandomStartFrame", "motionBlur"] {
                set(def, values, flag, Value::Pod(vec![0]))?;
            }
            if stairs_collision { set(def, values, "collision", Value::Pod(vec![1]))?; }
            for flag in ["render", "enabled"] {
                set(def, values, flag, Value::Pod(vec![1]))?;
            }
        }
    }
    out.extend_from_slice(&ty.to_le_bytes());
    cstr(out, name)?;
    serialize(&tgcl.types, ty, values, out)
}

pub(super) fn repair_mesh_refs(assets: &Path, resources: &[u8]) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(resources)?;
    let local = luadefs::parse(text);
    let global = defs(&assets.join("initial/Data/Resources/MeshDefs.lua"))?;
    let mut repaired = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let words: Vec<_> = line.split_ascii_whitespace().collect();
        if words.len() == 3 && words[0] == "resourceref" && words[1] == "\"Mesh\"" {
            let name: String = serde_json::from_str(words[2])?;
            if !local.iter().any(|d| d.kind == "Mesh" && d.name == name) {
                let candidates: Vec<_> = global.iter().filter(|d| d.kind == "Mesh" && d.name == name).collect();
                let def = candidates.first().ok_or_else(|| format!("mesh {name} has no installed definition"))?;
                if candidates.iter().any(|other| other.fields != def.fields) { return Err(format!("conflicting installed mesh {name}").into()); }
                let mesh = stem(def).ok_or_else(|| format!("mesh {name} uses unverified processing"))?;
                super::native_resources::resolve_existing(assets, &format!("Data/Meshes/Bin/{mesh}.mesh"))?;
                repaired.push_str(&definition(def, &name, None)?);
                if line.ends_with('\n') { repaired.push('\n'); }
                continue;
            }
        }
        repaired.push_str(line);
    }
    Ok(repaired.into_bytes())
}

fn add_ref(registrations: &mut BTreeSet<String>, original: &str, kind: &str, name: &str) {
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        if registrations.iter().any(|text|luadefs::parse(text).iter().any(|d|d.kind==kind && d.name==name)) {return;}
        let item = format!(r#"resourceref "{kind}" "{name}""#);
        if !original.lines().any(|line| line.trim().split_ascii_whitespace().eq(item.split_ascii_whitespace())) {
            registrations.insert(item);
        }
    }
}

fn word(data: &[u8], pos: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(data.get(pos..pos+4).ok_or("truncated header")?.try_into()?))
}

// Walk original field bytes without rewriting strings or changing TGCL reference ordinals.
fn skip_fields(reader: &mut Reader<'_>, types: &[TypeDef], ty: u32, visit: &mut dyn FnMut(&str, usize)) -> Result<()> {
    for field in &types[ty as usize].fields {
        visit(&field.name, reader.pos());
        match field.kind {
            FieldKind::Pod(size) => reader.skip(size as usize)?,
            FieldKind::Str => { reader.cstr()?; }
            FieldKind::Ref => reader.skip(4)?,
            FieldKind::RefArray => { let len = reader.u32()? as usize; reader.skip(len.checked_mul(4).ok_or("invalid TGCL reference array size")?)?; }
            FieldKind::StructArray(ty) => {
                let len = reader.u32()?;
                for _ in 0..len { skip_fields(reader, types, ty, &mut |_, _| {})?; }
            }
        }
    }
    Ok(())
}

fn patch_originals(tgcl: &Tgcl, original: &[u8], out: &mut [u8], edits: &[OriginalEdit], omitted: &mut Vec<String>) -> Result<()> {
    if !edits.iter().any(|edit| matches!(edit.target, OriginalTarget::Instance(_))) { return Ok(()); }
    // Same list prefix as the worker payload. Later entries are actors or generated previews.
    let mut instances = level::mesh_instances(tgcl);
    instances.extend(level::beamo_instances(tgcl, &level::materials(tgcl)));
    let mut writes = HashMap::new();
    for edit in edits {
        let OriginalTarget::Instance(index) = edit.target else { continue };
        let instance = instances.get(index as usize).ok_or_else(|| format!("原版组件 #{index} 不是可导出的原生网格，或地图版本不匹配"))?;
        let obj = tgcl.view(instance.object).ok_or("missing original mesh record")?;
        let mut fields = Vec::new();
        if edit.deleted {
            if matches!(obj.type_name(), "Beamo" | "BeamoDecal") {
                omitted.push(format!("原版组件 #{index}（{}）未删除：当前格式没有已验证的隐藏字段", obj.type_name()));
                continue;
            }
            if obj.type_name() != "LevelMesh" {
                return Err(format!("原版组件 #{index}（{}）没有已验证的隐藏字段", obj.type_name()).into());
            }
            for name in ["render", "enabled", "collision"] { fields.push((name, vec![0])); }
        } else {
            let source = obj.floats::<16>("transform").ok_or("missing original mesh transform")?;
            let source_mat = Mat4::from_cols_array(&source);
            let determinant = source_mat.determinant();
            if !source_mat.is_finite() || !determinant.is_finite() || determinant == 0.0 {
                return Err(format!("原版组件 #{index} 的变换矩阵无效").into());
            }
            let transform = sky_render::source_edits::source_instance_transform(&source, edit);
            let Value::Pod(bytes) = floats(transform.to_cols_array()) else { unreachable!() };
            fields.push(("transform", bytes));
        }
        for (name, bytes) in &fields {
            if obj.pod(name).is_none_or(|value| value.len() != bytes.len()) {
                return Err(format!("原版组件 #{index} 的 {name} 字段与预期不符").into());
            }
        }
        writes.insert(instance.object, fields);
    }
    let mut reader = Reader::at(original, word(original, 36)? as usize);
    for (index, obj) in tgcl.objects.iter().enumerate() {
        let ty = reader.u32()?;
        if ty != obj.ty || reader.cstr()? != obj.name { return Err("original object offset mismatch".into()); }
        let fields = writes.remove(&(index as u32));
        skip_fields(&mut reader, &tgcl.types, ty, &mut |name, offset| {
            if let Some((_, bytes)) = fields.as_ref().and_then(|fields| fields.iter().find(|(field, _)| *field == name)) {
                out[offset..offset + bytes.len()].copy_from_slice(bytes);
            }
        })?;
    }
    if reader.remaining() != 0 || !writes.is_empty() { return Err("original object field traversal mismatch".into()); }
    Ok(())
}

/// Field spans refer to the immutable original, so reference ordinals remain unchanged.
fn original_spans(tgcl: &Tgcl, original: &[u8]) -> Result<Vec<(usize, usize, Option<usize>, Option<usize>)>> {
    let mut reader = Reader::at(original, word(original, 36)? as usize);
    let mut spans = Vec::with_capacity(tgcl.objects.len());
    for obj in &tgcl.objects {
        let ty = reader.u32()?;
        if ty != obj.ty || reader.cstr()? != obj.name { return Err("original object offset mismatch".into()); }
        let start = reader.pos();
        let (mut transform, mut guid) = (None, None);
        skip_fields(&mut reader, &tgcl.types, ty, &mut |name, offset| match name {
            "transform" => transform = Some(offset), "bstGuid" => guid = Some(offset), _ => {},
        })?;
        spans.push((start, reader.pos(), transform, guid));
    }
    if reader.remaining() != 0 { return Err("original object field traversal mismatch".into()); }
    Ok(spans)
}

fn append_original(tgcl: &Tgcl, original: &[u8], span: (usize, usize, Option<usize>, Option<usize>), object: u32, node: &PropNode, name: &str, guid: u32, material_values: Option<&[Value]>, out: &mut Vec<u8>) -> Result<()> {
    let obj = tgcl.view(object).ok_or("missing original clone record")?;
    if obj.type_name() != "LevelMesh" || obj.pod("transform").is_none_or(|p| p.len() != 64)
        || obj.pod("bstGuid").is_none_or(|p| p.len() != 4) { return Err("original LevelMesh clone schema mismatch".into()); }
    let (start, end, transform, guid_offset) = span;
    let transform = transform.ok_or("missing original clone transform")? - start;
    let guid_offset = guid_offset.ok_or("missing original clone GUID")? - start;
    let source = node.source_instance.as_ref().ok_or("missing original source")?;
    let original_matrix = Mat4::from_cols_array(&source.transform);
    let [x, y, z] = node.rotation;
    let delta = Mat4::from_scale_rotation_translation(Vec3::from_array(node.scale), Quat::from_euler(EulerRot::XYZ, x, y, z), Vec3::from_array(node.position));
    let matrix = delta * Mat4::from_translation(-original_matrix.w_axis.truncate()) * original_matrix;
    if !matrix.is_finite() || matrix.determinant() == 0.0 { return Err("invalid original clone transform".into()); }
    let mut fields = original.get(start..end).ok_or("invalid original clone byte span")?.to_vec();
    let Value::Pod(matrix_bytes) = floats(matrix.to_cols_array()) else { unreachable!() };
    fields.get_mut(transform..transform + 64).ok_or("invalid clone transform span")?.copy_from_slice(&matrix_bytes);
    fields.get_mut(guid_offset..guid_offset + 4).ok_or("invalid clone GUID span")?.copy_from_slice(&guid.to_le_bytes());
    if let Some(values)=material_values {
        // Only shaderParams changes: preserve all original references, flags, and opaque fields.
        let mut reader=Reader::at(original,start);let mut param_start=None;let mut param_end=end;
        skip_fields(&mut reader,&tgcl.types,obj.obj.ty,&mut |name,offset| {
            if param_start.is_some() && param_end==end {param_end=offset;}
            if name=="shaderParams" {param_start=Some(offset);}
        })?;
        let index=tgcl.types[obj.obj.ty as usize].fields.iter().position(|f|f.name=="shaderParams").ok_or("missing clone shaderParams")?;
        let FieldKind::StructArray(ty)=tgcl.types[obj.obj.ty as usize].fields[index].kind else {return Err("invalid clone shaderParams schema".into());};
        let Some(Value::Structs(params))=values.get(index) else {return Err("invalid clone shaderParams values".into());};
        let mut replacement=u32::try_from(params.len())?.to_le_bytes().to_vec();
        for param in params {serialize(&tgcl.types,ty,param,&mut replacement)?;}
        let param_start=param_start.ok_or("missing clone shaderParams byte range")?;
        fields.splice(param_start-start..param_end-start,replacement);
    }
    out.extend_from_slice(&obj.obj.ty.to_le_bytes());
    cstr(out, name)?;
    out.extend_from_slice(&fields);
    Ok(())
}

pub(super) fn bake(assets: &Path, level: &Path, original: &[u8], resources: &[u8], scene: &Json) -> Result<(Vec<u8>, Option<Vec<u8>>, usize, Vec<String>, Dependencies)> {
    bake_for_platform(assets,level,original,resources,scene,ExportPlatform::Steam)
}

pub(super) fn bake_for_platform(assets: &Path, level: &Path, original: &[u8], resources: &[u8], scene: &Json, platform: ExportPlatform) -> Result<(Vec<u8>, Option<Vec<u8>>, usize, Vec<String>, Dependencies)> {
    let assets = assets.canonicalize()?;
    let level = level.canonicalize()?;
    let expected = level.strip_prefix(&assets)?.to_str().ok_or("invalid level path")?.replace(char::from(92), "/").to_ascii_lowercase();
    let edits: SceneEdits = serde_json::from_value(scene.clone())?;
    if !edits.matches(&edits.library, &expected) { return Err("invalid scene or level mismatch".into()); }
    if word(original, 40)? as usize != original.len() { return Err("TGCL size mismatch".into()); }
    let tgcl = Tgcl::parse(original)?;
    check_flower_budget(tgcl.objects_of("FlowerPatch").count(), edits.nodes().iter()
        .filter(|node| matches!(node.kind, PropKind::Grass | PropKind::Flower)).count())?;
    let mut omitted = Vec::new();
    let mut out = original.to_vec();
    patch_originals(&tgcl, original, &mut out, edits.original_edits(), &mut omitted)?;
    if edits.nodes().is_empty() && edits.animations().is_empty() { return Ok((out, None, 0, omitted, Vec::new())); }
    let mesh_ty = tgcl.type_index("LevelMesh");
    let grass = edits.nodes().iter().any(|n| n.kind == PropKind::Grass)
        .then(|| plant(&tgcl, PropKind::Grass));
    let flower = edits.nodes().iter().any(|n| n.kind == PropKind::Flower)
        .then(|| plant(&tgcl, PropKind::Flower));
    let block = edits.nodes().iter().any(|n| matches!(n.kind, PropKind::Block | PropKind::Barrier))
        .then(|| block_basis(&assets));
    let resource_text = std::str::from_utf8(resources)?;
    let mut local = luadefs::parse(resource_text);
    let level_defs = local.len();
    let resource_dir = assets.join("initial/Data/Resources");
    let shader_registry = defs(&resource_dir.join("ShaderDefs.lua"))?;
    local.extend(defs(&resource_dir.join("MeshDefs.lua"))?);
    local.extend_from_slice(&shader_registry);
    local.extend(defs(&resource_dir.join("ImageDefs.lua"))?);
    let mut names: HashSet<_> = tgcl.objects.iter().map(|o| o.name.clone()).collect();
    let mut guids: HashSet<_> = (0..tgcl.objects.len()).filter_map(|i| tgcl.view(i as u32)?.u32("bstGuid")).collect();
    let mut bindings = HashMap::<&str, std::result::Result<Binding, String>>::new();
    let mut registrations = BTreeSet::new();
    let mut dependencies = std::collections::BTreeMap::new();
    let spans = original_spans(&tgcl, original)?;
    let mut source_instances = level::mesh_instances(&tgcl);
    source_instances.extend(level::beamo_instances(&tgcl, &level::materials(&tgcl)));
    let mut exported = 0;
    let mut portal_count = tgcl.objects_of("Portal").count();
    let mut node_objects = HashMap::new();
    for node in edits.nodes() {
        if let Some(source) = &node.source_instance {
            if source.library != edits.library || source.level != expected {
                return Err(format!("原版副本 #{} 只能应用到来源地图", node.id).into());
            }
            let instance = source_instances.get(source.index as usize).ok_or("原版副本来源索引无效或地图版本已更改")?;
            let object = tgcl.view(instance.object).filter(|o| o.type_name() == "LevelMesh" && o.obj.name == source.object_name
                && o.str("resourceName") == Some(source.resource.as_str())).ok_or("原版副本来源对象名或资源已更改，拒绝替代资源")?;
            if instance.name != source.object_name || instance.resource != source.resource { return Err("原版副本来源身份不匹配".into()); }
            let mut guid = 4_000_000_000u32.checked_add(node.id).ok_or("invalid clone GUID")?;
            let name = loop {
                let name = format!("BstNode_{guid}");
                if !names.contains(&name) && !guids.contains(&guid) { names.insert(name.clone()); guids.insert(guid); break name; }
                guid = guid.checked_add(1).ok_or("no free placement GUID")?;
            };
            let mut material_values=node.material_override.as_ref().map(|_|object.obj.values.clone());
            if let (Some(material),Some(values))=(&node.material_override,&mut material_values) {
                super::material::apply_for_platform(&assets,&tgcl,object.obj.ty,values,material,platform).map_err(|e|format!("原版副本 #{}: {e}",node.id))?;
            }
            append_original(&tgcl, original, spans[instance.object as usize], instance.object, node, &name, guid, material_values.as_deref(), &mut out)?;
            node_objects.insert(node.id, (tgcl.objects.len() + exported) as u32);
            let _ = object;
            exported += 1;
            continue;
        }
        if node.kind == PropKind::Ground && node.terrain_chunk.is_some() { continue; }
        // Exported as an event chain by animations::append_seamless.
        if node.kind == PropKind::SeamlessPortal { continue; }
        let placement = (|| -> Result<_> {
            let plant = |value: &Result<(u32, Vec<Value>)>| value.as_ref().map(|(ty, values)| (*ty, vec![values.clone()], None, Vec::new())).map_err(|e| e.to_string().into());
            let key = match node.kind {
                PropKind::Grass => return plant(grass.as_ref().unwrap()),
                PropKind::Flower => return plant(flower.as_ref().unwrap()),
                PropKind::Block => {
                    block.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                    BLOCK
                }
                PropKind::Asset => node.asset_key.as_deref().ok_or("missing asset key")?,
                PropKind::Portal => {
                    portal::check_budget(platform, portal_count)?;
                    let (ty, values) = portal::binding(&assets, &level, &tgcl, node, platform)?;
                    return Ok((ty, vec![values], None, Vec::new()));
                }
                PropKind::Barrier => {
                    block.as_ref().unwrap().as_ref().map_err(|e| e.to_string())?;
                    let (ty, values, registration) = wall_light::barrier_binding(&assets, &local, &local[..level_defs], &tgcl, platform)?;
                    return Ok((ty, vec![values], (!registration.is_empty()).then_some(registration), Vec::new()));
                }
                PropKind::Light => {
                    let (ty, values, registration, dependencies) = wall_light::light_binding(&tgcl)?;
                    return Ok((ty, vec![values], registration, dependencies));
                }
                _ => return Err("no native placement binding".into()),
            };
            let ty = mesh_ty.ok_or("missing LevelMesh schema")?;
            if key.starts_with("imported/") {
                let model=edits.imported_model(key).ok_or("imported model payload is missing from scene")?;
                let (values,registration,dependencies)=super::imported_export::bake(&assets,&expected,&tgcl,ty,node,model,platform)?;
                return Ok((ty,values,registration,dependencies));
            }
            let values = bindings.entry(key).or_insert_with(|| binding(&assets, &local, &tgcl, ty, key, &expected, platform).map_err(|e| e.to_string()));
            let (values, registration, dependencies) = values.as_ref().map_err(String::as_str)?.clone();
            Ok((ty, vec![values], registration, dependencies))
        })().and_then(|placement| {
            if platform == ExportPlatform::Steam && !placement.3.is_empty() {
                return Err("Steam 的游戏资源清单未注册此模型或纹理所需的新文件，无法安全应用".into());
            }
            Ok(placement)
        });
        let (ty, placements, registration, files) = match placement {
            Ok(placement) => placement,
            Err(e) => {
                let label = node.asset_key.clone().unwrap_or_else(|| format!("{:?}", node.kind));
                let message = format!("#{} {label}: {e}", node.id);
                if node.asset_key.as_deref().is_some_and(|key| key.starts_with("imported/"))
                    || edits.animations().iter().any(|animation| animation.enabled && animation.target == sky_core::scene_edits::AnimationTarget::Node(node.id))
                {
                    return Err(message.into());
                }
                omitted.push(message);
                continue;
            }
        };
        if placements.is_empty() {return Err(format!("#{} has no exported model primitives",node.id).into());}
        if placements.len()>1 && edits.animations().iter().any(|animation|animation.enabled && animation.target==sky_core::scene_edits::AnimationTarget::Node(node.id)) {
            return Err(format!("导入模型 #{} 包含多个材质网格；当前尚不支持整体关键帧动画，请先移除该模型的动画后应用。本次未写入 Steam 文件。",node.id).into());
        }
        node_objects.insert(node.id, (tgcl.objects.len() + exported) as u32);
        if let Some(text) = registration {
            for added in luadefs::parse(&text) {
                for previous in registrations.iter().flat_map(|text: &String|luadefs::parse(text)) {
                    if previous.kind==added.kind && previous.name==added.name && previous.fields!=added.fields {
                        return Err(format!("conflicting imported {} definition {}",added.kind,added.name).into());
                    }
                }
            }
            registrations.insert(text);
        }
        for (path, data) in files {
            if dependencies.get(&path).is_some_and(|old| *old != data) { return Err("conflicting imported dependency".into()); }
            dependencies.insert(path, data);
        }
        for mut values in placements {
            let mut guid=4_000_000_000u32.checked_add(node.id).ok_or("invalid placement GUID")?;
            let name=loop {
                let name=format!("BstNode_{guid}");
                if !names.contains(&name) && !guids.contains(&guid) {names.insert(name.clone());guids.insert(guid);break name;}
                guid=guid.checked_add(1).ok_or("no free placement GUID")?;
            };
            let basis=block.as_ref().and_then(|r|r.as_ref().ok()).copied().unwrap_or(Mat4::IDENTITY);
            if let Some(material)=&node.material_override {
                super::material::apply_for_platform(&assets,&tgcl,ty,&mut values,material,platform).map_err(|e|format!("#{} {}: {e}",node.id,node.asset_key.as_deref().unwrap_or("placement")))?;
            }
            append(&tgcl,ty,&name,guid,&mut values,node,basis,platform,&mut out)
                .map_err(|e|format!("#{} {}: {e}",node.id,node.asset_key.as_deref().unwrap_or("placement")))?;
            if tgcl.types[ty as usize].name == "Portal" { portal_count += 1; }
        if tgcl.types[ty as usize].name == "LevelMesh" {
            let fields = &tgcl.types[ty as usize].fields;
            let field = |name| fields.iter().position(|f| f.name == name).and_then(|i| values.get(i));
            let Some(Value::Str(name)) = field("resourceName") else { return Err("missing mesh resource name".into()); };
            if !local[..level_defs].iter().any(|d| d.kind == "Mesh" && d.name == *name)
                && local[level_defs..].iter().any(|d| d.kind == "Mesh" && d.name == *name)
            {
                add_ref(&mut registrations, resource_text, "Mesh", name);
            }
            // LevelMesh resolves shaderName through the installed shader registry.
            // A level resource-script reference to that shader fails at game load.
            let Some(Value::Str(shader)) = field("shaderName") else { return Err("missing shader name".into()); };
            if !shader_registry.iter().any(|def| def.kind == "Shader" && def.name == *shader) {
                return Err(format!("shader {shader} is missing from the installed ShaderDefs.lua").into());
            }
            let Some(Value::Structs(params)) = field("shaderParams") else { return Err("missing mesh parameters".into()); };
            let param_fields = fields.iter().find_map(|f| match f.kind {
                FieldKind::StructArray(index) if f.name == "shaderParams" => Some(&tgcl.types[index as usize].fields),
                _ => None,
            }).ok_or("missing shader parameter schema")?;
            let texture_field = param_fields.iter().position(|f| f.name == "texValue").ok_or("missing texture field")?;
            for param in params {
                if let Some(Value::Str(texture)) = param.get(texture_field) {
                    add_ref(&mut registrations, resource_text, "Image", texture);
                }
            }
        }
        exported += 1;
        }
    }
    let count = u32::try_from(tgcl.objects.len() + exported)?;
    let size = u32::try_from(out.len())?;
    out[16..20].copy_from_slice(&count.to_le_bytes());
    out[40..44].copy_from_slice(&size.to_le_bytes());
    if Tgcl::parse(&out)?.objects.len() != count as usize { return Err("placement round-trip count mismatch".into()); }
    super::animations::append(&assets, &level, &mut out, &edits, &node_objects)?;
    super::animations::append_seamless(&assets, &mut out, &edits)?;
    let patched_resources = if registrations.is_empty() { None } else {
        let mut result = resources.to_vec();
        for registration in registrations {
            result.extend_from_slice(b"\n");
            result.extend_from_slice(registration.as_bytes());
            result.extend_from_slice(b"\n");
        }
        Some(if platform == ExportPlatform::Steam { repair_mesh_refs(&assets, &result)? } else { result })
    };
    Ok((out, patched_resources, exported, omitted, dependencies.into_iter().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_texture_validation_requires_etc2_and_never_falls_back_to_bc() {
        let unique=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root=std::env::temp_dir().join(format!("sky-native-platform-{}-{unique}",std::process::id()));
        let bc=root.join("initial/Data/Images/Bin/BC");let etc=root.join("initial/Data/Images/Bin/ETC2");
        fs::create_dir_all(&bc).unwrap();fs::create_dir_all(&etc).unwrap();
        let defs=luadefs::parse("resource \"Image\" \"White\" { source = \"White.png\" }");
        fs::write(bc.join("White.ktx"),[]).unwrap();
        assert!(check_texture_for_platform(&root,&defs,"White",ExportPlatform::Steam).is_ok());
        assert!(check_texture_for_platform(&root,&defs,"White",ExportPlatform::Android).is_err());
        fs::write(etc.join("White.ktx"),[]).unwrap();fs::remove_file(bc.join("White.ktx")).unwrap();
        assert!(check_texture_for_platform(&root,&defs,"White",ExportPlatform::Android).is_ok());
        assert!(check_texture_for_platform(&root,&defs,"White",ExportPlatform::Steam).is_err());
        assert_eq!(ExportPlatform::Android.shader_suffix(),"android");
        assert_eq!(ExportPlatform::Android.shader_variants(),["10f","11f","11h","13f","13h"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn original_clone_keeps_reference_and_material_bytes() {
        use sky_formats::tgcl::{FieldDef, Object};
        let schema = TypeDef { name: "LevelMesh".into(), fields: vec![
            FieldDef { name: "transform".into(), kind: FieldKind::Pod(64) },
            FieldDef { name: "bstGuid".into(), kind: FieldKind::Pod(4) },
            FieldDef { name: "parent".into(), kind: FieldKind::Ref },
            FieldDef { name: "links".into(), kind: FieldKind::RefArray },
            FieldDef { name: "shaderName".into(), kind: FieldKind::Str },
            FieldDef { name: "flags".into(), kind: FieldKind::Pod(4) },
        ] };
        let original_matrix = Mat4::from_scale_rotation_translation(Vec3::new(-1.0, 2.0, 3.0), Quat::IDENTITY, Vec3::new(4.0, 5.0, 6.0));
        let values = vec![floats(original_matrix.to_cols_array()), Value::Pod(12u32.to_le_bytes().to_vec()),
            Value::Ref(37), Value::Refs(vec![1, 5]), Value::Str("AuthoredMaterial".into()), Value::Pod(vec![1, 0, 1, 1])];
        let tgcl = Tgcl { types: vec![schema], objects: vec![Object { ty: 0, name: "Original".into(), values }] };
        let mut original = vec![0; 44]; original[36..40].copy_from_slice(&44u32.to_le_bytes());
        original.extend_from_slice(&0u32.to_le_bytes()); cstr(&mut original, "Original").unwrap();
        let start = original.len();
        let Value::Pod(matrix_bytes) = floats(original_matrix.to_cols_array()) else { unreachable!() };
        original.extend(matrix_bytes); original.extend_from_slice(&12u32.to_le_bytes());
        original.extend_from_slice(&37u32.to_le_bytes()); original.extend_from_slice(&2u32.to_le_bytes());
        original.extend_from_slice(&1u32.to_le_bytes()); original.extend_from_slice(&5u32.to_le_bytes());
        cstr(&mut original, "AuthoredMaterial").unwrap(); original.extend_from_slice(&[1, 0, 1, 1]);
        let spans = original_spans(&tgcl, &original).unwrap();
        let mut node = PropNode::new(PropKind::Asset, [4.0, 5.0, 6.0]);
        node.source_instance = Some(sky_core::scene_edits::SourceInstance { library: "library".into(), level: "map".into(), index: 0,
            object_name: "Original".into(), resource: "Mesh".into(), transform: original_matrix.to_cols_array() });
        let mut cloned = Vec::new(); append_original(&tgcl, &original, spans[0], 0, &node, "Copy", 99, None, &mut cloned).unwrap();
        let mut reader = Reader::new(&cloned); assert_eq!(reader.u32().unwrap(), 0); assert_eq!(reader.cstr().unwrap(), "Copy");
        let fields = &cloned[reader.pos()..];
        assert_eq!(&fields[..64], &original[start..start + 64]);
        assert_eq!(&fields[64..68], &99u32.to_le_bytes());
        assert_eq!(&fields[68..], &original[start + 68..]);
        let mut changed = node.clone(); changed.position[0] += 7.0;
        let mut moved = Vec::new(); append_original(&tgcl, &original, spans[0], 0, &changed, "Moved", 100, None, &mut moved).unwrap();
        let mut reader = Reader::new(&moved); reader.u32().unwrap(); reader.cstr().unwrap();
        assert_ne!(&moved[reader.pos()..reader.pos() + 64], &fields[..64]);
        assert_eq!(&moved[reader.pos() + 68..], &fields[68..]);
    }

    #[test]
    fn clone_material_patch_preserves_raw_references_and_following_fields() {
        use sky_formats::tgcl::{FieldDef,Object};
        let param=TypeDef{name:"ShaderParam".into(),fields:vec![FieldDef{name:"uniformName".into(),kind:FieldKind::Str},FieldDef{name:"vecValue".into(),kind:FieldKind::Pod(16)},FieldDef{name:"valueType".into(),kind:FieldKind::Pod(4)},FieldDef{name:"texValue".into(),kind:FieldKind::Str}]};
        let schema=TypeDef{name:"LevelMesh".into(),fields:vec![FieldDef{name:"transform".into(),kind:FieldKind::Pod(64)},FieldDef{name:"bstGuid".into(),kind:FieldKind::Pod(4)},FieldDef{name:"parent".into(),kind:FieldKind::Ref},FieldDef{name:"shaderParams".into(),kind:FieldKind::StructArray(1)},FieldDef{name:"flags".into(),kind:FieldKind::Pod(4)}]};
        let matrix=Mat4::IDENTITY;let row=vec![Value::Str("u_roughness".into()),floats([0.2,0.,0.,0.]),Value::Pod(0u32.to_le_bytes().to_vec()),Value::Str(String::new())];
        let values=vec![floats(matrix.to_cols_array()),Value::Pod(12u32.to_le_bytes().to_vec()),Value::Ref(37),Value::Structs(vec![row]),Value::Pod(vec![1,9,7,1])];
        let tgcl=Tgcl{types:vec![schema,param],objects:vec![Object{ty:0,name:"Original".into(),values:values.clone()}]};
        let mut original=vec![0;44];original[36..40].copy_from_slice(&44u32.to_le_bytes());original.extend_from_slice(&0u32.to_le_bytes());cstr(&mut original,"Original").unwrap();
        let start=original.len();let Value::Pod(matrix)=floats(matrix.to_cols_array()) else {unreachable!()};original.extend(matrix);original.extend_from_slice(&12u32.to_le_bytes());original.extend_from_slice(&37u32.to_le_bytes());
        original.extend_from_slice(&1u32.to_le_bytes());let Value::Structs(params)=&values[3] else {unreachable!()};serialize(&tgcl.types,1,&params[0],&mut original).unwrap();original.extend_from_slice(&[1,9,7,1]);
        let spans=original_spans(&tgcl,&original).unwrap();let mut node=PropNode::new(PropKind::Asset,[0.;3]);node.source_instance=Some(sky_core::scene_edits::SourceInstance{library:"lib".into(),level:"map".into(),index:0,object_name:"Original".into(),resource:"mesh".into(),transform:Mat4::IDENTITY.to_cols_array()});
        let mut changed=values.clone();let Value::Structs(params)=&mut changed[3] else {unreachable!()};params.push(vec![Value::Str("u_emissiveMult".into()),floats([1.,2.,3.,0.]),Value::Pod(1u32.to_le_bytes().to_vec()),Value::Str(String::new())]);
        let mut output=Vec::new();append_original(&tgcl,&original,spans[0],0,&node,"Copy",99,Some(&changed),&mut output).unwrap();let mut reader=Reader::new(&output);reader.u32().unwrap();reader.cstr().unwrap();let copied=&output[reader.pos()..];
        assert_eq!(&copied[..64],&original[start..start+64]);assert_eq!(&copied[68..72],&37u32.to_le_bytes());assert_eq!(word(copied,72).unwrap(),2);assert_eq!(&copied[copied.len()-4..],&[1,9,7,1]);
        let mut expected=Vec::new();let Value::Structs(params)=&changed[3] else {unreachable!()};expected.extend_from_slice(&2u32.to_le_bytes());for row in params {serialize(&tgcl.types,1,row,&mut expected).unwrap();}assert_eq!(&copied[72..copied.len()-4],expected);
    }

    #[test]
    fn native_flower_budget_accounts_for_stock_and_all_new_plants() {
        assert!(check_flower_budget(41, 23).is_ok());
        assert!(check_flower_budget(41, 24).is_err());
        assert!(check_flower_budget(41, 72).is_err());
        assert!(check_flower_budget(65, 1).is_err());
        assert!(check_flower_budget(65, 0).is_ok());
        assert!(check_flower_budget(usize::MAX, 1).is_err());
    }


    #[test]
    #[ignore = "requires installed Steam assets"]
    fn original_mesh_patch_preserves_ordinals() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let tgcl = Tgcl::parse(&original).unwrap();
        let instances = level::mesh_instances(&tgcl);
        let find = |skip: usize| instances.iter().enumerate().skip(skip).find(|(_, instance)| {
            let obj = tgcl.view(instance.object).unwrap();
            obj.bool("render") == Some(true) && obj.bool("enabled") == Some(true)
                && Mat4::from_cols_array(&instance.transform).determinant().abs() > 0.001
        }).unwrap();
        let (move_index, moved) = find(0);
        let (delete_index, deleted) = find(move_index + 1);
        let edit = OriginalEdit { target: OriginalTarget::Instance(move_index as u32), position: [42.0, 5.0, 7.0], rotation: [0.5, 0.1, 0.0], scale: [2.0, 3.0, 4.0], deleted: false };
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        scene.upsert_original(edit).unwrap();
        scene.upsert_original(OriginalEdit { target: OriginalTarget::Instance(delete_index as u32), deleted: true, ..edit }).unwrap();
        let (out, resources, added, omitted, dependencies) = bake(assets, &level, &original, b"", &serde_json::to_value(scene).unwrap()).unwrap();
        assert_eq!(out.len(), original.len());
        assert_eq!(out[..word(&original, 36).unwrap() as usize], original[..word(&original, 36).unwrap() as usize]);
        assert!(resources.is_none() && added == 0 && omitted.is_empty() && dependencies.is_empty());
        let patched = Tgcl::parse(&out).unwrap();
        assert_eq!(patched.objects.len(), tgcl.objects.len());
        assert_eq!(patched.view(moved.object).unwrap().floats::<16>("transform"), Some(sky_render::source_edits::source_instance_transform(&moved.transform, &edit).to_cols_array()));
        for field in ["render", "enabled", "collision"] {
            assert_eq!(patched.view(deleted.object).unwrap().bool(field), Some(false));
        }
        for (i, (before, after)) in tgcl.objects.iter().zip(&patched.objects).enumerate() {
            assert_eq!((&before.name, before.ty), (&after.name, after.ty));
            for (field, (old, new)) in tgcl.types[before.ty as usize].fields.iter().zip(before.values.iter().zip(&after.values)) {
                if (i == moved.object as usize && field.name == "transform") ||
                    (i == deleted.object as usize && matches!(field.name.as_str(), "render" | "enabled" | "collision")) { continue; }
                assert_eq!(serde_json::to_value(old).unwrap(), serde_json::to_value(new).unwrap(), "{} {}", before.name, field.name);
            }
        }
    }

    #[test]
    #[ignore = "requires installed Steam assets"]
    fn placed_block_uses_opaque_material() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let stock = Tgcl::parse(&original).unwrap();
        let volume = stock.objects_of("LevelMesh").find(|o| o.str("resourceName") == Some("Cube") && o.bool("render") == Some(true)).unwrap();
        assert_eq!(volume.str("shaderName"), Some("UnlitAlphaColor"));
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        scene.add_node(PropNode::new(PropKind::Block, [1.0, 2.0, 3.0])).unwrap();
        let (out, _, added, omitted, _) = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap();
        assert_eq!(added, 1, "{omitted:?}");
        let out = Tgcl::parse(&out).unwrap();
        let block = out.view(stock.objects.len() as u32).unwrap();
        let shader = block.str("shaderName").unwrap();
        assert_eq!(shader, "MeshSlNoShadows");
        let shaders = defs(&assets.join("initial/Data/Resources/ShaderDefs.lua")).unwrap();
        assert_eq!(shaders.iter().find(|def| def.name == shader).and_then(|def| def.get("group")), Some("Opaque"));
        assert_eq!(block.str("resourceName"), Some("Cube"));
        assert_eq!(block.bool("baked"), Some(false));
        assert_eq!(block.bool("enabled"), Some(true));
        assert_eq!(block.bool("render"), Some(true));
        assert_texture(block, "u_diffuse1Tex", "White");
        assert_texture(block, "u_normTex", "UpNormal");
    }

    fn verify_portal_export(assets: &Path, source: &str, target: &str, platform: ExportPlatform) {
        let level = assets.join(source);
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let mut scene = SceneEdits::new("portal-test".into(), source.to_ascii_lowercase());
        let mut portal = PropNode::new(PropKind::Portal, [1.0, 2.0, 3.0]);
        portal.destination_dir = Some(target.into());
        portal.rotation = [0.1, 0.2, 0.3];
        portal.scale = [1.0, 2.0, 3.0];
        let id = scene.add_node(portal.clone()).unwrap();
        let bake_scene = |scene: &SceneEdits| bake_for_platform(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap(), platform).unwrap();
        let (out, registration, added, omitted, dependencies) = bake_scene(&scene);
        assert_eq!(added, 1, "{omitted:?}");
        assert!(omitted.is_empty() && registration.is_none() && dependencies.is_empty());
        assert_eq!(&out[..16], &original[..16]);
        assert_eq!(&out[20..40], &original[20..40]);
        assert_eq!(&out[44..original.len()], &original[44..]);
        let result = Tgcl::parse(&out).unwrap();
        let native = result.view((result.objects.len() - 1) as u32).unwrap();
        assert_eq!(native.type_name(), "Portal");
        assert_eq!(native.u32("portalType"), Some(10));
        assert_eq!(native.str("customLevelName"), target.rsplit('/').next());
        assert_eq!(native.str("texture"), Some("PortalWhite"));
        assert_eq!(native.str("customHintText"), Some(""));
        assert_eq!(native.bool("enabled"), Some(true));
        assert_eq!(native.bool("visualOnly"), Some(false));
        assert_eq!(native.bool("tryToResume"), Some(false));
        let transform = Mat4::from_scale_rotation_translation(portal.scale.into(), Quat::from_euler(EulerRot::XYZ, 0.1, 0.2, 0.3), portal.position.into());
        assert_eq!(native.floats::<16>("transform"), Some(transform.to_cols_array()));
        let guid = native.u32("bstGuid").unwrap();
        assert_eq!(native.obj.name, format!("BstNode_{guid}"));
        assert_eq!((0..result.objects.len()).filter(|&i| result.view(i as u32).unwrap().u32("bstGuid") == Some(guid)).count(), 1);
        for (dir, checkpoint, reason) in [
            (Some(target), Some(1), "不支持编辑器自定义落点"),
            (Some(source), None, "仅支持跨地图"),
            (Some("initial/Data/Levels/Not_An_Installed_Map"), None, "找不到目标地图"),
            (Some("zlegacy/Data/Levels/Dawn"), None, "原版地图目录"),
            (None, None, "选择目标地图"),
        ] {
            scene.mutate_node(id, |node| {
                node.destination_dir = dir.map(str::to_owned);
                node.destination_node_id = checkpoint;
            }).unwrap();
            let (out, registration, added, omitted, dependencies) = bake_scene(&scene);
            assert_eq!(out, original);
            assert!(added == 0 && registration.is_none() && dependencies.is_empty());
            assert_eq!(omitted.len(), 1);
            assert!(omitted[0].contains(reason), "{omitted:?}");
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn native_portal_steam_round_trip() {
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        verify_portal_export(Path::new(&root), "dawn/Data/Levels/Dawn", "initial/Data/Levels/CandleSpace", ExportPlatform::Steam);
    }

    #[test]
    #[ignore = "requires current APK assets exported by the importer; reads source only"]
    fn native_portal_android_round_trip() {
        let root = std::env::var_os("SKY_TEST_PORTAL_ANDROID_ASSETS").expect("set SKY_TEST_PORTAL_ANDROID_ASSETS to the zlegacy directory");
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
        let fixture = Fixture(std::env::temp_dir().join(format!("sky-portal-{}-{nonce}", std::process::id())));
        for file in ["Data/Resources/ShaderDefs.lua", "Data/Resources/MeshDefs.lua", "Data/Resources/ImageDefs.lua", "Data/Resources/Persistent.lua",
            "Data/Levels/MainStreet/Objects.level.bin", "Data/Levels/MainStreet/Resources.lua", "Data/Levels/Dawn/Objects.level.bin"] {
            let destination = fixture.0.join("initial").join(file);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(Path::new(&root).join(file), destination).unwrap();
        }
        verify_portal_export(&fixture.0, "initial/Data/Levels/MainStreet", "initial/Data/Levels/Dawn", ExportPlatform::Android);
    }

    #[test]
    fn imported_mesh_names_are_deterministic_and_level_scoped() {
        let data = vec![1, 2, 3];
        let (path, name, output) = imported_mesh("initial/data/levels/candlespace", data.clone());
        assert_eq!(output, data);
        assert_eq!(path, format!("initial/Data/Meshes/Bin/{name}.mesh"));
        assert_eq!(name, imported_mesh("initial/data/levels/candlespace", data.clone()).1);
        assert_ne!(name, imported_mesh("dawn/data/levels/dawn", data.clone()).1);
        assert_ne!(name, imported_mesh("initial/data/levels/candlespace", vec![4]).1);
        assert!(name.ends_with(&format!("{:x}", Sha256::digest(&data))));
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn foreign_boat_reuses_manifest_mesh() {
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let source = assets.join("dawn/Data/Meshes/Bin/BoatDayAnimCheap_01.mesh");
        let source_bytes = fs::read(&source).unwrap();
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some("dawn/data/meshes/bin/boatdayanimcheap_01.mesh".into());
        scene.add_node(node.clone()).unwrap();
        node.position = [4.0, 5.0, 6.0];
        scene.add_node(node).unwrap();
        let (output, patched_resources, added, omitted, dependencies) = bake(assets, &level, &original, &resources, &serde_json::to_value(&scene).unwrap()).unwrap();
        assert_eq!(added, 2, "{omitted:?}");
        assert!(omitted.is_empty() && dependencies.is_empty());
        let patched_resources = patched_resources.unwrap();
        let registrations = luadefs::parse(std::str::from_utf8(&patched_resources).unwrap());
        let patched = Tgcl::parse(&output).unwrap();
        let original_count = Tgcl::parse(&original).unwrap().objects.len();
        for index in original_count..original_count + 2 {
            let object = patched.view(index as u32).unwrap();
            assert_eq!(object.str("shaderName"), Some("SpiritProps"));
            let resource = object.str("resourceName").unwrap();
            let definition = registrations.iter().find(|d| d.kind == "Mesh" && d.name == resource).unwrap();
            assert_eq!(definition.source_stem(), Some("BoatDayAnimCheap_01"));
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
        assert_eq!(fs::read(level.join("Resources.lua")).unwrap(), resources);
        assert_eq!(fs::read(source).unwrap(), source_bytes);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn imported_mesh_with_unlisted_dependency_is_rejected() {
        use sky_core::imported_model::{ImportedModel, ImportedPrimitive};
        let root=std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets=Path::new(&root); let level=assets.join("initial/Data/Levels/CandleSpace");
        let original=fs::read(level.join(OBJECTS)).unwrap();let resources=fs::read(level.join("Resources.lua")).unwrap();
        for primitives in [1usize,2] {
            let primitive=ImportedPrimitive{positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.];3],indices:vec![0,1,2],material:None,transform:Mat4::IDENTITY.to_cols_array()};
            let model=ImportedModel{version:1,id:format!("model-{}","a".repeat(64)),name:"triangle.obj".into(),primitives:vec![primitive;primitives],materials:vec![],images:vec![]};
            let mut scene=SceneEdits::new("steam-test".into(),"initial/data/levels/candlespace".into());
            let key=scene.add_imported_model(model).unwrap();
            let mut node=PropNode::new(PropKind::Asset,[1.,2.,3.]);node.asset_key=Some(key);scene.add_node(node).unwrap();
            let error = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap_err();
            assert!(error.to_string().contains("游戏资源清单"), "{error}");
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(),original);assert_eq!(fs::read(level.join("Resources.lua")).unwrap(),resources);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn unsupported_asset_reports_omission_and_only_blocks_empty_patch() {
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [0.0; 3]);
        node.asset_key = Some("dawn/data/meshes/bin/missing-export-fixture.mesh".into());
        let id = scene.add_node(node).unwrap();
        const DIR: &str = "initial/data/levels/candlespace";
        let error = super::super::build(assets, DIR, &serde_json::to_string(&scene).unwrap())
            .err().expect("an all-omitted patch must fail").to_string();
        assert!(error.contains(&format!("#{id}")), "{error}");
        assert!(error.contains("missing-export-fixture.mesh"), "{error}");
        scene.add_node(PropNode::new(PropKind::Block, [0.0; 3])).unwrap();
        let (patched, _, count, omitted, _) = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap();
        assert_ne!(patched, original);
        assert_eq!(count, 1);
        assert_eq!(omitted.len(), 1);
        assert!(omitted[0].contains("missing-export-fixture.mesh"));
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn animated_missing_foreign_mesh_is_rejected() {
        use sky_core::scene_edits::{AnimationTarget, ObjectAnimation, ObjectKeyframe};
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let source_key = "dawn/data/meshes/bin/missing-export-fixture.mesh";
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]); node.asset_key = Some(source_key.into());
        let id = scene.add_node(node).unwrap();
        let frames = vec![ObjectKeyframe { time: 0.0, position: [1.0,2.0,3.0], rotation: [0.1,0.2,0.3], scale: [1.0,2.0,3.0] },
            ObjectKeyframe { time: 0.7, position: [4.0,5.0,6.0], rotation: [0.4,-0.2,0.8], scale: [2.0,3.0,4.0] },
            ObjectKeyframe { time: 3.0, position: [7.0,8.0,9.0], rotation: [-0.1,0.5,0.7], scale: [4.0,2.0,1.0] }];
        scene.upsert_animation(ObjectAnimation { target: AnimationTarget::Node(id), points: Vec::new(), keyframes: frames.clone(), duration: 3.0, looping: true, orient: false, enabled: true }).unwrap();
        let error = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap_err();
        assert!(error.to_string().contains("missing-export-fixture.mesh"), "{error}");
        assert!(fs::read(level.join(OBJECTS)).unwrap() == original);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn pastry_table_preserves_placeable_material_and_native_mesh() {
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some("initial/data/meshes/bin/prop_pastryteatable.mesh".into());
        scene.add_node(node).unwrap();
        let (output, registration, count, omitted, dependencies) = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap();
        assert_eq!(count, 1, "{omitted:?}");
        assert!(omitted.is_empty() && dependencies.is_empty());
        let patched = Tgcl::parse(&output).unwrap();
        let record = patched.view((patched.objects.len() - 1) as u32).unwrap();
        let alias = record.str("resourceName").unwrap();
        assert!(alias.starts_with("SkyRust_Native_"));
        let definitions = luadefs::parse(std::str::from_utf8(&registration.unwrap()).unwrap());
        let registered = definitions.iter().find(|d| d.kind == "Mesh" && d.name == alias).unwrap();
        let original_meshes = defs(&assets.join("initial/Data/Resources/MeshDefs.lua")).unwrap();
        let original_mesh = original_meshes.iter().find(|d| d.kind == "Mesh" && d.name == "Prop_PastryTeaTable").unwrap();
        assert_eq!(registered.fields, original_mesh.fields);
        assert_eq!(record.str("shaderName"), Some("MeshSlNoShadows"));
        assert_texture(record, "u_diffuse1Tex", "White");
        assert_texture(record, "u_diffuse2Tex", "CharRampEvents");
        assert_texture(record, "u_normTex", "UpNormal");
        for (name, expected) in [("u_diffuse1TexScale", [0.2; 4]), ("u_normTexScale", [0.2; 4]),
            ("u_diffuseColor", [1.0; 4]), ("u_diffuse2TexOffset", [0.0; 4])] {
            let params = record.structs("shaderParams");
            let values = params.iter().find(|param| param.iter().any(|(key, value)| *key == "uniformName" && matches!(value, Value::Str(s) if s == name))).unwrap();
            assert!(values.iter().any(|(key, value)| *key == "vecValue" && matches!((value, floats(expected)), (Value::Pod(a), Value::Pod(b)) if a == &b)), "{name}");
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
        assert_eq!(fs::read(level.join("Resources.lua")).unwrap(), resources);
    }

    #[test]
    fn native_mesh_alias_is_explicit_and_bounded_even_when_global_definition_matches() {
        let definitions = luadefs::parse(r#"resource "Mesh" "Prop_PastryTeaTable" { source="Prop_PastryTeaTable.fbx", loadAsync=false, registerCollision=true }"#);
        let (name, text) = native_alias(&definitions, &definitions[0], "initial/data/meshes/bin/prop_pastryteatable.mesh").unwrap();
        assert!(name.starts_with("SkyRust_Native_"));
        assert!(name.len() < 32);
        let registered = luadefs::parse(&text);
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].name, name);
        assert_eq!(registered[0].fields, definitions[0].fields);
    }

    #[test]
    fn placeable_parameter_overrides_preserve_vector_and_texture() {
        let mut params = vec![("u_diffuse2Tex".into(), "White".into(), [0.0; 4], 2)];
        apply_placeable_params(&serde_json::json!({
            "textures": [{"shader_param_name":"u_diffuse2Tex","texture_name":"CharRampEvents"}],
            "vector4s": [{"shader_param_name":"u_diffuse2TexOffset","value":"(0.25, -0.5, 0, 0)"}]
        }), &mut params).unwrap();
        assert_eq!(params[0].1, "CharRampEvents");
        assert_eq!(params[1].2, [0.25, -0.5, 0.0, 0.0]);
    }

    fn assert_texture(record: ObjView<'_>, uniform: &str, texture: &str) {
        assert!(record.structs("shaderParams").iter().any(|param| {
            param.iter().any(|(key, value)| *key == "uniformName" && matches!(value, Value::Str(s) if s == uniform))
                && param.iter().any(|(key, value)| *key == "texValue" && matches!(value, Value::Str(s) if s == texture))
        }), "{} must bind {uniform} to {texture}", record.obj.name);
    }

    #[test]
    #[ignore = "requires installed Steam assets and current editor snapshot"]
    fn excessive_vegetation_is_rejected_before_baking() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/current-steam-project.scene.json");
        let scene: Json = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let error = bake(assets, &level, &original, b"", &scene).unwrap_err().to_string();
        assert!(error.contains("FlowerPatch"), "{error}");
        assert!(error.contains("未写入"), "{error}");
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    }

    #[test]
    fn unbaked_shader_requires_exact_authored_counterpart() {
        let mut defs=luadefs::parse(r#"resource "Shader" "Baked" { vs="Mesh.vert",fs="Mesh.frag",defines="CUTOUT BAKED" }
            resource "Shader" "Other" { vs="Mesh.vert",fs="Other.frag",defines="CUTOUT" }
            resource "Shader" "Plain" { vs="Mesh.vert",fs="Mesh.frag",defines="CUTOUT" }"#);
        assert_eq!(portable_shader(&defs,"Baked",true).unwrap().name,"Plain");
        assert_eq!(portable_shader(&defs,"Baked",false).unwrap().name,"Baked");
        defs.pop(); assert!(portable_shader(&defs,"Baked",true).is_err());
    }

    #[test]
    #[ignore = "requires installed Steam assets; never writes installation"]
    fn missing_target_image_definition_reuses_manifest_texture() {
        let root=std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets=Path::new(&root).canonicalize().unwrap();
        let directory=assets.join("dawn/Data/Levels/Dawn");
        let tgcl=Tgcl::parse(&fs::read(directory.join(OBJECTS)).unwrap()).unwrap();
        let donor=tgcl.objects_of("LevelMesh").find(|d|d.str("resourceName")==Some("BoatDayAnimCheap_01")).unwrap();
        let mesh=load_mesh(&assets,"dawn/data/meshes/bin/boatdayanimcheap_01.mesh").unwrap();
        let mut source=defs(&directory.join("Resources.lua")).unwrap();
        for name in ["ShaderDefs.lua","ImageDefs.lua"] { source.extend(defs(&assets.join("initial/Data/Resources").join(name)).unwrap()); }
        let mut local: Vec<_> = source.iter().filter(|d| !(d.kind == "Image" && d.name == "AncestorBlue")).cloned().collect();
        let (shader,textures,text,files)=portable_material(&assets,&local,&source,donor,&mesh,"initial/data/levels/candlespace",ExportPlatform::Steam).unwrap();
        assert_eq!(shader,"SpiritProps"); assert!(files.is_empty());
        let registered=luadefs::parse(&text);
        assert!(!registered.iter().any(|d| d.kind == "Shader"));
        local.retain(|d| !(d.kind == "Shader" && d.name == "SpiritProps"));
        let error = portable_material(&assets, &local, &source, donor, &mesh, "initial/data/levels/candlespace", ExportPlatform::Steam).unwrap_err();
        assert!(error.to_string().contains("missing from the installed shader registry"));
        let image=registered.iter().find(|d|d.kind=="Image" && Some(&d.name)==textures.get("AncestorBlue")).unwrap();
        let original=source.iter().find(|d|d.kind=="Image" && d.name=="AncestorBlue").unwrap();
        assert_eq!(image.fields, original.fields);
    }

    #[test]
    #[ignore = "requires installed Steam assets; never writes installation"]
    fn foreign_door_reuses_manifest_mesh() {
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [0.0;3]);
        node.asset_key = Some("dawn/data/meshes/bin/dawndoorl_01.mesh".into());
        scene.add_node(node).unwrap();
        let (bytes, registration, count, omitted, dependencies) = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap();
        assert_eq!(count, 1, "{omitted:?}");
        assert!(omitted.is_empty() && dependencies.is_empty());
        let definitions = luadefs::parse(std::str::from_utf8(&registration.unwrap()).unwrap());
        let output = Tgcl::parse(&bytes).unwrap();
        let object = output.view((output.objects.len() - 1) as u32).unwrap();
        let name = object.str("resourceName").unwrap();
        if let Some(definition) = definitions.iter().find(|d| d.kind == "Mesh" && d.name == name) {
            assert!(definition.source_stem().unwrap().eq_ignore_ascii_case("DawnDoorL_01"));
        } else {
            let globals = defs(&assets.join("initial/Data/Resources/MeshDefs.lua")).unwrap();
            assert!(globals.iter().any(|d| d.kind == "Mesh" && d.name == name && stem(d).as_deref() == Some("dawndoorl_01")));
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(),original);
    }

    #[test]
    #[ignore = "requires installed Steam assets; reads installation only"]
    fn unlisted_outfit_does_not_prevent_supported_original_deletion() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let native = Tgcl::parse(&original).unwrap();
        let meshes = level::mesh_instances(&native);
        let (delete_index, deleted) = meshes.iter().enumerate().find(|(_, mesh)| native.view(mesh.object).unwrap().bool("render") == Some(true)).unwrap();
        let beams = level::beamo_instances(&native, &level::materials(&native));
        let beam = beams.first().unwrap();
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [0.0; 3]);
        node.asset_key = Some("initial/data/meshes/bin/charskykid_prop_chairxmas_compocc_zippos_zipuvs_stripuv13_stripnorm.mesh".into());
        scene.add_node(node).unwrap();
        for index in [delete_index, meshes.len()] {
            scene.upsert_original(OriginalEdit { target: OriginalTarget::Instance(index as u32), position: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3], deleted: true }).unwrap();
        }
        let (out, _, count, omitted, _) = bake(assets, &level, &original, &resources, &serde_json::to_value(scene).unwrap()).unwrap();
        assert_eq!(count, 0);
        assert_eq!(omitted.len(), 2);
        assert!(omitted.iter().any(|reason| reason.contains("未删除")));
        assert!(omitted.iter().any(|reason| reason.contains("游戏资源清单")));
        let patched = Tgcl::parse(&out).unwrap();
        for field in ["render", "enabled", "collision"] {
            assert_eq!(patched.view(deleted.object).unwrap().bool(field), Some(false));
        }
        // Compare exact native record bytes of the omitted Beamo, including unknown fields.
        let (start, end, _, _) = original_spans(&native, &original).unwrap()[beam.object as usize];
        let (patched_start, patched_end, _, _) = original_spans(&patched, &out).unwrap()[beam.object as usize];
        assert_eq!(original[start..end], out[patched_start..patched_end]);
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    }

    #[test]
    #[ignore = "requires installed Steam assets and local editor snapshots"]
    fn user_scene_objects_probe() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let path = std::env::var_os("SKY_TEST_USER_SCENES").expect("set SKY_TEST_USER_SCENES");
        let scenes: Vec<Json> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        for (index, scene) in scenes.iter().enumerate() {
            let result = bake(assets, &level, &original, &resources, scene);
            if let Err(err) = &result {
                assert!(index + 1 < scenes.len() && err.to_string().contains("游戏资源清单"), "scene {index}: {err}");
                eprintln!("scene {index}: rejected unlisted dependency");
                continue;
            }
            let (output, _, count, omitted, _) = result.unwrap_or_else(|err| panic!("scene {index}: {err}"));
            Tgcl::parse(&output).unwrap();
            let object_omissions: Vec<_> = omitted.iter().filter(|item| !item.ends_with("Cloud: no native placement binding")).collect();
            eprintln!("scene {index}: {count} baked, {object_omissions:?}");
            let patch = super::super::build(assets, "initial/data/levels/candlespace", &serde_json::to_string(scene).unwrap());
            match patch {
                Ok(patch) => eprintln!("scene {index}: {} native patch files", patch.files.len()),
                Err(err) => {
                    assert!(index + 1 < scenes.len() && format!("{err:#}").contains("没有生成可用的补丁"), "scene {index} full build: {err:#}");
                    assert!(!object_omissions.is_empty());
                }
            }
        }
    }

    #[test]
    #[ignore = "requires installed Steam assets and current editor snapshot"]
    fn current_scene_round_trip() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let scene_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/current-steam-project.scene.json");
        let mut edits: SceneEdits = serde_json::from_slice(&fs::read(scene_path).unwrap()).unwrap();
        // Clouds are exported by cloud::bake before this stage in build_with_stock.
        let clouds:Vec<_>=edits.nodes().iter().filter(|node|node.kind==PropKind::Cloud).map(|node|node.id).collect();
        for id in clouds {edits.remove_node(id).unwrap();}
        for kind in [PropKind::Grass, PropKind::Flower] {
            let extra: Vec<_> = edits.nodes().iter().filter(|node| node.kind == kind)
                .skip(1).map(|node| node.id).collect();
            for id in extra {
                edits.remove_node(id).unwrap();
            }
        }
        let scene = serde_json::to_value(&edits).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let (output, patched_resources, count, omitted, _) = bake(assets, &level, &original, &resources, &scene).unwrap();
        assert_eq!(count, 13, "{omitted:#?}");
        assert!(omitted.is_empty(), "{omitted:?}");
        let patched_resources = patched_resources.unwrap();
        assert!(patched_resources.starts_with(&resources));
        let registrations = std::str::from_utf8(&patched_resources[resources.len()..]).unwrap();
        assert!(registrations.contains(r#"resource "Mesh" "MeditationAlter_01""#));
        assert!(registrations.contains(r#"resourceref "Image" "MeditationAlter""#));
        assert!(registrations.contains(r#"resourceref "Mesh" "AF_S27_CivilianTent_04""#));
        assert_eq!(count + omitted.len(), edits.nodes().len());
        assert_eq!(&output[..16], &original[..16]);
        assert_eq!(&output[20..40], &original[20..40]);
        assert_eq!(&output[44..original.len()], &original[44..]);
        let parsed = Tgcl::parse(&output).unwrap();
        let start = word(&original, 16).unwrap();
        assert!(registrations.contains(r#"resourceref "Mesh" "AP24PineTree_01_Canopy""#));
        for (resource, shader, textures) in [
            ("AP24PineTree_01_Canopy", "MeshFoliageAlphaTest", ["Leaves", "FoliageTintColor", "WallSh"]),
            ("AF_S27_CivilianTent_04", "Mesh", ["StoneBase", "StoneRamp", "StoneBaseSh"]),
            ("MeditationAlter_01", "Mesh", ["MeditationAlter", "White", "MeditationAlterSh"]),
        ] {
            let record = (start..start + count as u32).filter_map(|i| parsed.view(i))
                .find(|o| o.str("resourceName") == Some(resource)).unwrap();
            assert_eq!(record.str("shaderName"), Some(shader));
            assert_eq!(record.bool("baked"), Some(false));
            for (uniform, texture) in ["u_diffuse1Tex", "u_diffuse2Tex", "u_normTex"].into_iter().zip(textures) {
                assert_texture(record, uniform, texture);
            }
        }
        let mesh = load_mesh(&assets.canonicalize().unwrap(), BLOCK).unwrap();
        let lod = &mesh.lods[0];
        let cube_bottom = Vec3::new(
            (lod.bounds_min[0] + lod.bounds_max[0]) * 0.5,
            lod.bounds_min[1],
            (lod.bounds_min[2] + lod.bounds_max[2]) * 0.5,
        );
        let cube_height = lod.bounds_max[1] - lod.bounds_min[1];
        for node in edits.nodes().iter().filter(|n| matches!(n.kind, PropKind::Grass | PropKind::Flower | PropKind::Block)) {
            let name = format!("BstNode_{}", 4_000_000_000 + node.id);
            let record = (start..start + count as u32).find_map(|i| parsed.view(i).filter(|o| o.obj.name == name)).unwrap();
            let [x, y, z] = node.rotation;
            if node.kind == PropKind::Block {
                assert_eq!(record.type_name(), "LevelMesh");
                assert_eq!(record.str("resourceName"), Some("Cube"));
                assert_eq!(record.str("shaderName"), Some("MeshSlNoShadows"));
                assert_texture(record, "u_diffuse1Tex", "White");
                assert_texture(record, "u_normTex", "UpNormal");
                let mat = Mat4::from_cols_array(&record.floats::<16>("transform").unwrap());
                let expected_up = Quat::from_euler(EulerRot::XYZ, x, y, z) * Vec3::Y * node.scale[1];
                assert!(mat.transform_point3(cube_bottom).abs_diff_eq(Vec3::from_array(node.position), 1e-4));
                assert!(mat.transform_vector3(Vec3::Y * cube_height).abs_diff_eq(expected_up, 1e-4));
                continue;
            }
            assert_eq!(record.type_name(), "FlowerPatch");
            assert_eq!(record.u32("type"), Some(u32::from(node.kind == PropKind::Grass)));
            assert_eq!(record.floats::<3>("pos"), Some(node.position));
            assert_eq!(record.floats::<3>("scale"), Some(node.scale));
            assert_eq!(record.floats::<4>("quat"), Some(Quat::from_euler(EulerRot::XYZ, x, y, z).to_array()));
        }
    }

    #[test]
    #[ignore = "requires installed Steam assets"]
    fn cloned_mesh_with_animation_round_trips() {
        use sky_core::scene_edits::{AnimationTarget, ObjectAnimation, SourceInstance};
        let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&root);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let stock = Tgcl::parse(&original).unwrap();
        let instances = level::mesh_instances(&stock);
        let (index, source) = instances.iter().enumerate().find(|(_, mesh)| mesh.name == "BstNode_2439512838").unwrap();
        let mut scene = SceneEdits::new("steam-test".into(), "initial/data/levels/candlespace".into());
        let mut node = PropNode::new(PropKind::Asset, [source.transform[12], source.transform[13], source.transform[14]]);
        node.asset_key = Some("initial/data/meshes/bin/test.mesh".into());
        node.source_instance = Some(SourceInstance { library: scene.library.clone(), level: scene.level.clone(), index: index as u32, object_name: source.name.clone(), resource: source.resource.clone(), transform: source.transform });
        let second_id = scene.add_node(node.clone()).unwrap();
        let id = scene.add_node(node).unwrap();
        scene.upsert_animation(ObjectAnimation { target: AnimationTarget::Node(second_id), points: vec![[4.0,2.0,1.0], [9.0,5.0,1.0]], duration: 7.0, looping: false, orient: false, enabled: true, keyframes: Vec::new() }).unwrap();
        scene.upsert_animation(ObjectAnimation { target: AnimationTarget::Node(id), points: vec![[1.0,2.0,3.0], [5.0,4.0,3.0]], duration: 3.0, looping: true, orient: true, enabled: true, keyframes: Vec::new() }).unwrap();
        let (out, _, added, omitted, _) = bake(assets, &level, &original, &resources, &serde_json::to_value(&scene).unwrap()).unwrap();
        assert_eq!(added, 2); assert!(omitted.is_empty());
        let tgcl = Tgcl::parse(&out).unwrap();
        assert_eq!(tgcl.objects.len(), stock.objects.len() + 12);
        let clone = tgcl.view(stock.objects.len() as u32).unwrap();
        assert_eq!(clone.str("resourceName"), Some(source.resource.as_str()));
        let mut meshes = level::mesh_instances(&tgcl);
        sky_formats::motion::bind(&tgcl, &mut meshes, std::iter::empty());
        let clone_mesh = meshes.iter().find(|mesh| mesh.object == stock.objects.len() as u32).unwrap();
        assert!(matches!(clone_mesh.motion.as_slice(), [sky_formats::level::BinMotion::Rail { points, looping: false, orient: false, speed, use_speed: false, .. }] if points.len() == 2 && *speed == 7.0));
        let second_mesh = meshes.iter().find(|mesh| mesh.object == stock.objects.len() as u32 + 1).unwrap();
        assert!(matches!(second_mesh.motion.as_slice(), [sky_formats::level::BinMotion::Rail { points, looping: true, orient: true, speed, use_speed: false, .. }] if points.len() == 2 && *speed == 3.0));
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    }

    #[test]
    #[ignore = "requires installed Steam assets and latest editor snapshot"]
    fn candle_space_layout_round_trip() {
        let assets = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
        let assets = Path::new(&assets);
        let level = assets.join("initial/Data/Levels/CandleSpace");
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let scene = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/latest-home.scene.json");
        let Ok(snapshot) = fs::read(scene) else { eprintln!("No optional latest-home fixture"); return };
        let scene: SceneEdits = serde_json::from_slice(&snapshot).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let rejected: Vec<_> = scene.nodes().iter().filter(|node| node.asset_key.as_deref().is_some_and(|key| key.ends_with("shrinelantern.mesh"))).map(|node| node.id).collect();
        assert_eq!(rejected.len(), 3);
        let scene = serde_json::to_value(scene).unwrap();
        let (output, patched_resources, count, omitted, dependencies) = bake(assets, &level, &original, &resources, &scene).unwrap();
        assert_eq!(count, 20, "{omitted:#?}");
        assert_eq!(omitted.len(), rejected.len(), "{omitted:?}");
        assert!(omitted.iter().all(|reason| reason.contains("shrinelantern.mesh")));
        assert!(dependencies.is_empty());
        assert!(patched_resources.unwrap().starts_with(&resources));
        assert_eq!(&output[20..40], &original[20..40]);
        assert_eq!(&output[44..original.len()], &original[44..]);
        let parsed = Tgcl::parse(&output).unwrap();
        let start = word(&original, 16).unwrap();
        let shaders: Vec<_> = (start..start + count as u32).map(|i| parsed.view(i).unwrap().str("shaderName").unwrap()).collect();
        assert_eq!(shaders.iter().filter(|s| **s == "ChamAlpha").count(), 5);
        assert_eq!(shaders.iter().filter(|s| **s == "MeshFoliageAlphaTest").count(), 5);
        assert_eq!(shaders.iter().filter(|s| **s == "MeshSlNoShadows").count(), 9);
        assert_eq!(shaders.iter().filter(|s| **s == "Mesh").count(), 1);
        for record in (start..start + count as u32).filter_map(|i| parsed.view(i)) {
            assert_eq!(record.bool("baked"), Some(false));
            assert_eq!(record.bool("render"), Some(true));
            assert_eq!(record.bool("enabled"), Some(true));
            if record.str("resourceName") == Some("PropAPShrineTop") {
                assert_texture(record, "u_normTex", "StoneBaseSh");
            }
        }
        let mesh = Mesh::parse(&fs::read(assets.join("initial/Data/Meshes/Bin/PropAP02ShrineTop_CompOcc.mesh")).unwrap()).unwrap();
        assert!(check_shader(assets, "MeshSh", &mesh).unwrap_err().to_string().contains("a_light0"));
    }
}

#[cfg(test)]
mod placement_diagnostics {
    use super::*;

    /// Read-only survey: which installed meshes can be placed natively in CandleSpace, and why not.
    #[test]
    #[ignore = "requires SKY_TEST_STEAM_ASSETS; reads installed resources only"]
    fn survey_native_mesh_bindings() {
        let assets = std::path::PathBuf::from(std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS")).canonicalize().unwrap();
        let level_dir = "initial/Data/Levels/CandleSpace";
        let level = assets.join(level_dir);
        let tgcl = Tgcl::parse(&fs::read(level.join(OBJECTS)).unwrap()).unwrap();
        let ty = tgcl.type_index("LevelMesh").unwrap();
        let mut local = luadefs::parse(&fs::read_to_string(level.join("Resources.lua")).unwrap());
        let resource_dir = assets.join("initial/Data/Resources");
        local.extend(defs(&resource_dir.join("MeshDefs.lua")).unwrap());
        local.extend(defs(&resource_dir.join("ShaderDefs.lua")).unwrap());
        local.extend(defs(&resource_dir.join("ImageDefs.lua")).unwrap());
        let mut keys = Vec::new();
        for bundle in fs::read_dir(&assets).unwrap().flatten() {
            let bin = bundle.path().join("Data/Meshes/Bin");
            let Ok(files) = fs::read_dir(&bin) else { continue };
            for file in files.flatten() {
                let name = file.file_name().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(".mesh") {
                    keys.push(format!("{}/data/meshes/bin/{name}", bundle.file_name().to_string_lossy().to_ascii_lowercase()));
                }
            }
        }
        keys.sort();
        let mut ok = 0;
        let mut reasons: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for key in &keys {
            match binding(&assets, &local, &tgcl, ty, key, &level_dir.to_ascii_lowercase(), ExportPlatform::Steam) {
                Ok(_) => ok += 1,
                Err(e) => {
                    // Group by message shape: drop quoted names / numbers.
                    let msg = e.to_string();
                    let shape: String = msg.split_whitespace().map(|w| if w.chars().any(|c| c.is_ascii_digit()) || w.contains('_') { "#" } else { w }).collect::<Vec<_>>().join(" ");
                    reasons.entry(shape).or_default().push(key.rsplit('/').next().unwrap().to_owned());
                }
            }
        }
        println!("TOTAL {} OK {}", keys.len(), ok);
        let mut sorted: Vec<_> = reasons.into_iter().collect();
        sorted.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        for (shape, list) in sorted {
            println!("{:5}  {shape}\n        e.g. {}", list.len(), list.iter().take(4).cloned().collect::<Vec<_>>().join(", "));
        }
    }
}
