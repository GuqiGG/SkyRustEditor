//! Packs candle and authored point lights for the installed material shaders.
use glam::Vec3;
use web_sys::{WebGl2RenderingContext as GL, WebGlTexture};

use crate::{camera::Camera, official::proj_vulkan};

const COLS: usize = 32;
const ROWS: usize = 16;
const SLOTS: usize = 17; // Header and up to sixteen lights per tile.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorLight {
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
}

impl EditorLight {
    /// Native PR/CS parameters in world space; invalid or disabled lights do not render.
    pub fn native_parameters(&self) -> Option<([f32; 4], [f32; 4])> {
        if !self.position.iter().all(|v| v.is_finite())
            || !self.color.iter().all(|v| v.is_finite() && *v >= 0.0)
            || !self.intensity.is_finite() || self.intensity <= 0.0
            || !self.radius.is_finite() || self.radius <= 0.0
        { return None; }
        let radius_squared = self.radius * self.radius;
        let color = self.color.map(|v| v * self.intensity);
        if !radius_squared.is_finite() || !color.iter().all(|v| v.is_finite())
            || !color.iter().any(|v| *v > 0.0)
        { return None; }
        Some(([self.position[0], self.position[1], self.position[2], radius_squared * 0.12],
            [color[0], color[1], color[2], 0.12]))
    }
}

#[derive(Clone, Default)]
pub struct LightTiles {
    textures: [Option<WebGlTexture>; 2],
    active: bool,
    inputs: Option<LightTileInputs>,
}

#[derive(Clone)]
struct LightTileInputs {
    view: [f32; 16],
    projection: [f32; 16],
    flames: Vec<[f32; 5]>,
    lights: Vec<EditorLight>,
}

impl LightTileInputs {
    fn matches(&self, cam: &Camera, flames: &[[f32; 5]], lights: &[EditorLight]) -> bool {
        self.view == cam.view().to_cols_array()
            && self.projection == proj_vulkan(cam).to_cols_array()
            && self.flames == flames && self.lights == lights
    }

    fn new(cam: &Camera, flames: &[[f32; 5]], lights: &[EditorLight]) -> Self {
        Self { view: cam.view().to_cols_array(), projection: proj_vulkan(cam).to_cols_array(),
            flames: flames.to_vec(), lights: lights.to_vec() }
    }
}

impl LightTiles {
    pub fn update(&mut self, gl: &GL, cam: &Camera, flames: &[[f32; 5]]) {
        self.update_with_lights(gl, cam, flames, &[]);
    }

    pub fn update_with_lights(&mut self, gl: &GL, cam: &Camera, flames: &[[f32; 5]], lights: &[EditorLight]) {
        // Keep packed tiles and GPU textures until camera or either light input changes.
        if self.inputs.as_ref().is_some_and(|last| last.matches(cam, flames, lights)) { return; }
        self.active = false;
        let Some(data) = pack(cam, flames, lights) else {
            self.inputs = Some(LightTileInputs::new(cam, flames, lights));
            return;
        };
        for (texture, values) in self.textures.iter_mut().zip(data.iter()) {
            if texture.is_none() { *texture = gl.create_texture(); }
            if texture.is_none() { return; }
            gl.bind_texture(GL::TEXTURE_2D, texture.as_ref());
            gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::NEAREST as i32);
            gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::NEAREST as i32);
            let view = js_sys::Float32Array::from(values.as_slice());
            if gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_array_buffer_view(
                GL::TEXTURE_2D, 0, GL::RGBA32F as i32, SLOTS as i32, (COLS * ROWS) as i32,
                0, GL::RGBA, GL::FLOAT, Some(&view),
            ).is_err() { return; }
        }
        self.active = true;
        self.inputs = Some(LightTileInputs::new(cam, flames, lights));
    }

    pub fn texture(&self, sampler: &str) -> Option<&WebGlTexture> {
        if !self.active { return None; }
        match sampler {
            "u_lightPRTex" => self.textures[0].as_ref(),
            "u_lightCSTex" => self.textures[1].as_ref(),
            _ => None,
        }
    }

    pub fn free(self, gl: &GL) {
        for texture in self.textures.iter().flatten() { gl.delete_texture(Some(texture)); }
    }
}

fn pack(cam: &Camera, flames: &[[f32; 5]], lights: &[EditorLight]) -> Option<[Vec<f32>; 2]> {
    let view = cam.view();
    let projection = proj_vulkan(cam);
    let candles = flames.iter().filter(|f| f.iter().all(|v| v.is_finite()) && f[4] != 0.0 && f[3] >= 0.0).map(|f| {
        // shortcut: runtime candle range/intensity are unavailable, retain the bounded warm preview.
        EditorLight { position: [f[0], f[1] + 0.18 * f[3], f[2]], color: [4.35, 1.92, 0.72],
            intensity: 1.0, radius: (3.2 * f[3].sqrt()).clamp(1.0, 6.0) }
    });
    let mut visible: Vec<_> = candles.chain(lights.iter().copied()).filter_map(|light| {
        let (mut pr, cs) = light.native_parameters()?;
        let position = view.transform_point3(Vec3::from_array(light.position));
        if !position.is_finite() { return None; }
        pr[..3].copy_from_slice(&position.to_array());
        let radius = light.radius;
        let depth = -position.z;
        if depth + radius < cam.near { return None; }
        let axis = |center: f32, scale: f32, bins: usize| {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for edge in [center - radius, center + radius] {
                for z in [(depth - radius).max(cam.near), depth + radius] {
                    let ndc = edge * scale / z;
                    lo = lo.min(ndc);
                    hi = hi.max(ndc);
                }
            }
            if lo > 1.0 || hi < -1.0 { return None; }
            let index = |v: f32| (((v * 0.5 + 0.5) * bins as f32) as usize).min(bins - 1);
            Some(index(lo)..=index(hi))
        };
        Some((position, pr, cs, axis(position.x, projection.x_axis.x, COLS)?,
            axis(position.y, projection.y_axis.y, ROWS)?))
    }).collect();
    if visible.is_empty() { return None; }
    visible.sort_unstable_by(|a, b| a.0.length_squared().total_cmp(&b.0.length_squared()));
    let mut pr = vec![0.0; SLOTS * COLS * ROWS * 4];
    let mut cs = vec![0.0; pr.len()];
    for (_, light_pr, light_cs, columns, rows) in visible {
        for y in rows {
            for x in columns.clone() {
                let tile = y * COLS + x;
                let header = tile * SLOTS * 4;
                let count = pr[header + 2] as usize;
                if count + 1 == SLOTS { continue; }
                pr[header..header + 4].copy_from_slice(&[tile as f32, (COLS * ROWS - tile) as f32, (count + 1) as f32, 0.0]);
                let slot = header + (count + 1) * 4;
                // Official falloff is clamp((PR.w / distance² - CS.w) / (1 - CS.w), 0, 1).
                pr[slot..slot + 4].copy_from_slice(&light_pr);
                cs[slot..slot + 4].copy_from_slice(&light_cs);
            }
        }
    }
    Some([pr, cs])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light() -> EditorLight {
        EditorLight { position: [0.0, 0.0, -8.0], color: [1.0, 0.5, 0.25], intensity: 2.0, radius: 8.0 }
    }

    #[test]
    fn stationary_tiles_reuse_only_matching_camera_candles_and_point_lights() {
        let cam = Camera::default();
        let flames = [[0.0, 0.0, -8.0, 1.0, 1.0]];
        let inputs = LightTileInputs::new(&cam, &flames, &[light()]);
        assert!(inputs.matches(&cam, &flames, &[light()]));
        assert!(!inputs.matches(&Camera { yaw: cam.yaw + 0.1, ..cam }, &flames, &[light()]));
        assert!(!inputs.matches(&Camera { aspect: cam.aspect + 0.1, ..cam }, &flames, &[light()]));
        let mut moved = flames;
        moved[0][0] += 1.0;
        assert!(!inputs.matches(&cam, &moved, &[light()]));
        assert!(!inputs.matches(&cam, &[], &[light()]));
        assert!(!inputs.matches(&cam, &flames, &[]));
        for changed in [EditorLight { intensity: 3.0, ..light() }, EditorLight { radius: 9.0, ..light() },
            EditorLight { color: [0.0, 1.0, 0.0], ..light() }, EditorLight { position: [1.0, 0.0, -8.0], ..light() }]
        { assert!(!inputs.matches(&cam, &flames, &[changed])); }
        assert!(LightTileInputs::new(&cam, &[], &[]).matches(&cam, &[], &[]));
    }

    #[test]
    fn packs_visible_candle_into_official_tile_header() {
        let cam = Camera { position: Vec3::ZERO, pitch: 0.0, ..Camera::default() };
        let [pr, cs] = pack(&cam, &[[0.0, 0.0, -8.0, 1.0, 1.0]], &[]).unwrap();
        let tile = ROWS / 2 * COLS + COLS / 2;
        let start = tile * SLOTS * 4;
        assert_eq!(&pr[start..start + 4], &[tile as f32, (COLS * ROWS - tile) as f32, 1.0, 0.0]);
        assert_eq!(pr[start + 6], -8.0);
        assert!(cs[start + 4] > cs[start + 6]);
        assert_eq!(pr[2], 0.0);
        assert!(pack(&cam, &[[0.0, 0.0, -8.0, 1.0, 0.0]], &[]).is_none());
    }

    #[test]
    fn point_light_native_falloff_respects_color_intensity_radius_and_invalid_inputs() {
        let (pr, cs) = light().native_parameters().unwrap();
        assert_eq!(&cs[..3], &[2.0, 1.0, 0.5]);
        let falloff = |distance: f32| ((pr[3] / distance.powi(2) - cs[3]) / (1.0 - cs[3])).clamp(0.0, 1.0);
        assert_eq!(falloff(8.0), 0.0);
        assert!(falloff(4.0) > 0.0);
        assert!(falloff(1.0) > falloff(4.0));
        for invalid in [EditorLight { radius: 0.0, ..light() }, EditorLight { radius: f32::MAX, ..light() },
            EditorLight { intensity: f32::NAN, ..light() }, EditorLight { intensity: 0.0, ..light() },
            EditorLight { position: [f32::INFINITY, 0.0, 0.0], ..light() },
            EditorLight { color: [-1.0, 1.0, 1.0], ..light() }, EditorLight { color: [f32::MAX; 3], ..light() }]
        { assert!(invalid.native_parameters().is_none()); }
    }

    #[test]
    fn point_lights_share_candle_tiles_and_keep_nearest_sixteen() {
        let cam = Camera { position: Vec3::ZERO, pitch: 0.0, ..Camera::default() };
        let lights: Vec<_> = (0..20).rev().map(|i| EditorLight { position: [0.0, 0.0, -8.0 - i as f32], ..light() }).collect();
        let [pr, cs] = pack(&cam, &[], &lights).unwrap();
        let header = (ROWS / 2 * COLS + COLS / 2) * SLOTS * 4;
        assert_eq!(pr[header + 2], 16.0);
        assert_eq!(pr[header + 6], -8.0);
        assert_eq!(pr[header + 16 * 4 + 2], -23.0);
        assert_eq!(&cs[header + 4..header + 7], &[2.0, 1.0, 0.5]);
        assert_eq!(pack(&cam, &[[0.0, 0.0, -8.0, 1.0, 1.0]], &[light()]).unwrap()[0][header + 2], 2.0);
        assert!(pr.iter().chain(&cs).all(|v| v.is_finite()));
    }
}
