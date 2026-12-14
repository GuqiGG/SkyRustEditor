//! Conservative single-LOD, unskinned triangle-list writer.
//! Steam and Android 0.35.2 share the v32 layout (including a byte-identical
//! shipped Cube). Older mobile auxiliary streams remain explicitly unsupported.
use sky_core::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaticMeshTarget {
    SteamV32,
    AndroidV32,
    AndroidV28,
    IosV23,
}

pub struct StaticMeshInput<'a> {
    pub name: &'a str,
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub uvs: &'a [[f32; 2]],
    pub indices: &'a [u32],
}

/// Encode native Steam/current Android v32 streams inside a literal-only LZ4 block.
/// Coordinates, UV orientation and triangle winding are supplied by the caller.
/// The caller must separately verify the target package's v32 mesh profile.
pub fn write_static_mesh(input: &StaticMeshInput<'_>, target: StaticMeshTarget) -> Result<Vec<u8>> {
    if !matches!(target, StaticMeshTarget::SteamV32 | StaticMeshTarget::AndroidV32) {
        return Err(Error::unsupported("native old mobile mesh writing: Android v28/iOS v23 auxiliary stream semantics are not verified"));
    }
    let vc = input.positions.len();
    let ic = input.indices.len();
    if input.name.is_empty() || input.name.len() > 63 || input.name.bytes().any(|b| b == 0 || !b.is_ascii()) {
        return Err(Error::invalid("mesh name must be 1..63 non-NUL ASCII bytes"));
    }
    if vc == 0 || vc > 4_000_000 || ic == 0 || ic > 30_000_000 || ic % 3 != 0 {
        return Err(Error::invalid("static mesh requires nonempty triangle indices and supported vertex/index counts"));
    }
    if input.normals.len() != vc || input.uvs.len() != vc {
        return Err(Error::invalid("static mesh position/normal/UV counts differ"));
    }
    if input.indices.iter().any(|&i| i as usize >= vc) {
        return Err(Error::invalid("static mesh index out of range"));
    }
    if input.positions.iter().flatten().any(|v| !v.is_finite())
        || input.normals.iter().flatten().any(|v| !v.is_finite())
        || input.uvs.iter().flatten().any(|v| !v.is_finite() || v.abs() > 65504.0)
    {
        return Err(Error::invalid("static mesh requires finite positions/normals and half-representable UVs"));
    }
    let mut min = input.positions[0];
    let mut max = min;
    for p in input.positions {
        for k in 0..3 { min[k] = min[k].min(p[k]); max[k] = max[k].max(p[k]); }
    }
    let mut raw = Vec::new();
    float(&mut raw, f32::INFINITY); // One LOD remains active at every distance.
    for bounds in [min, max, min, max] { for v in bounds { float(&mut raw, v); } }
    raw.resize(0x74, 0); // Quantization bounds are unused by raw UV streams.
    word(&mut raw, vc as u32);
    word(&mut raw, ic as u32);
    let idx32 = vc > 65535;
    word(&mut raw, u32::from(idx32));
    raw.resize(0x94, 0); // No generated topology/occlusion streams.
    raw.extend_from_slice(&[1, 0, 1]); // Normals present; no adjacency; native static flag.
    raw.resize(0xB3, 0); // Raw positions/UVs, no skin/packed extension.
    for p in input.positions {
        for &v in p { float(&mut raw, v); }
        raw.extend_from_slice(&[255; 4]);
    }
    for n in input.normals {
        let length = n.iter().map(|&v| (v as f64).powi(2)).sum::<f64>().sqrt();
        if length <= 1e-20 { return Err(Error::invalid("static mesh has zero-length normal")); }
        for &v in n { raw.push(((v as f64 / length * 127.0).round() as i8) as u8); }
        raw.push(0);
    }
    for &[u, v] in input.uvs {
        // Native a_uv0 exposes two half2 pairs; duplicate the authored first set.
        for h in [crate::mesh::f16_bits(u), crate::mesh::f16_bits(v), crate::mesh::f16_bits(u), crate::mesh::f16_bits(v), 0, 0, 0, 0] {
            raw.extend_from_slice(&h.to_le_bytes());
        }
    }
    for &i in input.indices {
        if idx32 { word(&mut raw, i); } else { raw.extend_from_slice(&(i as u16).to_le_bytes()); }
    }
    for tri in input.indices.chunks_exact(3) {
        let a = input.positions[tri[0] as usize].map(f64::from);
        let b = input.positions[tri[1] as usize].map(f64::from);
        let c = input.positions[tri[2] as usize].map(f64::from);
        let ab = [b[0]-a[0], b[1]-a[1], b[2]-a[2]];
        let ac = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
        let cross = [ab[1]*ac[2]-ab[2]*ac[1], ab[2]*ac[0]-ab[0]*ac[2], ab[0]*ac[1]-ab[1]*ac[0]];
        let area = (cross.iter().map(|v| v*v).sum::<f64>().sqrt() * 0.5) as f32;
        if !area.is_finite() { return Err(Error::invalid("static mesh triangle area overflows f32")); }
        float(&mut raw, area);
    }
    let packed = literal_lz4(&raw);
    let mut bytes = Vec::new();
    word(&mut bytes, crate::mesh::VERSION);
    bytes.extend_from_slice(input.name.as_bytes());
    bytes.resize(68, 0);
    word(&mut bytes, 1);
    bytes.resize(0x4E, 0);
    word(&mut bytes, 1);
    word(&mut bytes, packed.len() as u32);
    word(&mut bytes, raw.len() as u32);
    bytes.extend_from_slice(&packed);
    Ok(bytes)
}

fn word(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn float(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_le_bytes()); }
fn literal_lz4(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![(raw.len().min(15) as u8) << 4];
    if raw.len() >= 15 {
        let mut extra = raw.len() - 15;
        while extra >= 255 { out.push(255); extra -= 255; }
        out.push(extra as u8);
    }
    out.extend_from_slice(raw);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn triangle() -> StaticMeshInput<'static> {
        StaticMeshInput { name: "ImportedTriangle", positions: &[[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]], normals: &[[0.,0.,1.];3], uvs: &[[0.,0.],[1.,0.],[0.,1.]], indices: &[0,1,2] }
    }
    #[test]
    fn steam_triangle_roundtrips_full_streams() {
        let bytes = write_static_mesh(&triangle(), StaticMeshTarget::SteamV32).unwrap();
        let mesh = crate::Mesh::parse(&bytes).unwrap();
        assert_eq!(mesh.name, "ImportedTriangle");
        assert!(!mesh.skinned);
        assert_eq!(mesh.lods.len(), 1);
        let lod = mesh.lod0();
        assert_eq!(lod.indices, [0,1,2]);
        assert_eq!(lod.bounds_min, [0.,0.,0.]);
        assert_eq!(lod.bounds_max, [1.,1.,0.]);
        assert_eq!(lod.positions.len(), 48);
        assert_eq!(&lod.positions[12..16], &[255;4]);
        assert_eq!(lod.normals, [0,0,127,0].repeat(3));
        assert_eq!(&lod.uvs[16..20], &[0,60,0,0]);
        assert!(lod.skin.is_empty());
        let raw = crate::lz4::decompress_block(&bytes[90..], u32::from_le_bytes(bytes[86..90].try_into().unwrap()) as usize).unwrap();
        assert_eq!(raw.len(), 0xB3 + 3*36 + 3*2 + 4);
        assert_eq!(f32::from_le_bytes(raw[raw.len()-4..].try_into().unwrap()), 0.5);
    }
    #[test]
    fn current_android_v32_uses_verified_shared_wire_format() {
        let steam=write_static_mesh(&triangle(),StaticMeshTarget::SteamV32).unwrap();
        let android=write_static_mesh(&triangle(),StaticMeshTarget::AndroidV32).unwrap();
        assert_eq!(android,steam);
        let parsed=crate::Mesh::parse(&android).unwrap();
        assert!(!parsed.skinned);assert_eq!(parsed.lods.len(),1);
        assert_eq!(parsed.lod0().indices,[0,1,2]);
    }
    #[test]
    fn uses_32_bit_indices_for_large_vertex_stream() {
        let p = vec![[0.,0.,0.];65536]; let n = vec![[0.,1.,0.];p.len()]; let uv = vec![[0.,0.];p.len()];
        let bytes = write_static_mesh(&StaticMeshInput {name:"Large",positions:&p,normals:&n,uvs:&uv,indices:&[0,65535,1]}, StaticMeshTarget::SteamV32).unwrap();
        assert_eq!(crate::Mesh::parse(&bytes).unwrap().lod0().indices, [0,65535,1]);
    }
    #[test]
    fn rejects_invalid_input_and_unverified_mobile_output() {
        let mut input = triangle();
        for target in [StaticMeshTarget::AndroidV28,StaticMeshTarget::IosV23] { assert!(write_static_mesh(&input,target).is_err()); }
        input.indices = &[0,1,3]; assert!(write_static_mesh(&input,StaticMeshTarget::SteamV32).is_err());
        input.indices = &[0,1]; assert!(write_static_mesh(&input,StaticMeshTarget::SteamV32).is_err());
        input = triangle(); input.uvs = &[[f32::NAN,0.];3]; assert!(write_static_mesh(&input,StaticMeshTarget::SteamV32).is_err());
        input = triangle(); input.normals = &[[0.;3];3]; assert!(write_static_mesh(&input,StaticMeshTarget::SteamV32).is_err());
    }
}
