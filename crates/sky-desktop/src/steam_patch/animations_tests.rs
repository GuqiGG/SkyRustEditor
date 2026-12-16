use super::*;
use sky_formats::tgcl::FieldDef;
use std::path::PathBuf;

fn fixture_assets() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SKY_STEAM_ASSETS") {
        let path = PathBuf::from(path);
        assert!(path.join(TEMPLATE_LEVEL).is_file(), "SKY_STEAM_ASSETS must contain the installed CandleSpace fixture");
        return Some(path);
    }
    let path = PathBuf::from(r"D:\Steam\steamapps\common\Sky Children of the Light\data\assets");
    path.join(TEMPLATE_LEVEL).is_file().then_some(path)
}

fn animation(index: u32, enabled: bool) -> ObjectAnimation {
    ObjectAnimation {
        target: AnimationTarget::OriginalInstance(index),
        points: vec![[12.0, 20.0, 30.0], [18.0, 22.0, 35.0], [24.0, 23.0, 32.0]],
        keyframes: Vec::new(),
        duration: 7.5,
        looping: true,
        orient: true,
        enabled,
    }
}

fn unbound_targets(tgcl: &Tgcl, count: usize) -> Vec<(u32, u32)> {
    level::mesh_instances(tgcl).iter().enumerate().filter_map(|(index, mesh)| {
        (check_mesh_target(tgcl, mesh.object, "fixture").is_ok()
            && reject_parent_overlap(tgcl, mesh.object).is_ok()
            && safe_existing_drivers(tgcl, mesh.object).is_ok_and(|drivers| drivers.is_empty()))
            .then_some((index as u32, mesh.object))
    }).take(count).collect()
}

fn check_new_motion(tgcl: &Tgcl, ordinal: u32, expected: &ObjectAnimation) {
    let mut instances = level::mesh_instances(tgcl);
    sky_formats::motion::bind(tgcl, &mut instances, std::iter::empty::<(u32, &mut Vec<level::BinMotion>)>());
    let instance = instances.iter().find(|mesh| mesh.object == ordinal).unwrap();
    assert_eq!(instance.motion.len(), 1);
    let level::BinMotion::Rail { points, looping, orient, use_speed, speed, axes, closest_start, start_offset, .. } = &instance.motion[0] else {
        panic!("exported motion is not a native Rail");
    };
    assert_eq!(points, &expected.points);
    assert_eq!(*looping, expected.looping);
    assert_eq!(*orient, expected.orient);
    assert!(!use_speed);
    assert_eq!(*speed, expected.duration);
    assert_eq!(*axes, [true; 3]);
    assert!(!closest_start);
    assert_eq!(*start_offset, 0.0);
}

#[test]
fn reference_slots_count_nulls_and_nested_arrays() {
    let tgcl = Tgcl { types: vec![], objects: vec![Object { ty: 0, name: "slots".into(), values: vec![
        Value::Ref(NULL_REF), Value::Refs(vec![NULL_REF, 3, NULL_REF]),
        Value::Structs(vec![vec![Value::Ref(NULL_REF), Value::Refs(vec![7, NULL_REF])]]),
    ] }] };
    assert_eq!(ref_slot_count(&tgcl).unwrap(), 7);
}

#[test]
fn controller_replacement_rejects_shared_delayed_and_triggered_drivers() {
    fn field(name: &str, kind: FieldKind) -> FieldDef { FieldDef { name: name.into(), kind } }
    let mut tgcl = Tgcl { types: vec![
        TypeDef { name: "LevelMesh".into(), fields: vec![] },
        TypeDef { name: "Clump".into(), fields: vec![field("data", FieldKind::RefArray)] },
        TypeDef { name: "MoveObjectAlongRail".into(), fields: vec![field("objects", FieldKind::Ref), field("autoStart", FieldKind::Pod(1))] },
    ], objects: vec![
        Object { ty: 0, name: "one".into(), values: vec![] },
        Object { ty: 0, name: "two".into(), values: vec![] },
        Object { ty: 1, name: "group".into(), values: vec![Value::Refs(vec![0, 1])] },
        Object { ty: 2, name: "driver".into(), values: vec![Value::Ref(2), Value::Pod(vec![1])] },
    ] };
    assert!(safe_existing_drivers(&tgcl, 0).unwrap_err().to_string().contains("shares"));
    tgcl.objects[2].values[0] = Value::Refs(vec![0]);
    assert_eq!(safe_existing_drivers(&tgcl, 0).unwrap(), vec![3]);
    tgcl.objects[3].values[1] = Value::Pod(vec![0]);
    assert!(safe_existing_drivers(&tgcl, 0).unwrap_err().to_string().contains("may start later"));
    tgcl.objects[3].values[1] = Value::Pod(vec![1]);
    tgcl.objects.push(Object { ty: 1, name: "trigger".into(), values: vec![Value::Refs(vec![3])] });
    assert!(safe_existing_drivers(&tgcl, 0).unwrap_err().to_string().contains("externally referenced"));
}

#[test]
fn installed_fixture_exports_two_native_tracks_without_changing_original_records() {
    let Some(assets) = fixture_assets() else { eprintln!("installed fixture unavailable; set SKY_STEAM_ASSETS to run"); return };
    let level_path = assets.join("initial/Data/Levels/CandleSpace");
    let original = fs::read(level_path.join("Objects.level.bin")).unwrap();
    let stock = Tgcl::parse(&original).unwrap();
    let targets = unbound_targets(&stock, 2);
    assert_eq!(targets.len(), 2, "fixture must contain two independent native meshes");
    let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
    let first = animation(targets[0].0, true);
    let mut second = animation(targets[1].0, true);
    second.duration = 11.0;
    second.looping = false;
    second.orient = false;
    second.points = vec![[42.0, 50.0, 10.0], [47.0, 55.0, 18.0]];
    scene.upsert_animation(first.clone()).unwrap();
    scene.upsert_animation(second.clone()).unwrap();
    let mut output = original.clone();
    assert_eq!(append(&assets, &level_path, &mut output, &scene, &HashMap::new()).unwrap(), 11);
    let parsed = Tgcl::parse(&output).unwrap();
    assert_eq!(parsed.objects.len(), stock.objects.len() + 11);
    assert_eq!(word(&output, 16).unwrap() as usize, parsed.objects.len());
    assert_eq!(word(&output, 20).unwrap(), ref_slot_count(&parsed).unwrap());
    assert_eq!(word(&output, 40).unwrap() as usize, output.len());
    assert_eq!(word(&output, 36).unwrap(), word(&original, 36).unwrap());
    assert_eq!(&output[44..original.len()], &original[44..]);
    check_new_motion(&parsed, targets[0].1, &first);
    check_new_motion(&parsed, targets[1].1, &second);
    let names: HashSet<_> = parsed.objects.iter().map(|object| object.name.as_str()).collect();
    assert_eq!(names.len(), parsed.objects.len(), "new native records must have unique names");
}

#[test]
fn installed_fixture_disabled_track_is_a_noop_for_static_mesh() {
    let Some(assets) = fixture_assets() else { return };
    let level_path = assets.join("initial/Data/Levels/CandleSpace");
    let original = fs::read(level_path.join("Objects.level.bin")).unwrap();
    let stock = Tgcl::parse(&original).unwrap();
    let target = unbound_targets(&stock, 1)[0];
    let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
    scene.upsert_animation(animation(target.0, false)).unwrap();
    let mut output = original.clone();
    assert_eq!(append(&assets, &level_path, &mut output, &scene, &HashMap::new()).unwrap(), 0);
    assert_eq!(output, original);
}

#[test]
fn installed_fixture_disables_independent_original_driver_in_memory() {
    let Some(assets) = fixture_assets() else { return };
    let level_path = assets.join("initial/Data/Levels/CandleSpace");
    let original = fs::read(level_path.join("Objects.level.bin")).unwrap();
    let stock = Tgcl::parse(&original).unwrap();
    let (target, ordinal) = unbound_targets(&stock, 1)[0];
    let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
    scene.upsert_animation(animation(target, true)).unwrap();
    let mut animated = original.clone();
    assert_eq!(append(&assets, &level_path, &mut animated, &scene, &HashMap::new()).unwrap(), 6);
    let animated_tgcl = Tgcl::parse(&animated).unwrap();
    let drivers = safe_existing_drivers(&animated_tgcl, ordinal).unwrap();
    assert_eq!(drivers.len(), 1);
    scene.upsert_animation(animation(target, false)).unwrap();
    let mut output = animated.clone();
    assert_eq!(append(&assets, &level_path, &mut output, &scene, &HashMap::new()).unwrap(), 0);
    assert_eq!(output.len(), animated.len());
    let parsed = Tgcl::parse(&output).unwrap();
    assert_eq!(parsed.objects.len(), animated_tgcl.objects.len());
    for driver in drivers { assert_eq!(parsed.view(driver).unwrap().bool("autoStart"), Some(false)); }
    let changes = animated.iter().zip(&output).filter(|(a, b)| a != b).count();
    assert_eq!(changes, 1);
}

#[test]
fn seamless_portal_pair_exports_region_and_relative_setpos_chain() {
    let Some(assets) = fixture_assets() else { eprintln!("installed fixture unavailable; set SKY_STEAM_ASSETS to run"); return };
    let original = fs::read(assets.join(TEMPLATE_LEVEL)).unwrap();
    let before = Tgcl::parse(&original).unwrap();
    let mut scene = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
    let mut a = sky_core::scene_edits::PropNode::new(PropKind::SeamlessPortal, [10.0, 20.0, 30.0]);
    a.scale = [3.0, 4.0, 0.5];
    a.rotation = [0.0, 0.7, 0.0];
    let a = scene.add_node(a).unwrap();
    let mut b = sky_core::scene_edits::PropNode::new(PropKind::SeamlessPortal, [80.0, 25.0, -40.0]);
    b.scale = [3.0, 4.0, 0.5];
    let b = scene.add_node(b).unwrap();
    scene.mutate_node(a, |n| n.link = Some(b)).unwrap();
    scene.mutate_node(b, |n| n.link = Some(a)).unwrap();

    let mut bytes = original.clone();
    assert_eq!(append_seamless(&assets, &mut bytes, &scene).unwrap(), 12);
    let after = Tgcl::parse(&bytes).unwrap();
    assert_eq!(after.objects.len(), before.objects.len() + 12);
    // The original file is kept as an exact prefix apart from the header counts.
    assert_eq!(&bytes[44..original.len()], &original[44..]);
    let first = before.objects.len() as u32;
    for hop in 0..2u32 {
        let base = first + hop * 6;
        let region = after.view(base + 4).unwrap();
        assert_eq!(region.type_name(), "OnRegion");
        assert_eq!((region.bool("autoStart"), region.bool("onEnter"), region.bool("useLocal")), (Some(true), Some(true), Some(true)));
        assert_eq!(region.reference("markers"), Some(base + 2));
        assert_eq!(region.reference("events"), Some(base + 3));
        let setpos = after.view(base + 5).unwrap();
        assert_eq!(setpos.type_name(), "AvatarSetPos");
        assert_eq!(setpos.reference("relMarker"), Some(base));
        assert_eq!(setpos.reference("marker"), Some(base + 1));
        assert_eq!((setpos.bool("killMomentum"), setpos.bool("onGround"), setpos.bool("autoStart")), (Some(false), Some(false), Some(false)));
        let entry = after.view(base).unwrap();
        let exit = after.view(base + 1).unwrap();
        assert_eq!(entry.type_name(), "Marker");
        // Same orientation and size at both ends: the hop is a pure translation.
        assert_eq!(entry.floats::<4>("quat"), exit.floats::<4>("quat"));
        assert_eq!(entry.floats::<4>("scale"), exit.floats::<4>("scale"));
    }
    // Unpaired portals are refused instead of half-written.
    let mut lone = SceneEdits::new("fixture".into(), "initial/data/levels/candlespace".into());
    lone.add_node(sky_core::scene_edits::PropNode::new(PropKind::SeamlessPortal, [0.0; 3])).unwrap();
    let mut untouched = original.clone();
    assert!(append_seamless(&assets, &mut untouched, &lone).is_err());
    assert_eq!(untouched, original);
}
