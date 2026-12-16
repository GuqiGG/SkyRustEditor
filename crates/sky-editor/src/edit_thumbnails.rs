//! Lazy geometry thumbnails, rendered on a canvas independent of the scene.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use glam::{Mat4, Vec3, vec3};
use sky_core::path;
use sky_render::{
    edit_primitives::{PrimitiveKind, geometry},
    gl,
};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    HtmlCanvasElement, HtmlImageElement, WebGl2RenderingContext as GL, WebGlBuffer,
    WebGlUniformLocation,
};

use crate::{
    edit_material::{self, GpuMaterial, MaterialBinding, MaterialUniforms},
    pool::Pool,
    protocol::{RequestBody, ResponseBody},
};

const SIZE: u32 = 192;
const CACHE_LIMIT: usize = 96;
const QUEUE_LIMIT: usize = 24;
type Preview = Option<Rc<str>>;

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static RENDERER: RefCell<Option<Result<Renderer, String>>> = const { RefCell::new(None) };
    static BUILTINS: RefCell<[Option<Preview>; 9]> = const { RefCell::new([const { None }; 9]) };
}

#[derive(Default)]
struct State {
    epoch: u64,
    active: usize,
    queue: VecDeque<(String, String, Rc<Pool>, Option<MaterialBinding>)>,
    waiting: HashMap<String, VecDeque<HtmlImageElement>>,
    cache: VecDeque<(String, Preview)>,
}

/// Invalidate the asset cache and detach old requests on a source change.
pub fn reset() {
    STATE.with_borrow_mut(|state| {
        state.epoch = state.epoch.wrapping_add(1);
        state.queue.clear();
        state.waiting.clear();
        state.cache.clear();
    });
}

/// The path is the case-preserved direct catalog path, with no name lookup.
pub fn request(pool: Rc<Pool>, path: String, img: HtmlImageElement, binding: Option<MaterialBinding>) {
    let key = path::key(&path);
    STATE.with_borrow_mut(|state| {
        if let Some(index) = state.cache.iter().position(|(k, _)| *k == key) {
            let entry = state.cache.remove(index).unwrap();
            set_preview(&img, &entry.1);
            state.cache.push_back(entry);
            return;
        }
        let _ = img.set_attribute("data-preview", "loading");
        if let Some(waiters) = state.waiting.get_mut(&key) {
            if waiters.len() == QUEUE_LIMIT {
                set_preview(&waiters.pop_front().unwrap(), &None);
            }
            waiters.push_back(img);
            if let Some(index) = state.queue.iter().position(|(k, _, _, _)| *k == key) {
                let job = state.queue.remove(index).unwrap();
                state.queue.push_back(job);
            }
        } else {
            if state.queue.len() == QUEUE_LIMIT {
                let (old, _, _, _) = state.queue.pop_front().unwrap();
                for img in state.waiting.remove(&old).unwrap() {
                    set_preview(&img, &None);
                }
            }
            state.waiting.insert(key.clone(), VecDeque::from([img]));
            state.queue.push_back((key, path, pool, binding));
        }
    });
    pump();
}

fn pump() {
    STATE.with_borrow_mut(|state| {
        while state.active < 2 {
            let Some((key, path, pool, binding)) = state.queue.pop_back() else {
                break;
            };
            state.active += 1;
            let epoch = state.epoch;
            spawn_local(async move {
                // Requests already posted cannot be cancelled, so keep their slots until they return.
                if STATE.with_borrow(|state| state.epoch == epoch) {
                    let reply = pool.request(RequestBody::LoadEditMesh { key: key.clone(), path, binding }).await;
                    STATE.with_borrow_mut(|state| {
                        if state.epoch != epoch {
                            return;
                        }
                        let preview = match reply {
                            ResponseBody::EditMesh(asset) if asset.mesh.key == key => with_renderer(|r| r.asset(&asset)),
                            _ => None,
                        };
                        if let Some(waiters) = state.waiting.remove(&key) {
                            for img in waiters {
                                set_preview(&img, &preview);
                            }
                        }
                        if state.cache.len() == CACHE_LIMIT {
                            state.cache.pop_front();
                        }
                        state.cache.push_back((key, preview));
                    });
                }
                STATE.with_borrow_mut(|state| state.active -= 1);
                pump();
            });
        }
    });
}

pub fn builtin(key: &str, img: &HtmlImageElement) {
    let kind = match key {
        "block" => PrimitiveKind::Block,
        "grass" => PrimitiveKind::Grass,
        "flower" => PrimitiveKind::Flower,
        "portal" => PrimitiveKind::Portal,
        "seamless" => PrimitiveKind::SeamlessPortal,
        "checkpoint" => PrimitiveKind::Checkpoint,
        "barrier" => PrimitiveKind::Barrier,
        "light" => PrimitiveKind::Light,
        _ => return set_preview(img, &None),
    };
    BUILTINS.with_borrow_mut(|cache| {
        let preview = cache[kind as usize].get_or_insert_with(|| with_renderer(|r| r.builtin(kind)));
        set_preview(img, preview);
    });
}

pub(crate) fn stock_brushes(a: &mut crate::app::App) {
    use sky_render::{camera::Camera, target::SceneTarget, terrain_edits::build_terrain_clay, tonemap::TONEMAP_SHADER};
    thread_local! { static STOCK: RefCell<Option<(u32, bool, bool)>> = const { RefCell::new(None) }; }
    let (Some(env), Some(payload), Some(tonemap), Some(program)) = (a.env.as_ref(), a.payload.as_ref(), a.official_tonemap.as_mut(), a.programs.get(TONEMAP_SHADER)) else { return };
    let cloud_ready = a.official_clouds.as_ref().is_some_and(|c| c.has_stock_preview())
        && [sky_render::clouds::DEPTH, sky_render::clouds::SUPER_COARSE, sky_render::clouds::COARSE, sky_render::clouds::FULL].iter().all(|key| a.programs.contains_key(*key));
    // The source terrain is immutable within a scene generation; do not scan its
    // triangles on every editor frame just to check a cached thumbnail.
    thread_local! { static GRASS_SOURCE: RefCell<Option<(u32, Option<Vec3>)>> = const { RefCell::new(None) }; }
    let grass_position = GRASS_SOURCE.with_borrow_mut(|state| {
        if state.as_ref().is_none_or(|(generation, _)| *generation != a.generation) {
            *state = Some((a.generation, sky_render::terrain_edits::grass_sample_position(&payload.terrain)));
        }
        state.as_ref().and_then(|(_, position)| *position)
    });
    let ground_ready = a.official_terrain.as_ref().is_some_and(|t| t.has_grass_brush(&a.programs, &a.terrain_textures)) && grass_position.is_some();
    let previous = STOCK.with_borrow_mut(|state| state.replace((a.generation, cloud_ready, ground_ready)));
    if previous == Some((a.generation, cloud_ready, ground_ready)) { return; }
    let gl = &a.gl;
    let Ok(mut target) = SceneTarget::new(gl) else { return };
    let size = (SIZE as i32, SIZE as i32);
    target.resize(gl, size.0, size.1);
    sky_render::official::set_render_options(true, true, true, true);
    for key in ["cloud", "ground"] {
        let ready = if key == "cloud" { cloud_ready } else { ground_ready };
        if previous.is_some_and(|(generation, cloud, ground)| generation == a.generation && ready == if key == "cloud" { cloud } else { ground }) { continue; }
        sky_render::official::set_material_view(key == "ground");
        let img: HtmlImageElement = crate::dom::by_id(&format!("edit-preview-{key}")).unchecked_into();
        target.bind(gl);
        gl.color_mask(true, true, true, true);
        gl.depth_mask(true);
        gl.disable(GL::SCISSOR_TEST);
        gl.disable(GL::CULL_FACE);
        gl.clear_color(0.025, 0.042, 0.060, 1.0);
        gl.clear_depth(0.0);
        gl.clear(GL::COLOR_BUFFER_BIT | GL::DEPTH_BUFFER_BIT);
        let mut cam = Camera { aspect: 1.0, fov_y: 42f32.to_radians(), ..Camera::default() };
        let drawn = if key == "cloud" {
            cam.position = vec3(0.0, 38.0, 115.0);
            cam.pitch = -0.13;
            a.official_clouds.as_mut().filter(|_| cloud_ready).and_then(|clouds| {
                clouds.draw_stock_thumbnail(gl, &a.programs, &cam, env, &target.fbo, size, &a.black).ok()
            }).is_some_and(|calls| calls > 0)
        } else if let Some((terrain, position)) = a.official_terrain.as_ref().filter(|t| t.has_grass_brush(&a.programs, &a.terrain_textures))
            .zip(grass_position) {
            let mesh = Rc::new(build_terrain_clay(&payload.terrain, &[crate::placement::grass_stamp(position, 8.0, 0.5)]));
            cam.position = position + vec3(0.0, 14.0, 18.0);
            cam.pitch = -0.64;
            terrain.draw_passes(gl, &a.programs, &mut a.frame_ubo, &cam, env, 0.0, size,
                &a.terrain_textures, &a.black, &a.cube, &a.sem, &a.official_models.light_tiles, Some(&mesh)).1 > 0
        } else { false };
        let preview = if drawn {
            if key == "ground" {
                target.encode_material(gl);
            } else {
                target.bind_ldr(gl);
                tonemap.draw(gl, program, &cam, env, 0.0, size, &target.color, &a.white, &a.black);
            }
            read_stock(gl, key == "ground")
        } else { None };
        let _ = img.set_attribute("title", match (key, preview.is_some()) {
            ("cloud", true) => "CloudGrid · CloudFluffy",
            ("ground", true) => "GEO0 · TerrainDepth · GrassSh",
            ("cloud", false) => "当前地图没有可预览的原版云数据",
            _ => "当前地图没有可用的原版草地材质",
        });
        set_preview(&img, &preview);
    }
    target.free(gl);
}

fn read_stock(gl: &GL, flipped: bool) -> Preview {
    let mut rgba = vec![0; (SIZE * SIZE * 4) as usize];
    gl.read_pixels_with_opt_u8_array(0, 0, SIZE as i32, SIZE as i32, GL::RGBA, GL::UNSIGNED_BYTE, Some(&mut rgba)).ok()?;
    let edge = SIZE as usize;
    if flipped {
        for y in 0..edge / 2 {
            let (top, bottom) = rgba.split_at_mut((edge - 1 - y) * edge * 4);
            top[y * edge * 4..(y + 1) * edge * 4].swap_with_slice(&mut bottom[..edge * 4]);
        }
    }
    // Fit the actual stock silhouette rather than the mostly empty cloud-grid box.
    let background = [rgba[0], rgba[1], rgba[2]];
    let mut lo = [edge; 2];
    let mut hi = [0; 2];
    let mut count = 0;
    for (index, pixel) in rgba.chunks_exact(4).enumerate() {
        if (0..3).any(|c| pixel[c].abs_diff(background[c]) > 15) {
            let [x, y] = [index % edge, index / edge];
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x), hi[1].max(y)];
            count += 1;
        }
    }
    if count < edge { return None; }
    let span = ((hi[0] - lo[0] + 1).max(hi[1] - lo[1] + 1) as f32 * 1.16).ceil();
    let center = [(lo[0] + hi[0]) as f32 * 0.5, (lo[1] + hi[1]) as f32 * 0.5];
    let mut fitted = vec![0; rgba.len()];
    for y in 0..edge {
        for x in 0..edge {
            let source = [x, y].map(|p| (p as f32 + 0.5) / edge as f32 - 0.5);
            let sx = (center[0] + source[0] * span).round() as isize;
            let sy = (center[1] + source[1] * span).round() as isize;
            let out = &mut fitted[4 * (x + edge * y)..4 * (x + edge * y) + 4];
            if (0..edge as isize).contains(&sx) && (0..edge as isize).contains(&sy) {
                let offset = 4 * (sx as usize + edge * sy as usize);
                out.copy_from_slice(&rgba[offset..offset + 4]);
            } else { out.copy_from_slice(&[background[0], background[1], background[2], 255]); }
        }
    }
    let rgba = fitted;
    // Top-down 24-bit BMP. The width is a multiple of four, so rows need no padding.
    let mut bmp = vec![0u8; 54];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&(54 + 3 * SIZE * SIZE).to_le_bytes());
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18..22].copy_from_slice(&SIZE.to_le_bytes());
    bmp[22..26].copy_from_slice(&(-(SIZE as i32)).to_le_bytes());
    bmp[26] = 1;
    bmp[28] = 24;
    for pixel in rgba.chunks_exact(4) { bmp.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]); }
    let bytes: String = bmp.into_iter().map(char::from).collect();
    let url = crate::dom::window().btoa(&bytes).ok()?;
    Some(Rc::from(format!("data:image/bmp;base64,{url}")))
}

fn set_preview(img: &HtmlImageElement, preview: &Preview) {
    let status = if let Some(url) = preview {
        img.set_src(url);
        "ready"
    } else {
        let _ = img.remove_attribute("src");
        "error"
    };
    let _ = img.set_attribute("data-preview", status);
}

fn with_renderer(draw: impl FnOnce(&Renderer) -> Preview) -> Preview {
    RENDERER.with_borrow_mut(|renderer| {
        let renderer = renderer.get_or_insert_with(|| {
            Renderer::new().inspect_err(|e| web_sys::console::warn_1(&format!("Thumbnails: {e}").into()))
        });
        renderer.as_ref().ok().and_then(draw)
    })
}

const VS: &str = r#"#version 300 es
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_color;
layout(location = 2) in vec3 a_normal;
layout(location = 3) in vec2 a_uv;
layout(location=4) in vec2 a_uv2;
uniform mat4 u_projection;
out vec3 v_position;
out vec3 v_color;
out vec3 v_normal;
out vec4 v_uv;
void main() {
    gl_Position = u_projection * vec4(a_position, 1.0);
    v_position = gl_Position.xyz;
    v_color = a_color;
    v_normal = a_normal;
    v_uv = vec4(a_uv, a_uv2);
}
"#;

const FS: &str = r#"
in vec3 v_position;
in vec3 v_color;
in vec3 v_normal;
in vec4 v_uv;
uniform bool u_builtin;
out vec4 o_color;
void main() {
    vec3 face = normalize(cross(dFdx(v_position), dFdy(v_position)));
    float facet = max(0.0, dot(face, normalize(vec3(-0.36, 0.61, 0.70))));
    float smoothLight = abs(dot(v_normal, normalize(vec3(-0.35, 0.85, 0.27))));
    vec3 color = u_builtin ? mix(vec3(0.23, 0.27, 0.34), vec3(1.0), v_color) : asset_base(v_uv);
    o_color = vec4(color * (0.50 + 0.44 * facet + 0.12 * smoothLight), 1.0);
}
"#;

struct Renderer {
    canvas: HtmlCanvasElement,
    gl: GL,
    projection: WebGlUniformLocation,
    builtin: Option<WebGlUniformLocation>,
    material: MaterialUniforms,
    caps: gl::Caps,
    uvs: WebGlBuffer,
    vertices: WebGlBuffer,
    normals: WebGlBuffer,
    indices: WebGlBuffer,
}

impl Renderer {
    fn new() -> Result<Self, String> {
        let doc = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
        let canvas: HtmlCanvasElement = doc.create_element("canvas")
            .map_err(|_| "cannot create canvas")?.unchecked_into();
        canvas.set_width(SIZE);
        canvas.set_height(SIZE);
        let gl: GL = canvas.get_context("webgl2").map_err(|_| "cannot create WebGL2 context")?
            .ok_or("WebGL2 unavailable")?.unchecked_into();
        let fs = format!("#version 300 es\nprecision highp float;\n{}{FS}", edit_material::SHADER);
        let program = gl::program(&gl, VS, &fs)?;
        let projection = gl::uniform(&gl, &program, "u_projection").ok_or("missing projection")?;
        sky_render::gl::use_program(&gl, Some(&program));
        gl.viewport(0, 0, SIZE as i32, SIZE as i32);
        gl.enable(GL::DEPTH_TEST);
        let vertices = gl.create_buffer().ok_or("cannot allocate vertices")?;
        let normals = gl.create_buffer().ok_or("cannot allocate normals")?;
        let indices = gl.create_buffer().ok_or("cannot allocate indices")?;
        let uvs = gl.create_buffer().ok_or("cannot allocate UVs")?;
        let builtin = gl::uniform(&gl, &program, "u_builtin");
        let material = MaterialUniforms::new(&gl, &program);
        let caps = gl::detect_caps(&gl);
        Ok(Self { canvas, gl, projection, builtin, material, caps, uvs, vertices, normals, indices })
    }

    fn asset(&self, asset: &edit_material::EditMesh) -> Preview {
        let mesh = &asset.mesh;
        let count = i32::try_from(mesh.indices.len()).ok()?;
        let vertices = mesh.vertex_count as usize;
        if count == 0 || count % 3 != 0
            || vertices.checked_mul(16) != Some(mesh.positions.len())
            || vertices.checked_mul(4) != Some(mesh.normals.len())
            || mesh.indices.iter().any(|&i| i >= mesh.vertex_count)
        {
            return None;
        }
        let min = Vec3::from_array(mesh.bounds_min);
        let max = Vec3::from_array(mesh.bounds_max);
        self.begin(min, max)?;
        let gl = &self.gl;
        self.upload(GL::ARRAY_BUFFER, &self.vertices, &mesh.positions);
        gl::attr(gl, 0, 3, GL::FLOAT, false, 16, 0);
        gl.disable_vertex_attrib_array(1);
        let has_uv = vertices.checked_mul(16) == Some(mesh.uvs.len());
        if has_uv {
            self.upload(GL::ARRAY_BUFFER, &self.uvs, &mesh.uvs);
            gl::attr(gl, 3, 2, GL::HALF_FLOAT, false, 16, 0);
            gl::attr(gl, 4, 2, GL::HALF_FLOAT, false, 16, 12);
        } else {
            gl.disable_vertex_attrib_array(3);
            gl.disable_vertex_attrib_array(4);
        }
        gl.uniform1i(self.builtin.as_ref(), 0);
        let material = GpuMaterial::upload(gl, &self.caps, asset.binding.as_ref(), &asset.textures, has_uv);
        self.material.bind(gl, &material);
        self.upload(GL::ARRAY_BUFFER, &self.normals, &mesh.normals);
        gl::attr(gl, 2, 3, GL::BYTE, true, 4, 0);
        self.upload(GL::ELEMENT_ARRAY_BUFFER, &self.indices, bytemuck::cast_slice(&mesh.indices));
        gl.draw_elements_with_i32(GL::TRIANGLES, count, GL::UNSIGNED_INT, 0);
        material.free(gl);
        self.snapshot()
    }

    fn builtin(&self, kind: PrimitiveKind) -> Preview {
        let vertices = geometry(kind);
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for &[x, y, z, ..] in &vertices {
            let p = vec3(x, y, z);
            min = min.min(p);
            max = max.max(p);
        }
        self.begin(min, max)?;
        let gl = &self.gl;
        self.upload(GL::ARRAY_BUFFER, &self.vertices, bytemuck::cast_slice(&vertices));
        gl::attr(gl, 0, 3, GL::FLOAT, false, 24, 0);
        gl::attr(gl, 1, 3, GL::FLOAT, false, 24, 12);
        gl.disable_vertex_attrib_array(2);
        gl.disable_vertex_attrib_array(3);
        gl.disable_vertex_attrib_array(4);
        gl.uniform1i(self.builtin.as_ref(), 1);
        self.material.bind(gl, &GpuMaterial::default());
        gl.draw_arrays(GL::TRIANGLES, 0, vertices.len() as i32);
        self.snapshot()
    }

    fn upload(&self, target: u32, buffer: &WebGlBuffer, bytes: &[u8]) {
        self.gl.bind_buffer(target, Some(buffer));
        self.gl.buffer_data_with_u8_array(target, bytes, GL::STREAM_DRAW);
    }

    fn begin(&self, min: Vec3, max: Vec3) -> Option<()> {
        let projection = frame(min, max)?;
        self.gl.clear(GL::COLOR_BUFFER_BIT | GL::DEPTH_BUFFER_BIT);
        self.gl.uniform_matrix4fv_with_f32_array(Some(&self.projection), false, &projection.to_cols_array());
        Some(())
    }

    fn snapshot(&self) -> Preview {
        if self.gl.get_error() != GL::NO_ERROR || self.gl.is_context_lost() {
            return None;
        }
        let url = self.canvas.to_data_url().ok()?;
        url.starts_with("data:image/png;").then(|| Rc::from(url))
    }
}

fn frame(min: Vec3, max: Vec3) -> Option<Mat4> {
    if !min.is_finite() || !max.is_finite() || !min.cmple(max).all() {
        return None;
    }
    let half = (max - min) * 0.5;
    let center = min + half;
    let rotation = Mat4::look_to_rh(Vec3::ZERO, vec3(-0.70, -0.48, -1.0), Vec3::Y);
    let extent = rotation.x_axis.truncate().abs() * half.x
        + rotation.y_axis.truncate().abs() * half.y
        + rotation.z_axis.truncate().abs() * half.z;
    let scale = 0.82 / extent.x.max(extent.y);
    let depth_scale = -0.90 / extent.z.max(extent.x.max(extent.y));
    let projection = Mat4::from_scale(vec3(scale, scale, depth_scale)) * rotation
        * Mat4::from_translation(-center);
    projection.is_finite().then_some(projection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_centers_and_fits_off_origin_mesh() {
        let min = vec3(20.0, -100.0, 5.0);
        let max = vec3(21.0, -50.0, 8.0);
        let view = frame(min, max).unwrap();
        let center = (min + max) * 0.5;
        assert!(view.transform_point3(center).length() < 0.00001);
        assert!(view.transform_point3(center + Vec3::Z).z < 0.0);
        for x in [min.x, max.x] {
            for y in [min.y, max.y] {
                for z in [min.z, max.z] {
                    let p = view.transform_point3(vec3(x, y, z));
                    assert!(p.abs().max_element() < 1.0);
                }
            }
        }
        assert!(frame(min, min).is_none());
        assert!(frame(max, min).is_none());
    }
}
