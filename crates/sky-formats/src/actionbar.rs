//! The in-game action bar (stances + emotes) rebuilt from game data:
//! icons from `Resources/UIPackedAtlas.lua` (`ImageRegion "UiEmote…" { image = "UIPackedAtlasN",
//! uv = { u0, v0, u1, v1 } }`), clips from `Meshes/Bin/AnimationList.dat` (see [`crate::animpack`]).
//! Icon ↔ clip pairing follows the shared naming: `UiEmoteAP07Gratitude` ↔ `gratitudeEmoteLv1`,
//! `UiEmoteStanceSassy` ↔ `idleStandSassy`. Calls (UiEmoteCall*) are not included.

use crate::animpack::{emote_parts, Clip};

#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    pub name: String,
    /// Atlas image name (e.g. `UIPackedAtlas3`, file `Images/Bin/BC/UIPackedAtlas3.ktx`).
    pub image: String,
    /// u0, v0, u1, v1
    pub uv: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipRef {
    pub pack: String,
    pub clip: Clip,
    /// "" | "Enter" | "Loop" | "Exit"
    pub part: String,
}

#[derive(Debug, Clone)]
pub struct Stance {
    pub icon: Icon,
    pub clip: ClipRef,
}

#[derive(Debug, Clone)]
pub struct Emote {
    pub icon: Icon,
    /// Emote base name in the clip list (e.g. `gratitudeEmote`).
    pub base: String,
    /// Tier 1..=4 → clip sequence (single clip, or Enter / Loop / Exit).
    pub tiers: [Vec<ClipRef>; 4],
}

#[derive(Debug, Clone, Default)]
pub struct ActionBar {
    pub stances: Vec<Stance>,
    pub emotes: Vec<Emote>,
}

/// `UIPackedAtlas.lua` image regions.
pub fn parse_icons(lua: &str) -> Vec<Icon> {
    let mut out = Vec::new();
    for line in lua.lines() {
        let Some(rest) = line.trim().strip_prefix("resource \"ImageRegion\" \"") else { continue };
        let Some((name, rest)) = rest.split_once('"') else { continue };
        let image = rest.split("image = \"").nth(1).and_then(|s| s.split('"').next());
        let uv = rest.split("uv = {").nth(1).and_then(|s| s.split('}').next()).map(|s| {
            s.split(',').filter_map(|v| v.trim().parse::<f32>().ok()).collect::<Vec<_>>()
        });
        if let (Some(image), Some(uv)) = (image, uv) {
            if uv.len() == 4 { out.push(Icon { name: name.into(), image: image.into(), uv: [uv[0], uv[1], uv[2], uv[3]] }); }
        }
    }
    out
}

/// `UiEmoteAP07Gratitude` → `gratitude`; `UiEmoteWave0` → `wave`.
fn icon_key(name: &str) -> String {
    let k = name.trim_start_matches("UiEmote");
    let k = if k.starts_with("AP") && k[2..].starts_with(|c: char| c.is_ascii_digit()) {
        k[2..].trim_start_matches(|c: char| c.is_ascii_digit())
    } else { k };
    k.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase()
}

/// Icon names whose clip base is spelled differently.
const EMOTE_ALIASES: &[(&str, &str)] = &[
    ("kiss", "blowkiss"), ("tsktsk", "tisktisk"), ("dontgo", "dontgo"), ("loopdance", "loopdance"),
    ("crabwalk", "crabwalk"), ("bellyscratch", "bellyscratch"), ("breakdance", "breakdance"),
    ("armwrestlea", "armwrestle"), ("slowwalk", "slowwalk"),
];
const STANCE_ALIASES: &[(&str, &[&str])] = &[
    ("default", &["idlestandneutral", "idlestandhandsout"]),
    ("hero", &["idlestandproud", "idlestandhero"]),
    ("wide", &["armswide"]),
    ("crossarm", &["idlestandcrossarm", "brocrossarmsa"]),
    ("lazycool", &["idlestandlazycool", "idlestandcool", "idlestandtough"]),
    ("guard", &["idlestandguard", "ap27_soldier_guarding_stance"]),
    ("happy", &["idlestandhappy"]),
    ("sad", &["idlestandsad", "ap26_sadstand_loopy"]),
    ("sneak", &["idlestandsneaky", "idlestandsneak"]),
    ("solemn", &["idlestandsolemn"]),
];

pub fn build(icons: &[Icon], list: &[(String, Vec<Clip>)]) -> ActionBar {
    let mut bar = ActionBar::default();
    let all = || list.iter().flat_map(|(p, cs)| cs.iter().map(move |c| (p, c)));

    // Emotes: group clips by lowercase base (without the trailing "Emote").
    let mut groups: Vec<(String, String, [Vec<ClipRef>; 4])> = Vec::new();
    for (pack, clip) in all() {
        if !pack.starts_with("CharKidAnimEmote") { continue; }
        let Some((base, tier, part)) = emote_parts(&clip.name) else { continue };
        let key = base.to_ascii_lowercase().trim_end_matches("emote").trim_end_matches('_').to_string();
        let i = match groups.iter().position(|g| g.0 == key) {
            Some(i) => i,
            None => { groups.push((key, base.to_string(), Default::default())); groups.len() - 1 }
        };
        let seq = &mut groups[i].2[tier as usize - 1];
        // Keep one pack per tier; order Enter < Loop < "" < Exit.
        if seq.first().is_some_and(|c| &c.pack != pack) || seq.iter().any(|c| c.part == part) { continue; }
        seq.push(ClipRef { pack: pack.clone(), clip: clip.clone(), part: part.to_string() });
        let rank = |p: &str| match p { "Enter" => 0, "Loop" => 1, "" => 2, _ => 3 };
        seq.sort_by_key(|c| rank(&c.part));
    }
    let mut seen = std::collections::HashSet::new();
    for icon in icons {
        if !icon.name.starts_with("UiEmote") || icon.name.starts_with("UiEmoteStance") || icon.name.starts_with("UiEmoteCall") { continue; }
        let mut key = icon_key(&icon.name);
        if let Some((_, to)) = EMOTE_ALIASES.iter().find(|(from, _)| *from == key) { key = to.to_string(); }
        if !seen.insert(key.clone()) { continue; }
        if let Some((_, base, tiers)) = groups.iter().find(|g| g.0 == key) {
            if tiers.iter().any(|t| !t.is_empty()) {
                bar.emotes.push(Emote { icon: icon.clone(), base: base.clone(), tiers: tiers.clone() });
            }
        }
    }

    // Stances: one standing pose per stance icon.
    for icon in icons.iter().filter(|i| i.name.starts_with("UiEmoteStance")) {
        let key = icon.name.trim_start_matches("UiEmoteStance").to_ascii_lowercase();
        let mut wanted: Vec<String> = STANCE_ALIASES.iter().find(|(k, _)| *k == key)
            .map(|(_, v)| v.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
        wanted.push(format!("idlestand{key}"));
        let found = wanted.iter().find_map(|w| {
            all().find(|(_, c)| c.name.eq_ignore_ascii_case(w))
                .or_else(|| all().find(|(_, c)| c.name.to_ascii_lowercase().starts_with(w.as_str())))
        });
        if let Some((pack, clip)) = found {
            bar.stances.push(Stance { icon: icon.clone(), clip: ClipRef { pack: pack.clone(), clip: clip.clone(), part: String::new() } });
        }
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_lines_and_keys() {
        let icons = parse_icons(r#"resource "ImageRegion" "UiEmoteAP07Gratitude" { image = "UIPackedAtlas3", uv = { 0.25, 0.0625, 0.375, 0.1875 } }"#);
        assert_eq!(icons, vec![Icon { name: "UiEmoteAP07Gratitude".into(), image: "UIPackedAtlas3".into(), uv: [0.25, 0.0625, 0.375, 0.1875] }]);
        assert_eq!(icon_key("UiEmoteAP07Gratitude"), "gratitude");
        assert_eq!(icon_key("UiEmoteWave0"), "wave");
        assert_eq!(icon_key("UiEmoteClap"), "clap");
    }

    #[test]
    #[ignore = "requires SKY_TEST_STEAM_ASSETS"]
    fn steam_action_bar() {
        let root = std::path::PathBuf::from(std::env::var_os("SKY_TEST_STEAM_ASSETS").unwrap()).join("initial/Data");
        let icons = parse_icons(&std::fs::read_to_string(root.join("Resources/UIPackedAtlas.lua")).unwrap());
        let list = crate::animpack::parse_list(&std::fs::read(root.join("Meshes/Bin/AnimationList.dat")).unwrap());
        let bar = build(&icons, &list);
        let tiers: usize = bar.emotes.iter().map(|e| e.tiers.iter().filter(|t| !t.is_empty()).count()).sum();
        eprintln!("stances {}: {:?}", bar.stances.len(), bar.stances.iter().map(|s| (&s.icon.name, &s.clip.clip.name)).collect::<Vec<_>>());
        eprintln!("emotes {} tiers {}: {:?}", bar.emotes.len(), tiers, bar.emotes.iter().map(|e| e.icon.name.as_str()).collect::<Vec<_>>());
        assert!(bar.stances.len() >= 10);
        assert!(bar.emotes.len() >= 60);
    }
}
