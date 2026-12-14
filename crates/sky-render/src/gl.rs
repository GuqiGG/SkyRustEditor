//! Thin WebGL2 helpers: program compilation with readable errors, buffers,
//! vertex arrays, and capability detection.

use wasm_bindgen::JsCast;
use web_sys::{WebGl2RenderingContext as GL, WebGlBuffer, WebGlProgram, WebGlShader, WebGlUniformLocation, WebGlVertexArrayObject};

#[derive(Debug, Clone, Default)]
pub struct Caps {
    pub bptc: bool,
    pub rgtc: bool,
    pub s3tc: bool,
    pub etc: bool,
    pub parallel_compile: bool,
    pub timer_query: bool,
    pub anisotropy: Option<f32>,
    pub max_texture_size: i32,
    pub renderer: String,
}

// Extension enums not exposed by web-sys.
pub const COMPRESSED_RGBA_BPTC_UNORM: u32 = 0x8E8C;
pub const COMPRESSED_SRGB_ALPHA_BPTC_UNORM: u32 = 0x8E8D;
pub const COMPRESSED_RED_RGTC1: u32 = 0x8DBB;
pub const COMPRESSED_SIGNED_RED_RGTC1: u32 = 0x8DBC;
pub const COMPRESSED_RG_RGTC2: u32 = 0x8DBD;
pub const TEXTURE_MAX_ANISOTROPY: u32 = 0x84FE;
pub const COMPLETION_STATUS_KHR: u32 = 0x91B1;

pub fn detect_caps(gl: &GL) -> Caps {
    let has = |name: &str| gl.get_extension(name).ok().flatten().is_some();
    let anisotropy = if has("EXT_texture_filter_anisotropic") {
        gl.get_parameter(0x84FF).ok().and_then(|v| v.as_f64()).map(|v| v as f32)
    } else {
        None
    };
    let renderer = if has("WEBGL_debug_renderer_info") {
        gl.get_parameter(0x9246).ok().and_then(|v| v.as_string()).unwrap_or_default()
    } else {
        String::new()
    };
    Caps {
        bptc: has("EXT_texture_compression_bptc"),
        rgtc: has("EXT_texture_compression_rgtc"),
        s3tc: has("WEBGL_compressed_texture_s3tc"),
        etc: has("WEBGL_compressed_texture_etc"),
        parallel_compile: has("KHR_parallel_shader_compile"),
        timer_query: has("EXT_disjoint_timer_query_webgl2"),
        anisotropy,
        max_texture_size: gl.get_parameter(GL::MAX_TEXTURE_SIZE).ok().and_then(|v| v.as_f64()).unwrap_or(4096.0) as i32,
        renderer,
    }
}

pub fn compile(gl: &GL, kind: u32, src: &str) -> Result<WebGlShader, String> {
    let sh = gl.create_shader(kind).ok_or("create_shader failed")?;
    gl.shader_source(&sh, src);
    gl.compile_shader(&sh);
    if gl.get_shader_parameter(&sh, GL::COMPILE_STATUS).as_bool().unwrap_or(false) {
        Ok(sh)
    } else {
        let log = gl.get_shader_info_log(&sh).unwrap_or_default();
        gl.delete_shader(Some(&sh));
        Err(log)
    }
}

/// Compile and link synchronously. Used for the editor's small preview
/// programs; official programs go through the async compile queue.
pub fn program(gl: &GL, vs: &str, fs: &str) -> Result<WebGlProgram, String> {
    let v = compile(gl, GL::VERTEX_SHADER, vs).map_err(|e| format!("vertex shader: {e}"))?;
    let f = compile(gl, GL::FRAGMENT_SHADER, fs).map_err(|e| format!("fragment shader: {e}"))?;
    let p = gl.create_program().ok_or("create_program failed")?;
    gl.attach_shader(&p, &v);
    gl.attach_shader(&p, &f);
    gl.link_program(&p);
    gl.delete_shader(Some(&v));
    gl.delete_shader(Some(&f));
    if gl.get_program_parameter(&p, GL::LINK_STATUS).as_bool().unwrap_or(false) {
        Ok(p)
    } else {
        Err(gl.get_program_info_log(&p).unwrap_or_default())
    }
}

pub fn uniform(gl: &GL, p: &WebGlProgram, name: &str) -> Option<WebGlUniformLocation> {
    gl.get_uniform_location(p, name)
}

pub fn buffer_u8(gl: &GL, target: u32, data: &[u8]) -> WebGlBuffer {
    let b = gl.create_buffer().expect("create_buffer");
    gl.bind_buffer(target, Some(&b));
    gl.buffer_data_with_u8_array(target, data, GL::STATIC_DRAW);
    b
}

pub fn buffer_u32(gl: &GL, target: u32, data: &[u32]) -> WebGlBuffer {
    buffer_u8(gl, target, bytemuck::cast_slice(data))
}

pub fn buffer_u16(gl: &GL, target: u32, data: &[u16]) -> WebGlBuffer {
    buffer_u8(gl, target, bytemuck::cast_slice(data))
}

pub fn buffer_f32(gl: &GL, target: u32, data: &[f32]) -> WebGlBuffer {
    buffer_u8(gl, target, bytemuck::cast_slice(data))
}

pub fn vao(gl: &GL) -> WebGlVertexArrayObject {
    gl.create_vertex_array().expect("create_vertex_array")
}

/// Float attribute (`normalized` for integer source types).
pub fn attr(gl: &GL, loc: u32, size: i32, ty: u32, normalized: bool, stride: i32, offset: i32) {
    gl.enable_vertex_attrib_array(loc);
    gl.vertex_attrib_pointer_with_i32(loc, size, ty, normalized, stride, offset);
}

/// Integer attribute (`uvec`/`ivec` in GLSL).
pub fn attr_int(gl: &GL, loc: u32, size: i32, ty: u32, stride: i32, offset: i32) {
    gl.enable_vertex_attrib_array(loc);
    gl.vertex_attrib_i_pointer_with_i32(loc, size, ty, stride, offset);
}

/// mat4 instance attribute occupying four consecutive locations.
pub fn attr_mat4_instanced(gl: &GL, loc: u32, stride: i32, offset: i32) {
    for i in 0..4 {
        gl.enable_vertex_attrib_array(loc + i);
        gl.vertex_attrib_pointer_with_i32(loc + i, 4, GL::FLOAT, false, stride, offset + 16 * i as i32);
        gl.vertex_attrib_divisor(loc + i, 1);
    }
}

pub fn context(canvas: &web_sys::HtmlCanvasElement) -> Result<GL, String> {
    let opts = js_sys::Object::new();
    let set = |k: &str, v: wasm_bindgen::JsValue| {
        let _ = js_sys::Reflect::set(&opts, &k.into(), &v);
    };
    set("antialias", false.into());
    set("alpha", false.into());
    set("depth", true.into());
    set("stencil", false.into());
    set("premultipliedAlpha", false.into());
    set("preserveDrawingBuffer", false.into());
    set("powerPreference", "high-performance".into());
    canvas
        .get_context_with_context_options("webgl2", &opts)
        .map_err(|_| "WebGL2 context creation threw".to_string())?
        .ok_or_else(|| "this browser or GPU does not provide WebGL2".to_string())?
        .dyn_into::<GL>()
        .map_err(|_| "context is not WebGL2".to_string())
}

// ---------- Redundant-state cache ----------
// Every WebGL call crosses wasm→JS→browser validation→GPU-process queue; most of a
// frame's CPU time was re-setting state that was already current. These wrappers skip a
// call when the same object is already bound. They track one context at a time and reset
// when called with another (the thumbnail renderer owns a second context), so all binds of
// these kinds must go through here.
use std::cell::RefCell;


#[derive(Default)]
struct StateCache {
    ctx: Option<GL>,
    program: Option<WebGlProgram>,
    /// Indexed UNIFORM_BUFFER bindings: buffer, offset, size (-1/-1 = whole buffer).
    ubo: Vec<Option<(WebGlBuffer, i32, i32)>>,
}

thread_local! { static STATE: RefCell<StateCache> = RefCell::new(StateCache::default()); }

fn with_state<R>(gl: &GL, f: impl FnOnce(&mut StateCache) -> R) -> R {
    STATE.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.ctx.as_ref() != Some(gl) {
            *s = StateCache { ctx: Some(gl.clone()), ..StateCache::default() };
        }
        f(&mut s)
    })
}

/// Forget cached bindings (e.g. after code outside these wrappers touched them).
pub fn invalidate_state() { STATE.with(|cell| *cell.borrow_mut() = StateCache::default()); }

pub fn use_program(gl: &impl AsRef<GL>, program: Option<&WebGlProgram>) {
    let gl = gl.as_ref();
    let skip = with_state(gl, |s| {
        if s.program.as_ref() == program { return true; }
        s.program = program.cloned();
        false
    });
    if !skip { gl.use_program(program); }
}

fn ubo_cached(gl: &GL, slot: u32, entry: (&WebGlBuffer, i32, i32)) -> bool {
    with_state(gl, |s| {
        let slot = slot as usize;
        if s.ubo.len() <= slot { s.ubo.resize(slot + 1, None); }
        if s.ubo[slot].as_ref().is_some_and(|(b, o, n)| b == entry.0 && *o == entry.1 && *n == entry.2) { return true; }
        s.ubo[slot] = Some((entry.0.clone(), entry.1, entry.2));
        false
    })
}

pub fn bind_ubo_range(gl: &impl AsRef<GL>, slot: u32, buffer: &WebGlBuffer, offset: i32, size: i32) {
    let gl = gl.as_ref();
    if !ubo_cached(gl, slot, (buffer, offset, size)) {
        gl.bind_buffer_range_with_i32_and_i32(GL::UNIFORM_BUFFER, slot, Some(buffer), offset, size);
    }
}

pub fn bind_ubo_base(gl: &impl AsRef<GL>, slot: u32, buffer: Option<&WebGlBuffer>) {
    let gl = gl.as_ref();
    let Some(buffer) = buffer else {
        with_state(gl, |s| if let Some(e) = s.ubo.get_mut(slot as usize) { *e = None; });
        gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, None);
        return;
    };
    if !ubo_cached(gl, slot, (buffer, -1, -1)) {
        gl.bind_buffer_base(GL::UNIFORM_BUFFER, slot, Some(buffer));
    }
}
