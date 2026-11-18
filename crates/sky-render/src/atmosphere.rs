//! The engine's ambience / atmosphere data, ported from Sky.exe (CPU side —
//! data generation, not shading):
//!
//! * `ramp`            — `AtmosphereTex` row 0 / the 64-entry table at
//!   ambience+0x69A50 (`sub_141937560`, ~line 1699): the level's five EnvNode
//!   tints (tintBot at t=0 … tintTop at t=1) blended with seven Gaussians
//!   `exp(-10·(c−t)²)`, c ∈ {−0.25, 0, 0.25, 0.5, 0.75, 1, 1.25}.
//! * `directions`      — the static 256-direction table (`sub_140099930`:
//!   Hammersley points on the sphere, then folded to the upper hemisphere).
//! * `average_skybox`  — `u_averageSkyboxColor` (ambience+0x69980).
//! * `sky_radiance`    — `sub_14193F9C0`, one direction of sky light; its
//!   256-direction mean is `u_averageSkyColor` (+0x69990) with
//!   `u_averageSkyOcclusion` (+0x699A0) in w.
//! * `atmosphere_sample` — `u_atmosphereSample` (+0x69A40).
//!
//! Every constant is the value read from Sky.exe at the address named next
//! to it. `sub_141D9E9B0` is exp2f (FogUpsampleHalf evaluates the same optical
//! depth with exp2), `sub_141D9EC20` (ramp Gaussians) is expf.

use std::sync::OnceLock;

use glam::{Vec3, Vec4};

/// `xmmword_141F6AC40`: earth centre (0, −640000, 0), radius 640000.
pub const EARTH: Vec4 = Vec4::new(0.0, -640_000.0, 0.0, 640_000.0);

const HORIZON_MIN: f32 = 15000.0; // dword_141DDA6E0
const FAR: f32 = 25000.0; // dword_141F6AC2C
const K: f32 = 0.000_901_684; // dword_141F6AC30
const PATH: f32 = 0.000_832_548; // dword_141F6AC34
const OD_MAX: f32 = 64000.0; // dword_141F6AC38

/// Inputs the ambience block holds (EnvNode values the engine copies in).
#[derive(Clone, Copy, Debug)]
pub struct AtmosphereInputs {
    /// tintTop, tintMidTop, tintMidMid, tintMidBot, tintBot (ambience +0x70…+0xB0).
    pub tints: [Vec3; 5],
    /// Unit vector towards the sun (the engine's `u_sunDir` is its negation).
    pub to_sun: Vec3,
    /// ambience +0x20 = `u_sunColor` = `u_atmosphereSunColor`.
    pub sun_color: Vec3,
    /// ambience +0x50 (EnvNode `sunToMoon`).
    pub sun_to_moon: f32,
    /// ambience +0xC0 (EnvNode `atmosphereDensity`).
    pub atmosphere_density: f32,
    /// ambience +0x204 / +0x208 (EnvNode `fogDensity`, `fogHeight`).
    pub fog_density: f32,
    pub fog_height: f32,
}

/// 64 RGBA entries; alpha = 1.
pub fn ramp(tints: &[Vec3; 5], sqrt_t: bool) -> [Vec4; 64] {
    let mut out = [Vec4::ONE; 64];
    for (i, o) in out.iter_mut().enumerate() {
        let lin = i as f32 / 63.0; // dword_141E6F8FC
        let t = if sqrt_t { lin.sqrt() } else { lin };
        let w = |c: f32| (-10.0 * (c - t) * (c - t)).exp(); // dword_141DD9F40 = −10
        let (w0, w1, w2, w3, w4, w5, w6) = (w(-0.25), w(0.0), w(0.25), w(0.5), w(0.75), w(1.0), w(1.25));
        let sum = w0 + w1 + w2 + w3 + w4 + w5 + w6;
        let c = (tints[0] * (w5 + w6) + tints[1] * w4 + tints[2] * w3 + tints[3] * w2 + tints[4] * (w0 + w1)) / sum;
        *o = c.extend(1.0);
    }
    out
}

fn ramp_lookup(table: &[Vec4; 64], s: f32) -> Vec4 {
    let x = s.clamp(0.0, 1.0) * 64.0; // dword_141DCE708 = 64
    let i = x.floor();
    let f = x - i;
    let a = (i as u32).min(63) as usize;
    let b = (i as u32 + 1).min(63) as usize;
    let mut c = table[a] + (table[b] - table[a]) * f;
    c.w = 1.0;
    c
}

/// The 256 hemisphere directions (computed once, like the engine).
pub fn directions() -> &'static [Vec3; 256] {
    static DIRS: OnceLock<[Vec3; 256]> = OnceLock::new();
    DIRS.get_or_init(|| {
        let n = 256.0f32;
        let mut out = [Vec3::Y; 256];
        for (i, o) in out.iter_mut().enumerate() {
            // Radical inverse base 2.
            let (mut v, mut bit, mut k) = (0.0f32, 0.5f32, i as u32);
            while k != 0 {
                if k & 1 != 0 {
                    v += bit;
                }
                bit *= 0.5;
                k >>= 1;
            }
            let z = v * 2.0 - 1.0;
            let phi = ((i as f32 * 2.0 + 1.0) / n) * std::f32::consts::PI;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let d = Vec3::new(r * phi.cos(), r * phi.sin(), z).normalize();
            *o = Vec3::new(d.x, d.y.abs(), d.z);
        }
        out
    })
}

/// Shared optical-depth setup of both integrals: returns (od_atmosphere, od_fog).
fn optical_depth(a: &AtmosphereInputs, cam: Vec3, d: Vec3) -> (f32, f32) {
    let c = EARTH.truncate();
    let r = EARTH.w;
    let dc = (c - cam).length();
    let h0 = (dc * dc - r * r).max(0.0).sqrt().max(HORIZON_MIN);
    let alt = ((cam - c) + d * h0).length() - r;
    let far = cam + d * FAR;
    let p = Vec3::new(far.x, alt, far.z);
    let v = p - cam;
    let s = if v.y < 0.0 { -(v.y.abs().max(0.01)) } else { v.y.abs().max(0.01) };
    let k = [K, K / a.fog_height];
    let dens = [a.atmosphere_density, a.fog_density];
    let scale = v.length() * PATH / s;
    let od = |i: usize| {
        let x = dens[i] * ((-cam.y * k[i]).exp2() - (-alt * k[i]).exp2()) * scale / k[i];
        if x.is_nan() {
            OD_MAX
        } else {
            x.min(OD_MAX)
        }
    };
    (od(0), od(1))
}

/// `u_atmosphereSample`: (1 − n.y)⁵, n = normalize(1, max(0.05, sun elevation)).
pub fn atmosphere_sample(to_sun: Vec3) -> f32 {
    let h = to_sun.y.max(0.05); // dword_141DD9F44
    let ny = h / (1.0 + h * h).sqrt();
    (1.0 - ny).powi(5)
}

/// `u_averageSkyboxColor`.
pub fn average_skybox(a: &AtmosphereInputs, table: &[Vec4; 64], cam: Vec3, sample: f32) -> Vec3 {
    let mut acc = Vec4::ZERO;
    for &d in directions() {
        let (od, _) = optical_depth(a, cam, d);
        let p = (d.dot(a.to_sun) * 0.5 + 0.5).powi(2) * -0.7 - 0.3; // dword_141E68B70, dword_141E3BE88
        let s = (p * sample * od).exp2();
        acc += ramp_lookup(table, s);
    }
    (acc * (1.0 / 256.0)).truncate() // dword_141EBDC70
}

/// `sub_14193F9C0`: sky light from direction `d` (rgb) and its coverage (w).
pub fn sky_radiance(a: &AtmosphereInputs, table: &[Vec4; 64], cam: Vec3, d: Vec3, skybox_avg: Vec3, sample: f32) -> Vec4 {
    let (od_a, od_f) = optical_depth(a, cam, d);
    // u_sunDir is −to_sun, so dot(−d, u_sunDir) = dot(d, to_sun).
    let mu = d.dot(a.to_sun);
    let mu2 = mu * mu;
    let ph_r = (0.4 * mu as f64 + 0.4 + 0.2 * mu2 as f64) as f32; // qword_141ED9420, qword_141E6E3C0
    let ea = (od_a * -5.0).exp2(); // dword_141E3CD60
    let one_a = 1.0 - ea;
    let eb = (od_f * -20.0).exp2(); // dword_141E4064C
    let one_b = 1.0 - eb;
    let m = 1.0 / (a.sun_to_moon * 2000.0 + 200.0); // dword_141E3CCB4, dword_141E439D0
    let den = (1.0 + m - mu).max(1e-5); // dword_141DD9F60
    let mie = m * 853_324_800.0 * od_f / 256_000.0 / den; // dword_141F6AD10, dword_141F6ACF0
    let sun_term = (Vec3::splat((mu * mu2 - a.sun_to_moon).max(0.0)) + skybox_avg * 3.0) * a.sun_color; // dword_141DCC718
    let blend = (eb as f64 * (mie.min(6400.0) - ph_r) as f64 + ph_r as f64) as f32; // dword_141F6ACF8
    let od_ph = od_a * ph_r;
    let s = (od_ph * -0.15 * sample).exp2(); // dword_141E3BEE8
    let col = ramp_lookup(table, s).truncate() * a.sun_color * ((od_ph * mu2 + od_ph) * one_a);
    let f = one_b.clamp(0.0, 1.0);
    let rgb = col + (sun_term * blend - col) * f;
    let w = eb * one_a + one_b;
    (rgb * 0.5).extend(w)
}

/// Everything the ambience system publishes for one camera position.
#[derive(Clone, Copy, Debug)]
pub struct Ambience {
    pub average_sky: Vec3,
    pub sky_occlusion: f32,
    pub average_skybox: Vec3,
    pub sample: f32,
}

pub fn ambience(a: &AtmosphereInputs, cam: Vec3) -> Ambience {
    let table = ramp(&a.tints, false);
    let sample = atmosphere_sample(a.to_sun);
    let skybox = average_skybox(a, &table, cam, sample);
    let mut acc = Vec4::ZERO;
    for &d in directions() {
        acc += sky_radiance(a, &table, cam, d, skybox, sample);
    }
    let avg = acc * (1.0 / 256.0);
    Ambience { average_sky: avg.truncate(), sky_occlusion: avg.w, average_skybox: skybox, sample }
}

/// The full 64×64 `AtmosphereTex` (row-major RGBA floats; the engine stores it
/// as R11G11B10F). Row 0 is `ramp`; each next row is the previous one blurred
/// with weights 0.4 / 0.2 / 0.4 (dword_141DD9FA0 / dword_141DCE714) at a
/// spacing of `y/4 + 1` texels, mirrored at both ends (Sky.exe 0x141938D64).
pub fn atmosphere_texture(tints: &[Vec3; 5]) -> Vec<Vec4> {
    let mut rows = vec![Vec4::ONE; 64 * 64];
    rows[..64].copy_from_slice(&ramp(tints, false));
    for y in 1..64usize {
        let off = (y >> 2) as i32;
        for x in 0..64i32 {
            let left = (x - off - 1).unsigned_abs() as usize;
            let right = if x + off >= 63 { (125 - off - x) as usize } else { (x + off + 1) as usize };
            let prev = &rows[(y - 1) * 64..y * 64];
            let v = prev[x as usize] * 0.2 + (prev[left.min(63)] + prev[right.min(63)]) * 0.4;
            rows[y * 64 + x as usize] = v;
        }
    }
    rows
}

/// Sky probe cube (the engine's `ProbeCube`, 32² per face): sky radiance per
/// direction from `sky_radiance`, lower hemisphere mirrored. Stored as
/// sqrt(colour) because the official shaders square the sample (probe.xyz²),
/// alpha 1 (they divide u_probeExposure by it). Face order +X −X +Y −Y +Z −Z.
/// APPROXIMATION of how the engine fills the cube (AmbienceRays not ported).
pub fn sky_probe(a: &AtmosphereInputs, cam: Vec3, size: usize) -> Vec<Vec<[f32; 4]>> {
    let table = ramp(&a.tints, false);
    let sample = atmosphere_sample(a.to_sun);
    let skybox = average_skybox(a, &table, cam, sample);
    let mut faces = Vec::with_capacity(6);
    for face in 0..6 {
        let mut px = Vec::with_capacity(size * size);
        for y in 0..size {
            for x in 0..size {
                let u = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                let v = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                let d = match face {
                    0 => Vec3::new(1.0, -v, -u),
                    1 => Vec3::new(-1.0, -v, u),
                    2 => Vec3::new(u, 1.0, v),
                    3 => Vec3::new(u, -1.0, -v),
                    4 => Vec3::new(u, -v, 1.0),
                    _ => Vec3::new(-u, -v, -1.0),
                }
                .normalize();
                let d = Vec3::new(d.x, d.y.abs().max(0.02), d.z).normalize();
                let c = sky_radiance(a, &table, cam, d, skybox, sample).truncate().max(Vec3::ZERO);
                px.push([c.x.sqrt(), c.y.sqrt(), c.z.sqrt(), 1.0]);
            }
        }
        faces.push(px);
    }
    faces
}
