//! Conservative per-instance material export; never invent uniforms for other shader families.
use std::{error::Error, fs, path::Path};
use sky_core::scene_edits::MaterialOverride;
use sky_formats::{shader_ref::StageKind, tgcl::{FieldKind, Tgcl, Value}, ShaderRef};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(super) fn apply(assets: &Path, tgcl: &Tgcl, ty: u32, values: &mut [Value], material: &MaterialOverride) -> Result<()> {
    apply_for_platform(assets,tgcl,ty,values,material,super::objects::ExportPlatform::Steam)
}

pub(super) fn apply_for_platform(assets: &Path, tgcl: &Tgcl, ty: u32, values: &mut [Value], material: &MaterialOverride, platform: super::objects::ExportPlatform) -> Result<()> {
    if !material.is_valid() { return Err("无效的物体材质属性".into()); }
    let schema = tgcl.types.get(ty as usize).ok_or("missing mesh schema")?;
    let shader_index = schema.fields.iter().position(|f| f.name == "shaderName").ok_or("missing shaderName")?;
    let Some(Value::Str(shader)) = values.get(shader_index) else { return Err("invalid shaderName".into()); };
    if !shader.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_') { return Err("invalid shaderName".into()); }
    let mut updates = Vec::new();
    if let Some(roughness) = material.roughness {
        let field = match shader.as_str() {
            "Brushstroke" => "u_roughness",
            "GrassShMesh" | "RockFaceShMesh" => "u_matRoughness",
            _ => return Err(format!("材质 {shader} 不支持已验证的原生粗糙度字段；该属性仅能在编辑器预览，请重置材质覆盖后导出").into()),
        };
        updates.push((field, [roughness, 0.0, 0.0, 0.0], 0u32, 1u8));
    }
    if let Some(rgb) = material.emissive {
        if !matches!(shader.as_str(), "Brushstroke") {
            return Err(format!("材质 {shader} 不支持已验证的 RGB 自发光字段；该属性仅能在编辑器预览，请重置材质覆盖后导出").into());
        }
        // Native Brushstroke emission is additionally modulated by its authored base texture.
        updates.push(("u_emissiveMult", [rgb[0] * material.emissive_strength, rgb[1] * material.emissive_strength, rgb[2] * material.emissive_strength, 0.0], 1u32, 3u8));
    }
    if updates.is_empty() { return Ok(()); }
    for variant in platform.shader_variants() {
        let reflection = ShaderRef::parse(&fs::read(assets.join("initial/Data/Shaders/Bin").join(format!("{shader}-{variant}.{}.ref",platform.shader_suffix())))?)?;
        let stage = reflection.stage(StageKind::Fragment).ok_or("missing fragment reflection")?;
        for (name, _, _, expected_type) in &updates {
            if !stage.blocks.iter().flat_map(|b| &b.members).any(|member| member.name == *name && member.ty == *expected_type) {
                return Err(format!("{shader}-{variant} 不存在兼容材质字段 {name}").into());
            }
        }
    }
    let index = schema.fields.iter().position(|f| f.name == "shaderParams").ok_or("missing shaderParams")?;
    let FieldKind::StructArray(param_type) = schema.fields[index].kind else { return Err("invalid shaderParams".into()); };
    let param = tgcl.types.get(param_type as usize).ok_or("missing shader parameter type")?;
    if param.fields.len() != 4 || !param.fields.iter().all(|field| match field.name.as_str() {
        "uniformName" | "texValue" => field.kind == FieldKind::Str,
        "vecValue" => field.kind == FieldKind::Pod(16),
        "valueType" => field.kind == FieldKind::Pod(4),
        _ => false,
    }) { return Err("unsupported shader parameter schema".into()); }
    let field = |name: &str| param.fields.iter().position(|f| f.name == name).ok_or_else(|| format!("missing {name}"));
    let uniform = field("uniformName")?;
    let vector = field("vecValue")?;
    let kind = field("valueType")?;
    let texture = field("texValue")?;
    let Some(Value::Structs(params)) = values.get_mut(index) else { return Err("invalid shader parameter array".into()); };
    for (name, value, value_type, _) in updates {
        let mut row = vec![Value::Pod(Vec::new()); param.fields.len()];
        row[uniform] = Value::Str(name.into());
        row[vector] = Value::Pod(value.into_iter().flat_map(f32::to_le_bytes).collect());
        row[kind] = Value::Pod(value_type.to_le_bytes().to_vec());
        row[texture] = Value::Str(String::new());
        params.retain(|row| !matches!(row.get(uniform), Some(Value::Str(old)) if old == name));
        params.push(row);
    }
    Ok(())
}
