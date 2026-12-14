//! FlowerBarn (PC): FlowerPatch distribution, per-frame growth and draw lists.
//!
//! 结构最初移植自 县小威（XianXiaoWei）的 Sky_Map_Editor_0318
//! <https://github.com/XianXiaoWei/Sky_Map_Editor_0318>（其逆向对象为 macOS 版
//! FlowerBarn，原文件 src/core/flower-*.ts，遵循作者《禁止商用版权许可》，
//! 许可全文见 `licenses/Sky_Map_Editor_0318-LICENSE.md`）。
//!
//! 2026-12 GUQI：按 PC 版 Sky.exe 重新对照并改写（IDA 反编译）：
//! - sub_141220F30 初始化：候选三角形按 面积/ds > 1.0015 − h(k)·2⁻³¹ 抽成种子（最多 4096），
//!   每个种子拆成花簇（type 0）与草簇（type ≠ 0）；只有花有初始点（总预算 32768）。
//! - sub_141220C40 选 patch：有界 patch 做 OBB 相交（半径, 2, 半径），不足 4 个再补无界 patch。
//! - sub_141222870 生成：噪声 n ^ ((n << 13) & 0x1FFFC000)，多项式 n·(15731n+789221)（无 n² 项）；三顶点材质匹配、
//!   草系材质（0x30–0x33）限制、材质交界噪声过渡、三顶点重心插值光照。
//! - sub_1412238C0 / sub_1412255B0 每帧：视深门槛（花 500 m、草 60 m）、
//!   目标数 = 0.5 + 总数 / √max(1, 视深 − max(10, 2r))，先缩减再按距离生长，
//!   每帧成功生成预算 300（重建后首帧 1500），每簇每次最多 256 个候选，失败位图不再重试；
//!   无透明度淡入淡出，高度/大小按 patch 的 growPercentage 缩放，0 则不画。
//! - 顶点为 PC 布局：position、userData0（255, 高, 大小, 草叶）、color（rgb, patch 序号）、
//!   normal（×127.5）、light0、light1。
//! 仍为编辑器近似：射线长度沿用 macOS 版 4 m；点池不足时按距离从远处回收；
//! 未接入角色推开（sub_140EE1BD0）与 35 号材质的颜色混合。

use std::collections::HashMap;

use glam::{Mat4, Vec3, Vec4};
use sky_formats::baked::TERRAIN_STRIDE;

use crate::payload::{FlowerPatchData, TerrainData};

/// One packed point (PC layout): position, userData0, colour, normal, light0, light1.
pub const STRIDE: usize = 32;
const SEED_CAPACITY: usize = 4096;
const INITIAL_BUDGET: f32 = 32768.0;
const POOL: usize = 65534;
const MAX_DRAW: usize = 0xFFFF;
const GROW_BATCH: usize = 256;
const FLOWER_DEPTH: f32 = 500.0;
const GRASS_DEPTH: f32 = 60.0;
const CELL: f32 = 4.0;

fn poly(n: i32) -> i32 {
    n.wrapping_mul(n.wrapping_mul(15731).wrapping_add(789221)).wrapping_add(1376312589) & 0x7fff_ffff
}
/// Sky.exe's lattice noise: x ^ ((x << 13) & 0x1FFFC000), then the polynomial.
fn hash(x: i32) -> f32 { poly(x ^ (x.wrapping_shl(13) & 0x1FFF_C000)) as f32 }
/// (1 - h · 2⁻³¹) ∈ (0, 1].
fn unit(x: i32) -> f32 { 1.0 - 4.656613e-10 * hash(x) }
/// (1 - h · 2⁻³⁰) ∈ (-1, 1].
fn signed(x: i32) -> f32 { 1.0 - 9.313226e-10 * hash(x) }

struct Patch {
    data: FlowerPatchData,
    matrix: Mat4,
    inverse: Mat4,
    /// growPercentage (barn+0x110 per patch): scales height / size, 0 hides.
    grow: f32,
    active: bool,
}

impl Patch {
    fn new(data: &FlowerPatchData) -> Self {
        let [x, y, z, w] = data.quat;
        let (xx, yy, zz) = (x * (x + x), y * (y + y), z * (z + z));
        let (xy, xz, yz) = (x * (y + y), x * (z + z), y * (z + z));
        let (wx, wy, wz) = (w * (x + x), w * (y + y), w * (z + z));
        let axes = [
            Vec3::new(1.0 - yy - zz, xy + wz, xz - wy),
            Vec3::new(xy - wz, 1.0 - xx - zz, yz + wx),
            Vec3::new(xz + wy, yz - wx, 1.0 - xx - yy),
        ];
        let column = |i: usize| (axes[i] * (data.scale[i] * 0.5)).extend(0.0);
        let matrix = Mat4::from_cols(column(0), column(1), column(2), Vec3::from_array(data.pos).extend(1.0));
        // Init disables patches whose density is exactly zero.
        let active = data.enabled && data.density != 0.0;
        Self { data: data.clone(), matrix, inverse: matrix.inverse(), grow: data.grow, active }
    }

    fn contains(&self, p: Vec3) -> bool {
        let l = self.inverse.transform_point3(p);
        match self.data.shape {
            0 => true,
            2 => l.abs().max_element() <= 1.0,
            _ => l.length_squared() <= 1.0,
        }
    }

    /// Separating-axis test of the patch box against the axis-aligned box `center ± half`.
    fn overlaps_box(&self, center: Vec3, half: Vec3) -> bool {
        let a = [self.matrix.x_axis.truncate(), self.matrix.y_axis.truncate(), self.matrix.z_axis.truncate()];
        let extent = Vec3::new(a[0].length(), a[1].length(), a[2].length());
        if !(extent.min_element() > 0.0) { return false; }
        let axes = a.map(|v| v.normalize());
        let delta = center - self.matrix.w_axis.truncate();
        let mut tests: Vec<Vec3> = vec![Vec3::X, Vec3::Y, Vec3::Z];
        tests.extend(axes);
        for u in axes {
            for e in [Vec3::X, Vec3::Y, Vec3::Z] {
                let c = u.cross(e);
                if c.length_squared() > 1e-10 { tests.push(c.normalize()); }
            }
        }
        tests.iter().all(|&l| {
            let ra = (0..3).map(|i| extent[i] * axes[i].dot(l).abs()).sum::<f32>();
            let rb = half.x * l.x.abs() + half.y * l.y.abs() + half.z * l.z.abs();
            delta.dot(l).abs() <= ra + rb
        })
    }
}

/// One cluster (Sky.exe's 36-byte record) of a seed: the flower or the grass half.
#[derive(Default)]
struct Cluster {
    /// Up to four patch indices, densest first.
    patches: Vec<usize>,
    density: f32,
    /// +0: points currently wanted / drawn.
    current: u16,
    /// +2 / +4: successful initial points and their offset.
    initial: u16,
    initial_at: usize,
    /// +8: dynamic candidates already attempted.
    attempted: u16,
    /// +10: candidates still available beyond the initial ones.
    remaining: u16,
    /// +16: first id in the failure bitset.
    id_base: usize,
    /// Pool slots in candidate order: (ordinal, slot).
    dynamic: Vec<(u16, u32)>,
}

impl Cluster {
    fn total(&self) -> u32 { u32::from(self.initial) + u32::from(self.remaining) }
}

struct Seed {
    sphere: Vec4,
    flower: Cluster,
    grass: Cluster,
}

struct Tri {
    p: [Vec3; 3],
    mat: [u8; 3],
    light: [[u8; 8]; 3],
}

struct Ground {
    tris: Vec<Tri>,
    grid: HashMap<(i32, i32), Vec<u32>>,
}

fn vertex(terrain: &TerrainData, i: u32) -> &[u8] {
    &terrain.vertices[i as usize * TERRAIN_STRIDE..(i as usize + 1) * TERRAIN_STRIDE]
}
fn position(v: &[u8]) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| f32::from_le_bytes(v[4 * i..4 * i + 4].try_into().unwrap())))
}

impl Ground {
    fn build(terrain: &TerrainData) -> Self {
        let mut tris = Vec::new();
        let mut grid: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for chunk in terrain.chunks.iter().filter(|c| !c.extra) {
            let start = chunk.index_start as usize;
            let Some(indices) = terrain.indices.get(start..start + chunk.index_count as usize) else { continue };
            for tri in indices.chunks_exact(3) {
                let v = [vertex(terrain, tri[0]), vertex(terrain, tri[1]), vertex(terrain, tri[2])];
                let p = v.map(position);
                let lo = p[0].min(p[1]).min(p[2]);
                let hi = p[0].max(p[1]).max(p[2]);
                if !lo.is_finite() || !hi.is_finite() { continue; }
                let id = tris.len() as u32;
                tris.push(Tri { p, mat: v.map(|b| b[16]), light: v.map(|b| b[24..32].try_into().unwrap()) });
                for x in (lo.x / CELL).floor() as i32..=(hi.x / CELL).floor() as i32 {
                    for z in (lo.z / CELL).floor() as i32..=(hi.z / CELL).floor() as i32 {
                        grid.entry((x, z)).or_default().push(id);
                    }
                }
            }
        }
        Self { tris, grid }
    }

    /// Nearest triangle straight below `origin` within `distance`: (distance, id, w_b, w_c).
    fn trace_down(&self, origin: Vec3, distance: f32) -> Option<(f32, u32, f32, f32)> {
        let key = ((origin.x / CELL).floor() as i32, (origin.z / CELL).floor() as i32);
        let mut best: Option<(f32, u32, f32, f32)> = None;
        for &id in self.grid.get(&key)? {
            let [a, b, c] = self.tris[id as usize].p;
            let (e, f) = (b - a, c - a);
            let det = e.x * f.z - e.z * f.x;
            if det.abs() < 1e-10 { continue; }
            let (dx, dz) = (origin.x - a.x, origin.z - a.z);
            let u = (dx * f.z - dz * f.x) / det;
            let v = (e.x * dz - e.z * dx) / det;
            if u < -1e-5 || v < -1e-5 || u + v > 1.0 + 1e-5 { continue; }
            let d = origin.y - (a.y + e.y * u + f.y * v);
            if d >= 0.0 && d <= best.map_or(distance, |b| b.0) { best = Some((d, id, u, v)); }
        }
        best
    }

    fn normal(&self, id: u32) -> Vec3 {
        let [a, b, c] = self.tris[id as usize].p;
        let n = (b - a).cross(c - a).normalize_or_zero();
        if n.y < 0.0 { -n } else { n }
    }
}

pub struct FlowerBarn {
    patches: Vec<Patch>,
    seeds: Vec<Seed>,
    density_scale: f32,
    ground: Ground,
    initial: Vec<[u8; STRIDE]>,
    pool: Vec<[u8; STRIDE]>,
    free: Vec<u32>,
    /// Failure bitset over cluster candidate ids (Sky.exe barn+0x377C88).
    failed: Vec<u32>,
    first_frame: bool,
    out: Vec<u8>,
}

impl FlowerBarn {
    pub fn build(terrain: &TerrainData, patches: &[FlowerPatchData]) -> Option<Self> {
        let patches: Vec<Patch> = patches.iter().map(Patch::new).collect();
        if !patches.iter().any(|p| p.active) { return None; }
        let ground = Ground::build(terrain);
        // Candidates: every upward triangle whose centroid lies in an active patch
        // whose material matches any of its three vertices.
        let mut candidates = Vec::new();
        let mut total_area = 0.0f32;
        for chunk in terrain.chunks.iter().filter(|c| !c.extra) {
            let start = chunk.index_start as usize;
            let Some(indices) = terrain.indices.get(start..start + chunk.index_count as usize) else { continue };
            for tri in indices.chunks_exact(3) {
                let v = [vertex(terrain, tri[0]), vertex(terrain, tri[1]), vertex(terrain, tri[2])];
                if v[0][13] as i8 <= 0 { continue; }
                let [a, b, c] = v.map(position);
                let area = 0.5 * (b - a).cross(c - a).length();
                if area == 0.0 || !area.is_finite() { continue; }
                let center = (a + b + c) * 0.333_333_34;
                let mats = [v[0][16], v[1][16], v[2][16]];
                if patches.iter().any(|p| p.active && mats.contains(&p.data.material) && p.contains(center)) {
                    candidates.push((center, area));
                    total_area += area;
                }
            }
        }
        let density_scale = 0.1f32.max(total_area * 0.000_244_140_62);
        let radius = density_scale.sqrt() * 1.5;
        let mut seeds = Vec::new();
        let (mut flower_density, mut grass_density) = (0.0f32, 0.0f32);
        // Area-weighted thinning: area / ds > 1.0015 - h(k)·2⁻³¹, k = candidate ordinal.
        for (k, &(center, area)) in candidates.iter().enumerate() {
            if seeds.len() == SEED_CAPACITY { break; }
            let k = k as i32;
            let h = poly(k ^ (k.wrapping_shl(13) & 0x1FFF_E000)) as f32;
            if !(area / density_scale > 1.0015 - 4.656613e-10 * h) { continue; }
            let mut sphere = center.extend(radius);
            let flower = Self::select(&patches, &mut sphere, false);
            let grass = Self::select(&patches, &mut sphere, true);
            flower_density += flower.density;
            grass_density += grass.density;
            seeds.push(Seed { sphere, flower, grass });
        }
        if seeds.is_empty() { return None; }
        let mut barn = Self {
            patches, seeds, density_scale, ground,
            initial: Vec::new(),
            pool: vec![[0; STRIDE]; POOL],
            free: (0..POOL as u32).rev().collect(),
            failed: Vec::new(),
            first_frame: true,
            out: Vec::new(),
        };
        // Flowers: initial points from the 32768 budget, the rest grows dynamically.
        let share = if flower_density > 0.0 { INITIAL_BUDGET / flower_density } else { INITIAL_BUDGET };
        let mut ids = 0usize;
        for index in 0..barn.seeds.len() {
            let cluster = &barn.seeds[index].flower;
            if cluster.patches.is_empty() { continue; }
            let full = ((cluster.density * density_scale + 0.5) as i64).clamp(0, 1024) as u32;
            let wanted = ((share * cluster.density).round() as i64).clamp(0, i64::from(full)) as usize;
            let points = barn.generate(index, false, wanted, (index as i32) << 10);
            let at = barn.initial.len();
            barn.initial.extend(points.into_iter().flatten());
            let made = (barn.initial.len() - at) as u16;
            let c = &mut barn.seeds[index].flower;
            c.initial = made;
            c.initial_at = at;
            c.remaining = (full - u32::from(made)) as u16;
            c.id_base = ids;
            ids += usize::from(c.remaining);
        }
        // Grass: everything grows dynamically.
        let _ = grass_density;
        for seed in &mut barn.seeds {
            let c = &mut seed.grass;
            if c.patches.is_empty() { continue; }
            c.remaining = ((c.density * density_scale + 0.5) as i64).clamp(0, 1024) as u16;
            c.id_base = ids;
            ids += usize::from(c.remaining);
        }
        barn.failed = vec![0; ids.div_ceil(32) + 1];
        Some(barn)
    }

    /// sub_141220C40: up to four patches of one kind for a seed; grows the sphere by noisiness.
    fn select(patches: &[Patch], sphere: &mut Vec4, blade: bool) -> Cluster {
        let r = sphere.w;
        let center = sphere.truncate();
        let mut chosen = Vec::new();
        let mut unbounded = Vec::new();
        for (i, p) in patches.iter().enumerate() {
            if chosen.len() > 3 { break; }
            if !p.active || p.data.blade != blade { continue; }
            if p.data.shape != 0 {
                if p.overlaps_box(center, Vec3::new(r, 2.0, r)) { chosen.push(i); }
            } else if unbounded.len() <= 3 {
                unbounded.push(i);
            }
        }
        for i in unbounded {
            if chosen.len() >= 4 { break; }
            chosen.push(i);
        }
        let mut w = sphere.w;
        let mut density = 0.0;
        for &i in &chosen {
            density += patches[i].data.density;
            w = w.max(w + patches[i].data.noisiness);
        }
        sphere.w = w;
        chosen.sort_by(|&a, &b| patches[b].data.density.total_cmp(&patches[a].data.density));
        Cluster { patches: chosen, density, ..Default::default() }
    }

    pub fn point_count(&self) -> usize { self.initial.len() }

    /// Debug summary: seeds, non-empty flower / grass clusters, their full counts, density scale.
    pub fn stats(&self) -> String {
        let f = self.seeds.iter().filter(|s| !s.flower.patches.is_empty());
        let g = self.seeds.iter().filter(|s| !s.grass.patches.is_empty());
        format!("seeds {} flower clusters {} (total {}) grass clusters {} (total {}) ds {:.2} r {:.2} free {}",
            self.seeds.len(), f.clone().count(), f.map(|s| s.flower.total()).sum::<u32>(),
            g.clone().count(), g.map(|s| s.grass.total()).sum::<u32>(), self.density_scale,
            self.seeds.first().map_or(0.0, |s| s.sphere.w), self.free.len())
    }

    /// sub_141222870: `count` candidates starting at noise seed `seed`.
    fn generate(&self, index: usize, grass: bool, count: usize, seed: i32) -> Vec<Option<[u8; STRIDE]>> {
        let s = &self.seeds[index];
        let cluster = if grass { &s.grass } else { &s.flower };
        let c = s.sphere.truncate();
        let r = s.sphere.w;
        (0..count).map(|k| {
            let b = (k as i32).wrapping_add(seed).wrapping_mul(10);
            let mut patch = cluster.patches[0];
            if cluster.patches.len() >= 2 {
                let threshold = cluster.density - cluster.density * 4.656613e-10 * hash(b + 2);
                let mut acc = self.patches[patch].data.density;
                let mut j = 1;
                while acc <= threshold {
                    patch = cluster.patches[j];
                    if j + 1 >= cluster.patches.len() { break; }
                    acc += self.patches[patch].data.density;
                    j += 1;
                }
            }
            let p = &self.patches[patch];
            if p.grow == 0.0 { return None; }
            let mut x = c.x + (2.0 * r * unit(b) - r);
            let mut z = c.z + (2.0 * r * unit(b + 1) - r);
            if !p.contains(Vec3::new(x, c.y, z)) { return None; }
            let mut border = b + 3;
            if p.data.noisiness > 0.0 {
                x += p.data.noisiness * signed(b + 3);
                z += p.data.noisiness * signed(b + 4);
                border = b + 5;
            }
            let fade = signed(border);
            let origin = Vec3::new(x, c.y + 2.0, z);
            let (distance, tri, wb, wc) = self.ground.trace_down(origin, 4.0)?;
            let t = &self.ground.tris[tri as usize];
            let m = p.data.material;
            let matches = t.mat.iter().filter(|&&v| v == m).count();
            if matches == 0 { return None; }
            if m & 0xFC == 0x30 && t.mat.iter().any(|&v| v & 0xFC != 0x30) { return None; }
            let w = [1.0 - (wb + wc), wb, wc];
            if matches <= 2 {
                let coverage: f32 = (0..3).filter(|&i| t.mat[i] == m).map(|i| w[i]).sum();
                if fade * 0.1 + 0.5 > coverage { return None; }
            }
            let normal = self.ground.normal(tri);
            let tc = 4.656613e-10 * hash(b);
            let height = p.data.height[0] + unit(b + 2) * (p.data.height[1] - p.data.height[0]);
            let size = p.data.size[0] + unit(b + 1) * (p.data.size[1] - p.data.size[0]);
            let mut out = [0u8; STRIDE];
            for (lane, value) in [x, origin.y - distance, z].into_iter().enumerate() {
                out[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
            out[12] = 255;
            out[13] = (255.0 * (size * 0.5 + height).clamp(0.0, 1.0)) as u8;
            out[14] = (255.0 * size.clamp(0.0, 1.0)) as u8;
            out[15] = if p.data.blade { 255 } else { 0 };
            for lane in 0..3 {
                let color = tc * p.data.color_min[lane] + (1.0 - tc) * p.data.color_max[lane];
                out[16 + lane] = (255.0 * color).clamp(0.0, 255.0) as u8;
                out[20 + lane] = (127.5 * normal[lane]).clamp(-128.0, 127.0) as i32 as i8 as u8;
            }
            out[19] = patch as u8;
            for i in 0..8 {
                out[24 + i] = (w[0] * f32::from(t.light[0][i]) + w[1] * f32::from(t.light[1][i]) + w[2] * f32::from(t.light[2][i])) as u8;
            }
            Some(out)
        }).collect()
    }

    fn is_failed(&self, id: usize) -> bool { self.failed[id >> 5] & (1 << (id & 31)) != 0 }

    /// sub_1412255B0: move a cluster toward `target`, generating at most 256 candidates.
    fn grow(&mut self, index: usize, grass: bool, target: u16, generated: &mut u32, budget: u32) {
        let c = if grass { &self.seeds[index].grass } else { &self.seeds[index].flower };
        if c.current == target { return; }
        let tried = u32::from(c.initial) + u32::from(c.attempted);
        let mut next = c.total().min(tried + budget.saturating_sub(*generated)).min(u32::from(target));
        if next <= tried {
            let c = if grass { &mut self.seeds[index].grass } else { &mut self.seeds[index].flower };
            c.current = next as u16;
            return;
        }
        let n = ((next - tried) as usize).min(GROW_BATCH);
        if self.free.len() < n { return; }
        let id0 = c.id_base + usize::from(c.attempted);
        let attempted = c.attempted;
        let points = self.generate(index, grass, n, tried as i32 + ((index as i32) << 10));
        let mut made = Vec::new();
        for (k, point) in points.into_iter().enumerate() {
            if self.is_failed(id0 + k) { continue; }
            match point {
                Some(point) => {
                    let slot = self.free.pop().unwrap();
                    self.pool[slot as usize] = point;
                    made.push((attempted + k as u16, slot));
                }
                None => self.failed[(id0 + k) >> 5] |= 1 << ((id0 + k) & 31),
            }
        }
        *generated += made.len() as u32;
        // The original advances by the full span even when the batch was capped at 256.
        next = next.min(u32::from(c.initial) + u32::from(c.remaining));
        let c = if grass { &mut self.seeds[index].grass } else { &mut self.seeds[index].flower };
        c.dynamic.extend(made);
        c.attempted = (next - u32::from(c.initial)) as u16;
        c.current = next as u16;
    }

    /// Return the farthest clusters' unused dynamic points to the pool.
    fn evict(&mut self, order: &[(usize, f32)], budget: u32) {
        for &(index, _) in order.iter().rev() {
            if self.free.len() as u32 > budget { break; }
            let seed = &mut self.seeds[index];
            for c in [&mut seed.flower, &mut seed.grass] {
                let keep = c.current.saturating_sub(c.initial);
                if c.attempted <= keep { continue; }
                c.dynamic.retain(|&(ordinal, slot)| {
                    if ordinal < keep { return true; }
                    self.free.push(slot);
                    false
                });
                c.attempted = keep;
            }
        }
    }

    /// One frame: visibility, depth limits, LOD targets, growth, draw list.
    pub fn update(&mut self, eye: Vec3, forward: Vec3, frustum: &[Vec4; 6]) -> &[u8] {
        let budget: u32 = if std::mem::take(&mut self.first_frame) { 1500 } else { 300 };
        let eye = eye + forward * 0.1;
        let mut visible: Vec<(usize, f32)> = Vec::new();
        for index in 0..self.seeds.len() {
            let sphere = self.seeds[index].sphere;
            let center = sphere.truncate();
            let depth = (center - eye).dot(forward);
            let in_view = frustum.iter().all(|pl| pl.truncate().dot(center) + pl.w >= -sphere.w);
            let grows = |c: &Cluster, patches: &[Patch]| c.patches.iter().any(|&p| patches[p].grow > 0.0);
            let seed = &self.seeds[index];
            let ok = |c: &Cluster, limit: f32| in_view && !c.patches.is_empty() && c.density != 0.0
                && depth <= limit && -sphere.w <= depth && grows(c, &self.patches);
            let (flower, grass) = (ok(&seed.flower, FLOWER_DEPTH), ok(&seed.grass, GRASS_DEPTH));
            let seed = &mut self.seeds[index];
            if !flower { seed.flower.current = 0; }
            if !grass { seed.grass.current = 0; }
            if flower || grass { visible.push((index, depth)); }
        }
        visible.sort_by(|a, b| a.1.total_cmp(&b.1));
        if (self.free.len() as u32) < budget { self.evict(&visible, budget); }
        let target = |c: &Cluster, depth: f32, r: f32| -> u16 {
            let d = (depth - 10.0f32.max(r + r)).max(1.0);
            (0.5 + c.total() as f32 / d.sqrt()).min(65535.0) as u16
        };
        let mut generated = 0u32;
        // Pass 1: shrink, or bootstrap clusters below ten points.
        for grass in [false, true] {
            for &(index, depth) in &visible {
                let s = &self.seeds[index];
                let c = if grass { &s.grass } else { &s.flower };
                if c.patches.is_empty() { continue; }
                let t = target(c, depth, s.sphere.w);
                if c.current < 10 || t < c.current { self.grow(index, grass, t, &mut generated, budget); }
            }
        }
        // Pass 2: grow nearest first within the frame budget.
        for grass in [false, true] {
            for &(index, depth) in &visible {
                let s = &self.seeds[index];
                let c = if grass { &s.grass } else { &s.flower };
                if c.patches.is_empty() { continue; }
                let t = target(c, depth, s.sphere.w);
                if t > c.current { self.grow(index, grass, t, &mut generated, budget); }
            }
        }
        // Draw list: initial points, then dynamic successes, height / size × grow.
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        let mut draw = 0usize;
        for grass in [false, true] {
            for &(index, _) in &visible {
                let s = &self.seeds[index];
                let c = if grass { &s.grass } else { &s.flower };
                let shown = c.current.min(c.initial) as usize;
                let extra = c.current.saturating_sub(c.initial);
                let points = self.initial[c.initial_at..c.initial_at + shown].iter()
                    .chain(c.dynamic.iter().filter(|(o, _)| *o < extra).map(|&(_, slot)| &self.pool[slot as usize]));
                for p in points {
                    if draw >= MAX_DRAW { break; }
                    let grow = self.patches.get(usize::from(p[19])).map_or(1.0, |p| p.grow);
                    if grow == 0.0 { continue; }
                    let start = out.len();
                    out.extend_from_slice(p);
                    if grow < 1.0 {
                        out[start + 13] = (grow * f32::from(p[13])) as u8;
                        out[start + 14] = (grow * f32::from(p[14])) as u8;
                    }
                    draw += 1;
                }
            }
        }
        self.out = out;
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_matches_sky_exe() {
        // PC: n ^ ((n << 13) & 0x1FFFC000), then (n*(15731*n+789221)+1376312589) & 0x7fffffff
        // (no n² term, unlike the macOS build).
        let x = 123_456_789i32;
        let n = x ^ ((x << 13) & 0x1FFF_C000);
        let expect = (n.wrapping_mul(n.wrapping_mul(15731).wrapping_add(789221)).wrapping_add(1376312589) & 0x7fff_ffff) as f32;
        assert_eq!(hash(x), expect);
        assert!((0.0..=1.0).contains(&unit(77)));
        assert!((-1.0..=1.0).contains(&signed(77)));
    }
}
