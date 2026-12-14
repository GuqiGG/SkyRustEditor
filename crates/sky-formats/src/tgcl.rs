//! `Objects.level.bin` — TGCL reflective object serialisation.
//!
//! ```text
//! "TGCL" u32 version(1) u32 n_types u32 n_fields u32 n_objects u32 n_refs?
//!        u32 types_off u32 fields_off u32 strings_off u32 data_off u32 file_size
//! types[n_types]:   u32 name_off, u32 first_field, u32 field_count
//! fields[n_fields]: u32 kind, u32 name_off, u32 size, u32 extra
//!     kind 0 = POD (size bytes), 1 = C string, 2 = object ref (u32, !0 = null),
//!     kind 3 = array: u32 count then elements; extra = !0 → refs, else inline struct of type `extra`
//! data: n_objects × { u32 type, cstring name, fields in schema order }
//! ```
//! Verified: parses all 176 level files in the game to exactly EOF.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sky_core::{Error, Reader, Result};

pub const NULL_REF: u32 = u32::MAX;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldKind {
    Pod(u32),
    Str,
    Ref,
    RefArray,
    StructArray(u32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDef {
    pub name: String,
    pub kind: FieldKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Value {
    Pod(Vec<u8>),
    Str(String),
    Ref(u32),
    Refs(Vec<u32>),
    Structs(Vec<Vec<Value>>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Object {
    pub ty: u32,
    pub name: String,
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tgcl {
    pub types: Vec<TypeDef>,
    pub objects: Vec<Object>,
}

impl Tgcl {
    pub fn parse(data: &[u8]) -> Result<Tgcl> {
        Self::parse_with_legacy_recovery(data, false)
    }

    pub fn parse_with_legacy_recovery(data: &[u8], legacy: bool) -> Result<Tgcl> {
        if data.len() < 0x2c || &data[..4] != b"TGCL" {
            return Err(Error::bad_magic("TGCL", String::from_utf8_lossy(&data[..data.len().min(4)])));
        }
        let mut r = Reader::at(data, 4);
        let version = r.u32()?;
        if version != 1 {
            return Err(Error::unsupported(format!("TGCL version {version}")));
        }
        let (n_types, n_fields, n_objects, _n_refs) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let (types_off, fields_off, strings_off, data_off) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let strings = data.get(strings_off as usize..data_off as usize).ok_or_else(|| Error::truncated("TGCL string pool"))?;
        let str_at = |off: u32| -> Result<String> {
            let s = strings.get(off as usize..).filter(|s| s.contains(&0)).ok_or_else(|| Error::truncated("TGCL string pool"))?;
            Ok(sky_core::reader::cstr(s))
        };
        let mut raw_fields = Vec::with_capacity(n_fields as usize);
        let mut fr = Reader::at(data, fields_off as usize);
        for _ in 0..n_fields {
            let (kind, name, size, extra) = (fr.u32()?, fr.u32()?, fr.u32()?, fr.u32()?);
            let kind = match kind {
                0 => FieldKind::Pod(size),
                1 => FieldKind::Str,
                2 => FieldKind::Ref,
                3 if extra == NULL_REF => FieldKind::RefArray,
                3 => FieldKind::StructArray(extra),
                k => return Err(Error::unsupported(format!("TGCL field kind {k}"))),
            };
            let name = match str_at(name) {
                // The iOS WorldEmpty build has a damaged field name, but its wire kind and size survive.
                Err(_) if legacy => String::new(),
                name => name?,
            };
            raw_fields.push(FieldDef { name, kind });
        }
        let mut types = Vec::with_capacity(n_types as usize);
        let mut tr = Reader::at(data, types_off as usize);
        for _ in 0..n_types {
            let (name, first, count) = (tr.u32()?, tr.u32()? as usize, tr.u32()? as usize);
            let end = first.checked_add(count).ok_or_else(|| Error::invalid("TGCL type field range"))?;
            let fields = raw_fields.get(first..end).ok_or_else(|| Error::invalid("TGCL type field range"))?.to_vec();
            types.push(TypeDef { name: str_at(name)?, fields });
        }
        let mut r = Reader::at(data, data_off as usize);
        let mut objects = Vec::with_capacity(n_objects as usize);
        for _ in 0..n_objects {
            let ty = r.u32()?;
            let name = r.cstr()?;
            let values = read_fields(&types, ty, &mut r, 0)?;
            objects.push(Object { ty, name, values });
        }
        if r.remaining() != 0 {
            return Err(Error::invalid(format!("{} unread bytes after last object", r.remaining())));
        }
        Ok(Tgcl { types, objects })
    }

    pub fn type_index(&self, name: &str) -> Option<u32> {
        self.types.iter().position(|t| t.name == name).map(|i| i as u32)
    }

    pub fn objects_of<'a>(&'a self, type_name: &str) -> impl Iterator<Item = ObjView<'a>> + 'a {
        let ty = self.type_index(type_name);
        self.objects
            .iter()
            .enumerate()
            .filter(move |(_, o)| Some(o.ty) == ty)
            .map(move |(i, o)| ObjView { tgcl: self, index: i as u32, obj: o })
    }

    pub fn view(&self, index: u32) -> Option<ObjView<'_>> {
        self.objects.get(index as usize).map(|obj| ObjView { tgcl: self, index, obj })
    }

    pub fn type_counts(&self) -> HashMap<String, usize> {
        let mut m = HashMap::new();
        for o in &self.objects {
            *m.entry(self.types[o.ty as usize].name.clone()).or_insert(0) += 1;
        }
        m
    }
}

fn read_fields(types: &[TypeDef], ty: u32, r: &mut Reader, depth: u32) -> Result<Vec<Value>> {
    if depth > 8 {
        return Err(Error::invalid("TGCL struct nesting too deep"));
    }
    let def = types.get(ty as usize).ok_or_else(|| Error::invalid(format!("TGCL object type {ty} out of range")))?;
    let mut out = Vec::with_capacity(def.fields.len());
    for f in &def.fields {
        out.push(match f.kind {
            FieldKind::Pod(n) => Value::Pod(r.bytes(n as usize)?.to_vec()),
            FieldKind::Str => Value::Str(r.cstr()?),
            FieldKind::Ref => Value::Ref(r.u32()?),
            FieldKind::RefArray => {
                let n = r.u32()? as usize;
                if n * 4 > r.remaining() {
                    return Err(Error::truncated("TGCL ref array"));
                }
                Value::Refs((0..n).map(|_| r.u32()).collect::<Result<_>>()?)
            }
            FieldKind::StructArray(t) => {
                let n = r.u32()? as usize;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(read_fields(types, t, r, depth + 1)?);
                }
                Value::Structs(v)
            }
        });
    }
    Ok(out)
}

/// Typed accessors over one object.
#[derive(Clone, Copy)]
pub struct ObjView<'a> {
    pub tgcl: &'a Tgcl,
    pub index: u32,
    pub obj: &'a Object,
}

impl<'a> ObjView<'a> {
    pub fn type_name(&self) -> &'a str {
        &self.tgcl.types[self.obj.ty as usize].name
    }
    pub fn get(&self, field: &str) -> Option<&'a Value> {
        let def = &self.tgcl.types[self.obj.ty as usize];
        def.fields.iter().position(|f| f.name == field).map(|i| &self.obj.values[i])
    }
    pub fn pod(&self, field: &str) -> Option<&'a [u8]> {
        match self.get(field)? {
            Value::Pod(b) => Some(b),
            _ => None,
        }
    }
    pub fn u8(&self, field: &str) -> Option<u8> {
        self.pod(field)?.first().copied()
    }
    pub fn bool(&self, field: &str) -> Option<bool> {
        self.u8(field).map(|v| v != 0)
    }
    pub fn u32(&self, field: &str) -> Option<u32> {
        let b = self.pod(field)?;
        (b.len() >= 4).then(|| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn f32(&self, field: &str) -> Option<f32> {
        self.u32(field).map(f32::from_bits)
    }
    pub fn floats<const N: usize>(&self, field: &str) -> Option<[f32; N]> {
        let b = self.pod(field)?;
        if b.len() < N * 4 {
            return None;
        }
        let mut out = [0.0; N];
        for (i, v) in out.iter_mut().enumerate() {
            *v = f32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]);
        }
        Some(out)
    }
    pub fn str(&self, field: &str) -> Option<&'a str> {
        match self.get(field)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn reference(&self, field: &str) -> Option<u32> {
        match self.get(field)? {
            Value::Ref(r) if *r != NULL_REF => Some(*r),
            _ => None,
        }
    }
    /// Inline struct array elements as (field name → value) pairs.
    pub fn structs(&self, field: &str) -> Vec<Vec<(&'a str, &'a Value)>> {
        let def = &self.tgcl.types[self.obj.ty as usize];
        let Some(fi) = def.fields.iter().position(|f| f.name == field) else { return vec![] };
        let (FieldKind::StructArray(t), Value::Structs(items)) = (def.fields[fi].kind, &self.obj.values[fi]) else { return vec![] };
        let sdef = &self.tgcl.types[t as usize];
        items.iter().map(|vals| sdef.fields.iter().map(|f| f.name.as_str()).zip(vals.iter()).collect()).collect()
    }
}

pub fn value_f32s(v: &Value) -> Vec<f32> {
    match v {
        Value::Pod(b) => b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        _ => vec![],
    }
}
