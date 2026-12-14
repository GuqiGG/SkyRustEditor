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
        Some("params") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).unwrap();
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            // Object index, or a shader name (all instances using that shader).
            let by_shader = args[4].parse::<u32>().is_err();
            let want: u32 = args[4].parse().unwrap_or(u32::MAX);
            let mats = level::materials(&t);
            let mut inst = level::mesh_instances(&t);
            inst.extend(level::beamo_instances(&t, &mats));
            for i in inst.iter().filter(|i| if by_shader { i.shader == args[4] } else { i.object == want }) {
                println!("{} {} render={} pos=({:.1},{:.1},{:.1})", i.resource, i.shader, i.render, i.transform[12], i.transform[13], i.transform[14]);
                for p in &i.params {
                    println!("  {} = {:?}", p.uniform, p.value);
                }
            }
            Ok(())
        }
        Some("mats") => {
            // Terrain / level materials of a level: id, name, shader, base colour, params.
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).unwrap();
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            for m in level::materials(&t) {
                println!("{:3} {} shader={} custom={} base={:?}", m.material, m.name, m.shader, m.custom_shader, m.base_color);
                for p in &m.params {
                    println!("      {} = {:?}", p.uniform, p.value);
                }
            }
            Ok(())
        }
        Some("uv") => {
            // LOD0 UV ranges of a mesh: 16 bytes/vertex = 8 halfs (uv0.xyzw, uv1.xyzw).
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let p = idx.mesh_path(&args[3]).ok_or_else(|| anyhow::anyhow!("no mesh"))?;
            let m = sky_formats::mesh::Mesh::parse(&std::fs::read(root.join(p))?)?;
            let l = &m.lods[0];
            let h = |b: &[u8]| -> f32 {
                let v = u16::from_le_bytes([b[0], b[1]]);
                let (s, e, f) = ((v >> 15) as i32, ((v >> 10) & 31) as i32, (v & 1023) as f32);
                let x = if e == 0 { f / 1024.0 * 2f32.powi(-14) } else { (1.0 + f / 1024.0) * 2f32.powi(e - 15) };
                if s == 1 { -x } else { x }
            };
            let mut lo = [f32::MAX; 8];
            let mut hi = [f32::MIN; 8];
            let mut distinct: Vec<std::collections::BTreeSet<i32>> = vec![Default::default(); 8];
            for v in 0..l.vertex_count as usize {
                for k in 0..8 {
                    let x = h(&l.uvs[v * 16 + k * 2..]);
                    lo[k] = lo[k].min(x);
                    hi[k] = hi[k].max(x);
                    distinct[k].insert((x * 1000.0) as i32);
                }
            }
            println!("verts {} uv bytes {}", l.vertex_count, l.uvs.len());
            for k in 0..8 {
                println!("  half{k}: {:.4} .. {:.4} ({} distinct)", lo[k], hi[k], distinct[k].len());
            }
            Ok(())
        }
        Some("birdpath") => {
            // Root-motion direction vs head direction of a skinned clip (model space).
            use glam::{Mat4, Quat, Vec3};
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let p = idx.mesh_path(&args[3]).ok_or_else(|| anyhow::anyhow!("no mesh"))?;
            let m = sky_formats::mesh::Mesh::parse(&std::fs::read(root.join(p))?)?;
            let sk = m.skeleton.as_ref().ok_or_else(|| anyhow::anyhow!("no skeleton"))?;
            let names: Vec<String> = sk.bones.iter().map(|b| b.name.clone()).collect();
            println!("bones: {:?}", names);
            let trs = |t: &sky_formats::mesh::Trs| Mat4::from_scale_rotation_translation(Vec3::from(t.s), Quat::from_array(t.q), Vec3::from(t.t));
            let global = |pose: &[sky_formats::mesh::Trs], i: usize| -> Mat4 {
                let mut m = trs(&pose[i]);
                let mut j = sk.bones[i].parent;
                while j >= 0 { m = trs(&pose[j as usize]) * m; j = sk.bones[j as usize].parent; }
                m
            };
            let head = names.iter().position(|n| n.to_ascii_lowercase().contains(args.get(4).map(String::as_str).unwrap_or("head"))).unwrap_or(sk.bones.len() - 1);
            let rootb = sk.bones.iter().position(|b| b.parent < 0).unwrap_or(0);
            println!("root {} head {} frames {}", names[rootb], names[head], sk.frames.len());
            let n = sk.frames.len();
            for f in (0..n).step_by((n / 12).max(1)) {
                let g = sk.frames[f].as_slice();
                let r = global(g, rootb).w_axis.truncate();
                let h = global(g, head).w_axis.truncate();
                let r2 = global(sk.frames[(f + 1).min(n - 1)].as_slice(), rootb).w_axis.truncate();
                let v = r2 - r;
                let d = (h - r).normalize_or_zero();
                println!("f{f:4} root ({:7.2},{:7.2},{:7.2}) vel ({:6.3},{:6.3},{:6.3}) headdir ({:5.2},{:5.2},{:5.2}) cos {:5.2}", r.x, r.y, r.z, v.x, v.y, v.z, d.x, d.y, d.z, v.normalize_or_zero().dot(d));
            }
            Ok(())
        }
        Some("anim") => anim_coverage(&resolve(&args[2])?),
        Some("skinstats") => skin_stats(&resolve(&args[2])?, &args[3]),
        Some("animlist") => anim_list(&resolve(&args[2])?, &args[3]),
        Some("skin") => skin_check(&resolve(&args[2])?, &args[3]),
        Some("meshlight") => probe_mesh_light(&resolve(&args[2])?, &args[3]),
        Some("shaders") => level_shaders(&resolve(&args[2])?, &args[3]),
        Some("env") => dump_env(&resolve(&args[2])?, &args[3]),
        Some("type") => dump_type(&resolve(&args[2])?, &args[3], &args[4]),
        // meshinfo <file.mesh>: LOD levels with switch distance, vertex and triangle counts.
        Some("meshinfo") => {
            let m = sky_formats::mesh::Mesh::parse(&std::fs::read(&args[2])?)?;
            println!("{} skinned={} lods={}", m.name, m.skinned, m.lods.len());
            for (i, l) in m.lods.iter().enumerate() {
                println!("  LOD{i}: distance {} verts {} tris {}", l.distance, l.vertex_count, l.indices.len() / 3);
                for v in l.positions.chunks_exact(16).take(6) { println!("    color bytes {:?}", &v[12..16]); }
            }
            Ok(())
        }
        // field <assets> <level> <fieldName>: which object types carry this field, and how many objects.
        Some("motes") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).ok_or_else(|| anyhow::anyhow!("no level"))?;
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            for o in t.objects_of("SpawnMotes") {
                let m = o.floats::<16>("transform").unwrap_or([0.0; 16]);
                println!("auto={:?} n={:?} pos=({:.1},{:.1},{:.1})", o.bool("autoStart"), o.u32("number"), m[12], m[13], m[14]);
            }
            Ok(())
        }
        Some("patches") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).ok_or_else(|| anyhow::anyhow!("no level"))?;
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            for o in t.objects_of("FlowerPatch") {
                println!("grow={:?} myst={:?} en={:?} pos={:?} scale={:?} type={:?} shape={:?} density={:?} mat={:?} size={:?}-{:?} h={:?}-{:?} cmin={:?}",
                    o.f32("growPercentage"), o.bool("mysticalSpherePatch"), o.bool("enabled"), o.floats::<4>("pos"), o.floats::<4>("scale"), o.u32("type"), o.u32("shape"), o.f32("density"),
                    o.pod("material").and_then(|m| m.first().copied()), o.f32("sizeMin"), o.f32("sizeMax"),
                    o.f32("heightMin"), o.f32("heightMax"), o.floats::<4>("colorMin"));
            }
            Ok(())
        }
        Some("field") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).ok_or_else(|| anyhow::anyhow!("no level"))?;
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            for ty in &t.types {
                if ty.fields.iter().any(|f| f.name == args[4]) {
                    println!("{} ({} objects): {}", ty.name, t.objects_of(&ty.name).count(),
                        ty.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", "));
                }
            }
            Ok(())
        }
        Some("types") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).unwrap();
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            let mut c: Vec<_> = t.type_counts().into_iter().collect();
            c.sort();
            for (k, n) in c {
                println!("{n:>6} {k}");
            }
            Ok(())
        }
        Some("water") => {
            let root = resolve(&args[2])?;
            let idx = AssetIndex::build(walk(&root));
            let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(&args[3])).unwrap();
            let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
            for o in t.objects_of("Water") {
                let m = o.floats::<16>("transform").unwrap_or([0.0; 16]);
                let ty = o.pod("waterType").map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
                println!(
                    "#{} type={} maxDepth={:?} render={:?} enabled={:?}
   X=({:.2},{:.2},{:.2}) Y=({:.2},{:.2},{:.2}) Z=({:.2},{:.2},{:.2}) T=({:.2},{:.2},{:.2})",
                    o.index, ty, o.floats::<1>("maxDepth"), o.bool("renderSurface"), o.bool("enabled"),
                    m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14]
                );
            }
            Ok(())
        }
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
        if *e && !*m && std::env::var("SHOW_ENABLED").is_ok() {
            println!("  ENABLED, no event: {r} x{n}");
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

/// Every environment object of a level with its placement and key colours.
fn dump_env(root: &Path, name: &str) -> anyhow::Result<()> {
    use sky_formats::tgcl::{value_f32s, Value};
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    for ty in ["SetEnvDefault", "EnvNode", "EnvProp", "EnvironmentBRoll"] {
        for o in t.objects_of(ty) {
            let f1 = |n: &str| o.floats::<1>(n).map(|v| v[0]).unwrap_or(f32::NAN);
            let sc = o.floats::<3>("scale").unwrap_or([0.0; 3]);
            let tr = o.floats::<16>("transform").unwrap_or([0.0; 16]);
            let top = o.floats::<3>("tintTop").unwrap_or([0.0; 3]);
            let lay = o.pod("layer").map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
            println!(
                "{ty:<14} #{:<5} en={:?} layer={} falloff={} pos=({:.0},{:.0},{:.0}) scale=({:.0},{:.0},{:.0}) sunY={} sunInt={} exp={} tintTop={:.2?}",
                o.index, o.bool("enabled"), lay, f1("falloff"), tr[12], tr[13], tr[14], sc[0], sc[1], sc[2], f1("sunAngleY"), f1("sunInt"), f1("exposure"), top
            );
            if std::env::var("ENV_FULL").is_err() {
                continue;
            }
            let def = &t.types[o.obj.ty as usize];
            for (f, v) in def.fields.iter().zip(&o.obj.values) {
                let keep = ["enabled", "name", "transform", "scale", "falloff", "layer", "hull", "priority", "tintTop", "tintMidMid", "tintBot", "sunColor", "sunInt", "sunAngleY", "sunAngleXZ", "grassTint", "atmosphereDensity", "fogDensity", "exposure"];
                if !keep.contains(&f.name.as_str()) {
                    continue;
                }
                let txt = match v {
                    Value::Pod(_) => format!("{:?}", value_f32s(v)),
                    Value::Str(s) => format!("{s:?}"),
                    Value::Ref(r) => format!("-> #{r}"),
                    other => format!("{other:?}").chars().take(80).collect(),
                };
                println!("   {} = {}", f.name, txt);
            }
        }
    }
    Ok(())
}

/// Every object of one type with all its fields.
fn dump_type(root: &Path, name: &str, ty: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let ids: Vec<u32> = t.objects_of(ty).map(|o| o.index).collect();
    drop(t);
    dump_obj(root, name, ids)
}

/// LOD0 per-mesh baked light entries next to the matching .mesh LODs.
fn probe_mesh_light(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level {name}"))?;
    let data = std::fs::read(root.join(l.baked.as_ref().unwrap()))?;
    let bk = Baked::parse(&data)?;
    let c = bk.chunks.iter().find(|c| c.tag == "LOD0").unwrap();
    let d = sky_formats::lz4::decompress_block_max(&data[c.offset as usize..(c.offset + c.size) as usize], 12 << 20)?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let mats = level::materials(&t);
    let mut inst = level::mesh_instances(&t);
    inst.extend(level::beamo_instances(&t, &mats));
    let by_guid: BTreeMap<u32, &level::MeshInstance> = inst.iter().filter_map(|i| t.view(i.object).and_then(|o| o.u32("bstGuid")).map(|g| (g, i))).collect();
    let mut o = 0usize;
    let u32_ = |d: &[u8], o: &mut usize| { let v = u32::from_le_bytes(d[*o..*o + 4].try_into().unwrap()); *o += 4; v };
    let n = u32_(&d, &mut o);
    println!("{n} entries");
    let limit: usize = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
    for e in 0..n {
        let len = u32_(&d, &mut o) as usize;
        let nm = String::from_utf8_lossy(&d[o..o + len]).to_string();
        o += len;
        let guid = u32_(&d, &mut o);
        let parts = u32_(&d, &mut o);
        let shared = d[o] != 0;
        o += 1;
        let mut desc = Vec::new();
        let mut last_light: Vec<u8> = Vec::new();
        for _ in 0..parts {
            let verts = u32_(&d, &mut o) as usize;
            let fb = u32_(&d, &mut o) as usize;
            let lb = if shared { 12 } else { verts * 12 };
            last_light = d[o..o + lb].to_vec();
            if std::env::var("DUMP").map(|v| nm.contains(&v)).unwrap_or(false) {
                let l = &d[o..o + lb];
                let n = (l.len() / 12) as f64;
                let mut sum = [0f64; 12];
                let mut zero_a = 0;
                for s in l.chunks_exact(12) {
                    for k in 0..12 { sum[k] += s[k] as f64; }
                    if s[3] == 0 { zero_a += 1; }
                }
                println!("DUMP {nm} verts {} mean {:?} a==0: {zero_a}", l.len() / 12, sum.map(|v| (v / n * 10.0).round() / 10.0));
                println!("  first {:?}", &l[..l.len().min(48)]);
            }
            let face = &d[o + lb..o + lb + fb];
            desc.push(format!("v{verts} f{fb} first{:?}", &face[..face.len().min(16)]));
            o += lb + fb;
        }
        if (e as usize) < limit {
            let i = by_guid.get(&guid);
            let mesh = i.and_then(|i| idx.mesh_path(&i.resource)).and_then(|p| std::fs::read(root.join(p)).ok()).and_then(|b| sky_formats::mesh::Mesh::parse(&b).ok());
            let lods: Vec<String> = mesh.as_ref().map(|m| m.lods.iter().map(|l| format!("v{} i{}", l.vertex_count, l.indices.len())).collect()).unwrap_or_default();
            let weld = mesh.as_ref().map(|m| {
                let l = &m.lods[0];
                let (mut a, mut b, mut c) = (std::collections::HashSet::new(), std::collections::HashSet::new(), std::collections::HashSet::new());
                for v in 0..l.vertex_count as usize {
                    let p = &l.positions[v * 16..v * 16 + 12];
                    let nrm = &l.normals[v * 4..v * 4 + 3];
                    let uv = &l.uvs[v * 16..v * 16 + 4];
                    a.insert(p.to_vec());
                    b.insert([p, nrm].concat());
                    c.insert([p, uv].concat());
                }
                let used: std::collections::HashSet<u32> = l.indices.iter().copied().collect();
                // Order test: map mesh vertices to welded ids by first occurrence in
                // vertex order vs in index order; smoother light across triangles wins.
                let key = |v: usize| [&l.positions[v * 16..v * 16 + 12], &l.normals[v * 4..v * 4 + 3]].concat();
                let score = |order: &mut dyn Iterator<Item = usize>| -> f64 {
                    let mut ids = std::collections::HashMap::new();
                    let mut map = vec![0usize; l.vertex_count as usize];
                    for v in order {
                        let n = ids.len();
                        map[v] = *ids.entry(key(v)).or_insert(n);
                    }
                    if ids.len() * 12 != last_light.len() { return -1.0; }
                    let mut acc = 0.0; let mut cnt = 0.0;
                    for t in l.indices.chunks_exact(3) {
                        for (x, y) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                            let (p, q) = (map[x as usize] * 12, map[y as usize] * 12);
                            for k in 0..12 { acc += (last_light[p + k] as f64 - last_light[q + k] as f64).abs(); }
                            cnt += 12.0;
                        }
                    }
                    acc / cnt
                };
                let s_vert = score(&mut (0..l.vertex_count as usize));
                let s_idx = score(&mut l.indices.iter().map(|&i| i as usize));
                (a.len(), b.len(), c.len(), used.len(), s_vert, s_idx)
            });
            println!("{nm} guid={guid} res={:?} shared={shared} parts: {:?}
   mesh lods {:?} weld(pos,pos+n,pos+uv,used)={:?}", i.map(|i| &i.resource), desc, lods, weld);
        }
    }
    println!("end {o} / {}", d.len());
    Ok(())
}

/// Count meshes whose skeleton has an embedded clip (skeletal animation coverage).
#[allow(dead_code)]
fn anim_coverage(root: &Path) -> anyhow::Result<()> {
    let (mut skinned, mut with_skel, mut with_clip) = (0, 0, 0);
    let mut fails = Vec::new();
    for p in walk(root).into_iter().map(|e| e.path).filter(|p| p.ends_with(".mesh")) {
        let Ok(b) = std::fs::read(root.join(&p)) else { continue };
        let Ok(m) = sky_formats::mesh::Mesh::parse(&b) else { continue };
        if !m.skinned { continue; }
        skinned += 1;
        match &m.skeleton {
            Some(s) => {
                with_skel += 1;
                if !s.frames.is_empty() { with_clip += 1; } else if fails.len() < 12 { fails.push(p.clone()); }
                if s.clip_trailing != 0 && fails.len() < 40 { fails.push(format!("{p} (trailing {} B)", s.clip_trailing)); }
            }
            None => if fails.len() < 12 { fails.push(format!("{p} (no skeleton)")); },
        }
    }
    println!("skinned {skinned}, skeleton {with_skel}, clip {with_clip}");
    for f in fails { println!("  {f}"); }
    Ok(())
}

/// Skin LOD0 at frame 0 under a few conventions and report vertex displacement.
#[allow(dead_code)]
fn skin_check(root: &Path, mesh: &str) -> anyhow::Result<()> {
    use glam::{Mat4, Quat, Vec3};
    let idx = AssetIndex::build(walk(root));
    let p = idx.mesh_path(mesh).ok_or_else(|| anyhow::anyhow!("no mesh"))?;
    let m = sky_formats::mesh::Mesh::parse(&std::fs::read(root.join(p))?)?;
    let sk = m.skeleton.as_ref().ok_or_else(|| anyhow::anyhow!("no skeleton"))?;
    let l = &m.lods[0];
    let nb = sk.bones.len();
    let mx = l.skin.chunks_exact(8).map(|s| *s[..4].iter().max().unwrap()).max().unwrap_or(0);
    println!("{} verts {} bones {} frames {} max bone idx {}", mesh, l.vertex_count, nb, sk.frames.len(), mx);
    let root = sk.bones.iter().position(|b| b.parent < 0).unwrap_or(0);
    let r0 = &sk.rest[root];
    let fix = if std::env::var("NOFIX").is_ok() { Mat4::IDENTITY } else { (Mat4::from_scale_rotation_translation(Vec3::from(r0.s), Quat::from_array(r0.q), Vec3::from(r0.t)) * Mat4::from_cols_array(&sk.bones[root].inv_bind)).inverse() };
    // Is rest × inv_bind the same matrix for every bone (a pure global offset)?
    {
        let mut g = vec![Mat4::IDENTITY; nb];
        let mut c0 = None; let mut dev = 0f32;
        for b in 0..nb {
            let t = &sk.rest[b];
            let local = Mat4::from_scale_rotation_translation(Vec3::from(t.s), Quat::from_array(t.q), Vec3::from(t.t));
            let par = sk.bones[b].parent;
            g[b] = if par >= 0 { g[par as usize] * local } else { local };
            let c = g[b] * Mat4::from_cols_array(&sk.bones[b].inv_bind);
            match c0 { None => c0 = Some(c), Some(c0) => dev = dev.max((c - c0).to_cols_array().iter().map(|v| v.abs()).fold(0.0, f32::max)) }
        }
        println!("  rest×inv_bind deviation across bones: {dev:.3}");
    }
    let pose = |pose: &Vec<sky_formats::mesh::Trs>, inv_t: bool| -> Vec<Mat4> {
        let mut g = vec![Mat4::IDENTITY; nb];
        let mut pal = vec![Mat4::IDENTITY; nb];
        for b in 0..nb {
            let t = &pose[b];
            let local = Mat4::from_scale_rotation_translation(Vec3::from(t.s), Quat::from_array(t.q), Vec3::from(t.t));
            let par = sk.bones[b].parent;
            g[b] = if par >= 0 { g[par as usize] * local } else { local };
            let ib = Mat4::from_cols_array(&sk.bones[b].inv_bind);
            pal[b] = fix * g[b] * if inv_t { ib.transpose() } else { ib };
        }
        pal
    };
    let pos_of = |v: usize| Vec3::new(
        f32::from_le_bytes(l.positions[v * 16..v * 16 + 4].try_into().unwrap()),
        f32::from_le_bytes(l.positions[v * 16 + 4..v * 16 + 8].try_into().unwrap()),
        f32::from_le_bytes(l.positions[v * 16 + 8..v * 16 + 12].try_into().unwrap()),
    );
    {
        let all: Vec<Vec3> = (0..l.vertex_count as usize).map(|v| pos_of(v)).collect();
        let ext = all.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
        println!("  bind extent {:?} min {:?}", (ext.1 - ext.0).to_array().map(|v| v.round()), ext.0.to_array().map(|v| v.round()));
        // which bone has the largest bind→skinned displacement at frame 0
        let pal = pose(&sk.frames[0], false);
        let mut worst = vec![0f32; nb];
        for v in 0..l.vertex_count as usize {
            let s = &l.skin[v * 8..v * 8 + 8];
            for j in 0..4 {
                if s[4 + j] == 0 || s[j] == 0 { continue; }
                let b = s[j] as usize - 1;
                let d = (pal[b].transform_point3(pos_of(v)) - pos_of(v)).length();
                worst[b] = worst[b].max(d);
            }
        }
        println!("  max displacement per bone (frame 0): {:?}", worst.iter().map(|v| v.round()).collect::<Vec<_>>());
        for b in 0..nb.min(6) {
            println!("   bone {b} rest {:?} frame0 {:?}", sk.rest[b], sk.frames[0][b]);
        }
    }
    for fi in [0usize, sk.frames.len() / 4, sk.frames.len() / 2, sk.frames.len() * 3 / 4] {
        for one_based in [true] {
            let pal = pose(&sk.frames[fi], false);
            let skinned: Vec<Vec3> = (0..l.vertex_count as usize).map(|v| {
                let pp = pos_of(v);
                let s = &l.skin[v * 8..v * 8 + 8];
                let (mut sp, mut ws) = (Vec3::ZERO, 0.0);
                for j in 0..4 {
                    let w = s[4 + j] as f32 / 255.0;
                    if w <= 0.0 { continue; }
                    let bi = s[j] as usize;
                    let m = if one_based { if bi == 0 { Mat4::IDENTITY } else { pal[(bi - 1).min(nb - 1)] } } else { pal[bi.min(nb - 1)] };
                    sp += m.transform_point3(pp) * w; ws += w;
                }
                if ws > 0.0 { sp / ws } else { pp }
            }).collect();
            let (mut st, mut n) = (0.0f32, 0);
            for t in l.indices.chunks_exact(3) {
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let e0 = (pos_of(a as usize) - pos_of(b as usize)).length();
                    if e0 < 1e-4 { continue; }
                    let e1 = (skinned[a as usize] - skinned[b as usize]).length();
                    st += (e1 / e0 - 1.0).abs(); n += 1;
                }
            }
            let ext = skinned.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
            println!("  frame {fi}: mean edge stretch {:.3}, skinned extent {:?}", st / n.max(1) as f32, (ext.1 - ext.0).to_array().map(|v| v.round()));
        }
    }
    Ok(())
}

/// Animated (skeleton + clip) meshes used by a level, with a frame-to-frame smoothness check.
#[allow(dead_code)]
fn anim_list(root: &Path, name: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let l = idx.levels.iter().find(|l| l.name.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow::anyhow!("no level"))?;
    let t = Tgcl::parse(&std::fs::read(root.join(l.objects.as_ref().unwrap()))?)?;
    let mats = level::materials(&t);
    let mut inst = level::mesh_instances(&t);
    inst.extend(level::beamo_instances(&t, &mats));
    let mut seen = std::collections::BTreeMap::new();
    for i in &inst { *seen.entry(i.resource.clone()).or_insert(0) += 1; }
    for (res, n) in seen {
        let Some(p) = idx.mesh_path(&res) else { continue };
        let Ok(m) = sky_formats::mesh::Mesh::parse(&std::fs::read(root.join(p))?) else { continue };
        let Some(sk) = &m.skeleton else { continue };
        // largest rotation change between consecutive frames (degrees)
        let mut worst = 0f32;
        for f in 1..sk.frames.len() {
            for b in 0..sk.bones.len() {
                let (a, c) = (sk.frames[f - 1][b].q, sk.frames[f][b].q);
                let d = (a[0] * c[0] + a[1] * c[1] + a[2] * c[2] + a[3] * c[3]).abs().min(1.0);
                worst = worst.max(2.0 * d.acos().to_degrees());
            }
        }
        println!("{n:>3}× {res}: {} bones, {} frames @ {} fps, max step {:.1}°", sk.bones.len(), sk.frames.len(), sk.fps, worst);
    }
    Ok(())
}

/// Skin weight statistics: vertices using bone index 0, with zero weight sum, max index.
#[allow(dead_code)]
fn skin_stats(root: &Path, mesh: &str) -> anyhow::Result<()> {
    let idx = AssetIndex::build(walk(root));
    let p = idx.mesh_path(mesh).ok_or_else(|| anyhow::anyhow!("no mesh"))?;
    let m = sky_formats::mesh::Mesh::parse(&std::fs::read(root.join(p))?)?;
    let l = &m.lods[0];
    let nb = m.skeleton.as_ref().map(|s| s.bones.len()).unwrap_or(0);
    let (mut zero_idx_w, mut zero_sum, mut over) = (0, 0, 0);
    let mut hist = std::collections::BTreeMap::new();
    for s in l.skin.chunks_exact(8) {
        let ws: u32 = s[4..].iter().map(|&w| w as u32).sum();
        if ws == 0 { zero_sum += 1; }
        for j in 0..4 {
            if s[4 + j] > 0 {
                *hist.entry(s[j]).or_insert(0) += 1;
                if s[j] == 0 { zero_idx_w += 1; }
                if s[j] as usize > nb { over += 1; }
            }
        }
    }
    println!("{mesh}: verts {} bones {nb} | weighted refs to index 0: {zero_idx_w} | zero-weight verts: {zero_sum} | index > bones: {over}", l.vertex_count);
    println!("  index histogram (weighted): {:?}", hist.iter().take(12).collect::<Vec<_>>());
    Ok(())
}
