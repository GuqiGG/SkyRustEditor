//! Official material draws for mesh programs that fit the loaded vertex layout.

use std::collections::HashMap;

use sky_formats::level::{ParamValue, ShaderParam};
use web_sys::{WebGl2RenderingContext as GL, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, surface_options, Environment, GlProgram, ProgramUniforms};
use crate::preview::{Batch, Layer, LevelGpu};

/// Refractive ice (samples the opaque scene colour).
pub const ICE: &str = "MeshIceRefraction";
/// Marks the editor's camera-facing, non-pickable WingBuff glow.
pub const WING_HALO: &str = "__skyWingHalo";

pub fn is_wing_halo(level: &LevelGpu, batch: &Batch) -> bool {
    batch.mesh == "unitplane" && batch.instances.first().is_some_and(|&i| {
        level.instances[i as usize].params.iter().any(|p| p.uniform == WING_HALO)
    })
}

/// Engine images a shader samples that are not in its material parameters.
pub fn shader_images(shader: &str) -> &'static [&'static str] {
    match shader {
        "SnowMesh" | "SnowMeshSh" => &["Noise3Ch", "OceanNormal"],
        "SnowShMesh" | "SnowShMeshDecal" => &["Noise3Ch", "OceanNormal", "SandMask"],
        _ => &[],
    }
}

#[derive(Default)]
pub struct OfficialModels {
    /// When set, `draw` renders only this instance of the batch (per-instance
    /// back-to-front sorting of blended objects).
    pub only_instance: Option<u32>,
    pub light_tiles: crate::light_tiles::LightTiles,
    uniforms: HashMap<String, ModelUniforms>,
    object_uniforms: HashMap<String, HashMap<u32, ObjectUniforms>>,
    frame: u64,
    vaos: HashMap<(String, String), WebGlVertexArrayObject>,
    /// Per-instance VAOs that also capture the baked per-vertex light attributes,
    /// so a frame binds one VAO instead of re-specifying three attributes per draw.
    instance_vaos: HashMap<u32, Vec<(String, String, WebGlVertexArrayObject)>>,
    /// VAOs of coarser LODs, keyed (mesh, shader, lod index ≥ 1).
    lod_vaos: HashMap<(String, String, usize), WebGlVertexArrayObject>,
    /// Object-average of the per-vertex baked light, used by coarser LODs whose
    /// vertices do not match the LOD0 light buffer.
    lod_light: HashMap<u32, [u8; 12]>,
    /// Object index -> per-vertex baked light buffer (12 B per mesh vertex),
    /// None when the baked data does not match the mesh.
    light_bufs: HashMap<u32, Option<web_sys::WebGlBuffer>>,
}

struct ModelUniforms {
    common: ProgramUniforms,
    frame: Option<u64>,
}

struct ObjectUniforms {
    uniforms: ProgramUniforms,
    state: ObjectState,
}

#[derive(Default)]
struct ObjectState {
    transform: Option<[u32; 16]>,
    params: Vec<(String, [u32; 4])>,
}

impl ObjectState {
    fn matches(&self, transform: &[f32; 16], params: &[ShaderParam]) -> bool {
        if self.transform != Some(transform.map(f32::to_bits)) { return false; }
        let mut cached = self.params.iter();
        for param in params {
            if let ParamValue::Vec4(values) = &param.value {
                let Some((name, bits)) = cached.next() else { return false };
                if name != &param.uniform || bits != &values.map(f32::to_bits) { return false; }
            }
        }
        cached.next().is_none()
    }

    fn remember(&mut self, transform: &[f32; 16], params: &[ShaderParam]) {
        self.transform = Some(transform.map(f32::to_bits));
        self.params.clear();
        for param in params {
            if let ParamValue::Vec4(values) = &param.value {
                self.params.push((param.uniform.clone(), values.map(f32::to_bits)));
            }
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn object_cache_reuses_static_data_and_invalidates_motion_and_materials() {
        let matrix = glam::Mat4::IDENTITY.to_cols_array();
        let params = vec![ShaderParam { uniform: "u_color".into(), value: ParamValue::Vec4([1.0; 4]) }];
        let mut state = ObjectState::default();
        assert!(!state.matches(&matrix, &params));
        state.remember(&matrix, &params);
        assert!(state.matches(&matrix, &params));
        let mut moved = matrix;
        moved[12] = 1.0;
        assert!(!state.matches(&moved, &params));
        let billboard = glam::Mat4::from_rotation_y(0.3).to_cols_array();
        assert!(!state.matches(&billboard, &params));
        let mut changed = params.clone();
        changed[0].value = ParamValue::Vec4([0.5; 4]);
        assert!(!state.matches(&matrix, &changed));
        changed = params.clone();
        changed[0].uniform = "u_other".into();
        assert!(!state.matches(&matrix, &changed));
        assert!(!state.matches(&matrix, &[]));
        state.remember(&moved, &changed);
        assert!(state.matches(&moved, &changed));
        assert!(!state.matches(&matrix, &params));
    }
}

impl OfficialModels {
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self, gl: &GL, level: &LevelGpu, batch: &Batch, programs: &HashMap<String, GlProgram>,
        env: &Environment, cam: &Camera, time: f32, width: f32, height: f32,
        images: &HashMap<String, WebGlTexture>, white: &WebGlTexture, black: &WebGlTexture,
        cube: &WebGlTexture, lighting: &HashMap<u32, [u8; 12]>, vertex_light: &HashMap<u32, Vec<u8>>,
        opaque_depth: Option<&WebGlTexture>,
        opaque_color: Option<&WebGlTexture>,
    ) -> Option<(u32, u64)> {
        let options = surface_options();
        if !options.shadows && batch.group == "FlowerShadows" {
            return Some((0, 0));
        }
        let shader = batch.shader.as_str();
        if !matches!(batch.layer, Layer::Opaque | Layer::Decal | Layer::Transparent | Layer::Sky)
            || shader.is_empty() || shader == crate::sky::SKY_SHADER
        {
            return None;
        }
        // The installed foliage programs already discard rejected leaf texels.
        // This batch has a distinct mesh and texture from the child. Suppress preview
        // fallback: a missing asset must not leave an opaque white square.
        let is_halo = is_wing_halo(level, batch);
        if is_halo && (!programs.contains_key(shader) || !images.contains_key("uistarglow") && !level.textures.contains_key("uistarglow")) {
            return Some((0, 0));
        }
        let program = programs.get(shader)?;
        let mesh = level.meshes.get(&batch.mesh)?;
        let supported = |name: &str| matches!(name,
            "a_position" | "a_color" | "a_normal" | "a_uv" | "a_uv0" | "a_uv1" |
            "a_light0" | "a_light1" | "a_light2");
        if !program.attribs.iter().any(|(_, name, _)| name == "a_position")
            || program.attribs.iter().any(|(_, name, _)| !supported(name))
            || program.blocks.iter().any(|(_, block, _)| !matches!(block.ref_name.as_str(),
                "PerFrameUniforms" | "PerPassUniforms" | "PerObjectUniforms"))
        {
            return None;
        }
        let resolve = |params: &[ShaderParam], name: &str| -> Option<&WebGlTexture> {
            ShaderParam::texture_ref(params, name)
                .and_then(|image| {
                    // Most names are already lowercase: look them up without allocating.
                    if !image.bytes().any(|c| c.is_ascii_uppercase()) {
                        return images.get(image).or_else(|| level.textures.get(image));
                    }
                    let key = image.to_ascii_lowercase();
                    images.get(&key).or_else(|| level.textures.get(&key))
                })
                .or_else(|| match name {
                    "u_opaqueDepth" if batch.layer == Layer::Transparent => opaque_depth,
                    "u_opaqueColor" => opaque_color,
                    "u_attribTex" | "u_waterSim" => Some(black),
                    "u_normalTex" if shader.starts_with("Snow") => images.get("noise3ch"),
                    "u_normalTex2" if shader.starts_with("Snow") => images.get("oceannormal"),
                    "u_grassMaskTexture" if shader.starts_with("SnowShMesh") => images.get("sandmask"),
                    "u_lightPRTex" | "u_lightCSTex" => self.light_tiles.texture(name).or(Some(black)),
                    // Global wind pattern (Sky.exe sub_14148DF80): foliage, sails, capes.
                    "u_windPattern" => images.get("grassnortex1"),
                    "u_normTex" => images.get("upnormal"),
                    // Static DarkStone may leave these slots empty, and land has no caustics.
                    "u_normal" if shader.contains("DarkStone") => images.get("upnormal"),
                    "u_texSpots" | "u_caustics" if shader.contains("DarkStone") => Some(black),
                    "u_texture" | "u_tex" | "u_diffuseTex" | "u_diffuse1Tex"
                    | "u_diffuse2Tex" | "u_lightTex" => Some(white),
                    _ => None,
                })
        };
        for &index in &batch.instances {
            if !level.instance_visible(index) { continue; }
            let params = &level.instances[index as usize].params;
            if program.sampler_kinds.iter().any(|(name, kind)| {
                if name == "u_probeCube" && kind == "samplerCube" { return false; }
                kind != "sampler2D" || resolve(params, name).is_none()
            }) {
                return None;
            }
        }
        let vao_for = |bufs: &(web_sys::WebGlBuffer, web_sys::WebGlBuffer, web_sys::WebGlBuffer, web_sys::WebGlBuffer)| {
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            let (pos, normal, uv, index) = bufs;
            for (_, name, location) in &program.attribs {
                let (buffer, components, kind, normalized, stride, offset) = match name.as_str() {
                    "a_position" => (pos, 3, GL::FLOAT, false, 16, 0),
                    "a_color" => (pos, 4, GL::UNSIGNED_BYTE, true, 16, 12),
                    "a_normal" => (normal, 4, GL::BYTE, true, 4, 0),
                    "a_uv" | "a_uv0" => (uv, 4, GL::HALF_FLOAT, false, 16, 0),
                    "a_uv1" => (uv, 4, GL::HALF_FLOAT, false, 16, 8),
                    _ => continue,
                };
                gl.bind_buffer(GL::ARRAY_BUFFER, Some(buffer));
                gl::attr(gl, *location, components, kind, normalized, stride, offset);
            }
            gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(index));
            vao
        };
        let base_vao = || vao_for(&mesh.bufs);
        let vao = self.vaos.entry((batch.mesh.clone(), shader.to_owned())).or_insert_with(&base_vao).clone();
        let vao = &vao;
        if !self.uniforms.contains_key(shader) {
            let common = ProgramUniforms::new_filtered(gl, program, |kind| kind != "PerObjectUniforms").ok()?;
            self.uniforms.insert(shader.to_owned(), ModelUniforms { common, frame: None });
        }
        self.object_uniforms.entry(shader.to_owned()).or_default();
        let uniforms = self.uniforms.get_mut(shader)?;
        crate::gl::use_program(&gl, Some(&program.program));
        program.bind_render_options(gl);
        gl.bind_vertex_array(Some(vao));
        // UnitPlane has magenta vertex colors. Keep that buffer for other uses of the shared VAO.
        let halo_color = if is_halo {
            program.attribs.iter().find(|(_, name, _)| name == "a_color").map(|(_, _, loc)| *loc)
        } else {
            None
        };
        if let Some(loc) = halo_color {
            gl.disable_vertex_attrib_array(loc);
            gl.vertex_attrib4f(loc, 1.0, 1.0, 1.0, 1.0);
        }
        // Scene alpha stays 0 (FogUpsample reads opaque.w = 1 as "over clouds");
        // the blended layer needs its alpha (it is divided out in FogUpsample).
        let blended = batch.layer == Layer::Transparent;
        gl.color_mask(true, true, true, blended && !is_halo);
        if is_halo {
            // Add glow without dimming the background or changing fog coverage.
            gl.blend_func(GL::SRC_ALPHA, GL::ONE);
        }
        let viewport = [width, height, width.recip(), height.recip()];
        if uniforms.frame != Some(self.frame) {
            uniforms.common.update(gl, |kind, block| match kind {
                "PerFrameUniforms" => {
                    fill_frame(block, cam, env, time, width, height);
                    if shader == "Candle" && !options.ao {
                        // The shader computes visibility as 1 - occlusion squared.
                        block.set("u_averageSkyOcclusion", &[0.0]);
                    }
                    block.set("u_averageProbeColor", &env.ambience(cam.position).average_skybox.max(glam::Vec3::ZERO).extend(1.0).to_array());
                }
                "PerPassUniforms" => block.set("u_viewportSize", &viewport),
                _ => {}
            });
            uniforms.frame = Some(self.frame);
        }
        // Other passes can replace the indexed bindings between batches.
        uniforms.common.bind_ranges(gl);
        let objects = self.object_uniforms.get_mut(shader)?;
        let indices = self.only_instance.as_slice();
        let indices = if indices.is_empty() { batch.instances.as_slice() } else { indices };
        let light_locations: Vec<(usize, u32)> = ["a_light0", "a_light1", "a_light2"].iter().enumerate()
            .filter_map(|(slot, attribute)| program.attribs.iter().find(|(_, a, _)| a == attribute).map(|(_, _, loc)| (slot, *loc)))
            .collect();
        // Bound VAO and per-unit textures within this batch; skips redundant rebinding.
        let mut bound_vao: *const WebGlVertexArrayObject = vao;
        let mut bound_tex: Vec<Option<*const WebGlTexture>> = Vec::new();
        // Per-instance culling: batches are culled by their union box, which keeps every
        // member drawn as long as one of them is on screen.
        let cull = (!is_halo && self.only_instance.is_none() && url_flag("cull")).then(|| InstanceCull::new(cam, height, mesh.bounds));
        let mut drawn = 0u32;
        for &index in indices {
            if !level.instance_visible(index) { continue; }
            let instance = &level.instances[index as usize];
            let mut lod = 0usize;
            if let Some(cull) = &cull {
                let Some((dist, percent)) = cull.keep(&instance.transform) else { continue };
                if lods_on() { lod = official_lod(&instance.lod, mesh.lods.len(), dist, percent); }
            }
            drawn += 1;
            let buf = self.light_bufs.entry(instance.object).or_insert_with(|| {
                let welded = vertex_light.get(&instance.object)?;
                let mut expanded: Vec<u8> = if welded.len() == 12 {
                    welded.repeat(mesh.weld.len())
                } else if welded.len() == mesh.welded * 12 {
                    mesh.weld.iter().flat_map(|&w| welded[w as usize * 12..w as usize * 12 + 12].iter().copied()).collect()
                } else {
                    return None;
                };
                // The shaders divide by light0.a (irradiance = rgb² / a): a 0 there
                // turns the whole surface white. Clamp to 1/255 (friend's fix).
                for sample in expanded.chunks_exact_mut(12) {
                    sample[3] = sample[3].max(1);
                }
                Some(gl::buffer_u8(gl, GL::ARRAY_BUFFER, &expanded))
            }).clone();
            let mut light = lighting.get(&instance.object).copied().unwrap_or([
                190, 190, 190, 255, 20, 255, 128, 0, 128, 255, 128, 0,
            ]);
            light[3] = light[3].max(1);
            let index_count = if lod == 0 { mesh.index_count } else { mesh.lods[lod - 1].index_count };
            if lod > 0 {
                let key = (batch.mesh.clone(), shader.to_owned(), lod);
                let lod_vao = self.lod_vaos.entry(key).or_insert_with(|| vao_for(&mesh.lods[lod - 1].bufs));
                if !std::ptr::eq(bound_vao, lod_vao) {
                    gl.bind_vertex_array(Some(lod_vao));
                    bound_vao = lod_vao;
                }
                if buf.is_some() {
                    light = *self.lod_light.entry(instance.object).or_insert_with(|| {
                        average_light(vertex_light.get(&instance.object).map_or(&[][..], Vec::as_slice)).unwrap_or(light)
                    });
                    light[3] = light[3].max(1);
                }
                for &(slot, location) in &light_locations {
                    gl.disable_vertex_attrib_array(location);
                    let light = &light[4 * slot..4 * slot + 4];
                    gl.vertex_attrib4f(location, light[0] as f32 / 255.0, light[1] as f32 / 255.0,
                        light[2] as f32 / 255.0, light[3] as f32 / 255.0);
                }
            } else {
            match &buf {
                Some(b) if !is_halo && !light_locations.is_empty() => {
                    // Official per-vertex baked mesh light (LOD0), captured once in an instance VAO.
                    // Grouped by object so the per-frame lookup allocates nothing.
                    let list = self.instance_vaos.entry(instance.object).or_default();
                    let at = match list.iter().position(|(m, sh, _)| *m == batch.mesh && sh == shader) {
                        Some(at) => at,
                        None => {
                            let v = base_vao();
                            gl.bind_buffer(GL::ARRAY_BUFFER, Some(b));
                            for &(slot, location) in &light_locations {
                                gl::attr(gl, location, 4, GL::UNSIGNED_BYTE, true, 12, (slot * 4) as i32);
                            }
                            list.push((batch.mesh.clone(), shader.to_owned(), v));
                            list.len() - 1
                        }
                    };
                    let inst = &list[at].2;
                    if !std::ptr::eq(bound_vao, inst) {
                        gl.bind_vertex_array(Some(inst));
                        bound_vao = inst;
                    }
                }
                _ => {
                    if !std::ptr::eq(bound_vao, vao) {
                        gl.bind_vertex_array(Some(vao));
                        bound_vao = vao;
                    }
                    for &(slot, location) in &light_locations {
                        if let Some(b) = &buf {
                            gl.bind_buffer(GL::ARRAY_BUFFER, Some(b));
                            gl::attr(gl, location, 4, GL::UNSIGNED_BYTE, true, 12, (slot * 4) as i32);
                        } else {
                            gl.disable_vertex_attrib_array(location);
                            let light = &light[4 * slot..4 * slot + 4];
                            gl.vertex_attrib4f(location, light[0] as f32 / 255.0, light[1] as f32 / 255.0,
                                light[2] as f32 / 255.0, light[3] as f32 / 255.0);
                        }
                    }
                }
            }
            }
            let transform = if is_halo {
                let model = glam::Mat4::from_cols_array(&instance.transform);
                let size = model.x_axis.x;
                let basis = cam.view().transpose();
                // UnitPlane is an XZ quad with its normal along local +Y.
                glam::Mat4::from_cols(
                    basis.x_axis.truncate().extend(0.0) * size,
                    basis.z_axis.truncate().extend(0.0) * size,
                    -basis.y_axis.truncate().extend(0.0) * size,
                    model.w_axis,
                ).to_cols_array()
            } else {
                instance.transform
            };
            if !objects.contains_key(&index) {
                let uniforms = ProgramUniforms::new_filtered(gl, program, |kind| kind == "PerObjectUniforms").ok()?;
                objects.insert(index, ObjectUniforms { uniforms, state: ObjectState::default() });
            }
            let object = objects.get_mut(&index)?;
            // Compare the final billboard matrix too: a camera turn changes halo geometry.
            if !object.state.matches(&transform, &instance.params) {
                object.uniforms.update(gl, |_, block| {
                block.bytes.fill(0);
                block.set("u_model", &transform);
                block.set("u_modelOld", &transform);
                for key in ["u_normTexScale", "u_diffuse1TexScale", "u_uvScale", "u_alpha"] {
                    block.set_material_param(key, &[1.0; 4]);
                }
                block.set("u_diffuseColor", &[1.0; 3]);
                block.set("u_color", &[1.0; 4]);
                if shader.starts_with("Snow") {
                    block.set("u_matColor", &[1.0; 3]);
                    block.set("u_matUvScale", &[1.0]);
                }
                for param in &instance.params {
                    if let ParamValue::Vec4(values) = &param.value {
                        block.set_material_param(&param.uniform, values);
                    }
                }
                });
                object.state.remember(&transform, &instance.params);
            }
            object.uniforms.bind_ranges(gl);
            for (name, unit) in &program.samplers {
                if !program.sampler_kinds.contains_key(name) { continue; }
                let cube_slot = name == "u_probeCube";
                let tex = if cube_slot { Some(cube) } else { resolve(&instance.params, name) };
                let slot = *unit as usize;
                if bound_tex.len() <= slot { bound_tex.resize(slot + 1, None); }
                let id = tex.map(|t| t as *const WebGlTexture);
                // Same texture object already on this unit from an earlier instance of this batch.
                if id.is_some() && bound_tex[slot] == id { continue; }
                bound_tex[slot] = id;
                gl.active_texture(GL::TEXTURE0 + unit);
                gl.bind_texture(if cube_slot { GL::TEXTURE_CUBE_MAP } else { GL::TEXTURE_2D }, tex);
            }
            if let Some(location) = &program.creature_brightness {
                let dark = batch.mesh == "chardarkcreatureanim" && instance.params.iter().any(|p| {
                    p.uniform == "u_diffuseTex"
                        && matches!(&p.value, ParamValue::Texture(tex) if tex.eq_ignore_ascii_case("CreatureRamp"))
                });
                gl.uniform1f(Some(location), if dark { 0.18 } else { 1.0 });
            }
            gl.draw_elements_with_i32(GL::TRIANGLES, index_count, GL::UNSIGNED_INT, 0);
        }
        if is_halo {
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
            gl.color_mask(true, true, true, blended);
        }
        if let Some(loc) = halo_color {
            gl.enable_vertex_attrib_array(loc);
        }
        Some((drawn, u64::from(drawn) * (mesh.index_count as u64 / 3)))
    }

    pub fn free(self, gl: &GL) {
        self.light_tiles.free(gl);
        for b in self.light_bufs.into_values().flatten() {
            gl.delete_buffer(Some(&b));
        }
        for vao in self.lod_vaos.into_values() {
            gl.delete_vertex_array(Some(&vao));
        }
        for (_, _, vao) in self.instance_vaos.into_values().flatten() {
            gl.delete_vertex_array(Some(&vao));
        }
        for vao in self.vaos.into_values() {
            gl.delete_vertex_array(Some(&vao));
        }
        for blocks in self.uniforms.into_values() {
            blocks.common.free(gl);
        }
        for objects in self.object_uniforms.into_values() {
            for object in objects.into_values() {
                object.uniforms.free(gl);
            }
        }
    }
}


/// Frustum + screen-size test for one mesh's instances, set up once per batch.
pub(crate) struct InstanceCull {
    planes: [glam::Vec4; 6],
    eye: glam::Vec3,
    /// Pixels per world unit at distance 1 (viewport height / (2·tan(fov/2))).
    px_per_unit: f32,
    center: glam::Vec3,
    radius: f32,
    /// Bounding-sphere radius without the culling margin, for screen-size LOD.
    true_radius: f32,
    viewport_height: f32,
}

/// Instances whose bounding sphere covers less than this many pixels (radius) are skipped.
const MIN_PIXEL_RADIUS: f32 = 1.5;

impl InstanceCull {
    pub(crate) fn new(cam: &Camera, viewport_height: f32, bounds: (glam::Vec3, glam::Vec3)) -> Self {
        let (lo, hi) = bounds;
        Self {
            planes: crate::camera::frustum_planes(&cam.view_proj_gl()),
            eye: cam.position,
            px_per_unit: viewport_height / (2.0 * (cam.fov_y * 0.5).tan()),
            center: (lo + hi) * 0.5,
            // Margin for skinned/animated vertices that leave the bind-pose box.
            radius: (hi - lo).length() * 0.5 * 1.5,
            true_radius: (hi - lo).length() * 0.5,
            viewport_height: viewport_height.max(1.0),
        }
    }

    /// (distance from the eye to the centre, screen-height percentage of the sphere's diameter)
    /// when the instance should be drawn.
    pub(crate) fn keep(&self, transform: &[f32; 16]) -> Option<(f32, f32)> {
        let m = glam::Mat4::from_cols_array(transform);
        let scale = m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
        let c = m.transform_point3(self.center);
        let r = self.radius * scale;
        if !c.is_finite() || !r.is_finite() { return Some((0.0, 100.0)); }
        if self.planes.iter().any(|p| p.truncate().dot(c) + p.w < -r) { return None; }
        let dist = (c - self.eye).length();
        if !(dist <= r || r / dist * self.px_per_unit >= MIN_PIXEL_RADIUS) { return None; }
        let diameter_px = 2.0 * self.true_radius * scale * self.px_per_unit / dist.max(1e-3);
        Some((dist, (diameter_px / self.viewport_height * 100.0).min(100.0)))
    }
}

#[cfg(test)]
mod cull_tests {
    use super::*;
    use glam::{Mat4, Vec3};

    fn cull() -> InstanceCull {
        let cam = Camera { position: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, ..Camera::default() };
        InstanceCull::new(&cam, 1000.0, (Vec3::splat(-0.5), Vec3::splat(0.5)))
    }
    fn at(p: Vec3, s: f32) -> [f32; 16] { Mat4::from_scale_rotation_translation(Vec3::splat(s), glam::Quat::IDENTITY, p).to_cols_array() }

    #[test]
    fn keeps_visible_and_skips_behind_and_tiny() {
        let c = cull();
        let ahead = c.eye + Camera { position: Vec3::ZERO, yaw: 0.0, pitch: 0.0, roll: 0.0, ..Camera::default() }.forward() * 20.0;
        assert!((c.keep(&at(ahead, 1.0)).unwrap().0 - 20.0).abs() < 1e-3);
        assert!(c.keep(&at(-ahead, 1.0)).is_none(), "behind the camera");
        assert!(c.keep(&at(ahead * 200.0, 1.0)).is_none(), "4 km away, sub-pixel");
        assert!(c.keep(&at(ahead * 200.0, 50.0)).is_some(), "large and far stays");
        assert!(c.keep(&at(Vec3::ZERO, 1.0)).is_some(), "camera inside the sphere");
    }

    #[test]
    fn average_light_of_welded_vertices() {
        assert_eq!(average_light(&[]), None);
        let mut data = vec![10u8; 12];
        data.extend([30u8; 12]);
        assert_eq!(average_light(&data), Some([20; 12]));
    }
}

/// Average of 12-byte per-vertex baked light samples.
fn average_light(samples: &[u8]) -> Option<[u8; 12]> {
    if samples.len() < 12 || samples.len() % 12 != 0 { return None; }
    let n = (samples.len() / 12) as u32;
    let mut sum = [0u32; 12];
    for chunk in samples.chunks_exact(12) {
        for (s, &v) in sum.iter_mut().zip(chunk) { *s += u32::from(v); }
    }
    Some(sum.map(|s| ((s + n / 2) / n) as u8))
}

thread_local! { static FLAGS: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((true, true)) }; }

/// Debug switches for A/B measurements (the editor maps `?lod=0` / `?cull=0` here).
pub fn set_debug_flags(lod: bool, cull: bool) { FLAGS.with(|f| f.set((lod, cull))); }
fn url_flag(name: &str) -> bool { FLAGS.with(|f| if name == "lod" { f.get().0 } else { f.get().1 }) }
fn lods_on() -> bool { url_flag("lod") }

/// Official per-object LOD choice: level i+1 is used while every level up to it switches.
/// A level switches by distance when `dists[i] >= 0`, else when the object's screen-height
/// percentage drops below `percents[i]`. (Field semantics from the engine's registration and
/// tool defaults; the exact screen-size measure is inferred: sphere diameter / viewport height.)
pub(crate) fn official_lod(lod: &sky_formats::level::LodParams, available: usize, dist: f32, percent: f32) -> usize {
    let mut level = 0;
    for i in 0..available.min(3) {
        let switch = lod.enables[i] && if lod.dists[i] >= 0.0 { dist >= lod.dists[i] } else { percent < lod.percents[i] };
        if !switch { break; }
        level = i + 1;
    }
    level
}

#[cfg(test)]
mod official_lod_tests {
    use super::*;
    use sky_formats::level::LodParams;
    #[test]
    fn percent_thresholds_follow_official_defaults() {
        let d = LodParams::default();
        assert_eq!(official_lod(&d, 3, 10.0, 40.0), 0);
        assert_eq!(official_lod(&d, 3, 10.0, 10.0), 1);
        assert_eq!(official_lod(&d, 3, 10.0, 5.0), 2);
        assert_eq!(official_lod(&d, 3, 10.0, 1.0), 3);
        assert_eq!(official_lod(&d, 1, 10.0, 1.0), 1, "never beyond the LODs the mesh has");
        let off = LodParams { enables: [true, false, true], ..d };
        assert_eq!(official_lod(&off, 3, 10.0, 1.0), 1, "a disabled level stops the chain");
        let by_dist = LodParams { dists: [30.0, 60.0, -1.0], ..d };
        assert_eq!(official_lod(&by_dist, 3, 45.0, 50.0), 1);
        assert_eq!(official_lod(&by_dist, 3, 70.0, 50.0), 2);
    }
}
