//! Convert retained imported geometry into explicit native static-mesh dependencies.
use super::objects::{check_material_for_platform, check_shader_for_platform, check_texture_for_platform, ExportPlatform, donor_values, floats, set};
use glam::{Mat3, Mat4, Vec3};
use sha2::{Digest, Sha256};
use sky_core::{imported_model::{ImportedImage, ImportedMaterial, ImportedModel, ImportedPrimitive}, scene_edits::PropNode};
use sky_formats::{luadefs, mesh_write::{write_static_mesh, StaticMeshInput, StaticMeshTarget}, tgcl::{FieldKind, Value}, Mesh, Tgcl};
use std::{collections::HashMap, error::Error, fs, io::Cursor, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Baked = (Vec<Vec<Value>>, Option<String>, Vec<(String, Vec<u8>)>);
const SHADER: &str = "MeshSlNoShadows";
const MAX_DEPENDENCY_BYTES: usize = 256 * 1024 * 1024;

fn check_dependency_budget(files: &[(String,Vec<u8>)], additional: usize) -> Result<()> {
    let size=files.iter().try_fold(additional,|size,(_,bytes)|size.checked_add(bytes.len()));
    if size.is_none_or(|size|size>MAX_DEPENDENCY_BYTES) {return Err("模型原生网格/纹理依赖超过 256 MiB 导出预算，请缩小贴图或拆分模型".into());}
    Ok(())
}

fn name(level: &str, bytes: &[u8]) -> String {
    let level_hash = format!("{:x}", Sha256::digest(level.as_bytes()));
    format!("SkyRust_{}_{:x}", &level_hash[..16], Sha256::digest(bytes))
}

fn material_supported(material: &ImportedMaterial) -> Result<()> {
    let reason = if material.alpha_mode != "OPAQUE" || material.base_color[3] != 1.0 { Some("透明/遮罩材质") }
        else if material.double_sided { Some("双面材质") }
        else if material.metallic != 0.0 || material.roughness != 1.0 || material.metallic_roughness_texture.is_some() { Some("金属度/粗糙度 PBR 参数或贴图") }
        else if material.emissive != [0.0;3] || material.emissive_texture.is_some() { Some("自发光参数或贴图") }
        else { None };
    if let Some(reason) = reason { return Err(format!("材质“{}”包含当前原生静态导出尚未验证的{reason}，请先转换为单面不透明漫反射材质", material.name).into()); }
    Ok(())
}

fn geometry(primitive: &ImportedPrimitive) -> Result<(Vec<[f32;3]>,Vec<[f32;3]>,Vec<u32>)> {
    let matrix = Mat4::from_cols_array(&primitive.transform);
    let linear = Mat3::from_mat4(matrix);
    let determinant = linear.determinant();
    if !determinant.is_finite() || determinant.abs() < 1e-12 { return Err("模型变换包含奇异缩放，无法正确生成法线".into()); }
    let normal_matrix = linear.inverse().transpose();
    let positions = primitive.positions.iter().map(|p| matrix.transform_point3(Vec3::from_array(*p)).to_array()).collect();
    let normals = primitive.normals.iter().map(|n| {
        let n = normal_matrix * Vec3::from_array(*n);
        if !n.is_finite() || n.length_squared() < 1e-20 { return Err("模型包含无法归一化的法线".into()); }
        Ok(n.normalize().to_array())
    }).collect::<Result<Vec<_>>>()?;
    let mut indices = primitive.indices.clone();
    if determinant < 0.0 { for face in indices.chunks_exact_mut(3) { face.swap(1,2); } }
    Ok((positions,normals,indices))
}

fn texture(image: &ImportedImage) -> Result<Vec<u8>> {
    let format = match image.mime_type.as_str() { "image/png" => image::ImageFormat::Png, "image/jpeg" => image::ImageFormat::Jpeg, _ => return Err("仅支持原始 PNG/JPEG 纹理".into()) };
    let (width,height)=image::ImageReader::with_format(Cursor::new(&image.bytes),format).into_dimensions()?;
    if width==0 || height==0 || width>8192 || height>8192 || width as u64 * height as u64 * 4 > 64*1024*1024 {
        return Err("纹理尺寸超出 8192×8192 或 RGBA 数据超过 64 MiB 导出预算".into());
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(&image.bytes),format);
    let mut limits = image::Limits::default();
    limits.max_image_width=Some(8192); limits.max_image_height=Some(8192); limits.max_alloc=Some(128*1024*1024);
    reader.limits(limits);
    let decoded=reader.decode()?.to_rgba8();
    let (width,height)=decoded.dimensions();
    if width as u64 * height as u64 * 4 > 64*1024*1024 { return Err("纹理 RGBA 数据超过 64 MiB 导出预算".into()); }
    // A stale/tampered browser cache must never silently change exported pixels.
    if let (Some(w),Some(h),Some(pixels))=(image.width,image.height,&image.rgba8) {
        if w!=width || h!=height || pixels.as_slice()!=decoded.as_raw().as_slice() {
            return Err(format!("纹理“{}”原图解码与预览缓存不一致，请重新导入后导出",image.name).into());
        }
    }
    Ok(sky_formats::ktx::write_rgba8(width,height,decoded.as_raw(),true)?)
}

pub(super) fn bake(assets: &Path, level: &str, tgcl: &Tgcl, ty: u32, _node: &PropNode, model: &ImportedModel, platform: ExportPlatform) -> Result<Baked> {
    if !model.is_valid() { return Err("导入模型数据无效，请重新导入 OBJ/glTF/GLB".into()); }
    let schema=tgcl.types.get(ty as usize).filter(|t|t.name=="LevelMesh").ok_or("missing native LevelMesh schema")?;
    let param=schema.fields.iter().find_map(|f|match f.kind {FieldKind::StructArray(p) if f.name=="shaderParams"=>tgcl.types.get(p as usize),_=>None}).ok_or("missing native shader parameter schema")?;
    let mut defs=luadefs::parse(&fs::read_to_string(assets.join(level).join("Resources.lua"))?);
    for file in ["ShaderDefs.lua","ImageDefs.lua","MeshDefs.lua"] { defs.extend(luadefs::parse(&fs::read_to_string(assets.join("initial/Data/Resources").join(file))?)); }
    if !defs.iter().any(|d|d.kind=="Shader" && d.name==SHADER) {return Err("目标地图未注册静态漫反射 shader".into());}
    for tex in ["White","UpNormal"] {check_texture_for_platform(assets,&defs,tex,platform)?;}
    let mut placements=Vec::new(); let mut registrations=String::new(); let mut dependencies=Vec::new();
    let mut textures=HashMap::<u32,String>::new();
    for (index,primitive) in model.primitives.iter().enumerate() {
        let result=(|| -> Result<Vec<Value>> {
            let material=primitive.material.map(|i|&model.materials[i as usize]);
            if let Some(material)=material {material_supported(material)?;}
            let (positions,normals,indices)=geometry(primitive)?;
            let label=format!("SkyRustImported{index}");
            let bytes=write_static_mesh(&StaticMeshInput{name:&label,positions:&positions,normals:&normals,uvs:&primitive.uvs,indices:&indices},match platform {ExportPlatform::Steam=>StaticMeshTarget::SteamV32,ExportPlatform::Android=>StaticMeshTarget::AndroidV32})?;
            let mesh=Mesh::parse(&bytes)?;
            check_shader_for_platform(assets,SHADER,&mesh,platform)?;
            let donor=tgcl.objects_of("LevelMesh").find(|o|o.bool("baked")==Some(false) && o.bool("render")==Some(true) && o.bool("enabled")==Some(true) && check_material_for_platform(assets,&defs,*o,&mesh,None,platform).is_ok()).ok_or("目标地图没有兼容的原生未烘焙 LevelMesh 模板")?;
            let mut values=donor_values(tgcl,ty,donor)?;
            let mesh_name=name(level,&bytes);
            let mesh_registration=format!(r#"resource "Mesh" "{mesh_name}" {{ source = "{mesh_name}.fbx", computeOcclusions = false, computeEdges = false, computeAdjacency = false, compressPositions = false, compressUvs = false, stripUv13 = false, stripNormals = false, forceIndex32 = {}, registerCollision = false, stripAnimation = false }}"#,positions.len()>u16::MAX as usize);
            if defs.iter().any(|d|d.kind=="Mesh" && d.name.eq_ignore_ascii_case(&mesh_name)) {return Err("导入网格资源名与地图中已有资源冲突".into());}
            registrations.push_str(&mesh_registration);registrations.push('\n');
            check_dependency_budget(&dependencies,bytes.len())?;
            dependencies.push((format!("initial/Data/Meshes/Bin/{mesh_name}.mesh"),bytes));
            let mut diffuse="White".to_string();
            if let Some(image_index)=material.and_then(|m|m.base_color_texture) {
                if let Some(cached)=textures.get(&image_index) { diffuse=cached.clone(); }
                else {
                    let bytes=texture(&model.images[image_index as usize])?;diffuse=name(level,&bytes);
                    if defs.iter().any(|d|d.kind=="Image" && d.name.eq_ignore_ascii_case(&diffuse)) {return Err("导入纹理资源名与地图中已有资源冲突".into());}
                    let path=format!("initial/Data/Images/Bin/{}/{diffuse}.ktx",platform.texture_format());
                    if !dependencies.iter().any(|(existing,_)|existing==&path) {
                        registrations.push_str(&format!("resource \"Image\" \"{diffuse}\" {{ source = \"{diffuse}.png\", gammaCorrection = true, disableMips = true }}\n"));
                        check_dependency_budget(&dependencies,bytes.len())?;
                        dependencies.push((path,bytes));
                    }
                    textures.insert(image_index,diffuse.clone());
                }
            }
            set(schema,&mut values,"resourceName",Value::Str(mesh_name))?;
            set(schema,&mut values,"shaderName",Value::Str(SHADER.into()))?;
            set(schema,&mut values,"useCustomShader",Value::Pod(vec![1]))?;
            let color=material.map(|m|m.base_color).unwrap_or([1.0;4]);
            let param_field=schema.fields.iter().position(|f|f.name=="shaderParams").ok_or("missing shaderParams")?;
            let template=match &values[param_field] { Value::Structs(params)=>params.first().filter(|p|p.len()==param.fields.len()).cloned(), _=>None }.ok_or("目标原生模板没有可复制的材质参数结构")?;
            let mut params=Vec::new();
            for (uniform,tex,vector,kind) in [("u_diffuse1Tex",diffuse.as_str(),[0.0;4],2u32),("u_diffuse2Tex","White",[0.0;4],2),("u_normTex","UpNormal",[0.0;4],2),("u_lightTex","White",[0.0;4],2),("u_diffuseColor","",color,1),("u_diffuse1TexScale","",[1.0;4],0),("u_normTexScale","",[1.0;4],0),("u_diffuse2TexOffset","",[0.0;4],1)] {
                let mut fields=template.clone();
                set(param,&mut fields,"uniformName",Value::Str(uniform.into()))?;set(param,&mut fields,"texValue",Value::Str(tex.into()))?;
                set(param,&mut fields,"vecValue",floats(vector))?;set(param,&mut fields,"valueType",Value::Pod(kind.to_le_bytes().to_vec()))?;params.push(fields);
            }
            set(schema,&mut values,"shaderParams",Value::Structs(params))?;
            Ok(values)
        })().map_err(|error|format!("模型“{}”第 {} 个网格导出失败：{error}",model.name,index+1))?;
        placements.push(result);
    }
    Ok((placements,Some(registrations),dependencies))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn primitive()->ImportedPrimitive {ImportedPrimitive{positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.];3],indices:vec![0,1,2],material:None,transform:Mat4::IDENTITY.to_cols_array()}}
    #[test]
    fn transforms_normals_and_reflected_winding() {
        let mut p=primitive();p.transform=Mat4::from_scale_rotation_translation(Vec3::new(-2.,3.,4.),glam::Quat::IDENTITY,Vec3::new(5.,6.,7.)).to_cols_array();
        let (positions,normals,indices)=geometry(&p).unwrap();assert_eq!(positions[1],[3.,6.,7.]);assert_eq!(normals[0],[0.,0.,1.]);assert_eq!(indices,[0,2,1]);
        p.transform=Mat4::from_scale(Vec3::new(0.,1.,1.)).to_cols_array();assert!(geometry(&p).is_err());
    }
    #[test]
    fn decodes_original_png_and_rejects_stale_preview_pixels() {
        let pixels=vec![12,34,56,255];
        let buffer=image::RgbaImage::from_raw(1,1,pixels.clone()).unwrap();
        let mut encoded=Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(buffer).write_to(&mut encoded,image::ImageFormat::Png).unwrap();
        let mut source=ImportedImage{name:"test.png".into(),mime_type:"image/png".into(),bytes:encoded.into_inner(),width:Some(1),height:Some(1),rgba8:Some(pixels.clone())};
        let bytes=texture(&source).unwrap();let parsed=sky_formats::ktx::Ktx::parse(&bytes).unwrap();
        assert_eq!(parsed.header.width,1);assert!(parsed.is_srgb());
        let level=&parsed.levels[0];assert_eq!(&bytes[level.offset..level.offset+level.len],pixels);
        source.rgba8=Some(vec![255;4]);assert!(texture(&source).is_err());
        source.rgba8=None;source.width=None;source.height=None;source.bytes=b"not png".to_vec();assert!(texture(&source).is_err());
    }
    #[test]
    fn rejects_unsupported_materials_without_silent_loss() {
        let mut m=ImportedMaterial{name:"test".into(),base_color:[1.;4],metallic:0.,roughness:1.,emissive:[0.;3],base_color_texture:None,metallic_roughness_texture:None,emissive_texture:None,alpha_mode:"OPAQUE".into(),alpha_cutoff:0.5,double_sided:false};
        assert!(material_supported(&m).is_ok());m.emissive_texture=Some(0);assert!(material_supported(&m).is_err());m.emissive_texture=None;m.metallic=1.;assert!(material_supported(&m).is_err());
    }
}
