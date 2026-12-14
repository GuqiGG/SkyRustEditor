//! Worker entry: owns a `Vfs`, parses and decodes on request, replies with
//! postcard-encoded payloads.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Reflect, Uint8Array};
use sky_assets::{detect_root, AssetIndex, LevelEntry, RootGuess};
use sky_core::{Error, Result, ResultExt};
use sky_formats::{level, Baked, Ktx, Mesh, Tgcl};
use sky_render::payload::{ChunkBounds, LevelPayload, MeshData, ObjectRow, TerrainData};
use sky_render::texture::TextureData;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent};

use crate::protocol::*;
use crate::vfs::Vfs;

thread_local! {
    static VFS: RefCell<Option<Rc<Vfs>>> = const { RefCell::new(None) };
}

fn scope() -> DedicatedWorkerGlobalScope {
    js_sys::global().unchecked_into()
}

fn send(resp: &Response) {
    let bytes = postcard::to_allocvec(resp).expect("encode response");
    let arr = Uint8Array::from(bytes.as_slice());
    let transfer = Array::of1(&arr.buffer());
    let _ = scope().post_message_with_transfer(&arr, &transfer);
}

pub fn start() {
    let on_msg = Closure::<dyn FnMut(MessageEvent)>::new(|ev: MessageEvent| {
        let data = ev.data();
        let bin: Uint8Array = Reflect::get(&data, &"bin".into()).map(|b| b.unchecked_into()).unwrap_or_else(|_| Uint8Array::new_with_length(0));
        let source = Reflect::get(&data, &"source".into()).unwrap_or(JsValue::UNDEFINED);
        let req: Request = match postcard::from_bytes(&bin.to_vec()) {
            Ok(r) => r,
            Err(e) => {
                web_sys::console::error_1(&format!("worker: bad request: {e}").into());
                return;
            }
        };
        wasm_bindgen_futures::spawn_local(handle(req, source));
    });
    scope().set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
    on_msg.forget();
}

async fn handle(req: Request, source: JsValue) {
    let id = req.id;
    let body = match run(req, source).await {
        Ok(b) => b,
        Err(e) => ResponseBody::Failed(e),
    };
    send(&Response { id, body });
}

fn vfs() -> Result<Rc<Vfs>> {
    VFS.with(|v| v.borrow().clone()).ok_or_else(|| Error::invalid("no directory selected"))
}

async fn run(req: Request, source: JsValue) -> Result<ResponseBody> {
    let id = req.id;
    match req.body {
        RequestBody::SetSource => {
            let mut v = Vfs::from_js(&source)?;
            if let Some(root) = Reflect::get(&source, &"root".into()).ok().and_then(|r| r.as_string()) {
                v.root = root;
            }
            VFS.with(|cell| *cell.borrow_mut() = Some(Rc::new(v)));
            Ok(ResponseBody::Ready)
        }
        RequestBody::BuildIndex => {
            let v = vfs()?;
            let top = v.top_level().await?;
            // Probe candidate marker directories (async), then decide.
            let mut present = Vec::new();
            for cand in [
                sky_assets::detect::SHADER_DIR.to_string(),
                format!("data/assets/{}", sky_assets::detect::SHADER_DIR),
                format!("assets/{}", sky_assets::detect::SHADER_DIR),
            ] {
                if v.has_dir_abs(&cand).await {
                    present.push(cand);
                }
            }
            let legacy = matches!(&v.source, crate::vfs::Source::Http(base) if base.starts_with("/__legacy/"));
            let root = match detect_root(&top, |p| present.iter().any(|c| c.eq_ignore_ascii_case(p))) {
                RootGuess::IsAssets => String::new(),
                RootGuess::NotFound { .. } if legacy => String::new(),
                RootGuess::Inside(sub) => sub,
                RootGuess::NotFound { looked_for } => {
                    return Err(Error::not_found(format!(
                        "这里不是光遇的 assets 目录：没有找到 {}。请选择游戏目录里的 data\\assets（或游戏根目录 / data 目录）。",
                        looked_for[0]
                    )))
                }
            };
            let v2 = Rc::new(v.with_root(&root));
            VFS.with(|cell| *cell.borrow_mut() = Some(v2.clone()));
            let last = RefCell::new(0u32);
            let files = v2
                .walk(&|n| {
                    if n >= *last.borrow() + 250 {
                        *last.borrow_mut() = n;
                        send(&Response { id, body: ResponseBody::Progress { stage: Stage::Listing, done: n, total: 0 } });
                    }
                })
                .await?;
            send(&Response { id, body: ResponseBody::Progress { stage: Stage::Indexing, done: files.len() as u32, total: files.len() as u32 } });
            let mut index = AssetIndex::build(files);
            // Installed shaders and textures can back the preview without exposing installed maps.
            if legacy {
                index.levels.retain(LevelEntry::is_legacy);
            }
            for p in index.defs_files() {
                if let Ok(bytes) = v2.read(&p).await {
                    index.apply_defs_for_level(
                        &sky_formats::luadefs::parse(&String::from_utf8_lossy(&bytes)),
                        p.to_ascii_lowercase().starts_with("zlegacy/"),
                    );
                }
            }
            if index.levels.is_empty() {
                return Err(Error::not_found("目录结构正确，但没有找到任何关卡（*/Data/Levels/*/Objects.level.bin）。游戏文件可能不完整，请在 Steam 中验证游戏文件完整性。"));
            }
            let names: Vec<String> = index.levels.iter().map(|l| l.name.clone()).collect();
            let titles = level_titles(&v, &root, &names).await;
            let mut placeables = Vec::new();
            for legacy in [true, false] {
                let path = if legacy { "zlegacy/data/resources/placeabledefs.json" }
                    else { "initial/data/resources/placeabledefs.json" };
                let Some(file) = index.files.iter().find(|file| file.path.eq_ignore_ascii_case(path)) else { continue };
                match v2.read(&file.path).await.and_then(|bytes| {
                    crate::edit_material::placeable_bindings_in_context(&index, &bytes, legacy, Some(&file.path))
                        .map_err(|e| Error::invalid(format!("{}: {e}", file.path)))
                }) {
                    Ok(bindings) => placeables.extend(bindings),
                    Err(e) => web_sys::console::warn_1(&e.to_string().into()),
                }
            }
            Ok(ResponseBody::Index { index: Box::new(index), root, titles, placeables })
        }
        RequestBody::ScanEditMaterials(index) => {
            let v = vfs()?;
            let mut bindings = std::collections::BTreeMap::new();
            let mut binding_visibility = std::collections::BTreeMap::<String, bool>::new();
            for entry in &index.levels {
                let Some(path) = &entry.objects else { continue };
                let legacy = entry.is_legacy();
                let tg = match v.read(path).await.and_then(|bytes| Tgcl::parse_with_legacy_recovery(&bytes, legacy).at(path.clone())) {
                    Ok(tg) => tg,
                    Err(e) => {
                        web_sys::console::warn_1(&format!("Asset materials {path}: {e}").into());
                        continue;
                    }
                };
                let materials = level::materials(&tg);
                let mut instances = level::mesh_instances(&tg);
                instances.extend(level::beamo_instances(&tg, &materials));
                terrain_mesh_materials(&mut instances, &materials);
                for inst in &instances {
                    let Some(binding) = crate::edit_material::binding_from_scan(&index, inst, &materials, legacy, path) else { continue };
                    let Some(mesh) = index.mesh_path_in_context(&inst.resource, path) else { continue };
                    let key = sky_core::path::key(mesh);
                    if legacy && !key.starts_with("zlegacy/") { continue; }
                    let visible = inst.render;
                    let old_visible = binding_visibility.get(&key).copied();
                    if old_visible.is_none_or(|old| (visible && !old)
                        || (visible == old && bindings.get(&key).is_none_or(|old: &crate::edit_material::MaterialBinding| old.should_replace(&binding)))) {
                        bindings.insert(key.clone(), binding);
                        binding_visibility.insert(key, visible);
                    }
                }
            }
            // The unsuffixed Kite mesh and its CompOcc variant share exact rendered geometry/UVs;
            // only the latter carries auxiliary occlusion streams. Verify before sharing its native row.
            let kite_comp_path = "initial/Data/Meshes/Bin/DoColor_KiteLighthorn_01_CompOcc.mesh";
            let kite_plain_path = "meshes/Data/Meshes/Bin/DoColor_KiteLighthorn_01.mesh";
            let kite_comp_key = sky_core::path::key(kite_comp_path);
            let kite_plain_key = sky_core::path::key(kite_plain_path);
            if let (Some(comp_binding), Ok(comp_bytes), Ok(plain_bytes)) = (
                bindings.get(&kite_comp_key).cloned(), v.read(kite_comp_path).await, v.read(kite_plain_path).await,
            ) {
                let same_render_geometry = Mesh::parse(&comp_bytes).ok().zip(Mesh::parse(&plain_bytes).ok())
                    .is_some_and(|(a, b)| a.lods.first().zip(b.lods.first()).is_some_and(|(a, b)|
                        a.vertex_count == b.vertex_count && a.positions == b.positions
                            && a.normals == b.normals && a.uvs == b.uvs && a.indices == b.indices));
                if same_render_geometry && !bindings.contains_key(&kite_plain_key) {
                    bindings.insert(kite_plain_key, comp_binding);
                }
            }
            for (legacy, path) in [(false, "initial/data/resources/outfitdefs.json"), (true, "zlegacy/data/resources/outfitdefs.json")] {
                let Some(file) = index.files.iter().find(|file| file.path.eq_ignore_ascii_case(path)) else { continue };
                match v.read(&file.path).await.and_then(|bytes| {
                    crate::edit_material::outfit_bindings_in_context(&index, &bytes, legacy, Some(&file.path))
                        .map_err(|e| Error::invalid(format!("{}: {e}", file.path)))
                }) {
                    Ok(outfits) => {
                        for (key, binding) in outfits {
                            if bindings.get(&key).is_none_or(|old: &crate::edit_material::MaterialBinding| old.should_replace(&binding)) {
                                bindings.insert(key, binding);
                            }
                        }
                    }
                    Err(e) => web_sys::console::warn_1(&e.to_string().into()),
                }
            }
            // The AP24 pine canopy shares the broadleaf canopy's Leaves atlas and tint UVs.
            let pine = "initial/data/meshes/bin/ap24foliagepinetree_01.mesh";
            let canopy = "initial/data/meshes/bin/ap24foliagetree_02.mesh";
            if !bindings.get(pine).is_some_and(crate::edit_material::MaterialBinding::has_texture) {
                if let Some(binding) = bindings.get(canopy).filter(|b| b.foliage && b.textures.iter().all(Option::is_some)).cloned() {
                    bindings.insert(pine.into(), binding);
                }
            }
            // Match the patch exporter's stone fallback for the shrine top.
            let shrine = "initial/data/meshes/bin/propap02shrinetop_compocc.mesh";
            if !bindings.get(shrine).is_some_and(crate::edit_material::MaterialBinding::has_texture) {
                if let (Some(base), Some(ramp)) = (index.texture_path("StoneBase"), index.texture_path("StoneRamp")) {
                    bindings.insert(shrine.into(), crate::edit_material::MaterialBinding {
                        textures: [Some(base.clone()), Some(ramp.clone())], tint: None,
                        scale: 1.0, offset: [0.0; 2], cutout: -1.0, foliage: false,
                    });
                }
            }
            Ok(ResponseBody::EditMaterials(bindings.into_iter().collect()))
        }
        RequestBody::LoadLevel(entry) => {
            let v = vfs()?;
            Ok(ResponseBody::Level(Box::new(load_level(&v, &entry).await?)))
        }
        RequestBody::LoadMesh { key, path } => {
            let v = vfs()?;
            Ok(ResponseBody::Mesh(Box::new(load_mesh(&v, key, &path).await?)))
        }
        RequestBody::LoadAvatar { data_dir, items, transform } => {
            let v = vfs()?;
            Ok(ResponseBody::Avatar(Box::new(crate::avatar::load(&v, &data_dir, &items, transform).await?)))
        }
        RequestBody::LoadAnimPack { path } => {
            let v = vfs()?;
            Ok(ResponseBody::AnimPack(Box::new(sky_formats::animpack::parse(&v.read(&path).await?).at(path)?)))
        }
        RequestBody::LoadActionBar { data_dir } => {
            let v = vfs()?;
            Ok(ResponseBody::Json(crate::avatar::action_bar_json(&v, &data_dir).await?))
        }
        RequestBody::LoadEditMesh { key, path, binding } => {
            let v = vfs()?;
            let mesh = load_mesh(&v, key, &path).await?;
            let mut textures = [None, None];
            if let Some(binding) = &binding {
                for (slot, path) in textures.iter_mut().zip(&binding.textures) {
                    if let Some(path) = path {
                        match load_texture(&v, path.clone(), path).await {
                            Ok(data) if !data.cube => *slot = Some(Box::new(data)),
                            Ok(_) => {},
                            Err(e) => web_sys::console::warn_1(&format!("Edit mesh texture {path}: {}", e.message).into()),
                        }
                    }
                }
            }
            Ok(ResponseBody::EditMesh(Box::new(crate::edit_material::EditMesh { mesh, binding, textures })))
        }
        RequestBody::TranslateProgram { name, vs, fs, reflection } => {
            let v = vfs()?;
            let vs_b = v.read(&vs).await?;
            let fs_b = v.read(&fs).await?;
            let refl = match reflection {
                Some(p) => Some(sky_formats::ShaderRef::parse(&v.read(&p).await?).at(p.clone())?),
                None => None,
            };
            let program = sky_spirv::translate_program(&vs_b, &fs_b, refl.as_ref()).at(name.clone())?;
            Ok(ResponseBody::Program { name, program: Box::new(program) })
        }
        RequestBody::BuildCloudNoise { path } => {
            let bytes = vfs()?.read(&path).await?;
            let vol = sky_formats::vol::Volume::parse(&bytes).at(path.clone())?;
            Ok(ResponseBody::Volume { size: vol.size, voxels: sky_formats::vol::cloud_noise_3d(&vol) })
        }
        RequestBody::BuildClouds { path } => {
            let bytes = vfs()?.read(&path).await?;
            let grid = sky_formats::clouds::CloudGrid::from_baked(&bytes).at(path.clone())?;
            let tex = match grid {
                Some(g) => Some(Box::new(g.build().at(path.clone())?)),
                None => None,
            };
            Ok(ResponseBody::Clouds(tex))
        }
        RequestBody::LoadTexture { name, path } => {
            let v = vfs()?;
            Ok(ResponseBody::Texture(Box::new(load_texture(&v, name, &path).await?)))
        }
    }
}

async fn load_mesh(v: &Vfs, key: String, path: &str) -> Result<MeshData> {
    let bytes = v.read(path).await?;
    let mut m = Mesh::parse(&bytes).at(path.to_owned())?;
    let mut rest = m.lods.split_off(1);
    let l = m.lods.swap_remove(0);
    // Skinned meshes keep their skeleton: an embedded clip animates them, and clipless
    // outfit parts (StripAnim) are posed by an action pack (Sky Kid / wardrobe).
    let skeleton = m.skeleton.take().filter(|_| !l.skin.is_empty());
    // Coarser LODs: static meshes only, each with a usable switch distance beyond the previous.
    let mut last = 0.0f32;
    rest.retain(|lod| {
        let ok = skeleton.is_none() && lod.distance.is_finite() && lod.distance > last
            && !lod.indices.is_empty() && lod.positions.len() == lod.vertex_count as usize * 16
            && lod.normals.len() == lod.vertex_count as usize * 4 && lod.uvs.len() == lod.vertex_count as usize * 16;
        if ok { last = lod.distance; }
        ok
    });
    let lods = rest.into_iter().map(|lod| sky_render::payload::LodData {
        distance: lod.distance, positions: lod.positions, normals: lod.normals, uvs: lod.uvs, indices: lod.indices,
    }).collect();
    Ok(MeshData {
        key,
        vertex_count: l.vertex_count,
        positions: l.positions,
        normals: l.normals,
        uvs: l.uvs,
        skin: if skeleton.is_some() { l.skin } else { Vec::new() },
        skeleton,
        indices: l.indices,
        bounds_min: l.bounds_min,
        bounds_max: l.bounds_max,
        lods,
    })
}

async fn load_texture(v: &Vfs, name: String, path: &str) -> Result<TextureData> {
    let bytes = v.read(path).await?;
    if bytes.starts_with(&sky_formats::pvr::IDENT) {
        use sky_formats::ktx::{GL_RGBA8, GL_SRGB8_ALPHA8};
        let pvr = sky_formats::pvr::Pvr::decode(&bytes).at(path.to_owned())?;
        let levels = pvr.levels.into_iter().enumerate().map(|(i, l)| (i as u32, 0, l.width, l.height, l.rgba)).collect();
        return Ok(TextureData {
            name,
            internal_format: if pvr.srgb { GL_SRGB8_ALPHA8 } else { GL_RGBA8 },
            compressed: false,
            cube: false,
            width: pvr.width,
            height: pvr.height,
            levels,
        });
    }
    let k = Ktx::parse(&bytes).at(path.to_owned())?;
    let levels = k.levels.iter().map(|l| (l.level, l.face, l.width, l.height, bytes[l.offset..l.offset + l.len].to_vec())).collect();
    Ok(TextureData {
        name,
        internal_format: k.header.gl_internal_format,
        compressed: k.is_compressed(),
        cube: k.is_cube(),
        width: k.header.width,
        height: k.header.height,
        levels,
    })
}

fn water_surfaces(tg: &sky_formats::tgcl::Tgcl) -> (Vec<u32>, Option<sky_render::payload::OceanParams>) {
    use sky_render::payload::{LocalWater, OceanParams};

    let global = tg.objects_of("SetOceanRender")
        .find(|o| o.bool("autoStart") == Some(true) && o.bool("render") == Some(true));
    let (indices, local): (Vec<_>, Vec<_>) = tg.objects_of("Water")
        .filter(|o| o.bool("renderSurface") == Some(true) && o.bool("enabled").unwrap_or(true))
        .filter_map(|o| {
            let transform = o.floats::<16>("transform")?;
            transform.iter().all(|v| v.is_finite())
                .then_some((o.index, LocalWater { transform, motion: Vec::new() }))
        })
        .unzip();
    let ocean = (global.is_some() || !local.is_empty()).then(|| OceanParams {
        global: global.is_some(),
        brighten: f32::from(global.as_ref().and_then(|o| o.bool("brightenOcean")).unwrap_or(false)),
        blue_tear: f32::from(global.as_ref().and_then(|o| o.bool("useBlueTear")).unwrap_or(false)),
        ripple_speed: global.as_ref().and_then(|o| o.f32("rippleSpeedScale")).unwrap_or(1.0),
        ripple_angle: global.as_ref().and_then(|o| o.f32("rippleAngle")).unwrap_or(0.0),
        local,
    });
    (indices, ocean)
}

async fn load_level(v: &Vfs, e: &LevelEntry) -> Result<LevelPayload> {
    let t0 = js_sys::Date::now();
    let mut warnings = Vec::new();
    let obj_path = e.objects.as_ref().ok_or_else(|| Error::not_found("Objects.level.bin").at(e.dir.clone()))?;
    let obj_bytes = v.read(obj_path).await?;
    let tg = Tgcl::parse_with_legacy_recovery(&obj_bytes, e.is_legacy()).at(obj_path.clone())?;

    let mut mesh_light = std::collections::HashMap::new();
    let mut mesh_light_vertex = std::collections::HashMap::new();
    let terrain = match &e.baked {
        Some(p) => match v.read(p).await.and_then(|bytes| {
            let baked = Baked::parse(&bytes).at(p.clone())?;
            if let Ok(samples) = sky_formats::clouds::mesh_light_vertices(&bytes, &baked) {
                for index in 0..tg.objects.len() as u32 {
                    if let Some(sample) = tg.view(index).and_then(|o| o.u32("bstGuid")).and_then(|id| samples.get(&id)) {
                        mesh_light_vertex.insert(index, sample.clone());
                    }
                }
            }
            if let Ok(samples) = sky_formats::clouds::mesh_light_samples(&bytes, &baked) {
                for index in 0..tg.objects.len() as u32 {
                    if let Some(sample) = tg.view(index).and_then(|o| o.u32("bstGuid")).and_then(|id| samples.get(&id)) {
                        mesh_light.insert(index, *sample);
                    }
                }
            }
            Ok(baked)
        }) {
            Ok(b) => {
                let t = b.terrain;
                let chunks = t
                    .chunks
                    .iter()
                    .map(|c| {
                        let mut lo = [f32::INFINITY; 3];
                        let mut hi = [f32::NEG_INFINITY; 3];
                        for vi in c.vertex_start..c.vertex_start + c.vertex_count {
                            let o = vi as usize * 36;
                            for k in 0..3 {
                                let x = f32::from_le_bytes(t.vertices[o + k * 4..o + k * 4 + 4].try_into().unwrap());
                                lo[k] = lo[k].min(x);
                                hi[k] = hi[k].max(x);
                            }
                        }
                        ChunkBounds { index_start: c.index_start, index_count: c.index_count, min: lo, max: hi, extra: c.extra }
                    })
                    .collect();
                let materials = terrain_material_draws(&t);
                TerrainData { vertex_count: t.vertex_count, vertices: t.vertices, indices: t.indices, chunks, bounds_min: t.bounds_min, bounds_max: t.bounds_max, materials }
            }
            Err(err) => {
                warnings.push(format!("地形未加载：{err}"));
                TerrainData::default()
            }
        },
        None => TerrainData::default(),
    };

    let objects = tg
        .objects
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let view = tg.view(i as u32).unwrap();
            let position = view
                .floats::<16>("transform")
                .map(|m| [m[12], m[13], m[14]])
                .or_else(|| view.floats::<3>("pos"));
            let label = ["resourceName", "name", "shaderName"].iter().find_map(|f| view.str(f).filter(|s| !s.is_empty()).map(str::to_string));
            ObjectRow { name: o.name.clone(), ty: tg.types[o.ty as usize].name.clone(), label, enabled: view.bool("enabled"), position }
        })
        .collect();
    let mut type_counts: Vec<(String, usize)> = tg.type_counts().into_iter().collect();
    type_counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

    let env_fields = |o: &sky_formats::tgcl::ObjView| -> Vec<(String, Vec<f32>)> {
        let def = &tg.types[o.obj.ty as usize];
        def.fields
            .iter()
            .zip(o.obj.values.iter())
            .filter_map(|(f, v)| match v {
                sky_formats::tgcl::Value::Pod(b) if f.name == "cheapFogEnabled" && b.len() == 1 => Some((f.name.clone(), vec![f32::from(u8::from(b[0] != 0))])),
                sky_formats::tgcl::Value::Pod(b)
                    if b.len() >= 4 && b.len() % 4 == 0 && !matches!(f.name.as_str(), "bstGuid" | "layer" | "transform" | "pos" | "quat" | "scale" | "falloff") =>
                {
                    let values = sky_formats::tgcl::value_f32s(v);
                    values.iter().all(|x| x.is_finite()).then(|| (f.name.clone(), values))
                }
                _ => None,
            })
            .collect()
    };
    // Legacy and Steam share the full fog fields. Android additionally carries cheap fog fields.
    let env_object = tg
        .objects_of("SetEnvDefault")
        .find(|o| o.bool("autoStart").unwrap_or(true) && o.bool("enabled").unwrap_or(true))
        .or_else(|| {
            tg.objects_of("EnvNode")
                .filter(|o| o.bool("enabled").unwrap_or(true))
                .max_by(|a, b| {
                    let volume = |o: &sky_formats::tgcl::ObjView| {
                        o.floats::<3>("scale").map(|s| (s[0] * s[1] * s[2]).abs()).filter(|v| v.is_finite()).unwrap_or(0.0)
                    };
                    volume(a).total_cmp(&volume(b))
                })
        });
    let env = env_object.map(|o| env_fields(&o)).unwrap_or_default();

    let spawn = tg.objects_of("Checkpoint").find_map(|c| marker_pose(&tg.view(c.reference("resumeRegion")?)?));

    // Shoreline foam ribbons.
    let foam_lines: Vec<sky_render::payload::FoamLineData> = tg
        .objects_of("OceanFoamLine")
        .filter(|o| o.bool("enabled").unwrap_or(true))
        .filter_map(|o| {
            let (points, looped) = sky_formats::motion::rail_points(&tg, o.reference("rail")?)?;
            Some(sky_render::payload::FoamLineData {
                points,
                looped,
                width: o.f32("width").unwrap_or(3.0),
                samples_per_unit: o.f32("samplesPerUnit").unwrap_or(0.2),
                shore_subdivisions: o.u32("shoreSubdivisions").unwrap_or(0) as i32,
                fade_edges: o.bool("fadeEdges").unwrap_or(true),
                snap_to_geometry: o.bool("snapToGeometry").unwrap_or(true),
            })
        })
        .collect();

    // Points of interest for the viewport markers.
    let markers = map_markers(&tg, e);

    // Enabled EnvNode volumes (the rest are switched by events: day/night
    // cycles, seasons). Blended over the default environment by camera position.
    // Home's authored night, daylight and sunset EnvNodes (friend's finding).
    let time_profiles: Vec<Vec<(String, Vec<f32>)>> = if e.name == "CandleSpace" {
        ["BstNode_405405778", "BstNode_405405781", "BstNode_405405780"]
            .iter()
            .map(|name| tg.objects_of("EnvNode").find(|n| n.obj.name == *name).map(|n| env_fields(&n)))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let env_volumes: Vec<sky_render::payload::EnvVolumeData> = tg
        .objects_of("EnvNode")
        .filter(|o| o.bool("enabled").unwrap_or(false))
        .filter_map(|o| {
            Some(sky_render::payload::EnvVolumeData {
                object: o.index,
                transform: o.floats::<16>("transform")?,
                falloff: o.floats::<1>("falloff").map(|v| v[0]).unwrap_or(0.0),
                layer: o.pod("layer").filter(|b| b.len() >= 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0),
                fields: env_fields(&o),
            })
        })
        .collect();

    let (mut event_names, event_member) = level::event_membership(&tg);
    // Disabled meshes no ScheduledEvent reaches are switched on by quests,
    // story progress or the server (props, gates, spirit platforms): they get
    // a pseudo-event so the activity switch hides them too.
    let conditional = event_names.len() as u16;
    event_names.push(level::CONDITIONAL_EVENT.to_string());
    let props = event_names.len() as u16;
    event_names.push(level::ACTIVITY_PROPS.to_string());
    let cutscene = event_names.len() as u16;
    event_names.push(level::CUTSCENE_CHARS.to_string());

    let (water_objects, mut ocean) = water_surfaces(&tg);

    let vegetation = crate::vegetation::scatter(&tg);
    let mut motes = sky_render::payload::MoteData { spawners: crate::motes::spawners(&tg), ..Default::default() };
    let mut dark_creatures = Vec::new();
    if tg.objects_of("DarkCreature").next().is_some() {
        match v.read(crate::krill::MESH).await {
            Ok(bytes) => match crate::krill::bones(&bytes) {
                Some(bones) => dark_creatures = crate::krill::creatures(&tg, bones),
                None => warnings.push("dark creatures: skeleton bones missing".into()),
            },
            Err(err) => warnings.push(format!("dark creatures: {err}")),
        }
    }
    if !motes.spawners.is_empty() {
        match v.read(crate::motes::MESH).await.and_then(|bytes| crate::motes::mesh(&bytes, &mut motes)) {
            Ok(()) => {}
            Err(err) => warnings.push(format!("butterflies: {err}")),
        }
    }
    let (candles, flames) = crate::candles::placements(&tg);
    Ok(LevelPayload {
        rain: sky_render::rain::RainParams::from_level(&tg, &e.name),
        desaturation: level::DesaturationEffect::from_level(&tg),
        vegetation,
        motes,
        dark_creatures,
        flames,
        name: e.name.clone(),
        region: e.region.clone(),
        terrain,
        instances: {
            // LevelMesh objects plus Beamo / BeamoDecal level geometry,
            // tagged with the events that control them.
            let mats = level::materials(&tg);
            let mut v = level::mesh_instances(&tg);
            v.extend(level::beamo_instances(&tg, &mats));
            v.extend(level::dark_creature_instances(&tg));
            let water = water_objects.into_iter().zip(ocean.iter_mut().flat_map(|o| &mut o.local).map(|w| &mut w.motion));
            sky_formats::motion::bind(&tg, &mut v, water);
            terrain_mesh_materials(&mut v, &mats);
            for inst in &mut v {
                // Home's Aviary gate and its two lanterns are enabled by the game's quest graph.
                if e.name == "CandleSpace" && matches!(inst.name.as_str(),
                    "BstNode_405405787" | "BstNode_3384672310" | "BstNode_3384672311")
                {
                    inst.render = true;
                    inst.enabled = true;
                    continue;
                }
                // Home's permanent realm gates stay visible in the editor's map preview.
                if e.name == "CandleSpace" && inst.resource.starts_with("LevelGates") {
                    continue;
                }
                if let Some(ev) = event_member.get(&inst.object) {
                    inst.events = ev.clone();
                } else if level::is_season_asset(&inst.resource) {
                    inst.events = vec![props];
                } else if !inst.enabled && level::is_cutscene_char(&inst.resource) {
                    inst.events = vec![cutscene];
                } else if !inst.enabled {
                    inst.events = vec![if level::is_progress_piece(&inst.resource) { conditional } else { props }];
                }
            }
            v.extend(candles);
            v.extend(crate::winged_light::instances(&tg));
            v
        },
        events: event_names,
        materials: level::materials(&tg),
        objects,
        type_counts,
        env,
        env_volumes,
        mesh_light,
        mesh_light_vertex,
        markers,
        regions: native_regions(&tg),
        foam_lines,
        portals: tg.objects_of("Portal").filter_map(|o| {
            if skip_visual_portal(&o, e) { return None; }
            let transform = o.floats::<16>("transform")?;
            if !transform.iter().all(|x| x.is_finite()) { return None; }
            let (image, mut uv) = sky_formats::level::portal_material(
                o.u8("portalType").unwrap_or(0), o.str("texture").unwrap_or(""), o.floats::<4>("uvBounds"),
            );
            for (axis, field) in ["flipX", "flipY"].into_iter().enumerate() {
                if o.bool(field) == Some(true) {
                    uv[axis] += uv[axis + 2];
                    uv[axis + 2] *= -1.0;
                }
            }
            let scalar = |name| o.f32(name).filter(|v| v.is_finite()).unwrap_or(1.0);
            Some(sky_render::payload::PortalData {
                transform, uv, image,
                enabled: visual_portal_enabled(&o, e),
                seed: (o.u32("bstGuid").unwrap_or(o.index) % 1024) as f32 * 0.03125,
                glow: scalar("pulseIntensity"), brightness: scalar("textureBrightness"), highlight: scalar("hightlightIntensity"),
            })
        }).collect(),
        time_profiles,
        ocean,
        spawn,
        parse_ms: (js_sys::Date::now() - t0) as f32,
        warnings,
    })
}


use sky_formats::tgcl::ObjView;
use sky_render::payload::{MapMarker, PortalLink};

fn marker_pose(o: &ObjView<'_>) -> Option<([f32; 3], [f32; 4])> {
    let p = o.floats::<3>("pos")?;
    if !p.iter().all(|x| x.is_finite()) { return None; }
    let q = o.floats::<4>("quat").map(glam::Quat::from_array).filter(|q| q.is_finite() && q.length_squared() > 1e-8);
    Some((p, q.map_or(glam::Quat::IDENTITY, |q| q.normalize()).to_array()))
}

fn skip_visual_portal(o: &ObjView<'_>, e: &LevelEntry) -> bool {
    e.name == "CandleSpace" && (o.str("customHintText") == Some("name_mainstreet_hidden") || o.obj.name == "BstNode_2753888305")
}

fn visual_portal_enabled(o: &ObjView<'_>, e: &LevelEntry) -> bool {
    o.bool("enabled").unwrap_or(false) || (e.name == "CandleSpace"
        && (o.str("customHintText") == Some("name_mainstreet") || (1..=7).contains(&o.u32("portalType").unwrap_or(0))))
}

fn portal_target<'a>(o: &ObjView<'a>) -> &'a str {
    if let Some(name) = o.str("customLevelName").filter(|s| !s.trim().is_empty()) { return name.trim(); }
    match o.u8("portalType").unwrap_or(0) {
        1 => "Dawn", 2 => "Prairie_ButterflyFields", 3 => "Rain", 4 => "Sunset",
        5 => "DuskStart", 6 => "Night", 7 => "Storm", 12 if o.str("customHintText") == Some("name_mainstreet") => "MainStreet",
        _ => "",
    }
}

fn map_markers(tg: &Tgcl, e: &LevelEntry) -> Vec<MapMarker> {
    let mut markers = Vec::new();
    for (ty, kind) in [("Checkpoint", 0u8), ("LevelLink", 1), ("Portal", 1), ("MapShrine", 2), ("AncientSpirit", 3), ("Npc", 4), ("BenchChat", 5)] {
        for o in tg.objects_of(ty) {
            if (kind == 4 && o.bool("enabled") != Some(true)) ||
                (ty == "Portal" && (skip_visual_portal(&o, e) || o.bool("visualOnly") == Some(true))) { continue; }
            let transform = |o: &ObjView<'_>| o.floats::<16>("transform").filter(|m| m.iter().all(|x| x.is_finite()));
            let pos_of = |o: &ObjView<'_>| transform(o).map(|m| [m[12], m[13], m[14]]).or_else(|| marker_pose(o).map(|p| p.0));
            let marker_ref = |field| o.reference(field).and_then(|r| tg.view(r));
            let pos = if kind == 1 {
                pos_of(&o).or_else(|| marker_ref("anchor").and_then(|m| pos_of(&m)))
            } else {
                ["resumeRegion", "spawnPos", "anchor"].into_iter().find_map(|f| marker_ref(f).and_then(|m| pos_of(&m)))
                    .or_else(|| pos_of(&o)).filter(|p| p.iter().any(|v| v.abs() > 1e-3))
            };
            let Some(pos) = pos else { continue };
            let label = match ty {
                "Portal" => portal_target(&o),
                "LevelLink" => o.str("levelName").unwrap_or("").trim(),
                _ => "",
            }.to_owned();
            let link = (kind == 1).then(|| PortalLink {
                id: format!("{ty}/{}", o.obj.name),
                name: o.str("linkName").unwrap_or("").to_owned(),
                transform: transform(&o),
                arrival: marker_ref("placementBoundary").or_else(|| marker_ref("anchor")).and_then(|m| marker_pose(&m)),
                enabled: if ty == "Portal" { visual_portal_enabled(&o, e) } else { o.bool("enabled").unwrap_or(true) },
            });
            markers.push(MapMarker { kind, label, pos, link });
        }
    }
    markers
}

/// Read-only native region inventory. Never infer collision from rendering alone.
fn native_regions(tg: &Tgcl) -> Vec<sky_render::payload::RegionData> {
    use sky_render::payload::{RegionData, RegionShape};
    fn leaves(tg: &Tgcl, index: u32, depth: usize, seen: &mut std::collections::HashSet<u32>, out: &mut Vec<u32>) {
        if depth > 8 || out.len() >= 256 || seen.len() >= 512 || !seen.insert(index) { return; }
        let Some(o) = tg.view(index) else { return };
        if tg.types[o.obj.ty as usize].name == "Clump" {
            if let Some(sky_formats::tgcl::Value::Refs(ids)) = o.get("data") { for &id in ids.iter().take(512) { leaves(tg, id, depth + 1, seen, out); } }
        } else { out.push(index); }
    }
    fn shape(o: &ObjView<'_>, marker_bounds: bool) -> Option<RegionShape> {
        if let Some(transform) = o.floats::<16>("transform").filter(|m| m.iter().all(|x| x.is_finite())) {
            return Some(RegionShape::Box { transform });
        }
        let (p, q) = marker_pose(o)?;
        let scale = o.floats::<3>("scale").filter(|s| s.iter().all(|x| x.is_finite()));
        if marker_bounds {
            if let Some(s) = scale.filter(|s| s.iter().all(|x| x.abs() > 1e-5)) {
                return Some(RegionShape::Box { transform: glam::Mat4::from_scale_rotation_translation(
                    glam::Vec3::from(s), glam::Quat::from_array(q), glam::Vec3::from(p)).to_cols_array() });
            }
        }
        Some(RegionShape::Point { position: p })
    }
    let mut result = Vec::new();
    for index in 0..tg.objects.len() as u32 {
        let Some(o) = tg.view(index) else { continue };
        let ty = tg.types[o.obj.ty as usize].name.as_str();
        let category = match ty {
            "Portal" | "LevelLink" | "Checkpoint" => "portal",
            "OnRegion" | "NotOnRegion" | "IfInRegion" | "ShowConstellationRegion" | "AvatarOutfitRegion" | "KillBox" => "trigger",
            "LevelMesh" if o.bool("collision") == Some(true) || o.bool("isInvisibleColliderOnly") == Some(true) => "collision",
            _ => continue,
        };
        let target = match ty {
            "Portal" => portal_target(&o).to_owned(),
            "LevelLink" => o.str("levelName").unwrap_or("").to_owned(),
            _ => ["events", "effects", "objects"].into_iter().filter_map(|field| o.reference(field)
                .and_then(|id| tg.view(id)).map(|v| format!("{field} → #{} {}", v.index, v.obj.name))).collect::<Vec<_>>().join("; "),
        };
        let enabled = o.bool("enabled");
        let mut add = |geometry_object, shape, note: &str| result.push(RegionData {
            object: index, geometry_object, category: category.to_owned(), ty: ty.to_owned(), name: o.obj.name.clone(),
            target: target.clone(), enabled, shape,
            note: if let Some(start) = o.bool("autoStart") { format!("{note} autoStart={start}（不是 enabled）") } else { note.to_owned() },
        });
        if category == "collision" {
            add(index, RegionShape::MeshBounds { object: index }, "原生 collision/colliderOnly 标记；显示加载网格 bounds，非精确碰撞形状。走路碰撞另由编辑器三角网格近似。");
            continue;
        }
        if matches!(ty, "Portal" | "LevelLink" | "KillBox") {
            if let Some(s) = shape(&o, false) { add(index, s, if ty == "Portal" {
                "原生 Portal 可视变换；不是已验证的触发 hitbox。"
            } else { "原生区域 transform 的单位立方体 bounds 示意；检测形状未验证，运行行为由游戏控制。" }); }
        }
        let fields: &[&str] = match ty {
            "Checkpoint" => &["resumeRegion"],
            "LevelLink" => &["placementBoundary", "anchor"],
            _ => &["markers", "region"],
        };
        let mut ids = Vec::new(); let mut seen = std::collections::HashSet::new();
        for field in fields { if let Some(id) = o.reference(field) { leaves(tg, id, 0, &mut seen, &mut ids); } }
        for id in ids {
            if let Some(s) = tg.view(id).and_then(|v| shape(&v, ty != "Checkpoint")) {
                add(id, s, "原生引用 Marker 的位置/缩放边界示意；Marker 检测形状未验证，不是精确 hitbox。");
            }
        }
    }
    result
}

#[cfg(test)]
#[test]
fn native_regions_preserve_ids_and_do_not_invent_collision_or_enabled() {
    use sky_formats::tgcl::{FieldDef, FieldKind, Object, TypeDef, Value};
    let ty = |name: &str, fields: &[(&str, FieldKind)]| TypeDef { name: name.into(), fields: fields.iter().map(|(n,k)| FieldDef { name: (*n).into(), kind: *k }).collect() };
    let floats = |v: &[f32]| Value::Pod(v.iter().flat_map(|f| f.to_le_bytes()).collect());
    let tg = Tgcl {
        types: vec![
            ty("Marker", &[("enabled",FieldKind::Pod(1)),("pos",FieldKind::Pod(16)),("scale",FieldKind::Pod(16)),("quat",FieldKind::Pod(16))]),
            ty("Clump", &[("data",FieldKind::RefArray)]),
            ty("OnRegion", &[("autoStart",FieldKind::Pod(1)),("markers",FieldKind::Ref)]),
            ty("LevelMesh", &[("collision",FieldKind::Pod(1))]),
        ],
        objects: vec![
            Object { ty:0, name:"marker".into(), values:vec![Value::Pod(vec![1]),floats(&[1.,2.,3.,1.]),floats(&[2.,4.,6.,1.]),floats(&[0.,0.,0.,1.])] },
            Object { ty:1, name:"cycle".into(), values:vec![Value::Refs(vec![0,1])] },
            Object { ty:2, name:"trigger".into(), values:vec![Value::Pod(vec![1]),Value::Ref(1)] },
            Object { ty:3, name:"visual".into(), values:vec![Value::Pod(vec![0])] },
            Object { ty:3, name:"collider".into(), values:vec![Value::Pod(vec![1])] },
        ],
    };
    let r = native_regions(&tg);
    assert_eq!(r.len(),2);
    assert_eq!((r[0].object,r[0].geometry_object),(2,0));
    assert_eq!(r[0].enabled,None); // autoStart is not enabled.
    assert!(matches!(r[0].shape, sky_render::payload::RegionShape::Box { .. }));
    assert_eq!(r[1].object,4);
    assert!(matches!(r[1].shape, sky_render::payload::RegionShape::MeshBounds { object:4 }));
}

/// Split terrain (not the cloud-sea group) into one draw per material, the way
/// the official TerrainMats shaders consume it: a triangle is drawn for every
/// material any of its vertices carries, and that material's per-vertex weight
/// goes into `a_normal.w` as snorm (`w·2−1`).
fn terrain_material_draws(t: &sky_formats::baked::Terrain) -> Vec<sky_render::payload::TerrainMaterialDraw> {
    use std::collections::BTreeMap;
    const S: usize = sky_formats::baked::TERRAIN_STRIDE;
    let v = &t.vertices;
    let weight = |vi: usize, m: u8| -> u32 {
        let o = vi * S;
        (0..4).filter(|&k| v[o + 16 + k] == m).map(|k| v[o + 20 + k] as u32).sum::<u32>().min(255)
    };
    let mut per: BTreeMap<u8, Vec<u32>> = BTreeMap::new();
    for c in t.chunks.iter().filter(|c| !c.extra) {
        let tris = &t.indices[c.index_start as usize..(c.index_start + c.index_count) as usize];
        for tri in tris.chunks_exact(3) {
            let mut mats: Vec<u8> = Vec::with_capacity(4);
            for &vi in tri {
                let o = vi as usize * S;
                for k in 0..4 {
                    if v[o + 20 + k] > 0 && !mats.contains(&v[o + 16 + k]) {
                        mats.push(v[o + 16 + k]);
                    }
                }
            }
            for m in mats {
                per.entry(m).or_default().extend_from_slice(tri);
            }
        }
    }
    per.into_iter()
        .map(|(material, indices)| {
            let n = t.vertex_count as usize;
            let mut normals = vec![0u8; n * 4];
            for vi in 0..n {
                let o = vi * S;
                normals[vi * 4..vi * 4 + 3].copy_from_slice(&v[o + 12..o + 15]);
                let w = weight(vi, material) as f32 / 255.0;
                normals[vi * 4 + 3] = ((w * 2.0 - 1.0) * 127.0).round() as i8 as u8;
            }
            sky_render::payload::TerrainMaterialDraw { material, indices, normals }
        })
        .collect()
}

/// Game string keys for levels whose key is not `title_<level>_01` /
/// `name_<level>` (lowercase level name → key in Localizable.strings).
const TITLE_ALIASES: &[(&str, &str)] = &[
    ("dawn_trialsair", "title_air_trial_01"),
    ("dawn_trialsearth", "title_earth_trial_01"),
    ("dawn_trialsfire", "title_fire_trial_01"),
    ("dawn_trialswater", "title_water_trial_01"),
    ("duskoasis", "title_oasis_01"),
    ("dusk_crabfield", "name_duskcrabfield"),
    ("night_jumble", "title_jumble_01"),
    ("night_infinitedesert", "title_infinitedesert_01"),
    ("sunset_yetipark", "title_yetipark_01"),
    ("sunsetvillage_musicshop", "title_sunsetmusicshop_01"),
    ("mainstreet_soundbath", "title_soundbath_01"),
    ("mainstreet_storyspace", "name_portal_storyspace"),
    ("event_daysofmischief", "title_mischief_01"),
    ("event_personality", "eventboard_name_personality"),
    ("event_daysofmoonlight_hugemoon", "eventboard_name_moonlight"),
    ("stormevent_voidspace", "name_darkvoidspace"),
    ("nightdesert_planets", "title_lp_planet_01"),
    ("season24void1", "title_stormy_void_memeory_01"),
];

/// Editor-side descriptive names for levels the game's string table has no
/// entry for (dev/test/internal scenes and sub-areas). Our own wording.
const TITLE_FALLBACK: &[(&str, &str)] = &[
    ("ar_bedroom", "AR 卧室"),
    ("ar_testlevel", "AR 测试关卡"),
    ("ar_wheatfield", "AR 麦田"),
    ("credits", "制作人员名单"),
    ("duskend_past", "暮土神庙（过去）"),
    ("duskmid_pastmarket", "最终之城集市"),
    ("dusk_hiddentemple", "暮土隐秘神殿"),
    ("dusk_pearlsea", "珍珠海"),
    ("dusk_triangleend", "宝藏暗礁深处"),
    ("event_arr_exhaleinhale", "极光音乐会 · 呼吸"),
    ("event_arr_eyesofachild", "极光音乐会 · 孩子的眼睛"),
    ("event_arr_runaway", "极光音乐会 · 逃离"),
    ("event_arr_softinside", "极光音乐会 · 内心柔软"),
    ("event_arr_theseed", "极光音乐会 · 种子"),
    ("event_arr_warrior", "极光音乐会 · 战士"),
    ("event_cinema", "影院"),
    ("event_daysofmischief_escape", "恶作剧之日 · 逃脱"),
    ("mainstreetflyingintro", "云巢飞行开场"),
    ("mainstreet_apartment", "云巢公寓"),
    ("mainstreet_cafe", "云巢咖啡厅"),
    ("mainstreet_cafe_wonderland", "仙境咖啡厅"),
    ("mainstreet_concerthall", "云巢音乐厅"),
    ("mainstreet_shopoutfits", "云巢服装店"),
    ("mainstreet_shopprops", "云巢道具店"),
    ("mainstreet_shopspells", "云巢魔法店"),
    ("nightend", "禁阁终点"),
    ("night_go_city", "星空画廊 · 城市"),
    ("night_go_farm", "星空画廊 · 农场"),
    ("night_go_field", "星空画廊 · 田野"),
    ("night_go_island", "星空画廊 · 岛屿"),
    ("night_go_town", "星空画廊 · 小镇"),
    ("night_go_tree", "星空画廊 · 树"),
    ("night_jarcave", "罐子洞穴"),
    ("night_valleyforest", "姆明谷森林"),
    ("night_valleyhouse", "姆明之家"),
    ("night_valleyhousesky", "姆明之家（天空）"),
    ("nintendo_candlespace", "遇境（Switch）"),
    ("orbitend", "星光净土 · 终点"),
    ("orbitmid", "星光净土 · 中段"),
    ("stormend", "暴风眼终点"),
    ("sunsetend", "霞谷终点"),
    ("undergroundoffice", "地下办公室"),
    ("voidsharedspace", "共享虚空"),
    ("worldempty", "空场景"),
];

/// Chinese level names, one per level: from the game's string table
/// (`data/Strings/zh-Hans.lproj/Localizable.strings`, read-only at runtime)
/// by `title_<level>_01` → `title_<level>` → `name_<level>` → alias, then the
/// editor's own fallback names. Returns (lowercase level name, title).
async fn level_titles(v: &crate::vfs::Vfs, root: &str, levels: &[String]) -> Vec<(String, String)> {
    const FILE: &str = "zh-Hans.lproj/Localizable.strings";
    let mut cands = Vec::new();
    let r = root.trim_end_matches('/');
    if r.eq_ignore_ascii_case("assets") || r.to_ascii_lowercase().ends_with("/assets") {
        cands.push(format!("{}Strings/{FILE}", &r[..r.len() - "assets".len()]));
    }
    cands.push(format!("data/Strings/{FILE}"));
    // Desktop exe: serves only the assets dir; strings via its read-only alias.
    cands.push(format!("__strings/{FILE}"));
    let mut table: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for c in cands {
        let Ok(bytes) = v.read(&c).await else { continue };
        for line in String::from_utf8_lossy(&bytes).lines() {
            let Some(rest) = line.trim().strip_prefix('"') else { continue };
            let Some((key, val)) = rest.split_once("\" = \"") else { continue };
            if !(key.starts_with("title_") || key.starts_with("name_") || key.starts_with("eventboard_name_")) {
                continue;
            }
            let val = val.trim_end().trim_end_matches(';').trim_end_matches('"');
            if !val.is_empty() {
                table.entry(key.to_ascii_lowercase()).or_insert_with(|| val.to_string());
            }
        }
        if !table.is_empty() {
            break;
        }
    }
    levels
        .iter()
        .filter_map(|name| {
            let l = name.to_ascii_lowercase();
            let alias = TITLE_ALIASES.iter().find(|a| a.0 == l).map(|a| a.1.to_string());
            [Some(format!("title_{l}_01")), Some(format!("title_{l}")), Some(format!("name_{l}")), Some(format!("name_{l}01")), alias]
                .into_iter()
                .flatten()
                .find_map(|k| table.get(&k).cloned())
                .or_else(|| TITLE_FALLBACK.iter().find(|f| f.0 == l).map(|f| f.1.to_string()))
                .map(|t| (l, t))
        })
        .collect()
}

/// Level geometry that uses a terrain material (LevelMesh with useCustomShader
/// 0, Beamo whose LevelMaterial is not custom, and explicit `*ShMesh` terrain
/// mesh shaders without parameters): the engine draws it with the material
/// id's terrain shader in its Mesh variant (RockFaceSh → RockFaceShMesh, …),
/// taking the geo textures and colour from the terrain material table, like
/// the terrain itself. Fill shader and parameters so the official model path
/// can draw it.
fn terrain_mesh_materials(v: &mut [level::MeshInstance], mats: &[level::LevelMaterial]) {
    use sky_formats::level::{ParamValue, ShaderParam};
    let sem = sky_render::official::semantics();
    for inst in v.iter_mut() {
        let terrain_family = inst.shader.ends_with("ShMesh") && inst.params.iter().all(|p| !matches!(&p.value, ParamValue::Texture(t) if !t.is_empty()));
        if !inst.shader.is_empty() && !terrain_family {
            continue;
        }
        if inst.shader.is_empty() {
            let base = sky_render::official::shader_for_material(&sem, inst.material);
            inst.shader = if base.ends_with("Mesh") { base } else { format!("{base}Mesh") };
        }
        // Colour: the level's non-custom LevelMaterial for this id when it has
        // one, else the terrain table (same rule as the terrain).
        let level_mat = mats.iter().find(|m| m.material == inst.material && !m.custom_shader);
        let c = sky_render::official::material_color(&sem, inst.material, level_mat);
        let mut params: Vec<ShaderParam> = sky_render::official::material_textures(&sem, inst.material)
            .into_iter()
            .map(|(uniform, image)| ShaderParam { uniform, value: ParamValue::Texture(image) })
            .collect();
        let (metal, rough, uv) = sky_render::official::material_surface(&sem, inst.material);
        for (uniform, value) in [
            ("u_matColor", [c[0], c[1], c[2], 0.0]),
            ("u_matUvScale", [uv, 0.0, 0.0, 0.0]),
            ("u_matMetalness", [metal, 0.0, 0.0, 0.0]),
            ("u_matRoughness", [rough, 0.0, 0.0, 0.0]),
        ] {
            params.push(ShaderParam { uniform: uniform.to_string(), value: ParamValue::Vec4(value) });
        }
        params.extend(inst.params.iter().filter(|p| matches!(p.value, ParamValue::Vec4(_))).cloned());
        inst.params = params;
    }
}
