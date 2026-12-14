//! GPU pre-skinning with the same position/color and packed normal layouts as LOD0.

use glam::Mat4;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlUniformLocation, WebGlVertexArrayObject};

const MAX_BONES: usize = 128;
const VS: &str = r#"#version 300 es
precision highp float;
precision highp int;
layout(location=0) in uvec4 a_pos;
layout(location=1) in uint a_normal;
layout(location=2) in uvec4 a_indices;
layout(location=3) in vec4 a_weights;
uniform mat4 u_bones[128];
uniform int u_count;
flat out uvec4 tf_position;
flat out uint tf_normal;
void main() {
    ivec3 bytes = ivec3(a_normal << 24, a_normal << 16, a_normal << 8) >> 24;
    vec3 position = uintBitsToFloat(a_pos.xyz);
    vec3 normal = vec3(bytes) / 127.0;
    vec3 p = vec3(0.0), n = vec3(0.0);
    float sum = 0.0;
    for (int i = 0; i < 4; ++i) {
        float w = a_weights[i];
        if (w == 0.0) continue;
        int index = int(a_indices[i]) - 1;
        mat4 m = mat4(1.0);
        if (index >= 0 && index < u_count) m = u_bones[index];
        p += (m * vec4(position, 1.0)).xyz * w;
        n += (mat3(m) * normal) * w;
        sum += w;
    }
    tf_position = a_pos;
    tf_normal = a_normal;
    if (sum > 0.0) {
        tf_position.xyz = floatBitsToUint(p / sum);
        vec3 scaled = dot(n, n) > 0.0 ? normalize(n) * 127.0 : vec3(0.0);
        uvec3 q = uvec3(ivec3(sign(scaled) * floor(abs(scaled) + 0.5))) & 255u;
        tf_normal = (a_normal & 0xff000000u) | q.x | (q.y << 8) | (q.z << 16);
    }
    gl_Position = vec4(0.0, 0.0, 0.0, 1.0);
    gl_PointSize = 1.0;
}"#;

pub(crate) struct GpuSkinner {
    program: WebGlProgram,
    bones: WebGlUniformLocation,
    count: WebGlUniformLocation,
}

impl GpuSkinner {
    pub(crate) fn new(gl: &GL) -> Option<Self> {
        let program = gl.create_program()?;
        let shaders = [
            (GL::VERTEX_SHADER, VS),
            (GL::FRAGMENT_SHADER, "#version 300 es
precision mediump float; out vec4 color; void main() { color = vec4(0.0); }"),
        ];
        for (stage, source) in shaders {
            match crate::gl::compile(gl, stage, source) {
                Ok(shader) => {
                    gl.attach_shader(&program, &shader);
                    gl.delete_shader(Some(&shader));
                }
                Err(error) => {
                    web_sys::console::warn_1(&format!("GPU skinning disabled: {error}").into());
                    gl.delete_program(Some(&program));
                    return None;
                }
            }
        }
        let names = js_sys::Array::of2(&"tf_position".into(), &"tf_normal".into());
        gl.transform_feedback_varyings(&program, &names, GL::SEPARATE_ATTRIBS);
        gl.link_program(&program);
        let bones = gl.get_uniform_location(&program, "u_bones[0]");
        let count = gl.get_uniform_location(&program, "u_count");
        match (bones, count) {
            (Some(bones), Some(count)) => Some(Self { program, bones, count }),
            _ => {
                let error = gl.get_program_info_log(&program).unwrap_or_default();
                web_sys::console::warn_1(&format!("GPU skinning disabled: {error}").into());
                gl.delete_program(Some(&program));
                None
            }
        }
    }

    pub(crate) fn run(&self, gl: &GL, mesh: &SkinInput, pos: &WebGlBuffer, nrm: &WebGlBuffer, palette: &[Mat4]) {
        crate::gl::use_program(&gl, Some(&self.program));
        let mut data = [0.0; MAX_BONES * 16];
        for (words, matrix) in data.chunks_exact_mut(16).zip(palette) {
            words.copy_from_slice(&matrix.to_cols_array());
        }
        gl.uniform_matrix4fv_with_f32_array(Some(&self.bones), false, &data[..palette.len() * 16]);
        gl.uniform1i(Some(&self.count), palette.len() as i32);
        gl.bind_vertex_array(Some(&mesh.vao));
        // The previous frame may have left an output bound as ARRAY_BUFFER.
        gl.bind_buffer(GL::ARRAY_BUFFER, None);
        gl.bind_buffer_base(GL::TRANSFORM_FEEDBACK_BUFFER, 0, Some(pos));
        gl.bind_buffer_base(GL::TRANSFORM_FEEDBACK_BUFFER, 1, Some(nrm));
        gl.enable(GL::RASTERIZER_DISCARD);
        gl.begin_transform_feedback(GL::POINTS);
        gl.draw_arrays(GL::POINTS, 0, mesh.vertices);
        gl.end_transform_feedback();
        gl.disable(GL::RASTERIZER_DISCARD);
        gl.bind_buffer_base(GL::TRANSFORM_FEEDBACK_BUFFER, 0, None);
        gl.bind_buffer_base(GL::TRANSFORM_FEEDBACK_BUFFER, 1, None);
        gl.bind_vertex_array(None);
    }

    pub(crate) fn free(self, gl: &GL) {
        gl.delete_program(Some(&self.program));
    }
}

pub(crate) struct SkinInput {
    vao: WebGlVertexArrayObject,
    buffers: [WebGlBuffer; 3],
    vertices: i32,
}

impl SkinInput {
    pub(crate) fn new(gl: &GL, pos: &[u8], nrm: &[u8], skin: &[u8], bones: usize) -> Option<Self> {
        let vertices = pos.len() / 16;
        if vertices == 0 || bones == 0 || bones > MAX_BONES || nrm.len() != vertices * 4 || skin.len() != vertices * 8 {
            return None;
        }
        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(&vao));
        let pos = crate::gl::buffer_u8(gl, GL::ARRAY_BUFFER, pos);
        // The fourth word contains color bytes, which are not a float.
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_i_pointer_with_i32(0, 4, GL::UNSIGNED_INT, 16, 0);
        let nrm = crate::gl::buffer_u8(gl, GL::ARRAY_BUFFER, nrm);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_i_pointer_with_i32(1, 1, GL::UNSIGNED_INT, 4, 0);
        let skin = crate::gl::buffer_u8(gl, GL::ARRAY_BUFFER, skin);
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_i_pointer_with_i32(2, 4, GL::UNSIGNED_BYTE, 8, 0);
        crate::gl::attr(gl, 3, 4, GL::UNSIGNED_BYTE, true, 8, 4);
        gl.bind_vertex_array(None);
        Some(Self { vao, buffers: [pos, nrm, skin], vertices: vertices as i32 })
    }

    pub(crate) fn free(&self, gl: &GL) {
        gl.delete_vertex_array(Some(&self.vao));
        for buffer in &self.buffers {
            gl.delete_buffer(Some(buffer));
        }
    }
}
