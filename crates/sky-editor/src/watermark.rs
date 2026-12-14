//! Subtle watermark in the middle of the 3D view: drawn into the WebGL canvas itself after
//! the frame is presented, so the window, screenshots and video exports all carry it.

use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{WebGl2RenderingContext as GL, WebGlProgram, WebGlTexture, WebGlUniformLocation};

const TEXT: &str = "SRE编辑器，认准GUQI";
const ALPHA: f32 = 0.10;
/// Text width as a fraction of the view width.
const WIDTH: f32 = 0.42;

const VS: &str = r#"#version 300 es
uniform vec4 u_rect;
out vec2 v_uv;
void main() {
    vec2 c = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    v_uv = vec2(c.x, 1.0 - c.y);
    gl_Position = vec4(mix(u_rect.xy, u_rect.zw, c), 0.0, 1.0);
}"#;
const FS: &str = r#"#version 300 es
precision mediump float;
uniform sampler2D u_tex;
uniform float u_alpha;
in vec2 v_uv;
out vec4 o_color;
void main() { vec4 t = texture(u_tex, v_uv); o_color = vec4(t.rgb, t.a * u_alpha); }"#;

struct Watermark {
    program: WebGlProgram,
    tex: WebGlTexture,
    rect: Option<WebGlUniformLocation>,
    alpha: Option<WebGlUniformLocation>,
    aspect: f32,
}

thread_local! { static MARK: RefCell<Option<Option<Watermark>>> = const { RefCell::new(None) }; }

fn build(gl: &GL) -> Option<Watermark> {
    let doc = web_sys::window()?.document()?;
    let canvas: web_sys::HtmlCanvasElement = doc.create_element("canvas").ok()?.dyn_into().ok()?;
    let ctx: web_sys::CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    let font = "600 72px \"PingFang SC\", \"Microsoft YaHei\", \"Noto Sans CJK SC\", sans-serif";
    ctx.set_font(font);
    let width = ctx.measure_text(TEXT).ok()?.width().ceil() as u32 + 32;
    let height = 112;
    canvas.set_width(width);
    canvas.set_height(height);
    ctx.set_font(font);
    ctx.set_text_align("center");
    ctx.set_text_baseline("middle");
    ctx.set_fill_style_str("#ffffff");
    ctx.fill_text(TEXT, width as f64 / 2.0, height as f64 / 2.0).ok()?;
    let program = sky_render::gl::program(gl, VS, FS).ok()?;
    let tex = gl.create_texture()?;
    gl.bind_texture(GL::TEXTURE_2D, Some(&tex));
    gl.pixel_storei(GL::UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);
    gl.tex_image_2d_with_u32_and_u32_and_html_canvas_element(GL::TEXTURE_2D, 0, GL::RGBA as i32, GL::RGBA, GL::UNSIGNED_BYTE, &canvas).ok()?;
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MIN_FILTER, GL::LINEAR as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_MAG_FILTER, GL::LINEAR as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_S, GL::CLAMP_TO_EDGE as i32);
    gl.tex_parameteri(GL::TEXTURE_2D, GL::TEXTURE_WRAP_T, GL::CLAMP_TO_EDGE as i32);
    let rect = gl.get_uniform_location(&program, "u_rect");
    let alpha = gl.get_uniform_location(&program, "u_alpha");
    Some(Watermark { program, tex, rect, alpha, aspect: width as f32 / height as f32 })
}

/// Draw over the presented frame (default framebuffer), centred.
pub fn draw(gl: &GL) {
    MARK.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(mark) = slot.get_or_insert_with(|| build(gl)) else { return };
        let (w, h) = (gl.drawing_buffer_width().max(1) as f32, gl.drawing_buffer_height().max(1) as f32);
        let half_w = WIDTH;
        let half_h = WIDTH * w / mark.aspect / h;
        gl.bind_framebuffer(GL::FRAMEBUFFER, None);
        gl.viewport(0, 0, w as i32, h as i32);
        gl.disable(GL::DEPTH_TEST);
        gl.disable(GL::CULL_FACE);
        gl.enable(GL::BLEND);
        gl.blend_func_separate(GL::SRC_ALPHA, GL::ONE_MINUS_SRC_ALPHA, GL::ZERO, GL::ONE);
        gl.color_mask(true, true, true, true);
        sky_render::gl::use_program(&gl, Some(&mark.program));
        gl.uniform4f(mark.rect.as_ref(), -half_w, -half_h, half_w, half_h);
        gl.uniform1f(mark.alpha.as_ref(), ALPHA);
        gl.active_texture(GL::TEXTURE0);
        gl.bind_texture(GL::TEXTURE_2D, Some(&mark.tex));
        gl.bind_vertex_array(None);
        gl.draw_arrays(GL::TRIANGLE_STRIP, 0, 4);
        gl.disable(GL::BLEND);
    });
}
