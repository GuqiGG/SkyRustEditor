use super::*;
use sky_formats::tgcl::{FieldDef, Object};

#[test]
fn point_light_transform_does_not_fabricate_color_intensity_or_radius() {
    let tgcl = Tgcl { types: vec![TypeDef { name: "PointLight".into(), fields: vec![FieldDef { name: "transform".into(), kind: FieldKind::Pod(64) }] }], objects: vec![] };
    let error = wall_light::light_binding(&tgcl).unwrap_err().to_string();
    assert!(error.contains("只有 transform"));
    assert!(error.contains("不写入游戏"));
    let missing = Tgcl { types: vec![], objects: vec![] };
    assert!(wall_light::light_binding(&missing).unwrap_err().to_string().contains("没有已验证"));
}

#[test]
fn barrier_flags_are_hidden_collidable_and_require_the_native_wire_types() {
    let names = ["render", "collision", "enabled", "baked", "passthrough", "isInvisibleColliderOnly", "isTransformOnly", "occludeCamera", "jumpable", "jumpAuto", "jumpGuardOnly", "playSoundIfRepulsion", "castShadow", "networked", "animationPlayDefault", "animationRandomStartFrame", "motionBlur"];
    let mut def = TypeDef { name: "LevelMesh".into(), fields: names.into_iter().map(|name| FieldDef { name: name.into(), kind: FieldKind::Pod(1) }).collect() };
    let mut values = vec![Value::Pod(vec![1]); def.fields.len()];
    wall_light::configure_barrier(&def, &mut values).unwrap();
    for (field, value) in def.fields.iter().zip(&values) {
        assert!(matches!(value, Value::Pod(bytes) if bytes.as_slice() == [u8::from(matches!(field.name.as_str(), "collision" | "enabled"))]));
    }
    def.fields[0].kind = FieldKind::Pod(4);
    assert!(wall_light::configure_barrier(&def, &mut values).unwrap_err().to_string().contains("类型不兼容"));
    def.fields.remove(0); values.remove(0);
    assert!(wall_light::configure_barrier(&def, &mut values).unwrap_err().to_string().contains("缺少原生字段 render"));
}

#[test]
fn cube_collision_registration_must_preserve_the_verified_processing() {
    let mut resource = luadefs::parse(r#"resource "Mesh" "Cube" { source = "Cube.fbx", registerCollision = true, computeOcclusions = false, computeEdges = false, computeAdjacency = false, compressPositions = false, compressUvs = false, stripUv13 = false, stripNormals = false, forceIndex32 = false, stripAnimation = false }"#).remove(0);
    wall_light::check_cube_resource(&resource).unwrap();
    resource.fields.insert("registerCollision".into(), "false".into());
    assert!(wall_light::check_cube_resource(&resource).is_err());
    resource.fields.insert("registerCollision".into(), "true".into());
    resource.fields.insert("stripNormals".into(), "true".into());
    assert!(wall_light::check_cube_resource(&resource).is_err());
}

fn fixture(assets: &Path, platform: ExportPlatform, dirs: &[&str]) {
    let cube_bytes = fs::read(assets.join(BLOCK)).unwrap();
    for dir in dirs {
        let level = assets.join(dir);
        let original = fs::read(level.join(OBJECTS)).unwrap();
        let resources = fs::read(level.join("Resources.lua")).unwrap();
        let source = Tgcl::parse(&original).unwrap();
        let local = defs(&assets.join("initial/Data/Levels/CandleSpace/Resources.lua")).unwrap();
        let (_, values, registration) = wall_light::barrier_binding(assets, &local, &local, &source, platform).unwrap();
        // CandleSpace registers Cube itself: the wall must reuse it, with no second alias.
        assert!(registration.is_empty(), "unexpected alias registration: {registration}");
        let ty = source.type_index("LevelMesh").unwrap();
        let mut donor = Tgcl { types: source.types.clone(), objects: vec![Object { ty, name: "test".into(), values }] };
        // barrier_binding renames resourceName to the short alias; validate the donor shape against the native name.
        let name_index = donor.types[ty as usize].fields.iter().position(|field| field.name == "resourceName").unwrap();
        donor.objects[0].values[name_index] = Value::Str("Cube".into());
        wall_light::barrier_donor(donor.view(0).unwrap()).unwrap();
        let index = donor.types[ty as usize].fields.iter().position(|field| field.name == "render").unwrap();
        donor.objects[0].values[index] = Value::Pod(vec![1]);
        assert!(wall_light::barrier_donor(donor.view(0).unwrap()).is_err());
        donor.objects[0].values[index] = Value::Pod(vec![0]);
        donor.types[ty as usize].fields.push(FieldDef { name: "externalCollider".into(), kind: FieldKind::Ref });
        donor.objects[0].values.push(Value::Ref(42));
        assert!(wall_light::barrier_donor(donor.view(0).unwrap()).is_err());

        let mut scene = SceneEdits::new("wall-light-fixture".into(), dir.to_ascii_lowercase());
        let mut barrier = PropNode::new(PropKind::Barrier, [4.0, 2.0, -6.0]);
        barrier.rotation = [0.2, 0.7, 0.1]; barrier.scale = [5.0, 3.0, 0.25];
        let id = scene.add_node(barrier).unwrap();
        scene.add_node(PropNode::new(PropKind::Light, [4.0, 4.0, -6.0])).unwrap();
        let json = serde_json::to_value(&scene).unwrap();
        let (out, resource_patch, count, omitted, dependencies) = bake_for_platform(assets, &level, &original, &resources, &json, platform).unwrap();
        assert_eq!(count, 1); assert_eq!(omitted.len(), 1); assert!(omitted[0].contains("不写入游戏"));
        assert!(dependencies.is_empty());
        assert_eq!(&out[44..original.len()], &original[44..]);
        assert_eq!(word(&out, 20).unwrap(), word(&original, 20).unwrap());
        let result = Tgcl::parse(&out).unwrap(); assert_eq!(result.objects.len(), source.objects.len() + 1);
        let object = result.view(source.objects.len() as u32).unwrap();
        assert_eq!(object.type_name(), "LevelMesh");
        for (flag, expected) in [("render", false), ("collision", true), ("enabled", true), ("baked", false), ("passthrough", false), ("isInvisibleColliderOnly", false)] { assert_eq!(object.bool(flag), Some(expected), "{flag}"); }
        let node = scene.node(id).unwrap();
        let expected = Mat4::from_scale_rotation_translation(Vec3::from_array(node.scale), Quat::from_euler(EulerRot::XYZ, node.rotation[0], node.rotation[1], node.rotation[2]), Vec3::from_array(node.position)) * block_basis(assets).unwrap();
        assert_eq!(object.floats::<16>("transform").unwrap(), expected.to_cols_array());
        let level_defs = luadefs::parse(std::str::from_utf8(&resources).unwrap());
        let reused = level_defs.iter().any(|def| def.kind == "Mesh" && Some(def.name.as_str()) == object.str("resourceName"));
        if reused {
            assert_eq!(object.str("resourceName"), Some("Cube"));
            assert!(resource_patch.as_ref().is_none_or(|patch| !std::str::from_utf8(patch).unwrap().contains("Cube.fbx")), "no duplicate Cube registration");
        } else {
            let patch = std::str::from_utf8(resource_patch.as_ref().unwrap()).unwrap();
            let definition = luadefs::parse(patch).into_iter().find(|def| def.kind == "Mesh" && Some(def.name.as_str()) == object.str("resourceName")).unwrap();
            assert_eq!(definition.source_stem(), Some("Cube")); assert_eq!(definition.get("registerCollision"), Some("true"));
        }
        assert_eq!(fs::read(level.join(OBJECTS)).unwrap(), original); assert_eq!(fs::read(level.join("Resources.lua")).unwrap(), resources);
    }
    assert_eq!(fs::read(assets.join(BLOCK)).unwrap(), cube_bytes);
}

#[test]
#[ignore = "requires SKY_TEST_STEAM_ASSETS; reads original native resources only"]
fn native_steam_barrier_and_light_policy_round_trip() {
    let root = std::env::var_os("SKY_TEST_STEAM_ASSETS").expect("set SKY_TEST_STEAM_ASSETS");
    let assets = Path::new(&root).canonicalize().unwrap();
    fixture(&assets, ExportPlatform::Steam, &["initial/Data/Levels/CandleSpace", "dawn/Data/Levels/Dawn"]);
}

#[test]
#[ignore = "requires SKY_TEST_ANDROID_NATIVE_ASSETS normalized initial/Data tree; reads source only"]
fn native_android_barrier_and_light_policy_round_trip() {
    let root = std::env::var_os("SKY_TEST_ANDROID_NATIVE_ASSETS").expect("set SKY_TEST_ANDROID_NATIVE_ASSETS");
    let assets = Path::new(&root).canonicalize().unwrap();
    fixture(&assets, ExportPlatform::Android, &["initial/Data/Levels/CandleSpace", "initial/Data/Levels/Dawn"]);
}
