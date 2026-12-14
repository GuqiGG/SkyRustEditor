use super::*;
use sky_formats::tgcl::{FieldDef, Object};

fn field(name: &str, kind: FieldKind) -> FieldDef { FieldDef { name: name.into(), kind } }

#[test]
fn older_mesh_schema_projects_named_fields_and_only_known_defaults() {
    let params = vec![field("uniformName", FieldKind::Str), field("texValue", FieldKind::Str), field("vecValue", FieldKind::Pod(16)), field("valueType", FieldKind::Pod(4))];
    let source_params = vec![params[3].clone(), params[1].clone(), params[0].clone(), params[2].clone()];
    let source = Tgcl {
        types: vec![TypeDef { name: "LevelMesh".into(), fields: vec![field("resourceName", FieldKind::Str), field("shaderParams", FieldKind::StructArray(1))] }, TypeDef { name: "ShaderParam".into(), fields: source_params }],
        objects: vec![Object { ty: 0, name: "source".into(), values: vec![Value::Str("stairs".into()), Value::Structs(vec![vec![Value::Pod(2u32.to_le_bytes().to_vec()), Value::Str("WoodBase".into()), Value::Str("u_diffuse1Tex".into()), floats([0.0; 4])]])] }],
    };
    let mut target = Tgcl {
        types: vec![TypeDef { name: "LevelMesh".into(), fields: vec![field("frustrumCulling", FieldKind::Pod(1)), field("lodPercents", FieldKind::Pod(16)), field("shaderParams", FieldKind::StructArray(1)), field("resourceName", FieldKind::Str)] }, TypeDef { name: "ShaderParam".into(), fields: params }],
        objects: vec![Object { ty: 0, name: "target".into(), values: vec![Value::Pod(vec![1]), floats([0.7, 0.2, 0.1, 0.0]), Value::Structs(vec![]), Value::Str("original".into())] }],
    };
    let result = donor_values(&target, 0, source.view(0).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&result[0]).unwrap(), serde_json::to_value(&target.objects[0].values[0]).unwrap());
    assert_eq!(serde_json::to_value(&result[1]).unwrap(), serde_json::to_value(&target.objects[0].values[1]).unwrap());
    let Value::Structs(rows) = &result[2] else { panic!("missing projected shader parameters") };
    assert!(matches!(&rows[0][0], Value::Str(name) if name == "u_diffuse1Tex"));
    assert!(matches!(&rows[0][1], Value::Str(name) if name == "WoodBase"));
    target.types[0].fields.push(field("unknownProcessing", FieldKind::Pod(1)));
    target.objects[0].values.push(Value::Pod(vec![0]));
    assert!(donor_values(&target, 0, source.view(0).unwrap()).unwrap_err().to_string().contains("unknownProcessing"));
    target.types[0].fields.pop();
    target.types[1].fields[2].kind = FieldKind::Pod(8);
    assert!(donor_values(&target, 0, source.view(0).unwrap()).unwrap_err().to_string().contains("shader parameter schema"));
}

#[test]
#[ignore = "requires installed Steam assets; reads only immutable source resources"]
fn stairs_and_global_mesh_refs_round_trip_without_new_files() {
    let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
    let canonical = Path::new(&root).canonicalize().unwrap();
    let assets = canonical.as_path();
    let level = assets.join("initial/Data/Levels/CandleSpace");
    let original = fs::read(level.join(OBJECTS)).unwrap();
    let original_resources = fs::read(level.join("Resources.lua")).unwrap();
    // The regression must exercise a global-only registry entry even after live recovery.
    let resources = std::str::from_utf8(&original_resources).unwrap().lines().filter(|line| !line.contains("CShrineCivilian_01")).collect::<Vec<_>>().join("\n").into_bytes();
    let stairs_key = STAIRS;
    let stairs = fs::read(assets.join(stairs_key)).unwrap();
    let source_level = assets.join("night/Data/Levels/Night_ValleyHouse");
    let source_bytes = fs::read(source_level.join(OBJECTS)).unwrap();
    let source = Tgcl::parse(&source_bytes).unwrap();
    let source_defs = defs(&source_level.join("Resources.lua")).unwrap();
    let resource = source_defs.iter().find(|def| def.kind == "Mesh" && def.name == "AP24HouseInterior_Stairs").unwrap();
    let donor = source.view(1705).filter(|object| object.obj.name == "BstNode_1344048680" && object.str("resourceName") == Some("AP24HouseInterior_Stairs")).expect("original colliding stair donor changed");
    let mesh = load_mesh(assets, stairs_key).unwrap();
    assert_eq!(donor.bool("baked"), Some(true));
    check_stairs_collision(resource, donor, &mesh).unwrap();
    assert!(check_stairs_collision(resource, source.view(611).unwrap(), &mesh).is_err());
    let mut changed = resource.clone();
    changed.fields.insert("registerCollision".into(), "false".into());
    assert!(check_stairs_collision(&changed, donor, &mesh).is_err());
    let mut changed_mesh = mesh.clone();
    changed_mesh.lods[0].normals_stripped = true;
    assert!(check_stairs_collision(resource, donor, &changed_mesh).is_err());
    let mut referenced = source.clone();
    referenced.types[donor.obj.ty as usize].fields.push(field("unverifiedCollider", FieldKind::Ref));
    assert!(check_stairs_collision(resource, referenced.view(1705).unwrap(), &mesh).is_err());
    let mut scene = SceneEdits::new("stairs-readonly".into(), "initial/data/levels/candlespace".into());
    for key in [stairs_key, "initial/data/meshes/bin/cshrinecivilian_01.mesh", BLOCK] {
        let mut node = PropNode::new(PropKind::Asset, [1.0, 2.0, 3.0]);
        node.asset_key = Some(key.into());
        scene.add_node(node).unwrap();
    }
    let (output, registration, count, omitted, dependencies) = bake(assets, &level, &original, &resources, &serde_json::to_value(&scene).unwrap()).unwrap();
    assert_eq!(count, 3, "{omitted:?}");
    assert!(omitted.is_empty() && dependencies.is_empty());
    assert_eq!(&output[44..original.len()], &original[44..]);
    let parsed = Tgcl::parse(&output).unwrap();
    let old_count = Tgcl::parse(&original).unwrap().objects.len();
    let registrations = luadefs::parse(std::str::from_utf8(&registration.unwrap()).unwrap());
    for index in old_count..old_count + 3 {
        let object = parsed.view(index as u32).unwrap();
        let name = object.str("resourceName").unwrap();
        assert!(registrations.iter().any(|d| d.kind == "Mesh" && d.name == name), "missing complete mesh definition: {name}");
        assert_eq!(object.bool("enabled"), Some(true));
        assert_eq!(object.bool("baked"), Some(false));
        assert_eq!(object.bool("collision"), Some(index == old_count));
        assert_eq!(object.bool("jumpAuto"), Some(false));
        assert_eq!(object.bool("jumpGuardOnly"), Some(false));
    }
    let object = parsed.view(old_count as u32).unwrap();
    assert_eq!(object.str("shaderName"), Some("Mesh"));
    let resource = registrations.iter().find(|d| d.kind == "Mesh" && Some(d.name.as_str()) == object.str("resourceName")).unwrap();
    assert_eq!(resource.source_stem(), Some("AP24HouseInterior_Stairs"));
    assert_eq!(resource.get("registerCollision"), Some("true"));
    let textures: Vec<_> = object.structs("shaderParams").into_iter().flatten().filter_map(|(field,value)| match (field, value) { ("texValue", Value::Str(value)) if !value.is_empty() => Some(value.as_str()), _ => None }).collect();
    for name in ["WoodBase", "WoodBaseSh", "PropRampAntiqueTint"] { assert!(textures.contains(&name), "missing authored texture {name}"); }
    let repaired = repair_mesh_refs(assets, b"resourceref \"Mesh\" \"CShrineCivilian_01\"\n").unwrap();
    assert!(luadefs::parse(std::str::from_utf8(&repaired).unwrap()).iter().any(|d| d.kind == "Mesh" && d.name == "CShrineCivilian_01"));
    assert_eq!(repair_mesh_refs(assets, &repaired).unwrap(), repaired);
    assert!(repair_mesh_refs(assets, b"resourceref \"Mesh\" \"NotAnInstalledMesh\"\n").is_err());
    assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original);
    assert_eq!(fs::read(level.join("Resources.lua")).unwrap(), original_resources);
    assert_eq!(fs::read(assets.join(stairs_key)).unwrap(), stairs);
    assert_eq!(fs::read(source_level.join(OBJECTS)).unwrap(), source_bytes);
}
