//! Draw CPU-scattered vegetation with the game's non-SSBO variants.
use std::collections::HashMap;

use glam::{Mat4, Vec3};
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlTexture, WebGlVertexArrayObject};

use crate::{
    camera::{aabb_visible, frustum_planes, Camera},
    gl,
    official::{fill_frame, Environment, GlProgram, ProgramUniforms},
    flowers::FlowerBarn,
    payload::{TerrainData, VegetationData},
};

pub const GRASS: &str = "GrassBlade";
pub const FLOWER: &str = "Flower";
/// Global `u_windPattern` (Sky.exe sub_14148DF80 binds GrassNorTex1).
pub const WIND_TEXTURE: &str = "GrassNorTex1";

pub fn required_shaders(data: &VegetationData) -> Vec<String> {
    [(GRASS, data.tiles.iter().any(|tile| !tile.grass.is_empty())),
        (FLOWER, data.tiles.iter().any(|tile| !tile.flowers.is_empty()))]
        .into_iter().filter(|(_, present)| *present).map(|(name, _)| name.to_owned()).collect()
}

struct Tile {
    min: Vec3,
    max: Vec3,
    first: i32,
    count: i32,
}

struct Plants {
    vao: WebGlVertexArrayObject,
    buffer: WebGlBuffer,
    uniforms: ProgramUniforms,
    tiles: Vec<Tile>,
    flower: bool,
    stride: i32,
    attributes: Vec<(u32, i32, u32, i32)>,
    /// Runtime-grown FlowerPatch points (official 32-byte layout), re-uploaded each frame.
    barn: Option<FlowerBarn>,
    points: i32,
}

impl Plants {
    fn build(gl: &GL, data: &VegetationData, program: &GlProgram, flower: bool) -> Result<Self, String> {
        Self::build_layout(gl, data, program, flower, None)
    }

    fn build_barn(gl: &GL, barn: FlowerBarn, program: &GlProgram) -> Result<Self, String> {
        Self::build_layout(gl, &VegetationData::default(), program, true, Some(barn))
    }

    fn build_layout(gl: &GL, data: &VegetationData, program: &GlProgram, flower: bool, barn: Option<FlowerBarn>) -> Result<Self, String> {
        let stride = if barn.is_some() { crate::flowers::STRIDE as i32 } else if flower { 44 } else { 24 };
        let mut tiles = Vec::new();
        let mut packed = Vec::new();
        for tile in &data.tiles {
            let bytes = if flower { &tile.flowers } else { &tile.grass };
            if bytes.is_empty() { continue; }
            tiles.push(Tile {
                min: Vec3::from_array(tile.min) - Vec3::splat(0.3),
                max: Vec3::from_array(tile.max) + Vec3::splat(1.0),
                first: packed.len() as i32 / stride,
                count: bytes.len() as i32 / stride,
            });
            packed.extend_from_slice(bytes);
        }
        let layout = if barn.is_some() {
            // PC FlowerBarn layout (Sky.exe sub_14121FF00 vertex format).
            &[(1, 3, GL::FLOAT, 0), (24, 4, GL::UNSIGNED_BYTE, 12), (2, 4, GL::UNSIGNED_BYTE, 16),
                (3, 4, GL::BYTE, 20), (13, 4, GL::UNSIGNED_BYTE, 24), (14, 4, GL::UNSIGNED_BYTE, 28)][..]
        } else if flower {
            &[(1, 3, GL::FLOAT, 0), (24, 4, GL::FLOAT, 12), (2, 4, GL::UNSIGNED_BYTE, 28),
                (3, 4, GL::BYTE, 32), (13, 4, GL::UNSIGNED_BYTE, 36), (14, 4, GL::UNSIGNED_BYTE, 40)][..]
        } else {
            &[(1, 3, GL::FLOAT, 0), (2, 4, GL::UNSIGNED_BYTE, 12),
                (13, 4, GL::UNSIGNED_BYTE, 16), (14, 4, GL::UNSIGNED_BYTE, 20)][..]
        };
        let attributes = layout.iter().map(|&(semantic, size, ty, offset)| {
            let location = program.attrib(semantic).ok_or_else(|| format!("{}: vertex semantic {semantic} missing", program.name))?;
            Ok((location, size, ty, offset))
        }).collect::<Result<_, String>>()?;
        let uniforms = ProgramUniforms::new(gl, program)?;
        let vao = gl::vao(gl);
        let buffer = gl::buffer_u8(gl, GL::ARRAY_BUFFER, &packed);
        Ok(Self { vao, buffer, uniforms, tiles, flower, stride, attributes, barn, points: 0 })
    }

    fn bind_attributes(&self, gl: &GL, first: i32) {
        for &(location, size, ty, offset) in &self.attributes {
            gl::attr(gl, location, size, ty, ty != GL::FLOAT, self.stride, first * self.stride + offset);
            gl.vertex_attrib_divisor(location, u32::from(!self.flower));
        }
    }

    fn free(self, gl: &GL) {
        self.uniforms.free(gl);
        gl.delete_buffer(Some(&self.buffer));
        gl.delete_vertex_array(Some(&self.vao));
    }
}

pub struct Vegetation {
    plants: Vec<Plants>,
    neutral_wind: WebGlTexture,
    wind_regions: Vec<(Mat4, Vec3, Vec3, f32)>,
    wind_time: Option<f32>,
    wind_scroll: [Vec3; 2],
}

impl Vegetation {
    /// `terrain`: grow the payload's FlowerPatch volumes on it (official FlowerBarn).
    pub fn build(gl: &GL, data: &VegetationData, programs: &HashMap<String, GlProgram>, terrain: Option<&TerrainData>) -> Result<Option<Self>, String> {
        let mut plants = Vec::new();
        if let (Some(terrain), Some(program)) = (terrain, programs.get(FLOWER)) {
            if let Some(barn) = FlowerBarn::build(terrain, &data.patches) {
                web_sys::console::log_1(&format!("flowers: {} patches, {} initial points", data.patches.len(), barn.point_count()).into());
                plants.push(Plants::build_barn(gl, barn, program)?);
            }
        }
        for name in required_shaders(data) {
            let batch = programs.get(&name).ok_or_else(|| format!("{name}: official shader unavailable"))
                .and_then(|program| Plants::build(gl, data, program, name == FLOWER));
            match batch {
                Ok(batch) => plants.push(batch),
                Err(error) => {
                    for batch in plants { batch.free(gl); }
                    return Err(error);
                }
            }
        }
        if plants.is_empty() { return Ok(None); }
        let wind_regions = data.wind_regions.iter().filter_map(|region| {
            let model = Mat4::from_cols_array(&region.transform);
            let inverse = model.inverse();
            let scale = Vec3::new(model.x_axis.truncate().length(), model.y_axis.truncate().length(), model.z_axis.truncate().length());
            let direction = (model.z_axis.truncate() * Vec3::new(1.0, 0.0, 1.0)).normalize_or_zero();
            inverse.is_finite().then(|| (inverse, scale, direction * region.intensity.min(4.0) * 0.014, region.falloff))
        }).collect();
        Ok(Some(Self { plants, neutral_wind: crate::texture::solid(gl, [128, 128, 0, 0]),
            wind_regions, wind_time: None, wind_scroll: [Vec3::ZERO; 2] }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, gl: &GL, programs: &HashMap<String, GlProgram>, cam: &Camera,
        env: &Environment, time: f32, size: (i32, i32), textures: &HashMap<String, WebGlTexture>,
        black: &WebGlTexture,
    ) -> (u32, u64) {
        let frustum = frustum_planes(&cam.view_proj_gl());
        let wind = textures.get(&WIND_TEXTURE.to_ascii_lowercase()).unwrap_or(&self.neutral_wind);
        let dt = self.wind_time.replace(time).map_or(0.0, |last| (time - last).clamp(0.0, 0.25));
        let mut velocity = Vec3::new(0.02, 0.0, 0.013);
        for (inverse, scale, direction, falloff) in &self.wind_regions {
            let inset = ((Vec3::splat(0.5) - inverse.transform_point3(cam.position).abs()) * *scale).min_element();
            if inset < 0.0 { continue; }
            let weight = if *falloff > 0.0 { (inset / falloff).clamp(0.0, 1.0) } else { 1.0 };
            velocity = velocity.lerp(*direction, weight);
        }
        self.wind_scroll[0] += velocity * dt;
        self.wind_scroll[1] += Vec3::new(-velocity.z, 0.0, velocity.x) * (dt * 0.85);
        gl.disable(GL::BLEND);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::DEPTH_TEST);
        gl.depth_func(GL::GEQUAL);
        gl.depth_mask(true);
        gl.color_mask(true, true, true, false);
        let mut calls = 0;
        let mut triangles = 0;
        for batch in &mut self.plants {
            let program = &programs[if batch.flower { FLOWER } else { GRASS }];
            crate::gl::use_program(&gl, Some(&program.program));
            program.bind_render_options(gl);
            batch.uniforms.bind(gl, |name, block| match name {
                "PerFrameUniforms" => {
                    fill_frame(block, cam, env, time, size.0 as f32, size.1 as f32);
                    block.set("u_windScroll1", &self.wind_scroll[0].to_array());
                    block.set("u_windScroll2", &self.wind_scroll[1].to_array());
                }
                "PerPassUniforms" => block.set("u_viewportSize", &[size.0 as f32, size.1 as f32,
                    1.0 / size.0 as f32, 1.0 / size.1 as f32]),
                "PerObjectUniforms" => {
                    block.set("u_flowerHeight", &[1.0]);
                    block.set("u_flowerSize", &[1.0]);
                }
                _ => {}
            });
            for (name, unit) in &program.samplers {
                gl.active_texture(GL::TEXTURE0 + unit);
                gl.bind_texture(GL::TEXTURE_2D, Some(if name == "u_windPattern" { wind } else { black }));
            }
            gl.bind_vertex_array(Some(&batch.vao));
            gl.bind_buffer(GL::ARRAY_BUFFER, Some(&batch.buffer));
            if let Some(barn) = batch.barn.as_mut() {
                let bytes = barn.update(cam.position, cam.forward(), &frustum);
                batch.points = (bytes.len() / crate::flowers::STRIDE) as i32;
                if batch.points > 0 {
                    gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytes, GL::DYNAMIC_DRAW);
                    batch.bind_attributes(gl, 0);
                    gl.draw_arrays(GL::POINTS, 0, batch.points);
                    calls += 1;
                }
                continue;
            }
            if batch.flower { batch.bind_attributes(gl, 0); }
            let limit: f32 = if batch.flower { 110.0 } else { 55.0 };
            for tile in &batch.tiles {
                if cam.position.clamp(tile.min, tile.max).distance_squared(cam.position) > limit * limit
                    || !aabb_visible(&frustum, tile.min, tile.max) {
                    continue;
                }
                if batch.flower {
                    gl.draw_arrays(GL::POINTS, tile.first, tile.count);
                } else {
                    batch.bind_attributes(gl, tile.first);
                    gl.draw_arrays_instanced(GL::TRIANGLE_STRIP, 0, 4, tile.count);
                    triangles += tile.count as u64 * 2;
                }
                calls += 1;
            }
        }
        gl.bind_vertex_array(None);
        gl.color_mask(true, true, true, true);
        (calls, triangles)
    }

    pub fn free(self, gl: &GL) {
        for batch in self.plants { batch.free(gl); }
        gl.delete_texture(Some(&self.neutral_wind));
    }
}
