//! Shared authoring material display for the catalog and the viewport.

use serde::{Deserialize, Serialize};
use sky_assets::AssetIndex;
use sky_formats::level::{LevelMaterial, MeshInstance, ShaderParam};
use sky_render::{gl, payload::MeshData, texture};
use web_sys::{WebGl2RenderingContext as GL, WebGlProgram, WebGlTexture, WebGlUniformLocation};

pub const NEUTRAL: [f32; 3] = [0.55; 3];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialBinding {
    pub tint: Option<[f32; 3]>,
    pub textures: [Option<String>; 2],
    pub scale: f32,
    pub offset: [f32; 2],
    pub cutout: f32,
    pub foliage: bool,
}

impl MaterialBinding {
    pub fn has_texture(&self) -> bool {
        self.textures.iter().any(Option::is_some)
    }

    pub fn should_replace(&self, candidate: &Self) -> bool {
        let same_semantics = self.tint == candidate.tint
            && self.scale == candidate.scale
            && self.offset == candidate.offset
            && self.cutout == candidate.cutout
            && self.foliage == candidate.foliage;
        if !same_semantics { return false; }
        let old_count = self.textures.iter().filter(|path| path.is_some()).count();
        let new_count = candidate.textures.iter().filter(|path| path.is_some()).count();
        new_count > old_count && self.textures.iter().zip(&candidate.textures)
            .all(|(old, new)| old.as_ref().is_none_or(|old| new.as_ref() == Some(old)))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EditMesh {
    pub mesh: MeshData,
    pub binding: Option<MaterialBinding>,
    pub textures: [Option<Box<texture::TextureData>>; 2],
}

#[cfg(test)]
pub fn placeable_bindings(
    index: &AssetIndex, bytes: &[u8], legacy: bool,
) -> serde_json::Result<Vec<(String, MaterialBinding)>> {
    placeable_bindings_in_context(index, bytes, legacy, None)
}

pub fn placeable_bindings_in_context(
    index: &AssetIndex, bytes: &[u8], legacy: bool, source_path: Option<&str>,
) -> serde_json::Result<Vec<(String, MaterialBinding)>> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    Ok(rows.iter().filter_map(|row| {
        let path = source_path.map_or_else(
            || index.mesh_path_for_level(row["mesh"].as_str()?, legacy),
            |source| index.mesh_path_in_context(row["mesh"].as_str()?, source),
        )?;
        if legacy && !sky_core::path::key(path).starts_with("zlegacy/") {
            return None;
        }
        let textures = ["diffuse1Tex", "diffuse2Tex"].map(|field| {
            row[field].as_str().and_then(|name| source_path.map_or_else(
                || index.texture_path_for_level(name, legacy),
                |source| index.texture_path_in_context(name, source),
            )).cloned()
        });
        if textures.iter().all(Option::is_none) {
            return None;
        }
        let shader = row["shader"].as_str().unwrap_or_default();
        let foliage = shader.starts_with("MeshFoliage") && textures[1].is_some();
        let scale = row["diffuse1_scale"].as_f64().map(|v| v as f32)
            .filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0);
        Some((sky_core::path::key(path), MaterialBinding {
            tint: None, textures, scale, offset: [0.0; 2], foliage,
            cutout: cutout(index, shader, foliage, legacy),
        }))
    }).collect())
}

// Keep the legacy wrapper for tests; worker uses the source-aware resolver.
#[cfg(test)]
pub fn outfit_bindings(
    index: &AssetIndex, bytes: &[u8], legacy: bool,
) -> serde_json::Result<Vec<(String, MaterialBinding)>> {
    outfit_bindings_in_context(index, bytes, legacy, None)
}

fn explicit_rgb(value: &serde_json::Value) -> Option<[f32; 3]> {
    let values = value.as_array()?;
    if values.len() < 3 { return None; }
    let rgb = [
        values[0].as_f64()? as f32,
        values[1].as_f64()? as f32,
        values[2].as_f64()? as f32,
    ];
    rgb.iter().all(|channel| channel.is_finite()).then_some(rgb)
}

pub fn outfit_bindings_in_context(
    index: &AssetIndex, bytes: &[u8], legacy: bool, source_path: Option<&str>,
) -> serde_json::Result<Vec<(String, MaterialBinding)>> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    Ok(rows.iter().filter_map(|row| {
        if !matches!(row["shader"].as_str()?, "LitAlphaColor" | "Avatar" | "AvatarGem") { return None; }
        let mesh_path = source_path.map_or_else(
            || index.mesh_path_for_level(row["mesh"].as_str()?, legacy),
            |source| index.mesh_path_in_context(row["mesh"].as_str()?, source),
        )?;
        let mesh = sky_core::path::key(mesh_path);
        if legacy && !mesh.starts_with("zlegacy/") { return None; }
        let diffuse = source_path.map_or_else(
            || index.texture_path_for_level(row["diffuseTex"].as_str()?, legacy),
            |source| index.texture_path_in_context(row["diffuseTex"].as_str()?, source),
        )?.clone();
        let shader = row["shader"].as_str()?;
        Some((mesh, MaterialBinding {
            tint: explicit_rgb(&row["diffuseColor"]), textures: [Some(diffuse), None], scale: 1.0, offset: [0.0; 2],
            cutout: cutout(index, shader, false, legacy), foliage: false,
        }))
    }).collect())
}

fn cutout(index: &AssetIndex, shader: &str, foliage: bool, legacy: bool) -> f32 {
    let group = legacy.then(|| index.legacy_shader_group.get(shader)).flatten().or_else(|| index.shader_group.get(shader));
    if foliage { 0.4 }
    else if group.is_some_and(|g| g.starts_with("AlphaTest")) || shader.contains("AlphaTest") { 0.5 }
    else { -1.0 }
}

pub fn binding_from_instance(
    index: &AssetIndex, inst: &MeshInstance, materials: &[LevelMaterial], legacy: bool,
) -> Option<MaterialBinding> {
    binding_from_instance_with_context(index, inst, materials, legacy, None, true)
}

pub fn binding_from_instance_in_context(
    index: &AssetIndex, inst: &MeshInstance, materials: &[LevelMaterial], legacy: bool, source_path: &str,
) -> Option<MaterialBinding> {
    binding_from_instance_with_context(index, inst, materials, legacy, Some(source_path), true)
}

pub fn binding_from_scan(
    index: &AssetIndex, inst: &MeshInstance, materials: &[LevelMaterial], legacy: bool, source_path: &str,
) -> Option<MaterialBinding> {
    binding_from_instance_with_context(index, inst, materials, legacy, Some(source_path), false)
}

fn binding_from_instance_with_context(
    index: &AssetIndex, inst: &MeshInstance, materials: &[LevelMaterial], legacy: bool,
    source_path: Option<&str>, require_render: bool,
) -> Option<MaterialBinding> {
    if require_render && !inst.render {
        return None;
    }
    let material = materials.iter().find(|m| m.material == inst.material && m.shader == inst.shader);
    let vec = |name| ShaderParam::vec4(&inst.params, name)
        .or_else(|| material.and_then(|m| ShaderParam::vec4(&m.params, name)));
    let image = |names: &[&str]| names.iter().find_map(|name| ShaderParam::texture(&inst.params, name))
        .or_else(|| material.and_then(|m| names.iter().find_map(|name| ShaderParam::texture(&m.params, name))));
    let names = [image(&["u_diffuse1Tex", "u_texture", "u_diffuseTex", "u_tex"]), image(&["u_diffuse2Tex"])];
    let textures = names.each_ref().map(|name| name.as_ref().and_then(|name| {
        source_path.map_or_else(
            || index.texture_path_for_level(name, legacy),
            |source| index.texture_path_in_context(name, source),
        ).cloned()
    }));
    let tint = vec("u_diffuseColor").or_else(|| vec("u_color"))
        .filter(|v| inst.shader.contains("DarkStone") || v[..3].iter().any(|&v| v > 0.0))
        .or_else(|| {
            // Triplanar terrain samplers are not diffuse UV textures.
            if inst.shader.ends_with("ShMesh") && textures.iter().all(Option::is_none) {
                vec("u_matColor")
            } else { None }
        })
        .or_else(|| material.filter(|_| names.iter().all(Option::is_none)).map(|m| m.base_color))
        .map(|[r, g, b, _]| [r, g, b]).filter(|rgb| rgb.iter().all(|v| v.is_finite()));
    if tint.is_none() && textures.iter().all(Option::is_none) {
        return None;
    }
    let foliage = inst.shader.starts_with("MeshFoliage") && textures[1].is_some();
    let cutout = cutout(index, &inst.shader, foliage, legacy);
    Some(MaterialBinding {
        tint, textures, foliage, cutout,
        scale: vec("u_diffuse1TexScale").map(|v| v[0]).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0),
        offset: vec("u_diffuse2TexOffset").map(|[x, y, ..]| [x, y]).filter(|v| v.iter().all(|v| v.is_finite())).unwrap_or([0.0; 2]),
    })
}

// shortcut: reuse authored diffuse bindings, switch to full shaders once the editor can host them.
pub const SHADER: &str = r#"
uniform sampler2D u_material1, u_material2;
uniform vec3 u_tint;
uniform float u_uvScale, u_cutout;
uniform vec2 u_uvOffset;
uniform bool u_foliage;
vec3 asset_base(vec4 uv) {
    vec4 a = texture(u_material1, uv.xy * u_uvScale);
    vec4 b = texture(u_material2, uv.zw + u_uvOffset);
    vec4 t = u_foliage ? vec4(b.rgb, a.r * b.a) : vec4(a.rgb * b.rgb, a.a);
    if (t.a < u_cutout) discard;
    return t.rgb * u_tint;
}
"#;

pub struct MaterialUniforms {
    first: Option<WebGlUniformLocation>,
    second: Option<WebGlUniformLocation>,
    tint: Option<WebGlUniformLocation>,
    scale: Option<WebGlUniformLocation>,
    offset: Option<WebGlUniformLocation>,
    cutout: Option<WebGlUniformLocation>,
    foliage: Option<WebGlUniformLocation>,
    white: WebGlTexture,
}

impl MaterialUniforms {
    pub fn new(gl: &GL, program: &WebGlProgram) -> Self {
        let uniform = |name| gl::uniform(gl, program, name);
        Self {
            first: uniform("u_material1"),
            second: uniform("u_material2"),
            tint: uniform("u_tint"),
            scale: uniform("u_uvScale"),
            offset: uniform("u_uvOffset"),
            cutout: uniform("u_cutout"),
            foliage: uniform("u_foliage"),
            white: texture::solid(gl, [255; 4]),
        }
    }

    pub fn bind(&self, gl: &GL, material: &GpuMaterial) {
        gl.active_texture(GL::TEXTURE1);
        gl.bind_texture(GL::TEXTURE_2D, material.textures[1].as_ref().or(Some(&self.white)));
        gl.active_texture(GL::TEXTURE0);
        gl.bind_texture(GL::TEXTURE_2D, material.textures[0].as_ref().or(Some(&self.white)));
        gl.uniform1i(self.first.as_ref(), 0);
        gl.uniform1i(self.second.as_ref(), 1);
        gl.uniform3fv_with_f32_array(self.tint.as_ref(), &material.tint);
        gl.uniform1f(self.scale.as_ref(), material.scale);
        gl.uniform2fv_with_f32_array(self.offset.as_ref(), &material.offset);
        gl.uniform1f(self.cutout.as_ref(), material.cutout);
        gl.uniform1i(self.foliage.as_ref(), i32::from(material.foliage));
    }

    pub fn free(&self, gl: &GL) {
        gl.delete_texture(Some(&self.white));
    }
}

pub struct GpuMaterial {
    pub textures: [Option<WebGlTexture>; 2],
    pub tint: [f32; 3],
    pub scale: f32,
    pub offset: [f32; 2],
    pub cutout: f32,
    pub foliage: bool,
}

impl Default for GpuMaterial {
    fn default() -> Self {
        Self { textures: [None, None], tint: NEUTRAL, scale: 1.0, offset: [0.0; 2], cutout: -1.0, foliage: false }
    }
}

impl GpuMaterial {
    pub fn upload(
        gl: &GL, caps: &gl::Caps, binding: Option<&MaterialBinding>,
        textures: &[Option<Box<texture::TextureData>>; 2], has_uv: bool,
    ) -> Self {
        let Some(binding) = binding else { return Self::default() };
        gl.active_texture(GL::TEXTURE0);
        let textures = textures.each_ref().map(|data| {
            let data = data.as_deref().filter(|data| has_uv && !data.cube && !data.levels.is_empty())?;
            texture::upload(gl, caps, data).ok()
        });
        let textured = textures.iter().any(Option::is_some);
        Self {
            tint: binding.tint.unwrap_or(if textured { [1.0; 3] } else { NEUTRAL }),
            scale: binding.scale,
            offset: binding.offset,
            cutout: if textured { binding.cutout } else { -1.0 },
            foliage: binding.foliage && textures[1].is_some(),
            textures,
        }
    }

    pub fn free(&self, gl: &GL) {
        for tex in self.textures.iter().flatten() {
            gl.delete_texture(Some(tex));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_formats::level::ParamValue;

    #[test]
    fn material_binding_upgrade_is_whole_and_preserves_existing_slots() {
        let binding = |first: Option<&str>, second: Option<&str>| MaterialBinding {
            tint: None,
            textures: [first.map(str::to_owned), second.map(str::to_owned)],
            scale: 1.0, offset: [0.0; 2], cutout: -1.0, foliage: false,
        };
        let partial = binding(Some("atlas.ktx"), None);
        assert!(partial.should_replace(&binding(Some("atlas.ktx"), Some("ramp.ktx"))));
        assert!(!partial.should_replace(&binding(Some("other.ktx"), Some("ramp.ktx"))));
        assert!(!partial.should_replace(&binding(None, Some("ramp.ktx"))));
        let mut changed_tint = binding(Some("atlas.ktx"), Some("ramp.ktx"));
        changed_tint.tint = Some([0.2, 0.3, 0.4]);
        assert!(!partial.should_replace(&changed_tint));
        assert!(binding(None, None).should_replace(&partial));
        assert!(!partial.should_replace(&binding(Some("atlas.ktx"), None)));
    }

    #[test]
    fn scan_bindings_accept_render_disabled_native_donors_in_source_context() {
        let index = AssetIndex::build([
            "initial/Data/Meshes/Bin/Prop.mesh", "initial/Data/Images/Bin/White.ktx",
            "home/Data/Levels/Home/Objects.level.bin", "home/Data/Images/Bin/White.ktx",
            "zlegacy/Data/Images/Bin/White.etc.pvr",
        ].into_iter().map(|path| sky_assets::FileEntry { path: path.into(), size: 1 }).collect());
        let mut inst = MeshInstance {
            object: 1, name: "hidden donor".into(), resource: "Prop".into(), shader: "UnlitAlphaColor".into(),
            transform: [0.0; 16], enabled: false, render: false, material: 0,
            events: vec![], motion: vec![],
            lod: Default::default(),
            params: vec![ShaderParam { uniform: "u_texture".into(), value: ParamValue::Texture("White".into()) }],
        };
        assert!(binding_from_instance(&index, &inst, &[], false).is_none());
        let source = "home/Data/Levels/Home/Objects.level.bin";
        assert_eq!(binding_from_scan(&index, &inst, &[], false, source).unwrap().textures,
            [Some("home/Data/Images/Bin/White.ktx".into()), None]);
        inst.render = true;
        assert_eq!(binding_from_instance_in_context(&index, &inst, &[], false, source).unwrap().textures[0].as_deref(),
            Some("home/Data/Images/Bin/White.ktx"));
    }

    #[test]
    #[ignore = "requires a locally imported Android asset fixture (SKY_APK_ASSETS)"]
    fn apk_dawn_native_materials_resolve() {
        let root = std::path::PathBuf::from(std::env::var_os("SKY_APK_ASSETS").unwrap());
        fn walk(root: &std::path::Path, dir: &std::path::Path, files: &mut Vec<sky_assets::FileEntry>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let metadata = entry.metadata().unwrap();
                if metadata.is_dir() {
                    walk(root, &path, files);
                } else if metadata.is_file() {
                    files.push(sky_assets::FileEntry {
                        path: path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"),
                        size: metadata.len(),
                    });
                }
            }
        }
        let mut files = Vec::new();
        walk(&root, &root.join("zlegacy"), &mut files);
        let mut index = AssetIndex::build(files);
        for path in index.defs_files() {
            let lua = std::fs::read(root.join(path)).unwrap();
            index.apply_defs_for_level(&sky_formats::luadefs::parse(&String::from_utf8_lossy(&lua)), true);
        }
        let dawn = index.level("Dawn", true).unwrap().objects.as_deref().unwrap();
        let objects = sky_formats::Tgcl::parse_with_legacy_recovery(&std::fs::read(root.join(dawn)).unwrap(), true).unwrap();
        let materials = sky_formats::level::materials(&objects);
        let instances = sky_formats::level::mesh_instances(&objects);
        let textured: Vec<_> = instances.iter().filter_map(|instance| {
            let mesh = index.mesh_path_in_context(&instance.resource, dawn)?;
            let binding = binding_from_scan(&index, instance, &materials, true, dawn)?;
            binding.has_texture().then_some((mesh, binding))
        }).collect();
        let atlas = index.texture_path_in_context("BasicGeoAtlas1", dawn).unwrap();
        assert!(atlas.ends_with("LandColTex.ktx"));
        assert!(textured.iter().any(|(_, binding)| binding.textures.contains(&Some(atlas.clone()))));
        eprintln!("Dawn has {} textured native instances out of {}", textured.len(), instances.len());
    }

    #[test]
    fn outfit_fallback_only_accepts_natively_supported_base_shaders() {
        let mut index = AssetIndex::default();
        index.meshes.insert("swing".into(), "initial/swing.mesh".into());
        index.textures.insert("landcoltex".into(), "initial/landcoltex.ktx".into());
        let rows = br#"[
            {"mesh":"swing","shader":"Avatar","diffuseTex":"LandColTex"},
            {"mesh":"swing","shader":"AvatarGem","diffuseTex":"LandColTex"},
            {"mesh":"swing","shader":"AvatarScrollAlphaTest","diffuseTex":"LandColTex"},
            {"mesh":"swing","shader":"LitAlphaColor","diffuseTex":"LandColTex"},
            {"mesh":"swing","shader":"Other","diffuseTex":"LandColTex"}
        ]"#;
        let bindings = outfit_bindings(&index, rows, false).unwrap();
        assert_eq!(bindings.len(), 3);
        assert_eq!(bindings[0].0, "initial/swing.mesh");
        assert_eq!(bindings[0].1.textures, [Some("initial/landcoltex.ktx".into()), None]);
        assert_eq!(bindings[1].1.textures, [Some("initial/landcoltex.ktx".into()), None]);
        assert_eq!(bindings[2].1.textures, [Some("initial/landcoltex.ktx".into()), None]);
        assert!(outfit_bindings(&index, rows, true).unwrap().is_empty());
    }

    #[test]
    fn cham_alpha_edge_color_is_not_a_base_tint() {
        let mut index = AssetIndex::default();
        index.textures.insert("white".into(), "initial/White.ktx".into());
        let mut inst = MeshInstance {
            object: 1573, name: "MapShrineSymbol_01".into(), resource: "MapShrineSymbol_01".into(),
            shader: "ChamAlpha".into(), transform: [0.0; 16], enabled: true, render: true, material: 32,
            events: vec![], motion: vec![],
            lod: Default::default(),
            params: vec![
                ShaderParam { uniform: "u_diffuse1Tex".into(), value: ParamValue::Texture("White".into()) },
                ShaderParam { uniform: "u_chamColor".into(), value: ParamValue::Vec4([0.868653, 0.05115, 0.05115, 0.0]) },
            ],
        };
        assert_eq!(binding_from_instance(&index, &inst, &[], false).unwrap().tint, None);
        inst.shader = "MeshSh".into();
        assert_eq!(binding_from_instance(&index, &inst, &[], false).unwrap().tint, None);
    }

    #[test]
    fn keeps_the_authored_slot_and_uses_source_local_textures() {
        let mut index = AssetIndex::default();
        index.textures.insert("paint".into(), "steam/paint.ktx".into());
        index.legacy_textures.insert("paint".into(), "legacy/paint.ktx".into());
        let mut inst = MeshInstance {
            object: 1, name: "seat".into(), resource: "seat".into(), shader: "MeshAlphaTest".into(),
            transform: [0.0; 16], enabled: true, render: true, material: 0,
            events: vec![], motion: vec![],
            lod: Default::default(),
            params: vec![ShaderParam { uniform: "u_diffuse2Tex".into(), value: ParamValue::Texture("Paint".into()) }],
        };
        let binding = binding_from_instance(&index, &inst, &[], true).unwrap();
        assert_eq!(binding.textures, [None, Some("legacy/paint.ktx".into())]);
        assert_eq!(binding.cutout, 0.5);
        assert_eq!(binding.tint, None);
        inst.params.clear();
        assert!(binding_from_instance(&index, &inst, &[], true).is_none());
        assert_eq!(GpuMaterial::default().tint, [0.55; 3]);
        inst.shader = "RockFaceShMesh".into();
        inst.params = vec![
            ShaderParam { uniform: "u_matColor".into(), value: ParamValue::Vec4([0.1, 0.2, 0.3, 0.0]) },
            ShaderParam { uniform: "u_sideGeoTexture".into(), value: ParamValue::Texture("Paint".into()) },
        ];
        let binding = binding_from_instance(&index, &inst, &[], true).unwrap();
        assert_eq!(binding.tint, Some([0.1, 0.2, 0.3]));
        assert!(!binding.has_texture());
    }
}
