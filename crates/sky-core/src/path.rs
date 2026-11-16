//! Asset paths are always stored relative to the `assets` root, with `/`
//! separators and original casing. Lookups are case-insensitive because the
//! game data is authored on case-insensitive file systems.

/// Normalise separators and strip leading `./` and `/`.
pub fn normalize(p: &str) -> String {
    let s = p.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in s.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    parts.join("/")
}

/// Key used for case-insensitive maps.
pub fn key(p: &str) -> String {
    normalize(p).to_ascii_lowercase()
}

pub fn file_name(p: &str) -> &str {
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

pub fn parent(p: &str) -> &str {
    match p.rfind(['/', '\\']) {
        Some(i) => &p[..i],
        None => "",
    }
}

/// File name without the *first* dot suffix: `Foo-13f.win.vs.spv` → `Foo-13f`.
pub fn stem_all(p: &str) -> &str {
    let f = file_name(p);
    match f.find('.') {
        Some(i) => &f[..i],
        None => f,
    }
}

pub fn extension(p: &str) -> &str {
    let f = file_name(p);
    match f.rfind('.') {
        Some(i) => &f[i + 1..],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn norm() {
        assert_eq!(normalize(".\\a\\b/../c//d"), "a/c/d");
        assert_eq!(stem_all("x/Foo-13f.win.vs.spv"), "Foo-13f");
        assert_eq!(extension("a/b.mesh"), "mesh");
    }
}
