//! Native APK scene export; current verified Android resources use the shared scene baker.
//! Repacking and unsigned/split-signature policy belong to apk_export.
use anyhow::{bail, ensure, Context, Result};
use glam::Mat4;
use sha2::{Digest, Sha256};
use sky_core::{scene_edits::{OriginalEdit, OriginalTarget, SceneEdits}, Reader};
use sky_formats::{level, tgcl::{FieldKind, Tgcl}};
use std::{collections::{HashMap,HashSet}, fs, io::{Cursor, Read, Seek}, path::{Path,PathBuf}};
use zip::ZipArchive;
use crate::apk_export::{self, AssetPatch, ExportReport};

const MAX_ENTRY: u64 = 512 << 20;
fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
fn file_sha(path: &Path) -> Result<String> {
    let mut file=fs::File::open(path)?;let mut digest=Sha256::new();let mut buffer=[0;128*1024];
    loop {let count=file.read(&mut buffer)?;if count==0 {break;}digest.update(&buffer[..count]);}
    Ok(format!("{:x}",digest.finalize()))
}
fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(offset..offset+4).context("截断的TGCL头")?.try_into()?))
}
fn level_stem(path: &str) -> Result<&str> {
    ensure!(!path.contains(['\\', ':']) && !path.chars().any(char::is_control), "无效的APK地图路径");
    let parts: Vec<_> = path.split('/').collect();
    let parts = if parts.first().is_some_and(|p| p.eq_ignore_ascii_case("initial") || p.eq_ignore_ascii_case("zlegacy")) {
        &parts[1..]
    } else {
        &parts[..]
    };
    ensure!(parts.len()==3 && parts[0].eq_ignore_ascii_case("Data") && parts[1].eq_ignore_ascii_case("Levels")
        && !parts[2].is_empty() && parts[2]!="." && parts[2]!="..", "APK地图路径必须为 Data/Levels/地图名");
    Ok(parts[2])
}
fn validate_scene(scene: &SceneEdits, dir: &str) -> Result<()> {
    ensure!(level_stem(&scene.level)?.eq_ignore_ascii_case(level_stem(dir)?), "场景地图与选中的APK地图不一致");
    ensure!(scene.nodes().is_empty() && scene.imported_models().is_empty(), "APK场景导出目前不支持新增物体、原版副本、导入模型或材质覆盖；请先移除这些改动");
    ensure!(scene.terrain_stamps().is_empty() && scene.clay_stamps().is_empty(), "APK场景导出目前不支持地形或笔刷改动");
    ensure!(scene.animations().is_empty(), "APK场景导出目前不支持动画");
    ensure!(!scene.original_edits().is_empty(), "场景没有可导出的APK原版网格改动");
    ensure!(scene.original_edits().iter().all(|e|matches!(e.target,OriginalTarget::Instance(_))), "APK场景导出目前不支持原版地形块改动");
    Ok(())
}
fn read_unique<R: Read + Seek>(zip: &mut ZipArchive<R>, expected: &str) -> Result<Vec<u8>> {
    let matches: Vec<_> = zip.file_names().filter(|name|name.eq_ignore_ascii_case(expected)).map(str::to_owned).collect();
    ensure!(matches.len()==1, "APK资源缺失或存在大小写歧义：{expected}");
    let mut entry=zip.by_name(&matches[0])?;
    ensure!(entry.size()<=MAX_ENTRY && !entry.encrypted(), "APK资源过大或已加密：{expected}");
    let mut bytes=Vec::new(); (&mut entry).take(MAX_ENTRY+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_ENTRY, "APK资源解压超过限制：{expected}");
    Ok(bytes)
}
fn skip_fields(reader: &mut Reader<'_>, tgcl: &Tgcl, ty: u32, visit: &mut dyn FnMut(&str,usize), depth: usize) -> Result<()> {
    ensure!(depth<=32, "TGCL结构嵌套过深");
    for field in &tgcl.types.get(ty as usize).context("无效的TGCL类型")?.fields {
        visit(&field.name,reader.pos());
        match field.kind {
            FieldKind::Pod(size)=>reader.skip(size as usize)?,
            FieldKind::Str=>{reader.cstr()?;},
            FieldKind::Ref=>reader.skip(4)?,
            FieldKind::RefArray=>{let count=reader.u32()? as usize;reader.skip(count.checked_mul(4).context("TGCL引用数量溢出")?)?;},
            FieldKind::StructArray(ty)=>{let count=reader.u32()?;for _ in 0..count {skip_fields(reader,tgcl,ty,&mut |_,_|{},depth+1)?;}},
        }
    }
    Ok(())
}
fn patch_objects(original: &[u8], edits: &[OriginalEdit]) -> Result<Vec<u8>> {
    ensure!(word(original,40)? as usize==original.len(), "TGCL原始文件长度不匹配");
    let tgcl=Tgcl::parse(original)?;
    let instances=level::mesh_instances(&tgcl);
    let mut writes=HashMap::new();
    for edit in edits {
        let OriginalTarget::Instance(index)=edit.target else {bail!("不支持APK地形块编辑");};
        let instance=instances.get(index as usize).with_context(||format!("APK原版网格 #{index} 不存在或版本已改变"))?;
        let object=tgcl.view(instance.object).context("缺少APK原版对象")?;
        ensure!(object.type_name()=="LevelMesh", "APK原版组件 #{index} 不是已验证的LevelMesh");
        let mut fields=Vec::new();
        if edit.deleted {
            for name in ["render","enabled","collision"] {fields.push((name,vec![0]));}
        } else {
            let source=object.floats::<16>("transform").context("APK网格缺少原生transform")?;
            let source_mat=Mat4::from_cols_array(&source);
            ensure!(source_mat.is_finite() && source_mat.determinant().is_finite() && source_mat.determinant()!=0., "APK原版网格 #{index} 变换无效");
            let matrix=sky_render::source_edits::source_instance_transform(&source,edit);
            ensure!(matrix.is_finite() && matrix.determinant().is_finite() && matrix.determinant()!=0., "APK网格编辑产生无效变换");
            fields.push(("transform",matrix.to_cols_array().into_iter().flat_map(f32::to_le_bytes).collect()));
        }
        for (name,bytes) in &fields {ensure!(object.pod(name).is_some_and(|p|p.len()==bytes.len()), "APK网格 #{index} 的 {name} 字段与预期不符");}
        ensure!(writes.insert(instance.object,fields).is_none(), "同一APK原版网格存在重复编辑");
    }
    let mut output=original.to_vec();let mut reader=Reader::at(original,word(original,36)? as usize);
    for (index,object) in tgcl.objects.iter().enumerate() {
        ensure!(reader.u32()?==object.ty && reader.cstr()?==object.name, "APK对象偏移校验失败");
        let fields=writes.remove(&(index as u32));
        let mut spans=Vec::new();
        skip_fields(&mut reader,&tgcl,object.ty,&mut |name,offset| {
            if let Some(bytes)=fields.as_ref().and_then(|fields|fields.iter().find(|(field,_)|*field==name).map(|(_,bytes)|bytes)) {spans.push((offset,bytes));}
        },0)?;
        for (offset,bytes) in spans {output.get_mut(offset..offset+bytes.len()).context("APK修改字段越界")?.copy_from_slice(bytes);}
    }
    ensure!(reader.remaining()==0 && writes.is_empty(), "APK原版对象遍历或编辑目标不完整");
    ensure!(Tgcl::parse(&output)?.objects.len()==tgcl.objects.len(), "APK编辑后对象数量变化");
    Ok(output)
}

struct NativeTree(PathBuf);
impl Drop for NativeTree {fn drop(&mut self) {let _=fs::remove_dir_all(&self.0);}}
fn extract_native_tree<R:Read+Seek>(zip:&mut ZipArchive<R>)->Result<NativeTree> {
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let tree=NativeTree(std::env::temp_dir().join(format!("sky-apk-scene-{}-{nonce}",std::process::id())));
    fs::create_dir(&tree.0)?;
    let mut used=HashSet::new();let mut total=0u64;
    for index in 0..zip.len() {
        let mut entry=zip.by_index(index)?;
        let Some(relative)=entry.name().strip_prefix("assets/Data/") else {continue;};
        if entry.is_dir() {continue;}
        let parts:Vec<_>=relative.split('/').collect();
        if !matches!(parts.first().copied(),Some("Levels"|"Meshes"|"Resources"|"Shaders"|"Images"|"Volumes"|"BlobPrefabs")) {continue;}
        ensure!(parts.len()>=2 && parts.iter().all(|p|!p.is_empty()&&*p!="."&&*p!=".."&&!p.contains(['\\',':'])&&!p.chars().any(char::is_control)&&!p.ends_with(['.',' '])),"APK资源路径不安全");
        ensure!(entry.unix_mode().is_none_or(|mode|mode&0o170000==0||mode&0o170000==0o100000),"APK资源不是普通文件");
        ensure!(!entry.encrypted()&&entry.size()<=MAX_ENTRY&&used.insert(relative.to_ascii_lowercase()),"APK资源加密、过大或重复");
        total=total.checked_add(entry.size()).context("APK资源大小溢出")?;
        ensure!(total<=4<<30&&used.len()<=40_000,"APK资源超出隔离导出限制");
        let destination=tree.0.join("initial/Data").join(relative);
        fs::create_dir_all(destination.parent().context("资源目录缺失")?)?;
        let mut output=fs::OpenOptions::new().write(true).create_new(true).open(destination)?;
        let copied=std::io::copy(&mut (&mut entry).take(MAX_ENTRY+1),&mut output)?;
        ensure!(copied==entry.size(),"APK资源解压长度不匹配");
    }
    ensure!(!used.is_empty(),"APK没有可用原生资源");
    Ok(tree)
}
fn normalize_native_scene(scene:&str,dir:&str)->Result<String> {
    let mut scene:SceneEdits=serde_json::from_str(scene).context("无效的APK场景数据")?;
    let stem=level_stem(dir)?;
    let scene_stem=level_stem(&scene.level)?;
    ensure!(scene_stem.eq_ignore_ascii_case(stem),"场景地图与选中的APK地图不一致");
    let normalized=format!("initial/data/levels/{}",stem.to_ascii_lowercase());
    let previous=scene.level.clone();scene.level=normalized.clone();
    let ids:Vec<_>=scene.nodes().iter().map(|node|node.id).collect();
    for id in ids {scene.mutate_node(id,|node| {
        if let Some(key)=node.asset_key.as_mut() {if key.to_ascii_lowercase().starts_with("zlegacy/data/") {*key=format!("initial/{}",&key[8..]);}}
        if let Some(source)=node.source_instance.as_mut() {if source.level.eq_ignore_ascii_case(&previous) {source.level=normalized.clone();}}
        if let Some(destination)=node.destination_dir.as_mut() {if destination.to_ascii_lowercase().starts_with("zlegacy/data/") {*destination=format!("initial/{}",&destination[8..]);}}
    }).context("规范化APK节点失败")?;}
    Ok(serde_json::to_string(&scene)?)
}
fn native_patches<R: Read + Seek>(zip: &mut ZipArchive<R>, dir: &str, scene: &str, confirm_skipped: impl FnOnce(&str) -> bool) -> Result<Option<Vec<AssetPatch>>> {
    let tree=extract_native_tree(zip)?;
    let normalized=format!("initial/Data/Levels/{}",level_stem(dir)?);
    let scene=normalize_native_scene(scene,dir)?;
    let Some(resources) = crate::steam_patch::build_apk_resources(&tree.0, &normalized, &scene, confirm_skipped)? else {
        return Ok(None);
    };
    let mut patches=Vec::new();
    for (relative,original,patched) in resources {
        let Some(bytes)=patched else {bail!("APK导出不支持删除资源文件：{relative}");};
        let Some(path)=relative.strip_prefix("initial/") else {bail!("APK导出产生了非Android资源路径：{relative}");};
        let original_sha256=original.as_ref().map(|bytes|sha(bytes));
        patches.push(AssetPatch{path:path.to_owned(),original_sha256,bytes});
    }
    ensure!(!patches.is_empty(),"场景没有可导出的APK修改");
    Ok(Some(patches))
}

/// Produces an unsigned, unaligned APK/split container. No source APK is changed.
pub fn export(source: &Path, output: &Path, dir: &str, scene: &str, confirm_skipped: impl FnOnce(&str) -> bool) -> Result<Option<ExportReport>> {
    let scene_json=scene;
    let scene:SceneEdits=serde_json::from_str(scene_json).context("无效的APK场景数据")?;
    let source_hash=file_sha(source)?;
    let layout=apk_export::inspect(source)?;
    let matches:Vec<_>=layout.levels.iter().filter(|level|level_stem(&level.path).is_ok_and(|stem|level_stem(dir).is_ok_and(|want|stem.eq_ignore_ascii_case(want)))).collect();
    ensure!(matches.len()==1, "APK地图不存在或多个split含同名地图");
    let selected=matches[0];
    ensure!(selected.supported && layout.verified_manifest, "APK版本、manifest或地图schema尚未验证，拒绝导出");
    let path=format!("{}/Objects.level.bin",selected.path);
    let mut zip=ZipArchive::new(fs::File::open(source)?)?;
    if selected.split.is_none() && [51,60,61].contains(&selected.baked_version) {
        let Some(patches) = native_patches(&mut zip, &selected.path, scene_json, confirm_skipped)? else {
            return Ok(None);
        };
        ensure!(file_sha(source)?==source_hash,"源APK在导出过程中发生变化，请重新加载");
        return apk_export::export(source,output,&selected.path,&patches).map(Some);
    }
    validate_scene(&scene,dir)?;
    let original=if let Some(split)=&selected.split {
        let bytes=read_unique(&mut zip,split)?;
        read_unique(&mut ZipArchive::new(Cursor::new(bytes))?,&format!("assets/{path}"))?
    } else {read_unique(&mut zip,&format!("assets/{path}"))?};
    let bytes=patch_objects(&original,scene.original_edits())?;
    // Re-read before repacking: never bind saved ordinals to a changed source archive.
    ensure!(file_sha(source)?==source_hash,"源APK在导出过程中发生变化，请重新加载");
    apk_export::export(source,output,&selected.path,&[AssetPatch{path,original_sha256:Some(sha(&original)),bytes}]).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_core::scene_edits::{PropKind,PropNode};
    #[test]
    fn rejects_unsupported_changes_and_mismatched_levels() {
        let mut scene=SceneEdits::new("apk-test".into(),"zlegacy/data/levels/candlespace".into());
        let edit=OriginalEdit{target:OriginalTarget::Instance(0),position:[0.;3],rotation:[0.;3],scale:[1.;3],deleted:true};
        scene.upsert_original(edit).unwrap();
        assert!(validate_scene(&scene,"Data/Levels/CandleSpace").is_ok());
        assert!(validate_scene(&scene,"Data/Levels/Dawn").is_err());
        scene.add_node(PropNode::new(PropKind::Block,[0.;3])).unwrap();
        assert!(validate_scene(&scene,"Data/Levels/CandleSpace").is_err());
        assert!(level_stem("Data/Levels/../CandleSpace").is_err());
    }
    #[test]
    fn native_scene_normalization_preserves_models_and_source_identity() {
        let mut scene=SceneEdits::new("source-library".into(),"zlegacy/data/levels/candlespace".into());
        let mut asset=PropNode::new(PropKind::Asset,[0.;3]);asset.asset_key=Some("zlegacy/data/meshes/bin/boat.mesh".into());scene.add_node(asset).unwrap();
        let model=sky_core::imported_model::ImportedModel{version:1,id:format!("model-{}","a".repeat(64)),name:"triangle.obj".into(),primitives:vec![sky_core::imported_model::ImportedPrimitive{positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.];3],indices:vec![0,1,2],material:None,transform:Mat4::IDENTITY.to_cols_array()}],materials:vec![],images:vec![]};
        let key=scene.add_imported_model(model).unwrap();let mut imported=PropNode::new(PropKind::Asset,[1.;3]);imported.asset_key=Some(key);scene.add_node(imported).unwrap();
        let output=normalize_native_scene(&serde_json::to_string(&scene).unwrap(),"Data/Levels/CandleSpace").unwrap();let output:SceneEdits=serde_json::from_str(&output).unwrap();
        assert_eq!(output.library,"source-library");assert_eq!(output.level,"initial/data/levels/candlespace");assert_eq!(output.nodes()[0].asset_key.as_deref(),Some("initial/data/meshes/bin/boat.mesh"));assert_eq!(output.nodes()[1].asset_key,scene.nodes()[1].asset_key);
        assert!(normalize_native_scene(&serde_json::to_string(&scene).unwrap(),"Data/Levels/Dawn").is_err());
    }
    #[test]
    fn nested_zip_entry_matching_is_unique_and_case_insensitive() {
        use std::io::Write;
        let mut writer=zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in ["assets/Data/Levels/CandleSpace/Objects.level.bin","other"] {writer.start_file(name,zip::write::SimpleFileOptions::default()).unwrap();writer.write_all(b"original").unwrap();}
        let bytes=writer.finish().unwrap().into_inner();
        assert_eq!(read_unique(&mut ZipArchive::new(Cursor::new(bytes)).unwrap(),"ASSETS/data/levels/candlespace/objects.level.bin").unwrap(),b"original");
    }
    #[test]
    #[ignore = "requires the latest APK fixture in SKY_TEST_APK_LATEST"]
    fn latest_apk_single_component_and_delete() {
        let source = std::env::var_os("SKY_TEST_APK_LATEST").unwrap();
        let mut zip = ZipArchive::new(fs::File::open(source).unwrap()).unwrap();
        let tree = extract_native_tree(&mut zip).unwrap();
        for level in ["CandleSpace", "Dawn"] {
            let dir = format!("initial/Data/Levels/{level}");
            let apk_dir = format!("Data/Levels/{level}");
            let object_path = format!("{dir}/Objects.level.bin");
            let original = fs::read(tree.0.join(&object_path)).unwrap();
            let stock = Tgcl::parse(&original).unwrap();
            let instances = level::mesh_instances(&stock);
            let instance = instances.iter().enumerate().find(|(_, mesh)| {
                stock.view(mesh.object).is_some_and(|object| object.bool("render") == Some(true))
            }).map(|(index, mesh)| (index as u32, mesh.object)).unwrap();
            for (place, delete) in [(true, false), (false, true), (true, true)] {
                let mut scene = SceneEdits::new("apk-test".into(), format!("zlegacy/data/levels/{}", level.to_ascii_lowercase()));
                if place { scene.add_node(PropNode::new(PropKind::Block, [1., 2., 3.])).unwrap(); }
                if delete {
                    scene.upsert_original(OriginalEdit { target: OriginalTarget::Instance(instance.0), position: [0.; 3], rotation: [0.; 3], scale: [1.; 3], deleted: true }).unwrap();
                }
                let json = normalize_native_scene(&serde_json::to_string(&scene).unwrap(), &apk_dir).unwrap();
                let patches = crate::steam_patch::build_apk_resources(&tree.0, &dir, &json, |summary| panic!("unexpected skips: {summary}"))
                    .unwrap_or_else(|error| panic!("{level}, place={place}, delete={delete}: {error:#}")).unwrap();
                let patched = patches.iter().find(|(path, _, _)| path == &object_path).unwrap();
                let output = Tgcl::parse(patched.2.as_ref().unwrap()).unwrap();
                assert_eq!(output.objects.len(), stock.objects.len() + usize::from(place));
                if delete { assert_eq!(output.view(instance.1).unwrap().bool("render"), Some(false)); }
                assert_eq!(fs::read(tree.0.join(&object_path)).unwrap(), original);
            }
            if level == "CandleSpace" {
                let beamo = level::beamo_instances(&stock, &level::materials(&stock));
                let (beamo_index, beamo_mesh) = beamo.iter().enumerate().find(|(_, mesh)| {
                    stock.view(mesh.object).is_some_and(|object| object.type_name() == "Beamo")
                }).unwrap();
                let mut scene = SceneEdits::new("apk-test".into(), dir.to_ascii_lowercase());
                scene.upsert_original(OriginalEdit {
                    target: OriginalTarget::Instance((instances.len() + beamo_index) as u32),
                    position: [0.; 3], rotation: [0.; 3], scale: [1.; 3], deleted: true,
                }).unwrap();
                let only_delete = serde_json::to_string(&scene).unwrap();
                let error = crate::steam_patch::build_apk_resources(&tree.0, &dir, &only_delete, |_| panic!("nothing to confirm")).unwrap_err();
                assert!(error.to_string().contains("Beamo"));
                scene.add_node(PropNode::new(PropKind::Block, [1., 2., 3.])).unwrap();
                let json = serde_json::to_string(&scene).unwrap();
                assert!(crate::steam_patch::build_apk_resources(&tree.0, &dir, &json, |summary| {
                    assert!(summary.contains("Beamo"));
                    false
                }).unwrap().is_none());
                let patches = crate::steam_patch::build_apk_resources(&tree.0, &dir, &json, |summary| {
                    assert!(summary.contains("Beamo"));
                    true
                }).unwrap().unwrap();
                let patched = patches.iter().find(|(name, _, _)| name == &object_path).unwrap();
                let output = Tgcl::parse(patched.2.as_ref().unwrap()).unwrap();
                assert_eq!(output.objects.len(), stock.objects.len() + 1);
                let ordinal = beamo_mesh.object as usize;
                assert_eq!(serde_json::to_value(&output.objects[ordinal]).unwrap(), serde_json::to_value(&stock.objects[ordinal]).unwrap());
            }
        }
    }

    #[test]
    #[ignore = "requires the latest APK fixture in SKY_TEST_APK_LATEST"]
    fn latest_apk_outfit_furniture_placement() {
        let source = std::env::var_os("SKY_TEST_APK_LATEST").unwrap();
        let mut zip = ZipArchive::new(fs::File::open(source).unwrap()).unwrap();
        let tree = extract_native_tree(&mut zip).unwrap();
        let dir = "initial/Data/Levels/CandleSpace";
        let path = format!("{dir}/Objects.level.bin");
        let original = fs::read(tree.0.join(&path)).unwrap();
        let stock = Tgcl::parse(&original).unwrap();
        let mut scene = SceneEdits::new("apk-test".into(), "zlegacy/data/levels/candlespace".into());
        for asset in ["chairxmas", "pastryteatable"] {
            let mut node = PropNode::new(PropKind::Asset, [1., 2., 3.]);
            node.asset_key = Some(format!("zlegacy/data/meshes/bin/charskykid_prop_{asset}_compocc_zippos_zipuvs_stripuv13_stripnorm.mesh"));
            scene.add_node(node).unwrap();
        }
        let json = normalize_native_scene(&serde_json::to_string(&scene).unwrap(), "Data/Levels/CandleSpace").unwrap();
        let patches = crate::steam_patch::build_apk_resources(&tree.0, dir, &json, |summary| panic!("unexpected skips: {summary}")).unwrap().unwrap();
        let objects = patches.iter().find(|(name, _, _)| name == &path).unwrap();
        let patched = Tgcl::parse(objects.2.as_ref().unwrap()).unwrap();
        assert_eq!(patched.objects.len(), stock.objects.len() + 2);
        let resources = patches.iter().find(|(name, _, _)| name.ends_with("/Resources.lua")).unwrap();
        let registry = String::from_utf8_lossy(resources.2.as_ref().unwrap());
        for dependency in ["CharRampXmas", "CharRampEvents"] {
            assert!(registry.to_ascii_lowercase().contains(&dependency.to_ascii_lowercase()), "missing {dependency}");
        }
        assert_eq!(fs::read(tree.0.join(path)).unwrap(), original);
    }

    #[test]
    #[ignore="requires SKY_TEST_APK_LATEST; latest APK native scene/export read-only source integration"]
    fn latest_apk_model_texture_animation_terrain_clone_delete_round_trip() {
        use sky_core::{imported_model::{ImportedModel,ImportedPrimitive,ImportedMaterial,ImportedImage},scene_edits::{SourceInstance,TerrainStamp,AnimationTarget,ObjectAnimation,ObjectKeyframe}};
        let source=std::env::var_os("SKY_TEST_APK_LATEST").expect("set SKY_TEST_APK_LATEST");let source=Path::new(&source);
        let before=file_sha(source).unwrap();let mut zip=ZipArchive::new(fs::File::open(source).unwrap()).unwrap();
        let original=read_unique(&mut zip,"assets/Data/Levels/CandleSpace/Objects.level.bin").unwrap();let stock=Tgcl::parse(&original).unwrap();let instances=level::mesh_instances(&stock);assert!(instances.len()>1);
        let terrain=read_unique(&mut zip,"assets/Data/Levels/CandleSpace/BstBaked.meshes").unwrap();let baked=sky_formats::baked::Baked::parse(&terrain).unwrap();
        let mut scene=SceneEdits::new("apk-test".into(),"zlegacy/data/levels/candlespace".into());
        scene.upsert_original(OriginalEdit{target:OriginalTarget::Instance(1),position:[0.;3],rotation:[0.;3],scale:[1.;3],deleted:true}).unwrap();
        let instance=&instances[0];let object=stock.view(instance.object).unwrap();let transform=object.floats::<16>("transform").unwrap();
        let mut clone=PropNode::new(PropKind::Asset,[12.,13.,14.]);clone.asset_key=Some("zlegacy/data/meshes/bin/cube.mesh".into());clone.source_instance=Some(SourceInstance{library:"apk-test".into(),level:scene.level.clone(),index:0,object_name:object.obj.name.clone(),resource:object.str("resourceName").unwrap().into(),transform});scene.add_node(clone).unwrap();
        let mut png=Cursor::new(Vec::new());image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2,2,image::Rgba([255,100,50,255]))).write_to(&mut png,image::ImageFormat::Png).unwrap();
        let model=ImportedModel{version:1,id:format!("model-{}","a".repeat(64)),name:"android-triangle.obj".into(),primitives:vec![ImportedPrimitive{positions:vec![[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]],normals:vec![[0.,0.,1.];3],uvs:vec![[0.,0.],[1.,0.],[0.,1.]],indices:vec![0,1,2],material:Some(0),transform:Mat4::IDENTITY.to_cols_array()}],materials:vec![ImportedMaterial{name:"diffuse".into(),base_color:[1.;4],metallic:0.,roughness:1.,emissive:[0.;3],base_color_texture:Some(0),metallic_roughness_texture:None,emissive_texture:None,alpha_mode:"OPAQUE".into(),alpha_cutoff:0.5,double_sided:false}],images:vec![ImportedImage{name:"diffuse.png".into(),mime_type:"image/png".into(),bytes:png.into_inner(),width:None,height:None,rgba8:None}]};
        let key=scene.add_imported_model(model).unwrap();let mut node=PropNode::new(PropKind::Asset,[1.,2.,3.]);node.asset_key=Some(key);let id=scene.add_node(node).unwrap();
        scene.upsert_animation(ObjectAnimation{target:AnimationTarget::Node(id),points:vec![],keyframes:vec![ObjectKeyframe{time:0.,position:[1.,2.,3.],rotation:[0.;3],scale:[1.;3]},ObjectKeyframe{time:1.7,position:[4.,5.,6.],rotation:[0.1,0.2,0.3],scale:[2.;3]}],duration:1.7,looping:true,orient:false,enabled:true}).unwrap();
        let vertex=&baked.terrain.vertices[..sky_formats::baked::TERRAIN_STRIDE];let center=std::array::from_fn(|i|f32::from_le_bytes(vertex[i*4..i*4+4].try_into().unwrap()));scene.add_terrain_stamp(TerrainStamp { smooth: 0.0, center,radius:5.,height:1.,slope:[0.;2],flatten:0.}).unwrap();
        let mut chair = PropNode::new(PropKind::Asset, [7., 8., 9.]);
        chair.asset_key = Some("zlegacy/data/meshes/bin/charskykid_prop_chairxmas_compocc_zippos_zipuvs_stripuv13_stripnorm.mesh".into());
        scene.add_node(chair).unwrap();
        let json=serde_json::to_string(&scene).unwrap();let patches=native_patches(&mut zip, "Data/Levels/CandleSpace", &json, |summary| panic!("unexpected skips: {summary}")).unwrap().unwrap();
        assert!(patches.iter().any(|p|p.path=="Data/Levels/CandleSpace/BstBaked.meshes"&&p.bytes!=terrain));
        let objects=patches.iter().find(|p|p.path=="Data/Levels/CandleSpace/Objects.level.bin").unwrap();let parsed=Tgcl::parse(&objects.bytes).unwrap();assert!(parsed.objects.len()>stock.objects.len()+2);
        let deleted=parsed.view(instances[1].object).unwrap();assert_eq!(deleted.bool("render"),Some(false));assert_eq!(deleted.bool("enabled"),Some(false));
        assert!(parsed.objects.iter().any(|o|parsed.types[o.ty as usize].name=="TransformObject"));
        let meshes: Vec<_> = patches.iter().filter(|p| p.path.ends_with(".mesh")).map(|patch| {
            assert_eq!(word(&patch.bytes, 0).unwrap(), 32);
            sky_formats::mesh::Mesh::parse(&patch.bytes).unwrap()
        }).collect();
        assert!(meshes.iter().any(|mesh| mesh.lods[0].vertex_count == 3));
        assert!(meshes.iter().any(|mesh| mesh.name.eq_ignore_ascii_case("CharSkyKid_Prop_ChairXmas") && mesh.lods[0].vertex_count > 3));
        let images:Vec<_>=patches.iter().filter(|p|p.path.ends_with(".ktx")).collect();assert!(!images.is_empty());for p in images {assert!(p.path.contains("/ETC2/"));sky_formats::ktx::Ktx::parse(&p.bytes).unwrap();}assert!(!patches.iter().any(|p|p.path.contains("/BC/")));
        assert_eq!(file_sha(source).unwrap(),before,"source changed");
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let output = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/apk-latest/latest-scene-unsigned-{nonce}.apk"));
        let report=apk_export::export(source,&output,"Data/Levels/CandleSpace",&patches).unwrap();assert_eq!(report.changed_resources,patches.len());assert_eq!(report.source_sha256,before);assert_eq!(file_sha(source).unwrap(),before);
        let mut output_zip=ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();for patch in &patches {assert_eq!(read_unique(&mut output_zip,&format!("assets/{}",patch.path)).unwrap(),patch.bytes);}
        let report_path=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/apk-latest/scene-validation.json");fs::write(report_path,serde_json::to_vec_pretty(&serde_json::json!({"sourceSha256":before,"changedResources":patches.len(),"output":output,"sourceUnchanged":true,"nativeAndroidShader":true,"nativeMeshVersion":32,"textureRoot":"ETC2","model":true,"animation":true,"terrain":true,"clone":true,"delete":true,"deviceRuntimeVerified":false})).unwrap()).unwrap();
        eprintln!("latest unsigned APK: {}",output.display());
    }
    #[test]
    #[ignore="requires SKY_TEST_APK_SOURCE; writes only a new validation output under target"]
    fn native_apk_scene_exports_unsigned_container() {
        let source=std::env::var_os("SKY_TEST_APK_SOURCE").expect("set SKY_TEST_APK_SOURCE");let source=Path::new(&source);
        let before=file_sha(source).unwrap();
        let mut scene=SceneEdits::new("apk-test".into(),"zlegacy/data/levels/candlespace".into());
        scene.upsert_original(OriginalEdit{target:OriginalTarget::Instance(0),position:[12.,13.,14.],rotation:[0.1,0.2,0.3],scale:[2.,3.,4.],deleted:false}).unwrap();
        scene.upsert_original(OriginalEdit{target:OriginalTarget::Instance(1),position:[0.;3],rotation:[0.;3],scale:[1.;3],deleted:true}).unwrap();
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let output=Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/apk-scene-validation-{nonce}.apk"));
        let report = export(source, &output, "Data/Levels/CandleSpace", &serde_json::to_string(&scene).unwrap(), |summary| panic!("unexpected skips: {summary}")).unwrap().unwrap();
        assert!(report.split_set);assert_eq!(report.changed_resources,1);assert_eq!(report.source_sha256,before);assert!(!report.unsigned_apks.is_empty());
        let layout=apk_export::inspect(&output).unwrap();let selected=layout.levels.iter().find(|l|l.path.ends_with("/CandleSpace")).unwrap();
        let mut zip=ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        let split=selected.split.as_ref().unwrap();let bytes=read_unique(&mut zip,split).unwrap();let mut inner=ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert!(!inner.file_names().any(|name| {let upper=name.to_ascii_uppercase();upper.starts_with("META-INF/")&&(upper.ends_with(".RSA")||upper.ends_with(".SF")||upper=="META-INF/MANIFEST.MF")}));
        let bytes=read_unique(&mut inner,&format!("assets/{}/Objects.level.bin",selected.path)).unwrap();let tgcl=Tgcl::parse(&bytes).unwrap();let instances=level::mesh_instances(&tgcl);let matrix=tgcl.view(instances[0].object).unwrap().floats::<16>("transform").unwrap();assert_eq!(&matrix[12..15],&[12.,13.,14.]);
        for field in ["render", "enabled", "collision"] {
            assert_eq!(tgcl.view(instances[1].object).unwrap().bool(field), Some(false));
        }
        assert_eq!(file_sha(source).unwrap(),before);
        eprintln!("unsigned APK scene validation: {}",output.display());
    }
    #[test]
    #[ignore="requires SKY_TEST_APK_SOURCE; reads installed/source package only"]
    fn native_apk_mesh_edits_preserve_all_other_bytes() {
        let source=std::env::var_os("SKY_TEST_APK_SOURCE").expect("set SKY_TEST_APK_SOURCE");let source=Path::new(&source);
        let before=file_sha(source).unwrap();let layout=apk_export::inspect(source).unwrap();
        let selected=layout.levels.iter().find(|l|l.path.ends_with("/CandleSpace")&&l.supported).unwrap();let mut zip=ZipArchive::new(fs::File::open(source).unwrap()).unwrap();
        let path=format!("assets/{}/Objects.level.bin",selected.path);
        let original=if let Some(split)=&selected.split {let bytes=read_unique(&mut zip,split).unwrap();read_unique(&mut ZipArchive::new(Cursor::new(bytes)).unwrap(),&path).unwrap()}else{read_unique(&mut zip,&path).unwrap()};
        let tgcl=Tgcl::parse(&original).unwrap();let instances=level::mesh_instances(&tgcl);assert!(instances.len()>1);
        let edits=[OriginalEdit{target:OriginalTarget::Instance(0),position:[12.,13.,14.],rotation:[0.1,0.2,0.3],scale:[2.,3.,4.],deleted:false},OriginalEdit{target:OriginalTarget::Instance(1),position:[0.;3],rotation:[0.;3],scale:[1.;3],deleted:true}];
        let output=patch_objects(&original,&edits).unwrap();let patched=Tgcl::parse(&output).unwrap();assert_eq!(original.len(),output.len());assert_eq!(tgcl.objects.len(),patched.objects.len());
        for (index,(old,new)) in tgcl.objects.iter().zip(&patched.objects).enumerate() {
            for (field,(old,new)) in tgcl.types[old.ty as usize].fields.iter().zip(old.values.iter().zip(&new.values)) {
                let changed=index==instances[0].object as usize&&field.name=="transform" || index==instances[1].object as usize&&["render","enabled","collision"].contains(&field.name.as_str());
                if !changed {assert_eq!(serde_json::to_value(old).unwrap(),serde_json::to_value(new).unwrap(),"object {index} field {}",field.name);}
            }
        }
        let moved=patched.view(instances[0].object).unwrap().floats::<16>("transform").unwrap();assert_eq!(&moved[12..15],&[12.,13.,14.]);
        for field in ["render","enabled","collision"] {assert_eq!(patched.view(instances[1].object).unwrap().bool(field),Some(false));}
        assert_eq!(file_sha(source).unwrap(),before);
    }
}
