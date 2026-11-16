//! Native regression harness. Runs the same parsers the browser uses over a
//! real `assets` directory and reports every failure with its file.
//!
//!   sky-tools check <dir>          parse everything, print a summary
//!   sky-tools level <dir> <name>   dump one level's renderable content

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sky_assets::{detect_root, AssetIndex, FileEntry, RootGuess};
use sky_formats::{level, Baked, Ktx, Mesh, ShaderRef, Tgcl};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("check") => check(&resolve(&args[2])?),
        Some("level") => dump_level(&resolve(&args[2])?, &args[3]),
        Some("find") => find_mesh(&resolve(&args[2])?, &args[3], args.get(4).map(String::as_str)),
        Some("obj") => dump_obj(&resolve(&args[2])?, &args[3], args[4..].iter().map(|a| a.parse().unwrap()).collect()),
        Some("disabled") => list_disabled(&resolve(&args[2])?, &args[3]),
        Some("lod0") => explore_lod0(&resolve(&args[2])?, &args[3]),
        Some("shaders") => level_shaders(&resolve(&args[2])?, &args[3]),
        Some("spirv") => spirv_all(&resolve(&args[2])?, args.get(3).map(String::as_str), args.get(4).map(String::as_str)),
        _ => {
            eprintln!("usage:\n  sky-tools check <dir>\n  sky-tools level <dir> <LevelName>");
            Ok(())
        }
    }
}

fn resolve(picked: &str) -> anyhow::Result<PathBuf> {
    let p = PathBuf::from(picked);
    let top: Vec<String> = std::fs::read_dir(&p)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    match detect_root(&top, |rel| p.join(rel).is_dir()) {
        RootGuess::IsAssets => Ok(p),
        RootGuess::Inside(sub) => Ok(p.join(sub)),
        RootGuess::NotFound { looked_for } => anyhow::bail!("not an assets directory; looked for {looked_for:?}"),
    }
}

fn walk(root: &Path) -> Vec<FileEntry> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(md) = e.metadata() {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.push(FileEntry { path: rel, size: md.len() });
            }
        }
    }
    out
}

struct Tally {
    ok: usize,
    errors: BTreeMap<String, Vec<String>>,
}

impl Tally {
    fn new() -> Self {
        Self { ok: 0, errors: BTreeMap::new() }
    }
    fn record<T>(&mut self, path: &str, r: sky_core::Result<T>) -> Option<T> {
        match r {
            Ok(v) => {
                self.ok += 1;
                Some(v)
            }
            Err(e) => {
                let key: String = e.message.chars().take(90).collect();
                self.errors.entry(key).or_default().push(path.to_string());
                None
            }
        }
    }
    fn report(&self, what: &str) {
        let bad: usize = self.errors.values().map(Vec::len).sum();
        println!("{what:<10} ok {:>5}  failed {:>4}", self.ok, bad);
        for (k, v) in &self.errors {
            println!("    [{:>4}] {k}   e.g. {}", v.len(), v[0]);
        }
    }
}

fn check(root: &Path) -> anyhow::Result<()> {
    let t0 = Instant::now();
    let mut idx = AssetIndex::build(walk(root));
    for p in idx.defs_files() {
        if let Ok(b) = std::fs::read(root.join(&p)) {
            idx.apply_defs(&sky_formats::luadefs::parse(&String::from_utf8_lossy(&b)));
        }
    }
    let (vs, fs, cs) = idx.shader_stage_count();
    println!(
        "index: {} files, {:.1} GB, fingerprint {}, {} shaders ({vs} vs / {fs} fs / {cs} cs), {} levels, {} meshes, {} textures ({:.1}s)",
        idx.file_count,
        idx.total_bytes as f64 / 1e9,
        idx.fingerprint,
        idx.shaders.len(),
        idx.levels.len(),
        idx.meshes.len(),
        idx.textures.len(),
        t0.elapsed().as_secs_f32()
    );
    let read = |p: &str| std::fs::read(root.join(p)).map_err(|e| sky_core::Error::io(e.to_string()));

    let mut refs = Tally::new();
    for s in &idx.shaders {
        for v in &s.variants {
            if let Some(p) = &v.reflection {
                refs.record(p, read(p).and_then(|b| ShaderRef::parse(&b)));
            }
        }
    }
    refs.report("ref");

    let mut tg = Tally::new();
    let mut bk = Tally::new();
    let mut referenced_meshes = std::collections::BTreeSet::new();
    let mut referenced_tex = std::collections::BTreeSet::new();
    for l in &idx.levels {
        if let Some(p) = &l.objects {
            if let Some(t) = tg.record(p, read(p).and_then(|b| Tgcl::parse(&b))) {
                for m in level::mesh_instances(&t) {
                    referenced_meshes.insert(m.resource.to_ascii_lowercase());
                    for prm in &m.params {
                        if let level::ParamValue::Texture(n) = &prm.value {
                            referenced_tex.insert(n.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        if let Some(p) = &l.baked {
            bk.record(p, read(p).and_then(|b| Baked::parse(&b)));
        }
    }
    tg.report("tgcl");
    bk.report("baked");

    let mut me = Tally::new();
    let mut failed_paths = std::collections::BTreeSet::new();
    for p in idx.meshes.values() {
        if me.record(p, read(p).and_then(|b| Mesh::parse(&b))).is_none() {
            failed_paths.insert(p.clone());
        }
    }
    me.report("mesh");
    let ref_failed: Vec<_> = referenced_meshes.iter().filter(|m| idx.mesh_path(m).map(|p| failed_paths.contains(p)).unwrap_or(false)).collect();
    println!("    level-referenced meshes that fail to parse: {} e.g. {:?}", ref_failed.len(), ref_failed.iter().take(8).collect::<Vec<_>>());

    let mut kt = Tally::new();
    let mut formats: BTreeMap<String, usize> = BTreeMap::new();
    for p in idx.textures.values() {
        if let Some(k) = kt.record(p, read(p).and_then(|b| Ktx::parse(&b))) {
            *formats.entry(format!("{}{}", k.format_name(), if k.is_cube() { " cube" } else { "" })).or_insert(0) += 1;
        }
    }
    kt.report("ktx");
    println!("    formats: {formats:?}");

    let missing_mesh: Vec<_> = referenced_meshes.iter().filter(|m| idx.mesh_path(m).is_none()).collect();
    let missing_tex: Vec<_> = referenced_tex.iter().filter(|m| !m.is_empty() && idx.texture_path(m).is_none()).collect();
    println!(
        "references: {} meshes ({} missing, e.g. {:?}), {} textures ({} missing, e.g. {:?})",
        referenced_meshes.len(),
        missing_mesh.len(),
        missing_mesh.iter().take(5).collect::<Vec<_>>(),
        referenced_tex.len(),
        missing_tex.len(),
        missing_tex.iter().take(8).collect::<Vec<_>>()
    );
    println!("total {:.1}s", t0.elapsed().as_secs_f32());
    Ok(())
}

fn dump_level(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let mut counts: Vec<_> = t.type_counts().into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    println!("{} objects, top types {:?}", t.objects.len(), &counts[..counts.len().min(12)]);
    let inst = level::mesh_instances(&t);
    let mats = level::materials(&t);
    println!("{} mesh instances, {} materials", inst.len(), mats.len());
    for m in mats.iter().take(20) {
        println!("  mat {:>3} {:<22} {:<14} custom={} base={:?}", m.material, m.name, m.shader, m.custom_shader, m.base_color);
    }
    if let Some(b) = &l.baked {
        let bk = Baked::parse(&std::fs::read(root.join(b))?)?;
        let tr = &bk.terrain;
        println!(
            "terrain v{}: {} verts, {} tris, {} chunks, bounds {:?}..{:?}",
            bk.version,
            tr.vertex_count,
            tr.indices.len() / 3,
            tr.chunks.len(),
            tr.bounds_min,
            tr.bounds_max
        );
        let mut used = BTreeMap::new();
        for v in tr.vertices.chunks_exact(36) {
            for k in 0..4 {
                if v[20 + k] > 0 {
                    *used.entry(v[16 + k]).or_insert(0usize) += 1;
                }
            }
        }
        println!("terrain material ids used: {used:?}");
    }
    Ok(())
}

/// Translate every official program (one variant) to GLSL ES 3.00 and, when
/// `glslangValidator` is on PATH, compile + link each pair as ES 300.
fn spirv_all(root: &Path, variant: Option<&str>, filter: Option<&str>) -> anyhow::Result<()> {
    let variant = variant.unwrap_or("13f");
    let idx = AssetIndex::build(walk(root));
    let out_dir = std::env::temp_dir().join("sky_glsl");
    std::fs::create_dir_all(&out_dir)?;
    let validator = which("glslangValidator");
    let mut ok = 0usize;
    let mut total = 0usize;
    let mut fails: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in &idx.shaders {
        if let Some(f) = filter {
            if !s.name.contains(f) {
                continue;
            }
        }
        let Some(v) = s.variants.iter().find(|v| v.key == variant) else { continue };
        let (Some(vs), Some(fs)) = (&v.vs, &v.fs) else { continue };
        total += 1;
        let refl = v.reflection.as_ref().and_then(|p| std::fs::read(root.join(p)).ok()).and_then(|b| ShaderRef::parse(&b).ok());
        let prog = match sky_spirv::translate_program(&std::fs::read(root.join(vs))?, &std::fs::read(root.join(fs))?, refl.as_ref()) {
            Ok(p) => p,
            Err(e) => {
                fails.entry(format!("translate: {}", e.message.chars().take(80).collect::<String>())).or_default().push(s.name.clone());
                continue;
            }
        };
        let vp = out_dir.join(format!("{}.vert", s.name));
        let fp = out_dir.join(format!("{}.frag", s.name));
        std::fs::write(&vp, &prog.vs.source)?;
        std::fs::write(&fp, &prog.fs.source)?;
        if let Some(val) = &validator {
            let o = std::process::Command::new(val).arg("-l").arg(&vp).arg(&fp).output()?;
            if o.status.success() {
                ok += 1;
            } else {
                let text = String::from_utf8_lossy(&o.stdout).to_string();
                let first = text.lines().find(|l| l.contains("ERROR")).unwrap_or("?").to_string();
                let key: String = first.split(':').skip(3).collect::<Vec<_>>().join(":").chars().take(90).collect();
                fails.entry(format!("glsl: {key}")).or_default().push(s.name.clone());
            }
        } else {
            ok += 1;
        }
    }
    println!("{ok}/{total} programs ({variant}) translated{} → {}", if validator.is_some() { " and validated as GLSL ES 3.00" } else { "" }, out_dir.display());
    for (k, v) in &fails {
        println!("  [{:>3}] {k}
        e.g. {}", v.len(), v.iter().take(5).cloned().collect::<Vec<_>>().join(", "));
    }
    Ok(())
}

fn which(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(format!("{exe}.exe"))).find(|p| p.is_file())
}

/// Find mesh instances whose resource contains `needle` (optionally in one
/// level) and print event membership plus the chain of objects referencing them.
fn find_mesh(root: &Path, needle: &str, only: Option<&str>) -> anyhow::Result<()> {
    use sky_formats::tgcl::Value;
    let idx = AssetIndex::build(walk(root));
    let needle = needle.to_ascii_lowercase();
    for l in &idx.levels {
        if only.map(|o| !l.name.eq_ignore_ascii_case(o)).unwrap_or(false) {
            continue;
        }
        let Some(obj) = &l.objects else { continue };
        let Ok(t) = Tgcl::parse(&std::fs::read(root.join(obj))?) else { continue };
        let mats = level::materials(&t);
        let mut inst = level::mesh_instances(&t);
        inst.extend(level::beamo_instances(&t, &mats));
        let hits: Vec<_> = inst.iter().filter(|i| i.resource.to_ascii_lowercase().contains(&needle) || i.name.to_ascii_lowercase().contains(&needle)).collect();
        if hits.is_empty() {
            continue;
        }
        let (names, member) = level::event_membership(&t);
        let n = t.objects.len() as u32;
        let mut incoming: std::collections::HashMap<u32, Vec<u32>> = Default::default();
        for (i, o) in t.objects.iter().enumerate() {
            for v in &o.values {
                match v {
                    Value::Ref(r) if *r < n => incoming.entry(*r).or_default().push(i as u32),
                    Value::Refs(rs) => rs.iter().filter(|r| **r < n).for_each(|r| incoming.entry(*r).or_default().push(i as u32)),
                    _ => {}
                }
            }
        }
        let desc = |i: u32| format!("{}:{}#{}", t.types[t.objects[i as usize].ty as usize].name, t.objects[i as usize].name, i);
        println!("== {} ({} hits)", l.name, hits.len());
        for h in hits.iter().take(12) {
            let ev: Vec<&str> = member.get(&h.object).map(|v| v.iter().map(|&e| names[e as usize].as_str()).collect()).unwrap_or_default();
            println!("  {} res={} shader={} enabled={} events={:?}", desc(h.object), h.resource, h.shader, h.enabled, ev);
            // incoming chain, breadth 4, depth 4
            let mut frontier = vec![h.object];
            for d in 0..4 {
                let mut next = Vec::new();
                for &f in &frontier {
                    for &src in incoming.get(&f).map(|v| v.as_slice()).unwrap_or(&[]).iter().take(4) {
                        println!("    {}<- {} (via {})", "  ".repeat(d), desc(src), desc(f));
                        next.push(src);
                    }
                }
                frontier = next;
                if frontier.is_empty() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn dump_obj(root: &Path, name: &str, ids: Vec<u32>) -> anyhow::Result<()> {
    use sky_formats::tgcl::Value;
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    for id in ids {
        let o = &t.objects[id as usize];
        let ty = &t.types[o.ty as usize];
        println!("#{} {}:{}", id, ty.name, o.name);
        for (f, v) in ty.fields.iter().zip(&o.values) {
            let s = match v {
                Value::Ref(r) => format!("-> #{} {}:{}", r, t.objects.get(*r as usize).map(|x| t.types[x.ty as usize].name.as_str()).unwrap_or("?"), t.objects.get(*r as usize).map(|x| x.name.as_str()).unwrap_or("")),
                Value::Refs(rs) => format!("-> {:?}", rs.iter().take(40).map(|r| format!("#{} {}", r, t.objects.get(*r as usize).map(|x| t.types[x.ty as usize].name.as_str()).unwrap_or("?"))).collect::<Vec<_>>()),
                Value::Str(s) => format!("{s:?}"),
                Value::Pod(b) if b.len() <= 16 => format!("{b:?}"),
                other => { let d = format!("{other:?}"); d.chars().take(160).collect() }
            };
            println!("   {} = {}", f.name, s);
        }
    }
    Ok(())
}

fn list_disabled(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let (_, member) = level::event_membership(&t);
    let inst = level::mesh_instances(&t);
    let mut by: BTreeMap<(bool, bool, String), usize> = BTreeMap::new();
    for i in &inst {
        *by.entry((i.enabled, member.contains_key(&i.object), i.resource.clone())).or_default() += 1;
    }
    let mut tot: BTreeMap<(bool, bool), usize> = BTreeMap::new();
    for ((e, m, r), n) in &by {
        *tot.entry((*e, *m)).or_default() += n;
        if !*e && !*m {
            println!("  disabled, no event: {r} x{n}");
        }
    }
    println!("(enabled, in_event) -> count: {tot:?}");
    Ok(())
}

fn explore_lod0(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let data = std::fs::read(root.join(l.baked.as_ref().unwrap()))?;
    let bk = Baked::parse(&data)?;
    let c = bk.chunks.iter().find(|c| c.tag == "LOD0").unwrap();
    let src = &data[c.offset as usize..(c.offset + c.size) as usize];
    let d = sky_formats::lz4::decompress_block_max(src, 12 << 20)?;
    println!("LOD0 {} -> {} bytes", src.len(), d.len());
    std::fs::write(std::env::temp_dir().join(format!("{name}.lod0")), &d)?;
    let t0 = Instant::now();
    match sky_formats::clouds::CloudGrid::from_baked(&data)? {
        None => println!("no clouds"),
        Some(g) => {
            let t = g.build()?;
            let nz = |v: &[u8]| v.iter().filter(|&&b| b != 0).count();
            println!(
                "clouds: min_bin {:?} dims {:?} bins {} res {}/{} atlas {} scale {} built in {:?}",
                t.min_bin, t.dims, g.coords.len(), t.dist_res, t.amb_res, t.atlas, t.density_scale, t0.elapsed()
            );
            println!("  dist {:?} nonzero {}/{}  amb {:?} amb2 nonzero {}", t.dist_size, nz(&t.dist), t.dist.len(), t.amb_size, nz(&t.amb2));
            println!("  binMinWorld {:?} range {:?} voxelScales {:?}", t.bin_min_world(), t.bin_range_world(), t.voxel_scales());
            let mut h: Vec<u16> = t.sparse_dist.clone();
            h.sort();
            println!("  sparse_dist half bits min {:#x} median {:#x} max {:#x}", h[0], h[h.len() / 2], h[h.len() - 1]);
            println!("  dist sample {:?}  amb0 sample {:?}", &t.dist[..16], &t.amb0[..16]);
            let mut hist = [0usize; 8];
            for &v in &t.dist {
                hist[(v / 32) as usize] += 1;
            }
            println!("  dist histogram /32: {hist:?}  (127: {}, 128: {}, 255: {})", t.dist.iter().filter(|&&v| v == 127).count(), t.dist.iter().filter(|&&v| v == 128).count(), t.dist.iter().filter(|&&v| v == 255).count());
        }
    }
    Ok(())
}

fn level_shaders(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let mats = level::materials(&t);
    let mut inst = level::mesh_instances(&t);
    inst.extend(level::beamo_instances(&t, &mats));
    let mut by: BTreeMap<String, (usize, BTreeMap<String, usize>)> = BTreeMap::new();
    for i in &inst {
        let cloud = t.view(i.object).and_then(|o| o.bool("isCloud")).unwrap_or(false);
        let e = by.entry(format!("{}{}", i.shader, if cloud { " [isCloud]" } else { "" })).or_default();
        e.0 += 1;
        *e.1.entry(i.resource.clone()).or_default() += 1;
    }
    for (s, (n, r)) in by {
        let top: Vec<String> = r.iter().take(6).map(|(k, v)| format!("{k}×{v}")).collect();
        println!("{n:>5} {s:<28} {}", top.join(" "));
    }
    Ok(())
}
