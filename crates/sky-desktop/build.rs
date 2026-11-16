//! Embed everything under `web/` into the executable.
use std::{env, fs, path::Path};

fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, root, out);
        } else {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let abs = p.canonicalize().unwrap().to_string_lossy().replace('\\', "/");
            let abs = abs.trim_start_matches("//?/").to_string();
            out.push((rel, abs));
        }
    }
}

fn main() {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
    let mut files = Vec::new();
    walk(&web, &web, &mut files);
    files.sort();
    let mut src = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        src += &format!("    ({rel:?}, include_bytes!({abs:?})),\n");
    }
    src += "];\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("web_files.rs"), src).unwrap();
    println!("cargo:rerun-if-changed=../../web");
    println!("cargo:rerun-if-changed=../../web/pkg");
}
