//! High-level view of a level: renderable mesh instances and materials,
//! extracted from the TGCL objects. Raw objects stay available for the
//! outliner/inspector.

use serde::{Deserialize, Serialize};

use crate::tgcl::{Tgcl, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesaturationEffect {
    pub intensity: f32,
    pub invert: f32,
    pub luminance: [f32; 3],
    /// World center and un-squared radius.
    pub spheres: Vec<[f32; 4]>,
}

impl DesaturationEffect {
    pub fn from_level(level: &Tgcl) -> Option<Self> {
        let effect = level.objects_of("CameraDesaturationEffect")
            .find(|node| node.bool("autoStart") == Some(true))?;
        let intensity = effect.f32("intensityFloat").unwrap_or(1.0);
        if !intensity.is_finite() || intensity <= 0.0 {
            return None;
        }
        let spheres = effect.reference("saturationSpheresTransforms")
            .and_then(|id| level.view(id))
            .and_then(|clump| match clump.get("data") {
                Some(Value::Refs(ids)) => Some(ids),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter_map(|&id| {
                let marker = level.view(id)?;
                if marker.type_name() != "Marker" {
                    return None;
                }
                let [x, y, z] = marker.floats::<3>("pos")?;
                let [sx, sy, sz] = marker.floats::<3>("scale")?;
                let radius = (sx * sx + sy * sy + sz * sz).sqrt();
                let sphere = [x, y, z, radius];
                (radius > 0.0 && sphere.iter().all(|x| x.is_finite())).then_some(sphere)
            }).collect();
        let [r, g, b] = effect.floats::<3>("customDesaturationLum")
            .filter(|lum| lum.iter().all(|x| x.is_finite()))
            .unwrap_or([0.299, 0.587, 0.114]);
        Some(Self {
            intensity: intensity.min(1.0),
            invert: effect.f32("invert").filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0),
            luminance: [r, g, b],
            spheres,
        })
    }
}

/// Resolve the portal image and the shader's [offset U, offset V, scale U, scale V].
pub fn portal_material(portal_type: u8, texture: &str, bounds: Option<[f32; 4]>) -> (String, [f32; 4]) {
    const FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    const THIRD: f32 = 1.0 / 3.0;
    // Persistent.lua ImageRegions. Nintendo_CandleSpace explicitly names the defaults for types 1–7.
    const REALMS: [&str; 7] = ["portaldawn", "portalday", "portalrain", "portalsunset", "portaldusk", "portalnight", "portalstorm"];
    let mut image = texture.to_ascii_lowercase();
    let crop = bounds.and_then(|[u0, v0, u1, v1]| {
        ([u0, v0, u1, v1].iter().all(|x| x.is_finite()) && u1 > u0 && v1 > v0)
            .then_some([u0, v0, u1 - u0, v1 - v0])
    });
    if portal_type == 10 && image == "portal" && crop.is_none() {
        image = "portalwhite".to_owned();
    }
    if image.is_empty() {
        if let Some(realm) = portal_type.checked_sub(1).and_then(|i| REALMS.get(i as usize)) {
            image = (*realm).to_owned();
        }
    }
    let region = |cell: usize| [(cell % 3) as f32 * THIRD, (cell / 3) as f32 * THIRD, THIRD, THIRD];
    let (atlas, rect) = if let Some(cell) = REALMS.iter().position(|name| *name == image) {
        ("portal", region(cell))
    } else {
        match image.as_str() {
            "portalap" => ("portal", region(7)),
            "portalprairie" | "portalcandlespace" => ("portal", region(8)),
            "portalwhite" => ("portal", [0.5, 0.0, 0.6 - 0.5, 0.1]),
            "portallp" => ("storyspaceportals", region(0)),
            "portalaurora" => ("storyspaceportals", region(1)),
            "portaldeer" => ("storyspaceportals", region(2)),
            "portalmoomin" => ("storyspaceportals", region(3)),
            "portaltwoembers" => ("storyspaceportals", region(4)),
            "portalgo" => ("storyspaceportals", region(5)),
            "portaltwoembers2" => ("storyspaceportals", region(7)),
            "portalblank1" | "portalblank2" | "portalstoryspace" => ("storyspaceportals", region(8)),
            _ => return (image, crop.unwrap_or(FULL)),
        }
    };
    let [u, v, w, h] = crop.unwrap_or(FULL);
    let [x, y, sx, sy] = rect;
    (atlas.to_owned(), [x + u * sx, y + v * sy, w * sx, h * sy])
}

#[cfg(test)]
#[test]
fn portal_material_keeps_each_realm_in_its_own_region() {
    let step = 1.0 / 3.0;
    for (i, name) in ["PortalDawn", "PortalDay", "PortalRain", "PortalSunset", "PortalDusk", "PortalNight", "PortalStorm"].into_iter().enumerate() {
        let want = ("portal".to_owned(), [(i % 3) as f32 * step, (i / 3) as f32 * step, step, step]);
        assert_eq!(portal_material(i as u8 + 1, "", Some([0.0; 4])), want);
        assert_eq!(portal_material(0, name, Some([0.0, 0.0, 1.0, 1.0])), want);
    }
    assert_eq!(portal_material(12, "PortalAP", None), ("portal".to_owned(), [step, 2.0 * step, step, step]));
    let white = ("portal".to_owned(), [0.5, 0.0, 0.6 - 0.5, 0.1]);
    assert_eq!(portal_material(10, "Portal", Some([0.5, 0.0, 0.6, 0.1])), white);
    assert_eq!(portal_material(10, "Portal", Some([0.5, 0.0, 0.5, 0.1])), white);
    assert_eq!(portal_material(0, "PortalDeer", None), ("storyspaceportals".to_owned(), [step * 2.0, 0.0, step, step]));
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ParamValue {
    Texture(String),
    Vec4([f32; 4]),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShaderParam {
    pub uniform: String,
    pub value: ParamValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshInstance {
    /// Index of the object in `Tgcl::objects`.
    pub object: u32,
    pub name: String,
    pub resource: String,
    pub shader: String,
    /// Column-major 4×4.
    pub transform: [f32; 16],
    /// Original `enabled` flag (false = switched on later by logic).
    pub enabled: bool,
    pub render: bool,
    pub material: u8,
    pub params: Vec<ShaderParam>,
    /// Indices into the level's event list (`event_names`) of every
    /// ScheduledEvent whose logic graph reaches this object.
    #[serde(default)]
    pub events: Vec<u16>,
    /// Automatic BIN movement (RotateObject / MoveObjectAlongRail) driving this instance.
    #[serde(default)]
    pub motion: Vec<BinMotion>,
    /// Per-object LOD switching (LevelMesh / Beamo `lodDists`, `lodPercents`, `lodEnables`).
    #[serde(default)]
    pub lod: LodParams,
}

/// Official per-object LOD settings. Reversed from the engine's field registration
/// (sub_141046060): offsets +0x50 / +0x60 / +0x70, tool defaults "(-1, -1, -1)",
/// "(15, 8, 1.5)", "(1, 1, 1)". Index i controls the switch to LOD i+1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LodParams {
    /// Switch distance in metres; negative = not used.
    pub dists: [f32; 3],
    /// Screen-size percentage below which LOD i+1 is used.
    pub percents: [f32; 3],
    pub enables: [bool; 3],
}

impl Default for LodParams {
    fn default() -> Self { Self { dists: [-1.0; 3], percents: [15.0, 8.0, 1.5], enables: [true; 3] } }
}

impl LodParams {
    /// Read from an object carrying the three Pod16 fields; defaults when absent.
    pub fn from_object(o: &crate::tgcl::ObjView<'_>) -> Self {
        let d = Self::default();
        let take = |name: &str, fallback: [f32; 3]| o.floats::<4>(name).map_or(fallback, |v| [v[0], v[1], v[2]]);
        let enables = take("lodEnables", [1.0; 3]);
        Self { dists: take("lodDists", d.dists), percents: take("lodPercents", d.percents), enables: enables.map(|v| v != 0.0) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BinMotion {
    Rotate { anchor: [f32; 16], degrees_per_second: [f32; 3] },
    Rail {
        anchor: [f32; 16],
        points: Vec<[f32; 3]>,
        looping: bool,
        orient: bool,
        closest_start: bool,
        #[serde(default)]
        start_offset: f32,
        axes: [bool; 3],
        speed: f32,
        use_speed: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LevelMaterial {
    pub object: u32,
    pub name: String,
    /// Material enum used by terrain vertices and blobs.
    pub material: u8,
    pub shader: String,
    pub custom_shader: bool,
    pub base_color: [f32; 4],
    pub params: Vec<ShaderParam>,
    /// `bstGuid`; Beamo / BeamoDecal objects reference materials by it.
    pub bst_guid: u32,
}

impl ShaderParam {
    pub fn texture(params: &[ShaderParam], uniform: &str) -> Option<String> {
        params.iter().find(|p| p.uniform == uniform).and_then(|p| match &p.value {
            ParamValue::Texture(t) if !t.is_empty() => Some(t.clone()),
            _ => None,
        })
    }
    /// Borrowing variant of [Self::texture] for per-draw lookups.
    pub fn texture_ref<'a>(params: &'a [ShaderParam], uniform: &str) -> Option<&'a str> {
        params.iter().find(|p| p.uniform == uniform).and_then(|p| match &p.value {
            ParamValue::Texture(t) if !t.is_empty() => Some(t.as_str()),
            _ => None,
        })
    }
    pub fn vec4(params: &[ShaderParam], uniform: &str) -> Option<[f32; 4]> {
        params.iter().find(|p| p.uniform == uniform).and_then(|p| match &p.value {
            ParamValue::Vec4(v) => Some(*v),
            _ => None,
        })
    }
}

/// Shader parameter structs come in two field spellings:
/// `LevelMeshShaderParam {valueType, vecValue, uniformName, texValue}` and
/// `LevelMaterial` params `{tex, type, name, vec}`.
fn read_params(items: Vec<Vec<(&str, &Value)>>) -> Vec<ShaderParam> {
    let mut out = Vec::new();
    for fields in items {
        let mut uniform = String::new();
        let mut tex = String::new();
        let mut vec = [0f32; 4];
        let mut kind: Option<u32> = None;
        for (name, v) in fields {
            match (name, v) {
                ("uniformName" | "name", Value::Str(s)) => uniform = s.clone(),
                ("texValue" | "tex", Value::Str(s)) => tex = s.clone(),
                ("vecValue" | "vec", Value::Pod(b)) => {
                    for (i, c) in b.chunks_exact(4).take(4).enumerate() {
                        vec[i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    }
                }
                ("valueType" | "type", Value::Pod(b)) => kind = b.first().map(|&x| x as u32),
                _ => {}
            }
        }
        if uniform.is_empty() {
            continue;
        }
        // A non-empty texture name, or a uniform named like a sampler, is a texture.
        let is_tex = !tex.is_empty() || (uniform.ends_with("Tex") && kind != Some(0));
        out.push(ShaderParam { uniform, value: if is_tex { ParamValue::Texture(tex) } else { ParamValue::Vec4(vec) } });
    }
    out
}

pub fn mesh_instances(t: &Tgcl) -> Vec<MeshInstance> {
    let trap_meshes: std::collections::HashSet<_> = t.objects_of("SoulTrap")
        .filter(|trap| trap.bool("animateColor") == Some(true))
        .flat_map(|trap| crate::motion::targets(trap, "meshes"))
        .collect();
    t.objects_of("LevelMesh")
        .filter_map(|o| {
            let resource = o.str("resourceName")?.to_string();
            if resource.is_empty() {
                return None;
            }
            // useCustomShader = 0 selects the terrain material later.
            let shader = if o.bool("useCustomShader").unwrap_or(true) { o.str("shaderName").unwrap_or("") } else { "" };
            let mut params = read_params(o.structs("shaderParams"));
            if trap_meshes.contains(&o.index) && matches!(shader, "DarkStone" | "DarkStoneNoBake" | "MeteorDarkStoneNoBake") {
                // SoulTrap supplies these at initialization, even when BIN slots are empty.
                for (uniform, value) in [
                    ("u_normal", ParamValue::Texture("DarkstoneNorTex".into())),
                    ("u_texSpots", ParamValue::Texture("DeerSpotSDF".into())),
                    ("u_diffuseColor", ParamValue::Vec4([0.001, 0.001, 0.001, 0.003])),
                    ("u_spotsColor", ParamValue::Vec4([0.0; 4])),
                ] {
                    params.retain(|param| param.uniform != uniform);
                    params.push(ShaderParam { uniform: uniform.into(), value });
                }
            }
            Some(MeshInstance {
                object: o.index,
                name: o.obj.name.clone(),
                resource,
                shader: shader.into(),
                transform: o.floats::<16>("transform").unwrap_or(IDENTITY),
                enabled: o.bool("enabled").unwrap_or(true),
                render: o.bool("render").unwrap_or(true),
                material: o.u8("material").unwrap_or(0),
                params,
                events: Vec::new(),
                motion: Vec::new(),
                lod: LodParams::from_object(&o),
            })
        })
        .collect()
}

/// Dark creatures (krill): body (CharDarkCreatureAnim, official Mesh material from
/// Sky.exe sub_1413ECA00) and eye ball (SpUnitBall / UnlitColor). Their transforms
/// and eye colour are driven every frame by `sky_render::dark_creature`.
pub fn dark_creature_instances(t: &Tgcl) -> Vec<MeshInstance> {
    let tex = |u: &str, name: &str| ShaderParam { uniform: u.into(), value: ParamValue::Texture(name.into()) };
    let vec4 = |u: &str, v: [f32; 4]| ShaderParam { uniform: u.into(), value: ParamValue::Vec4(v) };
    t.objects_of("DarkCreature").flat_map(|actor| {
        let Some(params) = actor.reference("params").and_then(|p| t.view(p)) else { return Vec::new() };
        let source = actor.floats::<16>("transform").unwrap_or(IDENTITY);
        // Load: sizes = axis length × 1.5; Update: model axes × sizes × 0.125 (body), × 0.4 (eye).
        let scaled = |k: f32| {
            let mut m = source;
            for axis in m[..12].chunks_exact_mut(4) { for c in &mut axis[..3] { *c *= 1.5 * k; } }
            m
        };
        let enabled = params.bool("enabled").unwrap_or(true);
        let base = |name: String, resource: &str, shader: &str, transform, params| MeshInstance {
            object: actor.index, name, resource: resource.into(), shader: shader.into(), transform,
            enabled, render: true, material: 0, params, events: Vec::new(), motion: Vec::new(), lod: LodParams::default(),
        };
        vec![
            base(format!("Dark Creature {}", actor.index), "CharDarkCreatureAnim", "Mesh", scaled(0.125), vec![
                tex("u_diffuse1Tex", "AvatarMaskBasicTex"), tex("u_diffuse2Tex", "AttribSimpleGlow"),
                tex("u_lightTex", "AttribSimpleGlow"), tex("u_normTex", "UpNormal"),
                vec4("u_diffuse1TexScale", [1.0, 0.0, 0.0, 0.0]), vec4("u_normTexScale", [0.0; 4]),
            ]),
            base(format!("Dark Creature Eye {}", actor.index), "SpUnitBall", "UnlitColor", scaled(0.4), vec![
                tex("u_texture", "White"), vec4("u_diffuseColor", [0.0, 0.0, 0.0, 1.0]),
                vec4("u_uvScroll", [0.0; 4]), vec4("u_uvOffset", [0.0; 4]),
            ]),
        ]
    }).collect()
}

pub fn materials(t: &Tgcl) -> Vec<LevelMaterial> {
    t.objects_of("LevelMaterial")
        .map(|o| LevelMaterial {
            object: o.index,
            name: o.str("name").unwrap_or(&o.obj.name).to_string(),
            material: o.u8("material").unwrap_or(0),
            shader: o.str("shaderName").unwrap_or("").to_string(),
            custom_shader: o.bool("useCustomShader").unwrap_or(false),
            base_color: o.floats::<4>("baseColor").unwrap_or([1.0; 4]),
            params: read_params(o.structs("shaderParams")),
            bst_guid: o.u32("bstGuid").unwrap_or(0),
        })
        .collect()
}

/// Beamo / BeamoDecal: level geometry pieces. Each has a `transform`, a
/// `meshName` and a `materialBstGuid` naming the `LevelMaterial` (by its
/// `bstGuid`) that supplies shader, textures and colour.
pub fn beamo_instances(t: &Tgcl, mats: &[LevelMaterial]) -> Vec<MeshInstance> {
    let mut out = Vec::new();
    for ty in ["Beamo", "BeamoDecal"] {
        for o in t.objects_of(ty) {
            let Some(resource) = o.str("meshName").filter(|s| !s.is_empty()) else { continue };
            let guid = o.u32("materialBstGuid").unwrap_or(0);
            let mat = mats.iter().find(|m| m.bst_guid == guid && guid != 0);
            out.push(MeshInstance {
                object: o.index,
                name: o.obj.name.clone(),
                resource: resource.to_string(),
                // A LevelMaterial without useCustomShader uses the terrain material
                // (empty here, resolved by material id later).
                shader: match mat {
                    Some(m) if !m.custom_shader => String::new(),
                    Some(m) if !m.shader.is_empty() => m.shader.clone(),
                    _ => "MeshSh".into(),
                },
                transform: o.floats::<16>("transform").unwrap_or(IDENTITY),
                enabled: true,
                render: true,
                material: mat.map(|m| m.material).unwrap_or(0),
                params: mat.map(|m| m.params.clone()).unwrap_or_default(),
                events: Vec::new(),
                motion: Vec::new(),
                lod: LodParams::from_object(&o),
            });
        }
    }
    out
}

/// Terrain material lookup: material enum → the level material that defines it.
/// Prefers the non-custom-shader definition (terrain), falls back to any.
pub fn terrain_material_table(mats: &[LevelMaterial]) -> Vec<Option<usize>> {
    let mut table = vec![None; 256];
    for (i, m) in mats.iter().enumerate() {
        let slot = &mut table[m.material as usize];
        match slot {
            None => *slot = Some(i),
            Some(j) if mats[*j].custom_shader && !m.custom_shader => *slot = Some(i),
            _ => {}
        }
    }
    table
}

pub const IDENTITY: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

/// Season logic node types treated as event roots (see `event_membership`).
pub const SEASON_ROOTS: [&str; 7] = ["IsInActiveSeason", "SeasonQuestGiver", "SeasonEndCompleted", "OnSeasonPassPurchase", "IfLevelBundleAvailable", "VisitingVendor", "ShowSeasonEnd"];
/// Name prefix of the season pseudo events.
pub const SEASON_PREFIX: &str = "@season:";

/// Pseudo event for disabled props outside every event graph (season, spirit
/// and festival props: roses, deer stone, lanterns, violin, trophy, …). Part of
/// the activities, hidden by the activity master switch.
pub const ACTIVITY_PROPS: &str = "@props";
/// Default-off creature / character models (giant cutscene animals such as
/// MainStreet's CharOreoAAnim ×1653 far outside the map). Hidden by default.
pub const CUTSCENE_CHARS: &str = "@cutscene";

/// A disabled `Char*` model that is not a wearable/held kid prop.
pub fn is_cutscene_char(resource: &str) -> bool {
    resource.starts_with("Char") && !resource.to_ascii_lowercase().starts_with("charskykid")
}

/// Season-pass assets ("AP" + season number, e.g. AP18BoarMask): activity
/// props even when they are enabled by default.
pub fn is_season_asset(resource: &str) -> bool {
    let b = resource.as_bytes();
    b.len() > 2 && b[0] == b'A' && b[1] == b'P' && b[2].is_ascii_digit()
}

/// Disabled objects that stay a separate "default-off" switch: progress
/// pieces that are permanent once unlocked (realm gates).
pub fn is_progress_piece(resource: &str) -> bool {
    resource.starts_with("LevelGates") || is_light_effect(resource)
}

/// Light effects (god rays, light shafts, glows, auroras): ambience, not
/// activity props, even when disabled by default.
pub fn is_light_effect(resource: &str) -> bool {
    let r = resource.to_ascii_lowercase();
    ["light", "shaft", "glow", "ray", "aurora", "beam", "flare"].iter().any(|k| r.contains(k))
}

/// Pseudo event name for disabled objects outside every ScheduledEvent graph.
pub const CONDITIONAL_EVENT: &str = "@conditional";

/// Event / season membership.
///
/// Event content is switched by logic graphs rooted at `ScheduledEvent`
/// objects (named `global_bloom`, `season_28`, `treasure_day_village`, …):
/// `onActive` → Enable/IfEnabled/… nodes → `objects`/Clump `data` refs → the
/// meshes. Following every object reference from each ScheduledEvent (not
/// through other ScheduledEvents) yields the objects that event controls.
/// Returns (sorted event names, object index → event indices).
pub fn event_membership(t: &Tgcl) -> (Vec<String>, std::collections::HashMap<u32, Vec<u16>>) {
    use std::collections::{BTreeMap, HashMap, HashSet};
    let n = t.objects.len() as u32;
    let sched = t.type_index("ScheduledEvent");
    let refs = |i: u32| -> Vec<u32> {
        let mut out = Vec::new();
        for v in &t.objects[i as usize].values {
            match v {
                Value::Ref(r) if *r < n => out.push(*r),
                Value::Refs(rs) => out.extend(rs.iter().copied().filter(|r| *r < n)),
                _ => {}
            }
        }
        out
    };
    // Season content is also switched by season logic nodes (current season,
    // season pass, season bundles, travelling spirit); each type becomes a
    // pseudo event "@season:<Type>". Progress unlocks (OnUnlocked, Unlock,
    // OnQuestState) are deliberately not roots: they gate permanent objects
    // such as the Home realm gates.
    let season_types = SEASON_ROOTS.iter().filter_map(|n| t.type_index(n)).collect::<HashSet<u32>>();
    let mut roots: Vec<(String, u32)> = t
        .objects_of("ScheduledEvent")
        .filter_map(|o| o.str("name").filter(|n| !n.is_empty()).map(|n| (n.to_string(), o.index)))
        .collect();
    for ty in SEASON_ROOTS {
        for o in t.objects_of(ty) {
            roots.push((format!("{SEASON_PREFIX}{ty}"), o.index));
        }
    }
    let is_root = |i: u32| Some(t.objects[i as usize].ty) == sched || season_types.contains(&t.objects[i as usize].ty);
    let mut by_name: BTreeMap<String, HashSet<u32>> = BTreeMap::new();
    for (name, index) in roots {
        let o = t.view(index).unwrap();
        let set = by_name.entry(name).or_default();
        let mut seen = HashSet::from([o.index]);
        let mut stack = vec![o.index];
        while let Some(j) = stack.pop() {
            for r in refs(j) {
                if !seen.insert(r) {
                    continue;
                }
                set.insert(r);
                if !is_root(r) {
                    stack.push(r);
                }
            }
        }
    }
    let names: Vec<String> = by_name.keys().cloned().collect();
    let mut member: HashMap<u32, Vec<u16>> = HashMap::new();
    for (ei, (_, set)) in by_name.iter().enumerate() {
        for &o in set {
            member.entry(o).or_default().push(ei as u16);
        }
    }
    (names, member)
}
