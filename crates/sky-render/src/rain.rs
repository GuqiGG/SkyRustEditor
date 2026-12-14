//! Depth-tested precipitation for the editor's weather preview.
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use sky_formats::Tgcl;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlTexture, WebGlUniformLocation, WebGlVertexArrayObject};

use crate::{camera::Camera, gl, official::{self, GlProgram, ProgramUniforms}};

pub const SHADER: &str = "RainDrop";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RainParams {
    pub intensity: f32,
    pub fall_rate: f32,
}

impl RainParams {
    pub fn from_level(level: &Tgcl, name: &str) -> Option<Self> {
        let settings = level.objects_of("SetRainParams").filter_map(|node| {
            let rain = Self {
                intensity: node.f32("intensity")?,
                fall_rate: node.f32("fallRate")?,
            };
            (rain.intensity.is_finite() && rain.fall_rate.is_finite()
                && rain.intensity >= 0.0 && rain.fall_rate >= 0.0)
                .then(|| (node.bool("autoStart") == Some(true), rain))
        });
        // shortcut: these outdoor maps start rain through gameplay triggers the editor does
        // not run. Preview an authored wet state until the editor supports trigger evaluation.
        choose(settings, matches!(name, "Rain" | "RainForest" | "RainShelter"))
    }

    fn active(self) -> bool {
        self.intensity > 0.0 && self.fall_rate > 0.0
    }
}

fn choose(settings: impl IntoIterator<Item = (bool, RainParams)>, preview_triggered: bool) -> Option<RainParams> {
    let mut fallback = None;
    for (auto_start, rain) in settings {
        if auto_start {
            return rain.active().then_some(rain);
        }
        if preview_triggered && rain.active() && fallback.is_none() {
            fallback = Some(rain);
        }
    }
    fallback
}

pub(crate) struct OfficialRainPass {
    vao: WebGlVertexArrayObject,
    quad: WebGlBuffer,
    instances: WebGlBuffer,
    uniforms: ProgramUniforms,
    probe_unit: u32,
    drops: Vec<[f32; 6]>,
}

impl OfficialRainPass {
    pub(crate) fn new(gl: &GL, program: &GlProgram) -> Result<Self, String> {
        let attribute = |name| {
            let loc = gl.get_attrib_location(&program.program, name);
            u32::try_from(loc).map_err(|_| format!("missing attribute {name}"))
        };
        let position = attribute("a_position")?;
        let userdata0 = attribute("a_userdata0")?;
        let userdata1 = attribute("a_userdata1")?;
        let frame = program.block_named(0, "PerFrameUniforms").ok_or("missing rain frame block")?;
        for name in ["u_viewProj", "u_eyePos", "u_minLevelBounds", "u_levelBounds", "u_rainMovement", "u_probeExposure"] {
            if !frame.1.members.iter().any(|(member, _)| member == name) {
                return Err(format!("missing frame uniform {name}"));
            }
        }
        let probe_unit = program.samplers.iter()
            .find(|(name, _)| name == "u_probeCube" && program.sampler_kinds.get(name).is_some_and(|kind| kind == "samplerCube"))
            .map(|(_, unit)| *unit).ok_or("missing rain probe sampler")?;
        let uniforms = ProgramUniforms::new(gl, program)?;
        let vao = gl::vao(gl);
        gl.bind_vertex_array(Some(&vao));
        // Y = -1 is the head. The stock vertex shader offsets the tail by (y + 1).
        let quad = gl::buffer_f32(gl, GL::ARRAY_BUFFER, &[-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0]);
        gl.enable_vertex_attrib_array(position);
        gl.vertex_attrib_pointer_with_i32(position, 2, GL::FLOAT, false, 0, 0);
        let instances = gl.create_buffer().ok_or("rain instance buffer allocation failed")?;
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&instances));
        for (loc, size, offset) in [(userdata0, 4, 0), (userdata1, 2, 16)] {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_with_i32(loc, size, GL::FLOAT, false, 24, offset);
            gl.vertex_attrib_divisor(loc, 1);
        }
        gl.bind_vertex_array(None);
        Ok(Self { vao, quad, instances, uniforms, probe_unit, drops: Vec::new() })
    }

    pub(crate) fn draw(&mut self, gl: &GL, program: &GlProgram, cube: &WebGlTexture, cam: &Camera, time: f32, rain: RainParams, reduce: bool) -> (u32, u64) {
        let span = Vec3::new(36.0, 24.0, 36.0);
        let min = cam.position - span * 0.5;
        let speed = rain.fall_rate.min(24.0);
        let count = (rain.intensity.min(1.0) * if reduce { 650.0 } else { 3200.0 }).ceil() as u32;
        self.drops.clear();
        for id in 0..count {
            if let Some(drop) = drop_input(id, span, min, cam.position, if reduce { 0.0 } else { time }, speed) {
                self.drops.push(drop);
            }
        }
        // The shader multiplies movement by a vertex-dependent factor and scales Y by 0.05.
        // These are preview emitter values. The stock runtime emitter is not part of the data files.
        let length = (0.12 + 0.023 * speed) * if reduce { 0.6 } else { 1.0 };
        crate::gl::use_program(&gl, Some(&program.program));
        self.uniforms.bind(gl, |_, u| {
            u.set_mat4("u_viewProj", &(official::proj_vulkan(cam) * cam.view()));
            u.set("u_eyePos", &cam.position.to_array());
            u.set("u_minLevelBounds", &min.to_array());
            u.set("u_levelBounds", &span.to_array());
            u.set("u_rainMovement", &[0.12 * length, -20.0 * length, 0.04 * length]);
            u.set("u_probeExposure", &[official::probe_exposure()]);
        });
        gl.active_texture(GL::TEXTURE0 + self.probe_unit);
        gl.bind_texture(GL::TEXTURE_CUBE_MAP, Some(cube));
        gl.bind_vertex_array(Some(&self.vao));
        gl.bind_buffer(GL::ARRAY_BUFFER, Some(&self.instances));
        gl.buffer_data_with_u8_array(GL::ARRAY_BUFFER, bytemuck::cast_slice(&self.drops), GL::STREAM_DRAW);
        gl.draw_arrays_instanced(GL::TRIANGLE_STRIP, 0, 4, self.drops.len() as i32);
        (1, self.drops.len() as u64 * 2)
    }

    pub(crate) fn free(self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        gl.delete_buffer(Some(&self.quad));
        gl.delete_buffer(Some(&self.instances));
        self.uniforms.free(gl);
    }
}

fn drop_input(id: u32, span: Vec3, min: Vec3, eye: Vec3, time: f32, speed: f32) -> Option<[f32; 6]> {
    fn random(mut seed: u32) -> f32 {
        seed = (seed ^ (seed >> 16)).wrapping_mul(0x7feb352d);
        seed = (seed ^ (seed >> 15)).wrapping_mul(0x846ca68b);
        ((seed ^ (seed >> 16)) & 0xffffff) as f32 / 16777216.0
    }
    let id = 3 * id + 1;
    let seed = Vec3::new(random(id), random(id + 1), random(id + 2));
    let travel = time * speed * (0.8 + 0.4 * seed.z);
    let pos = seed + (Vec3::new(0.12, -1.0, 0.04) * travel - min) / span;
    let pos = pos - pos.floor();
    let dist2 = (min + pos * span).distance_squared(eye);
    // The stock shader widens the quad in clip space, so omit the nearest drops.
    (dist2 > 4.0 && dist2 < 17.5 * 17.5).then(|| [pos.x, pos.y, pos.z, 0.0, 0.32 + 0.28 * seed.y, 0.0])
}

pub(crate) struct RainPass {
    program: WebGlProgram,
    uniforms: [Option<WebGlUniformLocation>; 4],
}

impl RainPass {
    pub(crate) fn new(gl: &GL) -> Result<Self, String> {
        let program = gl::program(gl, VS, FS)?;
        let uniforms = ["u_viewProj", "u_eye", "u_right", "u_rain"]
            .map(|name| gl.get_uniform_location(&program, name));
        Ok(Self { program, uniforms })
    }

    pub(crate) fn draw(&self, gl: &GL, cam: &Camera, time: f32, rain: RainParams, reduce: bool) -> (u32, u64) {
        let intensity = rain.intensity.min(1.0);
        let count = (intensity * if reduce { 650.0 } else { 3200.0 }).ceil() as i32;
        let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        crate::gl::use_program(&gl, Some(&self.program));
        gl.uniform_matrix4fv_with_f32_array(self.uniforms[0].as_ref(), false, &(flip * cam.view_proj_reverse_gl()).to_cols_array());
        let [x, y, z] = cam.position.to_array();
        gl.uniform3f(self.uniforms[1].as_ref(), x, y, z);
        let [x, _, z] = cam.right().to_array();
        gl.uniform2f(self.uniforms[2].as_ref(), x, z);
        gl.uniform4f(self.uniforms[3].as_ref(), if reduce { 0.0 } else { time }, rain.fall_rate.min(24.0), intensity, if reduce { 0.6 } else { 1.0 });
        gl.draw_arrays_instanced(GL::TRIANGLES, 0, 6, count);
        (1, count as u64 * 2)
    }
}

const VS: &str = r#"#version 300 es
precision highp float;
precision highp int;
uniform mat4 u_viewProj;
uniform vec3 u_eye;
uniform vec2 u_right;
uniform vec4 u_rain; // time, fall rate, intensity, streak length scale
out vec2 v_uv;
out float v_alpha;

float random(uint seed) {
    seed = (seed ^ (seed >> 16u)) * 0x7feb352du;
    seed = (seed ^ (seed >> 15u)) * 0x846ca68bu;
    return float(seed & 0x00ffffffu) / 16777216.0;
}

void main() {
    const vec2 quad[6] = vec2[6](vec2(-1, 0), vec2(1, 0), vec2(-1, 1),
                                  vec2(-1, 1), vec2(1, 0), vec2(1, 1));
    const vec3 span = vec3(36.0, 24.0, 36.0);
    uint id = 3u * uint(gl_InstanceID) + 1u;
    vec3 seed = vec3(random(id), random(id+1u), random(id+2u));
    vec3 fall = vec3(0.12, -1.0, 0.04);
    float speed = u_rain.y * mix(0.8, 1.2, seed.z);
    // Wrap at the edge of a volume around the eye. Drops between the edges stay in world space.
    vec3 offset = mod(seed * span + fall * speed * u_rain.x - u_eye + span * 0.5, span) - span * 0.5;
    float distanceToEye = length(offset);
    v_uv = quad[gl_VertexID];
    v_alpha = 0.46 * sqrt(u_rain.z) * smoothstep(0.6, 2.0, distanceToEye)
            * (1.0 - smoothstep(9.0, 17.5, distanceToEye))
            * (1.0 - smoothstep(9.0, 12.0, abs(offset.y)));
    vec3 width = vec3(u_right.x, 0.0, u_right.y) * max(0.016, 0.0014 * distanceToEye);
    vec3 world = u_eye + offset + width * v_uv.x + fall * v_uv.y * (0.12 + 0.023 * speed) * u_rain.w;
    gl_Position = u_viewProj * vec4(world, 1.0);
}"#;

const FS: &str = r#"#version 300 es
precision highp float;
in vec2 v_uv;
in float v_alpha;
out vec4 o_color;
void main() {
    float shape = (1.0 - smoothstep(0.2, 1.0, abs(v_uv.x))) * smoothstep(0.0, 0.24, v_uv.y)
                * (1.0 - smoothstep(0.7, 1.0, v_uv.y));
    o_color = vec4(0.49, 0.65, 0.76, v_alpha * shape);
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_prefers_authored_autostart_including_dry() {
        let dry = RainParams { intensity: 0.0, fall_rate: 0.0 };
        let wet = RainParams { intensity: 0.8, fall_rate: 9.0 };
        let drizzle = RainParams { intensity: 0.001, fall_rate: 15.0 };
        assert_eq!(choose([(false, wet), (true, dry)], true), None);
        assert_eq!(choose([(false, wet), (true, drizzle)], true), Some(drizzle));
        assert_eq!(choose([(false, dry), (false, wet)], true), Some(wet));
        assert_eq!(choose([(false, wet)], false), None);
        assert_eq!(choose([], true), None);
    }
}
