//! The level's sky: its `SkyboxCloud` instances, drawn with the official
//! machine-translated `SkyboxCloud` program.
//!
//! Why SkyboxCloud and not SkyDomeFade (decided 2026-11-16 from Sky.exe):
//! none of SkyDomeFade's own uniforms (`u_skyColor`, `u_horizonColor`,
//! `u_skyFadeOut`, `u_highCloudSpeed`) exist in Sky.exe and no level places it,
//! while SkyboxCloud's do and the engine binds its `u_cloudNoise3D` itself.
//!
//! Every input comes from data: the mesh, transform and `shaderParams`
//! (`u_uvScroll`, `u_brightness`, `u_alphaMult`, `u_texture`) of each level
//! instance; `u_cloudNoise3D` is the engine's runtime `CloudNoise3D`
//! (see `sky_formats::vol::cloud_noise_3d`). Blending follows the official
//! fragment output: alpha = vertex alpha × u_alphaMult × noise² × 1.6.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use sky_formats::level::{MeshInstance, ShaderParam};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::camera::Camera;
use crate::gl;
use crate::official::{fill_frame, Environment, GlProgram, UboData, SLOT_STRIDE};
use crate::payload::MeshData;

pub const SKY_SHADER: &str = "SkyboxCloud";

struct SkyItem {
    vao: WebGlVertexArrayObject,
    bufs: Vec<WebGlBuffer>,
    count: i32,
    model: Mat4,
    texture: Option<String>,
    obj_vs: WebGlBuffer,
    obj_fs: WebGlBuffer,
    centre: Vec3,
}

pub struct OfficialSky {
    items: Vec<SkyItem>,
    noise: WebGlTexture,
    textures: HashMap<String, WebGlTexture>,
    frame_buf: WebGlBuffer,
    frame_data: Option<UboData>,
}

/// The level instances this sky draws.
pub fn sky_instances(instances: &[MeshInstance]) -> Vec<MeshInstance> {
    instances.iter().filter(|i| i.shader == SKY_SHADER).cloned().collect()
}

/// Texture names the sky instances need (lower-case).
pub fn sky_textures(instances: &[MeshInstance]) -> Vec<String> {
    let mut v: Vec<String> = instances.iter().filter_map(|i| ShaderParam::texture(&i.params, "u_texture")).map(|t| t.to_ascii_lowercase()).collect();
    v.sort();
    v.dedup();
    v
}

fn param_x(inst: &MeshInstance, name: &str, default: f32) -> f32 {
    ShaderParam::vec4(&inst.params, name).map(|v| v[0]).unwrap_or(default)
}

impl OfficialSky {
    pub fn required_shaders() -> Vec<String> {
        vec![SKY_SHADER.to_string()]
    }

    pub fn build(
        gl: &GL,
        prog: &GlProgram,
        items: &[(MeshInstance, MeshData)],
        textures: HashMap<String, WebGlTexture>,
        noise_size: u32,
        noise: &[u8],
    ) -> Result<OfficialSky, String> {
        let tex3d = gl.create_texture().ok_or("noise texture")?;
        gl.bind_texture(GL::TEXTURE_3D, Some(&tex3d));
        gl.pixel_storei(GL::UNPACK_ALIGNMENT, 1);
        let n = noise_size as i32;
        gl.tex_image_3d_with_opt_u8_array(GL::TEXTURE_3D, 0, GL::R8 as i32, n, n, n, 0, GL::RED, GL::UNSIGNED_BYTE, Some(noise))
            .map_err(|e| format!("CloudNoise3D upload: {e:?}"))?;
        for p in [GL::TEXTURE_WRAP_S, GL::TEXTURE_WRAP_T, GL::TEXTURE_WRAP_R] {
            gl.tex_parameteri(GL::TEXTURE_3D, p, GL::REPEAT as i32);
        }
        gl.tex_parameteri(GL::TEXTURE_3D, GL::TEXTURE_MIN_FILTER, GL::LINEAR as i32);
        gl.tex_parameteri(GL::TEXTURE_3D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);

        let loc_of = |name: &str, semantic: u8| prog.attribs.iter().find(|a| a.1 == name || a.0 == semantic).map(|a| a.2);
        let (vs_b, vs_sz) = prog.block_named(0, "PerObjectUniforms").map(|(_, b, s)| (b.clone(), *s)).ok_or("SkyboxCloud vs PerObjectUniforms")?;
        let (fs_b, fs_sz) = prog.block_named(1, "PerObjectUniforms").map(|(_, b, s)| (b.clone(), *s)).ok_or("SkyboxCloud fs PerObjectUniforms")?;

        let mut out = Vec::new();
        for (inst, m) in items {
            let vao = gl::vao(gl);
            gl.bind_vertex_array(Some(&vao));
            let pos = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.positions);
            if let Some(l) = loc_of("a_position", 1) {
                gl::attr(gl, l, 3, GL::FLOAT, false, 16, 0);
            }
            if let Some(l) = loc_of("a_color", 2) {
                gl::attr(gl, l, 4, GL::UNSIGNED_BYTE, true, 16, 12);
            }
            let uv = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &m.uvs);
            if let Some(l) = loc_of("a_uv", 5) {
                gl::attr(gl, l, 2, GL::HALF_FLOAT, false, 16, 0);
            }
            let ibo = gl::buffer_u32(gl, GL::ELEMENT_ARRAY_BUFFER, &m.indices);
            gl.bind_vertex_array(None);

            let model = Mat4::from_cols_array(&inst.transform);
            let mut vs = UboData::new(&vs_b, vs_sz);
            vs.set_mat4("u_model", &model);
            let scroll = ShaderParam::vec4(&inst.params, "u_uvScroll").unwrap_or([0.0; 4]);
            vs.set("u_uvScroll", &scroll);
            let mut fs = UboData::new(&fs_b, fs_sz);
            fs.set("u_brightness", &[param_x(inst, "u_brightness", 1.0)]);
            fs.set("u_alphaMult", &[param_x(inst, "u_alphaMult", 1.0)]);
            let obj_vs = gl.create_buffer().ok_or("sky vs ubo")?;
            vs.upload(gl, &obj_vs);
            let obj_fs = gl.create_buffer().ok_or("sky fs ubo")?;
            fs.upload(gl, &obj_fs);
            let centre = model.transform_point3((Vec3::from(m.bounds_min) + Vec3::from(m.bounds_max)) * 0.5);
            out.push(SkyItem {
                vao,
                bufs: vec![pos, uv, ibo],
                count: m.indices.len() as i32,
                model,
                texture: ShaderParam::texture(&inst.params, "u_texture").map(|t| t.to_ascii_lowercase()),
                obj_vs,
                obj_fs,
                centre,
            });
        }
        Ok(OfficialSky { items: out, noise: tex3d, textures, frame_buf: gl.create_buffer().ok_or("sky frame ubo")?, frame_data: None })
    }

    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Draw first, without depth, into the bound scene target. `cam` should
    /// reach the skybox (its far plane only clips; depth is not used).
    pub fn draw(&mut self, gl: &GL, prog: &GlProgram, cam: &Camera, env: &Environment, time: f32, size: (i32, i32), fallback: &WebGlTexture) -> (u32, u64) {
        if self.frame_data.is_none() {
            if let Some((_, b, sz)) = prog.block_named(0, "PerFrameUniforms").or_else(|| prog.block_named(1, "PerFrameUniforms")) {
                self.frame_data = Some(UboData::new(b, *sz));
            }
        }
        let Some(fu) = self.frame_data.as_mut() else { return (0, 0) };
        fill_frame(fu, cam, env, time, size.0 as f32, size.1 as f32);
        fu.upload(gl, &self.frame_buf);

        gl.use_program(Some(&prog.program));
        gl.disable(GL::DEPTH_TEST);
        gl.depth_mask(false);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::BLEND);
        gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);

        // Far layers first.
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by(|&a, &b| {
            let da = (self.items[a].centre - cam.position).length_squared();
            let db = (self.items[b].centre - cam.position).length_squared();
            db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut tris = 0u64;
        for &i in &order {
            let it = &self.items[i];
            for (stage, b, _) in &prog.blocks {
                let slot = stage * SLOT_STRIDE + b.binding;
                match b.ref_name.as_str() {
                    "PerFrameUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(&self.frame_buf)),
                    "PerObjectUniforms" => gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(if *stage == 0 { &it.obj_vs } else { &it.obj_fs })),
                    _ => {}
                }
            }
            for (name, unit) in &prog.samplers {
                gl.active_texture(GL::TEXTURE0 + unit);
                if name == "u_cloudNoise3D" {
                    gl.bind_texture(GL::TEXTURE_3D, Some(&self.noise));
                } else {
                    let t = it.texture.as_ref().and_then(|n| self.textures.get(n)).unwrap_or(fallback);
                    gl.bind_texture(GL::TEXTURE_2D, Some(t));
                }
            }
            gl.bind_vertex_array(Some(&it.vao));
            gl.draw_elements_with_i32(GL::TRIANGLES, it.count, GL::UNSIGNED_INT, 0);
            tris += it.count as u64 / 3;
        }
        gl.bind_vertex_array(None);
        gl.disable(GL::BLEND);
        gl.depth_mask(true);
        gl.enable(GL::DEPTH_TEST);
        let _ = self.items.iter().map(|i| i.model).count();
        (self.items.len() as u32, tris)
    }

    pub fn free(self, gl: &GL) {
        gl.delete_texture(Some(&self.noise));
        for t in self.textures.values() {
            gl.delete_texture(Some(t));
        }
        gl.delete_buffer(Some(&self.frame_buf));
        for it in self.items {
            gl.delete_vertex_array(Some(&it.vao));
            for b in it.bufs.iter().chain([&it.obj_vs, &it.obj_fs]) {
                gl.delete_buffer(Some(b));
            }
        }
    }
}
