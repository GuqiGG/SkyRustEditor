//! WebGL2 preview for portable, static imported models.

use std::collections::HashMap;

use glam::{Mat3, Mat4, Vec3};
use sky_core::{
    imported_model::{ImportedImage, ImportedMaterial, ImportedModel, ImportedPrimitive},
    scene_edits::{MaterialOverride, SceneEdits},
};
use sky_render::{camera::Camera, gl, light_tiles::EditorLight};
use web_sys::{
    WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

use crate::edit_assets::AssetInstance;

const VS: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_position;
layout(location=2) in vec3 a_normal;
layout(location=3) in vec2 a_uv;
uniform mat4 u_viewProj;
uniform mat4 u_model;
uniform mat3 u_normal;
out vec3 v_world;
out vec3 v_normal;
out vec2 v_uv;
void main() {
    vec4 world = u_model * vec4(a_position, 1.0);
    v_world = world.xyz;
    v_normal = u_normal * a_normal;
    v_uv = a_uv;
    gl_Position = u_viewProj * world;
}
"#;

const FS: &str = r#"#version 300 es
precision highp float;
in vec3 v_world;
in vec3 v_normal;
in vec2 v_uv;
uniform vec3 u_camera;
uniform vec4 u_base;
uniform vec2 u_metalRough;
uniform vec3 u_emissive;
uniform sampler2D u_baseTexture;
uniform sampler2D u_metalRoughTexture;
uniform sampler2D u_emissiveTexture;
uniform bool u_ghost;
uniform int u_lightCount;
uniform vec4 u_lightPR[8];
uniform vec4 u_lightCS[8];
out vec4 o_color;
const float PI = 3.14159265;
vec3 direction(vec3 v) {
    return v * inversesqrt(max(dot(v, v), 1e-20));
}
vec3 brdf(vec3 n, vec3 v, vec3 l, vec3 base, vec2 mr) {
    float nl = clamp(dot(n, l), 0.0, 1.0);
    vec3 h = direction(l + v);
    float nv = clamp(dot(n, v), 0.0, 1.0);
    float nh = clamp(dot(n, h), 0.0, 1.0);
    float vh = clamp(dot(v, h), 0.0, 1.0);
    float a = pow(max(mr.y, 0.045), 2.0);
    float a2 = a * a;
    float d = (1.0 - nh * nh) + nh * nh * a2;
    float distribution = a2 / (PI * d * d);
    float visibility = 0.5 / max(
        nl * sqrt(nv * nv * (1.0 - a2) + a2) +
        nv * sqrt(nl * nl * (1.0 - a2) + a2), 1e-5);
    vec3 f0 = mix(vec3(0.04), base, mr.x);
    vec3 fresnel = f0 + (1.0 - f0) * pow(1.0 - vh, 5.0);
    vec3 diffuse = (1.0 - fresnel) * (1.0 - mr.x) * base / PI;
    vec3 specular = distribution * visibility * fresnel;
    return nl * (diffuse + specular);
}
void main() {
    vec3 v = direction(u_camera - v_world);
    vec3 faceNormal = direction(cross(dFdx(v_world), dFdy(v_world)));
    vec3 n = dot(v_normal, v_normal) > 1e-20
        ? direction(gl_FrontFacing ? v_normal : -v_normal)
        : (dot(v, faceNormal) >= 0.0 ? faceNormal : -faceNormal);
    vec3 l = normalize(vec3(0.35, 0.85, 0.4));
    if (u_ghost) {
        o_color = vec4(vec3(0.08, 0.55, 1.0) * (0.6 + 0.4 * abs(dot(n, l))), 0.35);
        return;
    }
    vec3 base = u_base.rgb * texture(u_baseTexture, v_uv).rgb;
    vec2 mr = u_metalRough * texture(u_metalRoughTexture, v_uv).bg;
    vec3 emissive = u_emissive * texture(u_emissiveTexture, v_uv).rgb;

    // Retain the key/ambient preview; authored lights add the same linear-space BRDF.
    vec3 lighting = 2.0 * brdf(n, v, l, base, mr) + 0.25 * base + emissive;
    for (int i = 0; i < 8; ++i) {
        if (i >= u_lightCount) break;
        vec3 delta = u_lightPR[i].xyz - v_world;
        float falloff = clamp((u_lightPR[i].w / max(dot(delta, delta), 1e-6) - u_lightCS[i].w)
            / (1.0 - u_lightCS[i].w), 0.0, 1.0);
        lighting += falloff * u_lightCS[i].rgb * brdf(n, v, direction(delta), base, mr);
    }
    o_color = vec4(lighting, 0.0);
}
"#;

// Base color and emissive decode sRGB before filtering. The same image may
// also be used as linear data, so color space is part of its GPU cache key.
type TextureKey = (u32, bool);

struct Material {
    base: [f32; 4],
    metal_rough: [f32; 2],
    emissive: [f32; 3],
    textures: [Option<TextureKey>; 3],
    double_sided: bool,
}

impl Material {
    fn from_imported(material: Option<&ImportedMaterial>) -> Self {
        match material {
            Some(material) => Self {
                base: material.base_color,
                metal_rough: [material.metallic, material.roughness],
                emissive: material.emissive,
                textures: [
                    material.base_color_texture.map(|index| (index, true)),
                    material.metallic_roughness_texture.map(|index| (index, false)),
                    material.emissive_texture.map(|index| (index, true)),
                ],
                double_sided: material.double_sided,
            },
            None => Self {
                base: [1.0; 4],
                metal_rough: [1.0; 2],
                emissive: [0.0; 3],
                textures: [None; 3],
                double_sided: false,
            },
        }
    }

    fn factors(&self, material_override: Option<MaterialOverride>) -> ([f32; 2], [f32; 3]) {
        let Some(material_override) = material_override else {
            return (self.metal_rough, self.emissive);
        };
        let [metallic, roughness] = self.metal_rough;
        let roughness = material_override.roughness.unwrap_or(roughness);
        let emissive = material_override.emissive.map_or(self.emissive, |rgb| {
            rgb.map(|channel| channel * material_override.emissive_strength)
        });
        ([metallic, roughness], emissive)
    }
}

struct DrawProgram {
    gl: GL,
    program: WebGlProgram,
    white: WebGlTexture,
    vp: Option<WebGlUniformLocation>,
    model: Option<WebGlUniformLocation>,
    normal: Option<WebGlUniformLocation>,
    camera: Option<WebGlUniformLocation>,
    base: Option<WebGlUniformLocation>,
    metal_rough: Option<WebGlUniformLocation>,
    emissive: Option<WebGlUniformLocation>,
    ghost: Option<WebGlUniformLocation>,
    light_count: Option<WebGlUniformLocation>,
    light_pr: Option<WebGlUniformLocation>,
    light_cs: Option<WebGlUniformLocation>,
}

impl DrawProgram {
    fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, VS, FS)?;
        gl.active_texture(GL::TEXTURE0);
        let Some(white) = upload_texture(gl, 1, 1, &[255; 4], false) else {
            gl.delete_program(Some(&program));
            return Err("cannot allocate imported material fallback texture".into());
        };
        let uniform = |name| gl::uniform(gl, &program, name);
        sky_render::gl::use_program(&gl, Some(&program));
        for (unit, name) in ["u_baseTexture", "u_metalRoughTexture", "u_emissiveTexture"]
            .into_iter().enumerate()
        {
            gl.uniform1i(uniform(name).as_ref(), unit as i32);
        }
        let result = Self {
            gl: gl.clone(), white,
            vp: uniform("u_viewProj"), model: uniform("u_model"), normal: uniform("u_normal"),
            camera: uniform("u_camera"), base: uniform("u_base"), metal_rough: uniform("u_metalRough"),
            emissive: uniform("u_emissive"), ghost: uniform("u_ghost"),
            light_count: uniform("u_lightCount"), light_pr: uniform("u_lightPR[0]"), light_cs: uniform("u_lightCS[0]"),
            program,
        };
        sky_render::gl::use_program(&gl, None);
        Ok(result)
    }
}

impl Drop for DrawProgram {
    fn drop(&mut self) {
        self.gl.delete_texture(Some(&self.white));
        self.gl.delete_program(Some(&self.program));
    }
}

fn upload_texture(gl: &GL, width: u32, height: u32, pixels: &[u8], srgb: bool) -> Option<WebGlTexture> {
    let texture = gl.create_texture()?;
    gl.bind_texture(GL::TEXTURE_2D, Some(&texture));
    // The first decoded row is the top row. As with KTX byte uploads, v=0
    // addresses that row directly without changing UVs or reversing the bytes.
    let internal = if srgb { GL::SRGB8_ALPHA8 } else { GL::RGBA8 };
    let result = gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
        GL::TEXTURE_2D, 0, internal as i32, width as i32, height as i32, 0,
        GL::RGBA, GL::UNSIGNED_BYTE, Some(pixels),
    );
    if result.is_ok() {
        // ImportedModel carries image indices, so use glTF's default sampler.
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::REPEAT as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::REPEAT as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
        gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR_MIPMAP_LINEAR as i32);
        gl.generate_mipmap(GL::TEXTURE_2D);
    }
    gl.bind_texture(GL::TEXTURE_2D, None);
    if result.is_err() {
        gl.delete_texture(Some(&texture));
        return None;
    }
    Some(texture)
}

fn preview_pixels(image: &ImportedImage) -> Option<(u32, u32, &[u8])> {
    Some((image.width?, image.height?, image.rgba8.as_deref()?))
}

struct GpuPrimitive {
    gl: GL,
    vao: WebGlVertexArrayObject,
    vertices: WebGlBuffer,
    indices: WebGlBuffer,
    local: Mat4,
    material: usize,
    count: i32,
}

impl GpuPrimitive {
    fn upload(gl: &GL, primitive: &ImportedPrimitive) -> Option<Self> {
        let vao = gl.create_vertex_array()?;
        let Some(vertices) = gl.create_buffer() else {
            gl.delete_vertex_array(Some(&vao));
            return None;
        };
        let Some(indices) = gl.create_buffer() else {
            gl.delete_buffer(Some(&vertices));
            gl.delete_vertex_array(Some(&vao));
            return None;
        };
        let mut data = Vec::with_capacity(primitive.positions.len() * 8);
        for ((position, normal), uv) in primitive.positions.iter().zip(&primitive.normals).zip(&primitive.uvs) {
            data.extend_from_slice(position);
            data.extend_from_slice(normal);
            data.extend_from_slice(uv);
        }
        gl.bind_vertex_array(Some(&vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&vertices));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(&data), GL::STATIC_DRAW);
        gl::attr(gl, 0, 3, GL::FLOAT, false, 32, 0);
        gl::attr(gl, 2, 3, GL::FLOAT, false, 32, 12);
        gl::attr(gl, 3, 2, GL::FLOAT, false, 32, 24);
        gl.bind_buffer(GL::ELEMENT_ARRAY_BUFFER, Some(&indices));
        gl.buffer_data_with_u8_array(GL::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(&primitive.indices), GL::STATIC_DRAW);
        gl.bind_vertex_array(None);
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        Some(Self {
            gl: gl.clone(), vao, vertices, indices,
            local: Mat4::from_cols_array(&primitive.transform),
            material: primitive.material.map_or(0, |index| index as usize + 1),
            count: primitive.indices.len() as i32,
        })
    }
}

impl Drop for GpuPrimitive {
    fn drop(&mut self) {
        self.gl.delete_vertex_array(Some(&self.vao));
        self.gl.delete_buffer(Some(&self.vertices));
        self.gl.delete_buffer(Some(&self.indices));
    }
}

fn model_bounds(model: &ImportedModel) -> Option<(Vec3, Vec3)> {
    let mut points = model.primitives.iter().flat_map(|primitive| {
        let local = Mat4::from_cols_array(&primitive.transform);
        primitive.positions.iter().map(move |position| local.transform_point3(Vec3::from_array(*position)))
    });
    let first = points.next()?;
    Some(points.fold((first, first), |(min, max), point| (min.min(point), max.max(point))))
}

fn normal_and_winding(world: Mat4) -> (Mat3, u32) {
    let m = Mat3::from_mat4(world);
    let reflected = m.determinant() < 0.0;
    // Inverse transpose up to a positive scale, also defined for flat geometry.
    let sign = if reflected { -1.0 } else { 1.0 };
    let normal = Mat3::from_cols(
        m.y_axis.cross(m.z_axis) * sign,
        m.z_axis.cross(m.x_axis) * sign,
        m.x_axis.cross(m.y_axis) * sign,
    );
    // This pass's view-projection negates clip Y, reversing the usual winding.
    (normal, if reflected { GL::CCW } else { GL::CW })
}

struct GpuModel {
    gl: GL,
    bounds: (Vec3, Vec3),
    primitives: Vec<GpuPrimitive>,
    materials: Vec<Material>,
    // Missing pixels can arrive later; remember uploads that already failed.
    textures: HashMap<TextureKey, Option<Result<WebGlTexture, ()>>>,
}

impl GpuModel {
    fn upload(gl: &GL, model: &ImportedModel) -> Option<Self> {
        let bounds = model_bounds(model)?;
        let primitives = model.primitives.iter().map(|primitive| GpuPrimitive::upload(gl, primitive))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            gl: gl.clone(), bounds, primitives,
            materials: vec![Material::from_imported(None)],
            textures: HashMap::new(),
        })
    }

    fn sync_materials(&mut self, gl: &GL, model: &ImportedModel) {
        self.materials.truncate(1);
        self.materials.extend(model.materials.iter().map(|material| Material::from_imported(Some(material))));
        for key in self.primitives.iter().flat_map(|primitive| self.materials[primitive.material].textures).flatten() {
            self.textures.entry(key).or_insert(None);
        }
        let mut max_size = None;
        for (&(index, srgb), texture) in &mut self.textures {
            if texture.is_some() {
                continue;
            }
            let Some((width, height, pixels)) = preview_pixels(&model.images[index as usize]) else {
                continue;
            };
            let limit = *max_size.get_or_insert_with(|| {
                gl.active_texture(GL::TEXTURE0);
                gl.get_parameter(GL::MAX_TEXTURE_SIZE).ok().and_then(|n| n.as_f64())
                    .unwrap_or(4096.0) as u32
            });
            let uploaded = if width <= limit && height <= limit {
                upload_texture(gl, width, height, pixels, srgb).ok_or(())
            } else {
                Err(())
            };
            *texture = Some(uploaded);
        }
    }
}

impl Drop for GpuModel {
    fn drop(&mut self) {
        for texture in self.textures.values().flatten().filter_map(|texture| texture.as_ref().ok()) {
            self.gl.delete_texture(Some(texture));
        }
    }
}

const MAX_POINT_LIGHTS: usize = 8;

fn nearest_lights(lights: &[EditorLight], center: Vec3) -> Vec<EditorLight> {
    if !center.is_finite() { return vec![]; }
    let mut nearest: Vec<_> = lights.iter().copied().filter(|light| light.native_parameters().is_some()).collect();
    nearest.sort_by(|a, b| Vec3::from_array(a.position).distance_squared(center)
        .total_cmp(&Vec3::from_array(b.position).distance_squared(center)));
    // shortcut: eight nearest lights per model center; use tiles if large imported models need more.
    nearest.truncate(MAX_POINT_LIGHTS);
    nearest
}

#[derive(Default)]
pub struct ImportedAssets {
    program: Option<Result<DrawProgram, String>>,
    models: HashMap<String, Option<GpuModel>>,
    lights: Vec<EditorLight>,
}

impl ImportedAssets {
    /// World-space, linear RGB lights. Call every frame, including an empty slice on removal.
    pub fn set_lights(&mut self, lights: &[EditorLight]) {
        if self.lights == lights { return; }
        self.lights = lights.iter().copied().filter(|light| light.native_parameters().is_some()).collect();
    }

    pub fn reset(&mut self) {
        self.program = None;
        self.models.clear();
        self.lights.clear();
    }

    pub fn sync(&mut self, gl: &GL, edits: &SceneEdits) {
        if gl.is_context_lost() {
            self.reset();
            return;
        }
        self.models.retain(|key, _| edits.imported_model(key).is_some());
        for model in edits.imported_models() {
            let cached = self.models.entry(model.asset_key()).or_insert_with(|| {
                let gpu = GpuModel::upload(gl, model);
                if gpu.is_none() {
                    web_sys::console::warn_1(&format!("Could not upload imported model {}", model.name).into());
                }
                gpu
            });
            if let Some(gpu) = cached {
                gpu.sync_materials(gl, model);
            }
        }
    }

    /// Bounds in model space, including every primitive's authored node transform.
    pub fn bounds(&self, key: &str) -> Option<(Vec3, Vec3)> {
        Some(self.models.get(key)?.as_ref()?.bounds)
    }

    pub fn draw(&mut self, gl: &GL, camera: &Camera, instances: &[AssetInstance]) -> (u32, u64) {
        self.draw_instances(gl, camera, instances, false)
    }

    pub fn draw_ghost(&mut self, gl: &GL, camera: &Camera, instance: &AssetInstance) -> (u32, u64) {
        self.draw_instances(gl, camera, std::slice::from_ref(instance), true)
    }

    fn draw_instances(&mut self, gl: &GL, camera: &Camera, instances: &[AssetInstance], ghost: bool) -> (u32, u64) {
        if gl.is_context_lost() || !instances.iter().any(|instance| self.models.get(&instance.key).is_some_and(Option::is_some)) {
            return (0, 0);
        }
        let Ok(program) = self.program.get_or_insert_with(|| {
            DrawProgram::new(gl).inspect_err(|error| web_sys::console::warn_1(&format!("Imported model preview: {error}").into()))
        }) else { return (0, 0) };
        let vp = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)) * camera.view_proj_reverse_gl();
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(!ghost);
        if ghost {
            gl.enable(GL::BLEND);
            gl.blend_equation(GL::FUNC_ADD);
            gl.blend_func(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA);
        } else {
            gl.disable(GL::BLEND);
        }
        gl.cull_face(GL::BACK);
        gl.color_mask(true, true, true, false);
        sky_render::gl::use_program(&gl, Some(&program.program));
        gl.uniform_matrix4fv_with_f32_array(program.vp.as_ref(), false, &vp.to_cols_array());
        gl.uniform3fv_with_f32_array(program.camera.as_ref(), &camera.position.to_array());
        gl.uniform1i(program.ghost.as_ref(), i32::from(ghost));

        let mut stats = (0, 0);
        for instance in instances.iter().filter(|instance| instance.transform.is_finite()) {
            let Some(Some(model)) = self.models.get(&instance.key) else { continue };
            let center = instance.transform.transform_point3((model.bounds.0 + model.bounds.1) * 0.5);
            let lights = nearest_lights(&self.lights, center);
            gl.uniform1i(program.light_count.as_ref(), if ghost { 0 } else { lights.len() as i32 });
            if !ghost && !lights.is_empty() {
                let mut pr = Vec::with_capacity(lights.len() * 4);
                let mut cs = Vec::with_capacity(lights.len() * 4);
                for light in lights {
                    if let Some((light_pr, light_cs)) = light.native_parameters() {
                        pr.extend_from_slice(&light_pr);
                        cs.extend_from_slice(&light_cs);
                    }
                }
                gl.uniform4fv_with_f32_array(program.light_pr.as_ref(), &pr);
                gl.uniform4fv_with_f32_array(program.light_cs.as_ref(), &cs);
            }
            for primitive in &model.primitives {
                let world = instance.transform * primitive.local;
                if !world.is_finite() {
                    continue;
                }
                let material = &model.materials[primitive.material];
                let (normal, winding) = normal_and_winding(world);
                gl.front_face(winding);
                if material.double_sided {
                    gl.disable(GL::CULL_FACE);
                } else {
                    gl.enable(GL::CULL_FACE);
                }
                gl.uniform_matrix4fv_with_f32_array(program.model.as_ref(), false, &world.to_cols_array());
                gl.uniform_matrix3fv_with_f32_array(program.normal.as_ref(), false, &normal.to_cols_array());
                gl.uniform4fv_with_f32_array(program.base.as_ref(), &material.base);
                let (metal_rough, emissive) = material.factors(instance.material_override);
                gl.uniform2fv_with_f32_array(program.metal_rough.as_ref(), &metal_rough);
                gl.uniform3fv_with_f32_array(program.emissive.as_ref(), &emissive);
                for (unit, key) in material.textures.iter().enumerate() {
                    let texture = key.and_then(|key| model.textures.get(&key))
                        .and_then(Option::as_ref).and_then(|upload| upload.as_ref().ok());
                    gl.active_texture(GL::TEXTURE0 + unit as u32);
                    gl.bind_texture(GL::TEXTURE_2D, Some(texture.unwrap_or(&program.white)));
                }
                gl.bind_vertex_array(Some(&primitive.vao));
                gl.draw_elements_with_i32(GL::TRIANGLES, primitive.count, GL::UNSIGNED_INT, 0);
                stats.0 += 1;
                stats.1 += primitive.count as u64 / 3;
            }
        }
        gl.bind_vertex_array(None);
        for unit in (0..3).rev() {
            gl.active_texture(GL::TEXTURE0 + unit);
            gl.bind_texture(GL::TEXTURE_2D, None);
        }
        gl.front_face(GL::CCW);
        gl.disable(GL::CULL_FACE);
        if ghost {
            gl.disable(GL::BLEND);
            gl.depth_mask(true);
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_lights_select_nearest_eight_and_share_native_linear_parameters() {
        let lights: Vec<_> = (0..12).rev().map(|i| EditorLight { position: [i as f32, 0.0, 0.0],
            color: [0.25, 0.5, 1.0], intensity: 4.0, radius: 8.0 }).collect();
        let nearest = nearest_lights(&lights, Vec3::ZERO);
        assert_eq!(nearest.len(), MAX_POINT_LIGHTS);
        assert_eq!(nearest[0].position[0], 0.0);
        assert_eq!(nearest[7].position[0], 7.0);
        assert_eq!(nearest_lights(&lights, Vec3::new(11.0, 0.0, 0.0))[0].position[0], 11.0);
        let (pr, cs) = nearest[0].native_parameters().unwrap();
        assert_eq!(pr, [0.0, 0.0, 0.0, 64.0 * 0.12]);
        assert_eq!(cs, [1.0, 2.0, 4.0, 0.12]);
        let invalid = EditorLight { intensity: f32::INFINITY, ..nearest[0] };
        assert!(nearest_lights(&[invalid], Vec3::ZERO).is_empty());
        assert!(nearest_lights(&lights, Vec3::splat(f32::NAN)).is_empty());
        let mut assets = ImportedAssets::default();
        assets.set_lights(&lights);
        assets.set_lights(&lights);
        assert_eq!(assets.lights, lights);
        assets.set_lights(&[invalid]);
        assert!(assets.lights.is_empty());
        assets.set_lights(&lights);
        assets.set_lights(&[]);
        assert!(assets.lights.is_empty());
    }

    #[test]
    fn bounds_include_all_node_transforms_and_shear() {
        let primitive = |transform: Mat4| ImportedPrimitive {
            positions: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0; 2]; 3],
            indices: vec![0, 1, 2],
            material: None,
            transform: transform.to_cols_array(),
        };
        let shear = Mat4::from_cols_array(&[
            -1.0, 0.0, 0.0, 0.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 4.0, 2.0, 1.0, 1.0,
        ]);
        let model = ImportedModel {
            version: 1, id: format!("model-{}", "a".repeat(64)), name: "test".into(),
            primitives: vec![primitive(Mat4::IDENTITY), primitive(shear)],
            materials: vec![], images: vec![],
        };
        assert_eq!(model_bounds(&model), Some((Vec3::ZERO, Vec3::new(7.0, 3.0, 1.0))));
    }

    #[test]
    fn winding_accounts_for_reflection_without_negating_authored_normal() {
        let world = Mat4::from_scale(Vec3::new(-2.0, 3.0, 4.0));
        let (normal, winding) = normal_and_winding(world);
        assert_eq!(winding, GL::CCW);
        assert_eq!((normal * Vec3::X).normalize(), -Vec3::X);
        assert_eq!(normal_and_winding(Mat4::IDENTITY).1, GL::CW);
        assert!(normal_and_winding(Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0))).0.is_finite());
    }

    #[test]
    fn instance_factors_override_only_present_fields_and_preserve_model_material() {
        let mut material = Material::from_imported(None);
        material.metal_rough = [0.25, 0.75];
        material.emissive = [0.5, 0.25, 0.125];
        let original = ([0.25, 0.75], [0.5, 0.25, 0.125]);
        assert_eq!(material.factors(None), original);
        assert_eq!(material.factors(Some(MaterialOverride::default())), original);
        assert_eq!(material.factors(Some(MaterialOverride {
            roughness: Some(0.0), emissive: None, emissive_strength: 100.0,
        })), ([0.25, 0.0], original.1));
        assert_eq!(material.factors(Some(MaterialOverride {
            roughness: None, emissive: Some([0.25, 0.5, 1.0]), emissive_strength: 4.0,
        })), (original.0, [1.0, 2.0, 4.0]));
        assert_eq!(material.factors(Some(MaterialOverride {
            roughness: None, emissive: Some([1.0; 3]), emissive_strength: 0.0,
        })), (original.0, [0.0; 3]));
        assert_eq!(material.factors(None), original);
    }

    #[test]
    fn material_uses_separate_linear_and_color_variants() {
        let material = ImportedMaterial {
            name: String::new(), base_color: [0.5; 4], metallic: 0.25, roughness: 0.75,
            emissive: [0.25; 3], base_color_texture: Some(0), metallic_roughness_texture: Some(0),
            emissive_texture: Some(0), alpha_mode: "OPAQUE".into(), alpha_cutoff: 0.5, double_sided: true,
        };
        let preview = Material::from_imported(Some(&material));
        assert_eq!(preview.textures, [Some((0, true)), Some((0, false)), Some((0, true))]);
        assert_eq!(preview.metal_rough, [0.25, 0.75]);
        assert!(preview.double_sided);
        let default = Material::from_imported(None);
        assert_eq!(default.base, [1.0; 4]);
        assert_eq!(default.metal_rough, [1.0; 2]);
        assert!(!default.double_sided);
    }
}
