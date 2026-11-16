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
            let root = match detect_root(&top, |p| present.iter().any(|c| c.eq_ignore_ascii_case(p))) {
                RootGuess::IsAssets => String::new(),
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
            for p in index.defs_files() {
                if let Ok(bytes) = v2.read(&p).await {
                    index.apply_defs(&sky_formats::luadefs::parse(&String::from_utf8_lossy(&bytes)));
                }
            }
            if index.levels.is_empty() {
                return Err(Error::not_found("目录结构正确，但没有找到任何关卡（*/Data/Levels/*/Objects.level.bin）。游戏文件可能不完整，请在 Steam 中验证游戏文件完整性。"));
            }
            Ok(ResponseBody::Index { index: Box::new(index), root })
        }
        RequestBody::LoadLevel(entry) => {
            let v = vfs()?;
            Ok(ResponseBody::Level(Box::new(load_level(&v, &entry).await?)))
        }
        RequestBody::LoadMesh { key, path } => {
            let bytes = vfs()?.read(&path).await?;
            let mut m = Mesh::parse(&bytes).at(path.clone())?;
            let l = m.lods.swap_remove(0);
            Ok(ResponseBody::Mesh(Box::new(MeshData {
                key,
                vertex_count: l.vertex_count,
                positions: l.positions,
                normals: l.normals,
                uvs: l.uvs,
                indices: l.indices,
                bounds_min: l.bounds_min,
                bounds_max: l.bounds_max,
            })))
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
            let bytes = vfs()?.read(&path).await?;
            let k = Ktx::parse(&bytes).at(path.clone())?;
            let levels = k.levels.iter().map(|l| (l.level, l.face, l.width, l.height, bytes[l.offset..l.offset + l.len].to_vec())).collect();
            Ok(ResponseBody::Texture(Box::new(TextureData {
                name,
                internal_format: k.header.gl_internal_format,
                compressed: k.is_compressed(),
                cube: k.is_cube(),
                width: k.header.width,
                height: k.header.height,
                levels,
            })))
        }
    }
}

async fn load_level(v: &Vfs, e: &LevelEntry) -> Result<LevelPayload> {
    let t0 = js_sys::Date::now();
    let mut warnings = Vec::new();
    let obj_path = e.objects.as_ref().ok_or_else(|| Error::not_found("Objects.level.bin").at(e.dir.clone()))?;
    let obj_bytes = v.read(obj_path).await?;
    let tg = Tgcl::parse(&obj_bytes).at(obj_path.clone())?;

    let terrain = match &e.baked {
        Some(p) => match v.read(p).await.and_then(|b| Baked::parse(&b).at(p.clone())) {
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

    // Level-wide environment. `SetEnvDefault` is the level's default environment:
    // Sky.exe registers it as its own object type, and the levels that ship
    // alternate lighting (Sunset, Night) carry it as their base. EnvNodes are
    // local atmosphere volumes layered on top, so only fall back to the biggest
    // one when a level has no default environment at all.
    let env_object = tg
        .objects_of("SetEnvDefault")
        .find(|o| o.bool("enabled").unwrap_or(true))
        .or_else(|| {
            tg.objects_of("EnvNode").max_by(|a, b| {
                let vol = |o: &sky_formats::tgcl::ObjView| o.floats::<3>("scale").map(|s| (s[0] * s[1] * s[2]).abs()).unwrap_or(0.0);
                vol(a).partial_cmp(&vol(b)).unwrap_or(std::cmp::Ordering::Equal)
            })
        });
    let env = env_object
        .map(|o| {
            let def = &tg.types[o.obj.ty as usize];
            def.fields
                .iter()
                .zip(o.obj.values.iter())
                .filter_map(|(f, v)| match v {
                    sky_formats::tgcl::Value::Pod(b) if b.len() >= 4 && b.len() % 4 == 0 => Some((f.name.clone(), sky_formats::tgcl::value_f32s(v))),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    let spawn = tg.objects_of("Checkpoint").find_map(|c| {
        let m = tg.view(c.reference("resumeRegion")?)?;
        let p = m.floats::<3>("pos")?;
        let q = m.floats::<4>("quat").unwrap_or([0.0, 0.0, 0.0, 1.0]);
        Some((p, q))
    });

    let (mut event_names, event_member) = level::event_membership(&tg);
    // Disabled meshes no ScheduledEvent reaches are switched on by quests,
    // story progress or the server (props, gates, spirit platforms): they get
    // a pseudo-event so the activity switch hides them too.
    let conditional = event_names.len() as u16;
    event_names.push(level::CONDITIONAL_EVENT.to_string());

    Ok(LevelPayload {
        name: e.name.clone(),
        region: e.region.clone(),
        terrain,
        instances: {
            // LevelMesh objects plus Beamo / BeamoDecal level geometry,
            // tagged with the events that control them.
            let mats = level::materials(&tg);
            let mut v = level::mesh_instances(&tg);
            v.extend(level::beamo_instances(&tg, &mats));
            for inst in &mut v {
                if let Some(ev) = event_member.get(&inst.object) {
                    inst.events = ev.clone();
                } else if !inst.enabled {
                    inst.events = vec![conditional];
                }
            }
            v
        },
        events: event_names,
        materials: level::materials(&tg),
        objects,
        type_counts,
        env,
        spawn,
        parse_ms: (js_sys::Date::now() - t0) as f32,
        warnings,
    })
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
