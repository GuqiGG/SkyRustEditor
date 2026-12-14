//! Character animation packs (`*.animpack`, version 10/11) and the clip list
//! (`Meshes/Bin/AnimationList.dat`).
//!
//! Layout (little endian):
//! 0x00 i32 version · 0x04 name[64] · 0x44 i32 bone count · 0x48 i32 bone-defs flag ·
//! 0x4C i32 ref-SQT flag · v≥10: 0x50 u8 compression, 0x51 i32 name-table size, bones at 0x55.
//! Bone record (132 B): name[64], f32 matrix[16] (inverse bind; identity in PC packs), i32 parent+1.
//! Animation segment: optional ref SQTs (bones × 40 B) · u32 packed size · u32 unpacked size ·
//! LZ4 block. Unpacked clip: u32 header[6] (header[0] = key-set count) · base SQT per bone ·
//! key sets. A key set covers frames f1..=f2 of the pack's global timeline: u32 f1, f2, flags ·
//! 24 B (v>8) · v≥11: vec3 translation origin, vec3 translation range · u8 per-bone channel mask
//! (0x08/0x10/0x20 = one scale/rotation/translation key at f1, 0x01/0x02/0x04 = one per frame) ·
//! keys. Compression 2 stores rotations as 4×u16 and (flags&1) translations as 3×u16 in range.
//!
//! Clip names live in AnimationList.dat: for each pack a length-prefixed pack name, then
//! length-prefixed clip names each followed by u32 first and last global frame.

use serde::{Deserialize, Serialize};
use sky_core::{Error, Result};

const NAME: usize = 64;
const BONE_REC: usize = 132;
const SQT: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sqt {
    pub scale: [f32; 3],
    /// x, y, z, w
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
}

impl Default for Sqt {
    fn default() -> Self { Self { scale: [1.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], translation: [0.0; 3] } }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimBone {
    pub name: String,
    /// Column-major inverse bind matrix (identity in PC packs: use the mesh skeleton's).
    pub inverse_bind: [f32; 16],
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimPack {
    pub name: String,
    pub version: i32,
    pub bones: Vec<AnimBone>,
    /// First global frame stored in `frames`.
    pub first_frame: u32,
    pub frame_count: usize,
    /// `frames[frame * bones.len() + bone]`, fully filled (held keys / base pose).
    pub frames: Vec<Sqt>,
}

impl AnimPack {
    /// Local pose of `bone` at global frame `frame` (clamped to the stored range).
    pub fn pose(&self, frame: u32, bone: usize) -> Sqt {
        let f = frame.saturating_sub(self.first_frame).min(self.frame_count.saturating_sub(1) as u32) as usize;
        self.frames[f * self.bones.len() + bone]
    }
}

pub fn is_identity(m: &[f32; 16]) -> bool {
    m.iter().enumerate().all(|(i, v)| (v - if i % 5 == 0 { 1.0 } else { 0.0 }).abs() < 1e-6)
}

struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn u32(&self, o: usize) -> Result<u32> {
        self.0.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| Error::invalid("animpack truncated"))
    }
    fn f32(&self, o: usize) -> Result<f32> { self.u32(o).map(f32::from_bits) }
    fn u16(&self, o: usize) -> Result<u16> {
        self.0.get(o..o + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| Error::invalid("animpack truncated"))
    }
    fn vec3(&self, o: usize) -> Result<[f32; 3]> { Ok([self.f32(o)?, self.f32(o + 4)?, self.f32(o + 8)?]) }
    fn sqt(&self, o: usize) -> Result<Sqt> {
        Ok(Sqt { scale: self.vec3(o)?, rotation: [self.f32(o + 12)?, self.f32(o + 16)?, self.f32(o + 20)?, self.f32(o + 24)?], translation: self.vec3(o + 28)? })
    }
    fn name(&self, o: usize) -> String {
        let b = self.0.get(o..o + NAME).unwrap_or(&[]);
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..end]).into_owned()
    }
}

fn normalize(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-8 { q.map(|v| v / l) } else { [0.0, 0.0, 0.0, 1.0] }
}

pub fn parse(data: &[u8]) -> Result<AnimPack> {
    let r = Rd(data);
    if data.len() < 0x55 { return Err(Error::invalid("animpack too small")); }
    let version = r.u32(0)? as i32;
    let name = r.name(4);
    let bone_count = r.u32(0x44)? as usize;
    let bone_defs = r.u32(0x48)? as i32;
    let ref_sqt = r.u32(0x4C)? as i32;
    if bone_count == 0 || bone_count > 1024 { return Err(Error::invalid("implausible animpack bone count")); }
    let (compression, bones_at) = if version >= 10 { (data[0x50], 0x55) } else { (0, 0x50) };
    let mut bones = Vec::with_capacity(bone_count);
    for i in 0..bone_count {
        let o = bones_at + i * BONE_REC;
        let mut m = [0.0; 16];
        for (j, v) in m.iter_mut().enumerate() { *v = r.f32(o + 64 + j * 4)?; }
        let parent = r.u32(o + 128)? as i32;
        bones.push(AnimBone { name: r.name(o), inverse_bind: m, parent: (parent > 0).then(|| parent as usize - 1).filter(|&p| p < i) });
    }
    let mut off = bones_at + bone_count * BONE_REC;
    if ref_sqt > 0 && bone_defs > 0 { off += bone_count * SQT; }
    let clip = if compression > 0 {
        let packed = r.u32(off)? as usize;
        let unpacked = r.u32(off + 4)? as usize;
        let src = data.get(off + 8..off + 8 + packed).ok_or_else(|| Error::invalid("animpack segment truncated"))?;
        crate::lz4::decompress_block_max(src, unpacked)?
    } else {
        data[off..].to_vec()
    };
    decode(version, compression, name, bones, &clip)
}

fn decode(version: i32, compression: u8, name: String, bones: Vec<AnimBone>, clip: &[u8]) -> Result<AnimPack> {
    let r = Rd(clip);
    let bc = bones.len();
    let header_words = if version >= 10 { 6 } else { 5 };
    let sets = r.u32(0)? as usize;
    let mut base = Vec::with_capacity(bc);
    for i in 0..bc { base.push(r.sqt(header_words * 4 + i * SQT)?); }
    let start = header_words * 4 + bc * SQT;
    let rot_size = if compression == 2 { 8 } else { 16 };

    // Pass 1: global frame range.
    let (mut lo, mut hi) = (u32::MAX, 0u32);
    let mut o = start;
    for _ in 0..sets {
        let (f1, f2, flags) = (r.u32(o)?, r.u32(o + 4)?, r.u32(o + 8)?);
        o += 12 + if version > 8 { 24 } else { 0 } + if version >= 11 { 24 } else { 0 };
        lo = lo.min(f1);
        hi = hi.max(f2.max(f1));
        let mask = clip.get(o..o + bc).ok_or_else(|| Error::invalid("animpack mask truncated"))?;
        o += bc;
        let trans_size = if compression == 2 && flags & 1 != 0 { 6 } else { 12 };
        let count = |bit: u8| mask.iter().filter(|&&m| m & bit != 0).count();
        let main = count(0x08) * 12 + count(0x10) * rot_size + count(0x20) * trans_size;
        let per_frame = count(0x01) * 12 + count(0x02) * rot_size + count(0x04) * trans_size;
        o += main + (f2.max(f1) - f1 + 1) as usize * per_frame;
    }
    if lo == u32::MAX { lo = 1; hi = 1; }
    let frame_count = (hi - lo + 1) as usize;
    let mut s: Vec<Option<[f32; 3]>> = vec![None; frame_count * bc];
    let mut q: Vec<Option<[f32; 4]>> = vec![None; frame_count * bc];
    let mut t: Vec<Option<[f32; 3]>> = vec![None; frame_count * bc];

    // Pass 2: keys.
    let mut o = start;
    for _ in 0..sets {
        let (f1, f2, flags) = (r.u32(o)?, r.u32(o + 4)?, r.u32(o + 8)?);
        o += 12;
        if version > 8 { o += 24; }
        let (mut e1, mut e2) = ([0.0; 3], [0.0; 3]);
        if version >= 11 { e1 = r.vec3(o)?; e2 = r.vec3(o + 12)?; o += 24; }
        let mask = clip[o..o + bc].to_vec();
        o += bc;
        let i16_trans = compression == 2 && flags & 1 != 0;
        let read_q = |o: &mut usize| -> Result<[f32; 4]> {
            let v = if compression == 2 {
                let c = |k: usize| r.u16(*o + k * 2).map(|v| (v as f32 - 32768.0) / 32767.0);
                [c(0)?, c(1)?, c(2)?, c(3)?]
            } else { [r.f32(*o)?, r.f32(*o + 4)?, r.f32(*o + 8)?, r.f32(*o + 12)?] };
            *o += rot_size;
            Ok(normalize(v))
        };
        let read_t = |o: &mut usize| -> Result<[f32; 3]> {
            let v = if i16_trans {
                let at = *o;
                let c = |k: usize| r.u16(at + k * 2).map(|v| e1[k] + v as f32 / 65535.0 * e2[k]);
                *o += 6;
                [c(0)?, c(1)?, c(2)?]
            } else { let v = r.vec3(*o)?; *o += 12; v };
            Ok(v)
        };
        let idx = |frame: u32, bone: usize| ((frame - lo) as usize) * bc + bone;
        for b in 0..bc { if mask[b] & 0x08 != 0 { s[idx(f1, b)] = Some(r.vec3(o)?); o += 12; } }
        for b in 0..bc { if mask[b] & 0x10 != 0 { q[idx(f1, b)] = Some(read_q(&mut o)?); } }
        for b in 0..bc { if mask[b] & 0x20 != 0 { t[idx(f1, b)] = Some(read_t(&mut o)?); } }
        for f in f1..=f2.max(f1) {
            for b in 0..bc { if mask[b] & 0x01 != 0 { s[idx(f, b)] = Some(r.vec3(o)?); o += 12; } }
            for b in 0..bc { if mask[b] & 0x02 != 0 { q[idx(f, b)] = Some(read_q(&mut o)?); } }
            for b in 0..bc { if mask[b] & 0x04 != 0 { t[idx(f, b)] = Some(read_t(&mut o)?); } }
        }
    }

    // Fill: hold the previous key, else the next, else the base pose.
    fn fill<T: Copy>(v: &mut [Option<T>], frames: usize, bc: usize, bone: usize, base: T) {
        let first = (0..frames).find_map(|f| v[f * bc + bone]);
        let mut last = first.unwrap_or(base);
        for f in 0..frames {
            match v[f * bc + bone] { Some(x) => last = x, None => v[f * bc + bone] = Some(last) }
        }
    }
    for b in 0..bc {
        fill(&mut s, frame_count, bc, b, base[b].scale);
        fill(&mut q, frame_count, bc, b, base[b].rotation);
        fill(&mut t, frame_count, bc, b, base[b].translation);
    }
    let frames = (0..frame_count * bc).map(|i| Sqt { scale: s[i].unwrap(), rotation: q[i].unwrap(), translation: t[i].unwrap() }).collect();
    Ok(AnimPack { name, version, bones, first_frame: lo, frame_count, frames })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub first: u32,
    pub last: u32,
}

/// AnimationList.dat → (pack name, clips) in file order.
pub fn parse_list(data: &[u8]) -> Vec<(String, Vec<Clip>)> {
    let r = Rd(data);
    let mut out: Vec<(String, Vec<Clip>)> = Vec::new();
    let mut i = 0;
    while i + 12 < data.len() {
        let n = r.u32(i).unwrap_or(0) as usize;
        let valid = (3..=48).contains(&n) && i + 4 + n <= data.len()
            && data[i + 4].is_ascii_alphabetic() && data[i + 4..i + 4 + n].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if !valid { i += 1; continue; }
        let name = String::from_utf8_lossy(&data[i + 4..i + 4 + n]).into_owned();
        if name.starts_with("CharKidAnim") || out.is_empty() && name.starts_with("Char") {
            out.push((name, Vec::new()));
            i += 4 + n;
            continue;
        }
        if let (Some((_, clips)), Ok(a), Ok(e)) = (out.last_mut(), r.u32(i + 4 + n), r.u32(i + 8 + n)) {
            if a >= 1 && e >= a && e < 100_000 {
                if !clips.iter().any(|c| c.name == name) { clips.push(Clip { name, first: a, last: e }); }
                i += 12 + n;
                continue;
            }
        }
        i += 1;
    }
    out.retain(|(p, _)| p.starts_with("CharKidAnim"));
    out
}

/// Emote clips → (base, tier 1..=4, part ""|"Enter"|"Loop"|"Exit"). The packs use several
/// spellings: `bowEmote_2`, `thumbsUpEmote_2Enter`, `gratitudeEmoteLv1`, `peekEmoteEnterLv1`,
/// `peekEmoteEndLv1`, `KungFuEmotelvl` (= 1), `JoyEmotelv2`, `JuggleEmote` (= 1), `JuggleEmote_4`.
/// NPC / Silent / alternative variants are not player emotes and are skipped.
pub fn emote_parts(name: &str) -> Option<(&str, u8, &str)> {
    let lower = name.to_ascii_lowercase();
    let at = lower.rfind("emote")? + 5;
    let base = name[..at].trim_end_matches('_');
    let mut rest = &lower[at..];
    let mut part = "";
    let take_part = |rest: &mut &str, part: &mut &'static str, at_end: bool| {
        for (key, out) in [("enter", "Enter"), ("loop", "Loop"), ("exit", "Exit"), ("end", "Exit")] {
            let hit = if at_end { rest.strip_suffix(key) } else { rest.strip_prefix(key) };
            if let Some(r) = hit { *rest = r; *part = out; return; }
        }
    };
    take_part(&mut rest, &mut part, false);
    if part.is_empty() { take_part(&mut rest, &mut part, true); }
    let rest = rest.trim_start_matches('_');
    let rest = rest.strip_prefix("lvl").or_else(|| rest.strip_prefix("lv")).unwrap_or(rest).trim_start_matches('_');
    let tier = match rest {
        "" => 1,
        d if d.len() == 1 => d.chars().next()?.to_digit(10)? as u8,
        _ => return None,
    };
    (1..=4).contains(&tier).then_some((base, tier, part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emote_names_split_into_base_tier_part() {
        assert_eq!(emote_parts("thumbsUpEmote_2Enter"), Some(("thumbsUpEmote", 2, "Enter")));
        assert_eq!(emote_parts("bowEmote_2"), Some(("bowEmote", 2, "")));
        assert_eq!(emote_parts("noThanks_Emote_2"), Some(("noThanks_Emote", 2, "")));
        assert_eq!(emote_parts("thinkEmote_2NPC"), None);
        assert_eq!(emote_parts("jumpOnShoulders_1"), None);
        assert_eq!(emote_parts("gratitudeEmoteLv1"), Some(("gratitudeEmote", 1, "")));
        assert_eq!(emote_parts("peekEmoteEnterLv2"), Some(("peekEmote", 2, "Enter")));
        assert_eq!(emote_parts("peekEmoteEndLv1"), Some(("peekEmote", 1, "Exit")));
        assert_eq!(emote_parts("KungFuEmotelvl"), Some(("KungFuEmote", 1, "")));
        assert_eq!(emote_parts("JoyEmotelv2"), Some(("JoyEmote", 2, "")));
        assert_eq!(emote_parts("JuggleEmote_4"), Some(("JuggleEmote", 4, "")));
        assert_eq!(emote_parts("gratitudeEmoteLv2Silent"), None);
        assert_eq!(emote_parts("KungFuEmotelvl_3"), Some(("KungFuEmote", 3, "")));
    }

    #[test]
    fn list_parser_reads_packs_and_ranges() {
        let mut b = Vec::new();
        let s = |b: &mut Vec<u8>, t: &str| { b.extend((t.len() as u32).to_le_bytes()); b.extend(t.as_bytes()); };
        s(&mut b, "CharKidAnimGroundState"); b.extend([0, 0]);
        s(&mut b, "idleStandWeak"); b.extend(3u32.to_le_bytes()); b.extend(3u32.to_le_bytes()); b.extend([0; 6]);
        s(&mut b, "walkB"); b.extend(10u32.to_le_bytes()); b.extend(40u32.to_le_bytes()); b.extend([0; 6]);
        let list = parse_list(&b);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].1, vec![Clip { name: "idleStandWeak".into(), first: 3, last: 3 }, Clip { name: "walkB".into(), first: 10, last: 40 }]);
    }

    #[test]
    #[ignore = "requires SKY_TEST_STEAM_ASSETS"]
    fn steam_ground_state_pack_decodes() {
        let root = std::path::PathBuf::from(std::env::var_os("SKY_TEST_STEAM_ASSETS").unwrap());
        let bin = root.join("initial/Data/Meshes/Bin");
        let pack = parse(&std::fs::read(bin.join("CharKidAnimGroundState.animpack")).unwrap()).unwrap();
        assert_eq!(pack.bones.len(), 127);
        assert_eq!(pack.bones[0].name, "M_root");
        assert!(pack.frame_count > 2000);
        assert!(pack.frames.iter().all(|f| f.rotation.iter().all(|v| v.is_finite())));
        let list = parse_list(&std::fs::read(bin.join("AnimationList.dat")).unwrap());
        let ground = &list.iter().find(|(p, _)| p == "CharKidAnimGroundState").unwrap().1;
        let bad: Vec<_> = ground.iter().filter(|c| c.last > pack.first_frame + pack.frame_count as u32).collect(); // a few HIGH clips end one frame past the data; pose() clamps
        assert!(ground.len() > 100 && bad.is_empty(), "{} clips, first {} count {}, out of range {:?}", ground.len(), pack.first_frame, pack.frame_count, &bad[..bad.len().min(5)]);
        let emotes: usize = list.iter().filter(|(p, _)| p.starts_with("CharKidAnimEmote")).map(|(_, c)| c.iter().filter(|c| emote_parts(&c.name).is_some()).count()).sum();
        let per: Vec<_> = list.iter().filter(|(p, _)| p.starts_with("CharKidAnimEmote")).map(|(p, c)| (p.as_str(), c.len(), c.iter().filter(|c| emote_parts(&c.name).is_some()).count())).collect();
        assert!(emotes > 50, "{emotes} {per:?}");
        eprintln!("emote clips {emotes}: {per:?}");
    }
}
