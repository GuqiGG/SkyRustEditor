//! Resource definition files (`initial/Data/Resources/*Defs.lua`):
//!
//! ```lua
//! resource "Mesh" "SeasonCandle" { source = "AP07CandleA.fbx", loadAsync = false }
//! resourcedef "Image" "BasicGeoAtlas1" { source = "LandColTex.png" }
//! resource "Shader" "GrassSh" { group = "TerrainMats", vs = "Terrain.vert", defines = "GRASS OVERLAY" }
//! ```
//! Only this declarative subset is parsed; anything else is skipped.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Def {
    pub kind: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
}

impl Def {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.fields.get(k).map(String::as_str)
    }
    /// `source` without directory and extension.
    pub fn source_stem(&self) -> Option<&str> {
        let s = self.get("source")?;
        let f = s.rsplit(['/', '\\']).next().unwrap_or(s);
        Some(f.split('.').next().unwrap_or(f))
    }
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let mut in_str = false;
        let b = line.as_bytes();
        let mut cut = line.len();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'"' => in_str = !in_str,
                b'-' if !in_str && i + 1 < b.len() && b[i + 1] == b'-' => {
                    cut = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

pub fn parse(src: &str) -> Vec<Def> {
    let s = strip_comments(src);
    let mut out = Vec::new();
    let mut rest = s.as_str();
    while let Some(pos) = rest.find("resource") {
        rest = &rest[pos + "resource".len()..];
        let r = rest.strip_prefix("def").unwrap_or(rest);
        let Some((kind, r)) = quoted(r) else { continue };
        let Some((name, r)) = quoted(r) else { continue };
        let r = r.trim_start();
        let mut fields = BTreeMap::new();
        if let Some(body) = r.strip_prefix('{') {
            if let Some(end) = body.find('}') {
                for part in body[..end].split(',') {
                    if let Some((k, v)) = part.split_once('=') {
                        let v = v.trim();
                        let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
                        fields.insert(k.trim().to_string(), v.to_string());
                    }
                }
                rest = &body[end + 1..];
            }
        }
        out.push(Def { kind, name, fields });
    }
    out
}

fn quoted(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    let s = s.strip_prefix('"')?;
    let end = s.find('"')?;
    Some((s[..end].to_string(), &s[end + 1..]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_defs() {
        let d = super::parse(
            "-- c\nresource \"Mesh\" \"SeasonCandle\"\t{ source = \"AP07CandleA.fbx\", loadAsync = false } -- x\nresourcedef \"Image\" \"A\" { source = \"B.png\" }\n",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].source_stem(), Some("AP07CandleA"));
        assert_eq!(d[1].kind, "Image");
        assert_eq!(d[1].source_stem(), Some("B"));
    }
}
