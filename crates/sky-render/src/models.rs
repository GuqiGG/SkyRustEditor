//! Official material draws for mesh programs that fit the loaded vertex layout.

use std::collections::HashMap;

use sky_formats::level::{ParamValue, ShaderParam};
use web_sys::{WebGl2RenderingContext as GL, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, Environment, GlProgram, ProgramUniforms};
use crate::preview::{Batch, Layer, LevelGpu};

/// Refractive ice (samples the opaque scene colour).
pub const ICE: &str = "MeshIceRefraction";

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
    uniforms: HashMap<String, ProgramUniforms>,
    vaos: HashMap<(String, String), WebGlVertexArrayObject>,
    /// Object index -> per-vertex baked light buffer (12 B per mesh vertex),
    /// None when the baked data does not match the mesh.
    light_bufs: HashMap<u32, Option<web_sys::WebGlBuffer>>,
}

impl OfficialModels {
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self, gl: &GL, level: &LevelGpu, batch: &Batch, programs: &HashMap<String, GlProgram>,
        env: &Environment, cam: &Camera, time: f32, width: f32, height: f32,
        images: &HashMap<String, WebGlTexture>, white: &WebGlTexture, black: &WebGlTexture,
        cube: &WebGlTexture, lighting: &HashMap<u32, [u8; 12]>, vertex_light: &HashMap<u32, Vec<u8>>,
        opaque_depth: Option<&WebGlTexture>,
        opaque_color: Option<&WebGlTexture>,
    ) -> Option<(u32, u64)> {
        let shader = batch.shader.as_str();
        if !matches!(batch.layer, Layer::Opaque | Layer::Decal | Layer::Transparent | Layer::Sky)
            || shader.is_empty() || shader == crate::sky::SKY_SHADER
        {
            return None;
        }
        // Alpha-test groups rely on MSAA alpha-to-coverage in the engine; the
        // editor's scene target is single-sampled, so cut-out leaves would draw
        // their transparent texels black. Use the preview's alpha test instead.
        // MeshFoliage* (cut-out = diffuse1.r × diffuse2.a, engine alpha-to-coverage)
        // renders black through the official path here; the preview handles it.
        // Other alpha-test shaders (UnlitAlphaTest scrolling cards) stay official.
        if shader.starts_with("MeshFoliage") {
            return None;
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
            ShaderParam::texture(params, name)
                .and_then(|image| {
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
                    "u_lightPRTex" | "u_lightCSTex" => Some(black),
                    "u_normTex" => images.get("upnormal"),
                    "u_texture" | "u_tex" | "u_diffuseTex" | "u_diffuse1Tex"
                    | "u_diffuse2Tex" | "u_lightTex" => Some(white),
                    _ => None,
                })
        };
        for &index in &batch.instances {
            let params = &level.instances[index as usize].params;
            if program.sampler_kinds.iter().any(|(name, kind)| {
                if name == "u_probeCube" && kind == "samplerCube" { return false; }
                kind != "sampler2D" || resolve(params, name).is_none()
            }) {
                return None;
            }
        }
        let vao = self.vaos.entry((batch.mesh.clone(), shader.to_owned())).or_insert_with(|| {
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            let (pos, normal, uv, index) = &mesh.bufs;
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
        });
        if !self.uniforms.contains_key(shader) {
            self.uniforms.insert(shader.to_owned(), ProgramUniforms::new(gl, program).ok()?);
        }
        let uniforms = self.uniforms.get_mut(shader)?;
        gl.use_program(Some(&program.program));
        gl.bind_vertex_array(Some(vao));
        // Scene alpha stays 0 (FogUpsample reads opaque.w = 1 as "over clouds");
        // the blended layer needs its alpha (it is divided out in FogUpsample).
        let blended = batch.layer == Layer::Transparent;
        gl.color_mask(true, true, true, blended);
        let viewport = [width, height, width.recip(), height.recip()];
        let only = self.only_instance;
        for &index in batch.instances.iter().filter(|&&i| only.map_or(true, |o| o == i)) {
            let instance = &level.instances[index as usize];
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
            for (slot, attribute) in ["a_light0", "a_light1", "a_light2"].iter().enumerate() {
                if let Some((_, _, location)) = program.attribs.iter().find(|(_, a, _)| a == attribute) {
                    if let Some(b) = &buf {
                        // Official per-vertex baked mesh light (LOD0).
                        gl.bind_buffer(GL::ARRAY_BUFFER, Some(b));
                        gl::attr(gl, *location, 4, GL::UNSIGNED_BYTE, true, 12, (slot * 4) as i32);
                    } else {
                        gl.disable_vertex_attrib_array(*location);
                        let light = &light[4 * slot..4 * slot + 4];
                        gl.vertex_attrib4f(*location, light[0] as f32 / 255.0, light[1] as f32 / 255.0,
                            light[2] as f32 / 255.0, light[3] as f32 / 255.0);
                    }
                }
            }
            uniforms.bind(gl, |kind, block| match kind {
                "PerFrameUniforms" => {
                    fill_frame(block, cam, env, time, width, height);
                    block.set("u_averageProbeColor", &env.ambience(cam.position).average_skybox.max(glam::Vec3::ZERO).extend(1.0).to_array());
                }
                "PerPassUniforms" => block.set("u_viewportSize", &viewport),
                "PerObjectUniforms" => {
                    block.bytes.fill(0);
                    block.set("u_model", &instance.transform);
                    block.set("u_modelOld", &instance.transform);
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
                }
                _ => {}
            });
            for (name, unit) in &program.samplers {
                if !program.sampler_kinds.contains_key(name) { continue; }
                gl.active_texture(GL::TEXTURE0 + unit);
                if name == "u_probeCube" {
                    gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(cube));
                } else {
                    gl.bind_texture(GL::TEXTURE_2D, resolve(&instance.params, name));
                }
            }
            gl.draw_elements_with_i32(GL::TRIANGLES, mesh.index_count, GL::UNSIGNED_INT, 0);
        }
        let count = if only.is_some() { 1 } else { batch.instances.len() as u32 };
        Some((count, u64::from(count) * (mesh.index_count as u64 / 3)))
    }

    pub fn free(self, gl: &GL) {
        for b in self.light_bufs.into_values().flatten() {
            gl.delete_buffer(Some(&b));
        }
        for vao in self.vaos.into_values() {
            gl.delete_vertex_array(Some(&vao));
        }
        for blocks in self.uniforms.into_values() {
            blocks.free(gl);
        }
    }
}
