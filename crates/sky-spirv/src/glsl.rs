//! SPIR-V (glslang/spirv-opt output) → GLSL ES 3.00.
//!
//! Every official shader is translated mechanically; nothing here encodes
//! knowledge of a particular shader. Strategy:
//! - every SSA result becomes a function-scope temporary `_<id>`;
//! - structured control flow (OpSelectionMerge / OpLoopMerge) is rebuilt as
//!   `if`/`for(;;)`; switches become `if` chains so `break` keeps meaning
//!   "leave the loop"; continue constructs are emitted inline before `continue`;
//! - OpPhi becomes copies on each incoming edge;
//! - names come from the official `.win.ref` (SPIR-V is stripped);
//! - Vulkan → GL fixups are mechanical: clip-space z remap at the end of the
//!   vertex stage, 16-bit types widened, `TerminateInvocation` → `discard`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sky_core::{Error, Result};
use sky_formats::shader_ref::StageRef;

use crate::module::*;
use crate::spv::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    Vertex,
    Fragment,
}

impl Stage {
    fn tag(self) -> &'static str {
        match self {
            Stage::Vertex => "vs",
            Stage::Fragment => "fs",
        }
    }
}

/// How a varying is declared on both sides of the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Varying {
    pub ty: String,
    pub comps: u32,
    pub flat: bool,
    pub centroid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UboBinding {
    /// GLSL block (interface) name, used with `getUniformBlockIndex`.
    pub block: String,
    /// Official name from `.ref`, e.g. `PerFrameUniforms`.
    pub ref_name: String,
    pub set: u32,
    pub binding: u32,
    pub size: u32,
    /// (official member name, byte offset)
    pub members: Vec<(String, u32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SamplerBinding {
    pub name: String,
    pub set: u32,
    pub binding: u32,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttribBinding {
    pub location: u32,
    pub name: String,
    /// Vertex semantic from `.ref` (1 position, 2 color, 3 normal, 5 uv0, 6 uv1, 13..15 light0..2).
    pub semantic: u8,
    pub comps: u32,
    pub is_int: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageOutput {
    pub source: String,
    pub ubos: Vec<UboBinding>,
    pub samplers: Vec<SamplerBinding>,
    pub attribs: Vec<AttribBinding>,
    /// Fragment outputs by location.
    pub frag_outputs: Vec<u32>,
}

pub struct StageOptions<'a> {
    pub stage: Stage,
    pub refl: Option<&'a StageRef>,
    /// Varyings by location, shared by both stages of a program.
    pub varyings: BTreeMap<u32, Varying>,
}

// ------------------------------------------------------------------ interface probing

/// Location → (GLSL type, component count, is_int, flat, centroid) for stage inputs or outputs.
pub fn interface(m: &Module, storage: u32) -> BTreeMap<u32, (String, u32, bool, bool, bool)> {
    let w = Writer::bare(m);
    let mut out = BTreeMap::new();
    for g in &m.globals {
        if g.storage != storage || m.decoration(g.id, DEC_BUILTIN).is_some() {
            continue;
        }
        let Some(loc) = m.decoration(g.id, DEC_LOCATION).and_then(|a| a.first().copied()) else { continue };
        let ty = m.pointee(g.ptr_ty);
        let flat = m.has_decoration(g.id, DEC_FLAT);
        let centroid = m.has_decoration(g.id, DEC_CENTROID);
        out.insert(loc, (w.ty_name(ty), m.component_count(ty), m.is_int(ty), flat, centroid));
    }
    out
}

/// Unify vertex outputs and fragment inputs into one declaration per location.
pub fn link_varyings(vs: &Module, fs: &Module) -> BTreeMap<u32, Varying> {
    let vo = interface(vs, SC_OUTPUT);
    let fi = interface(fs, SC_INPUT);
    let mut out = BTreeMap::new();
    for loc in vo.keys().chain(fi.keys()).copied().collect::<BTreeSet<_>>() {
        let (ty, comps, int, flat_v, cen_v) = vo.get(&loc).or_else(|| fi.get(&loc)).cloned().unwrap();
        let (flat_f, cen_f) = fi.get(&loc).map(|f| (f.3, f.4)).unwrap_or((false, false));
        out.insert(loc, Varying { ty, comps, flat: int || flat_v || flat_f, centroid: cen_v || cen_f });
    }
    out
}

// ------------------------------------------------------------------ writer

struct LoopCtx {
    header: Id,
    merge: Id,
    cont: Id,
}

struct Writer<'a> {
    m: &'a Module,
    out: String,
    indent: usize,
    /// Id → expression (variables, access chains, opaque loads, constants already named).
    expr: HashMap<Id, String>,
    /// Struct type → member names.
    member_names: HashMap<Id, Vec<String>>,
    /// Struct types that are builtin blocks (gl_PerVertex).
    builtin_blocks: HashSet<Id>,
    /// Variables whose pointer is a builtin block.
    builtin_vars: HashSet<Id>,
    loops: Vec<LoopCtx>,
    helpers: BTreeSet<&'static str>,
    func: Option<&'a Function>,
    stage: Stage,
    writes_position: bool,
}

use std::collections::HashSet;

const SWZ: [&str; 4] = ["x", "y", "z", "w"];

fn err(s: impl Into<String>) -> Error {
    Error::unsupported(s.into())
}

fn sanitize(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    if s.starts_with("gl_") {
        s.insert_str(0, "x");
    }
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    s
}

impl<'a> Writer<'a> {
    fn bare(m: &'a Module) -> Self {
        Writer {
            m,
            out: String::new(),
            indent: 0,
            expr: HashMap::new(),
            member_names: HashMap::new(),
            builtin_blocks: HashSet::new(),
            builtin_vars: HashSet::new(),
            loops: vec![],
            helpers: BTreeSet::new(),
            func: None,
            stage: Stage::Vertex,
            writes_position: false,
        }
    }

    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    // ---------------------------------------------------------- types

    fn scalar_name(&self, ty: Id) -> &'static str {
        match self.m.ty(ty) {
            Type::Bool => "bool",
            Type::Int { signed: true, .. } => "int",
            Type::Int { signed: false, .. } => "uint",
            Type::Float { .. } => "float",
            _ => "float",
        }
    }

    fn ty_name(&self, ty: Id) -> String {
        match self.m.ty(ty) {
            Type::Void => "void".into(),
            Type::Bool | Type::Int { .. } | Type::Float { .. } => self.scalar_name(ty).into(),
            Type::Vector { elem, n } => {
                let p = match self.m.ty(*elem) {
                    Type::Bool => "b",
                    Type::Int { signed: true, .. } => "i",
                    Type::Int { signed: false, .. } => "u",
                    _ => "",
                };
                format!("{p}vec{n}")
            }
            Type::Matrix { col, n } => {
                let rows = self.m.component_count(*col);
                if rows == *n {
                    format!("mat{n}")
                } else {
                    format!("mat{n}x{rows}")
                }
            }
            Type::Struct { .. } => format!("S{ty}"),
            Type::Array { elem, len } => format!("{}[{}]", self.ty_name(*elem), self.m.const_u32(*len).unwrap_or(1)),
            Type::Image { .. } | Type::SampledImage { .. } => self.sampler_name(ty),
            Type::Pointer { pointee, .. } => self.ty_name(*pointee),
            _ => "float".into(),
        }
    }

    /// `T name` / `T name[N]` declarator.
    fn decl(&self, ty: Id, name: &str) -> String {
        let mut dims = String::new();
        let mut t = ty;
        while let Type::Array { elem, len } = self.m.ty(t) {
            let _ = write!(dims, "[{}]", self.m.const_u32(*len).unwrap_or(1));
            t = *elem;
        }
        format!("{} {name}{dims}", self.ty_name(t))
    }

    fn sampler_name(&self, ty: Id) -> String {
        let img = match self.m.ty(ty) {
            Type::SampledImage { image } => *image,
            _ => ty,
        };
        let Type::Image { sampled, dim, depth, arrayed, .. } = self.m.ty(img) else { return "sampler2D".into() };
        let p = match self.m.ty(*sampled) {
            Type::Int { signed: true, .. } => "i",
            Type::Int { signed: false, .. } => "u",
            _ => "",
        };
        let base = match dim {
            &DIM_3D => "3D",
            &DIM_CUBE => "Cube",
            _ => "2D",
        };
        let arr = if *arrayed != 0 { "Array" } else { "" };
        let shadow = if *depth == 1 && p.is_empty() { "Shadow" } else { "" };
        format!("{p}sampler{base}{arr}{shadow}")
    }

    fn zero(&self, ty: Id) -> String {
        match self.m.ty(ty) {
            Type::Bool => "false".into(),
            Type::Int { signed: true, .. } => "0".into(),
            Type::Int { signed: false, .. } => "0u".into(),
            Type::Float { .. } => "0.0".into(),
            Type::Vector { elem, .. } | Type::Matrix { col: elem, .. } => {
                let inner = if matches!(self.m.ty(ty), Type::Matrix { .. }) { "0.0".to_string() } else { self.zero(*elem) };
                format!("{}({inner})", self.ty_name(ty))
            }
            Type::Array { elem, len } => {
                let n = self.m.const_u32(*len).unwrap_or(1);
                let parts: Vec<String> = (0..n).map(|_| self.zero(*elem)).collect();
                format!("{}({})", self.ty_name(ty), parts.join(", "))
            }
            Type::Struct { members } => {
                let parts: Vec<String> = members.iter().map(|&t| self.zero(t)).collect();
                format!("{}({})", self.ty_name(ty), parts.join(", "))
            }
            _ => "0.0".into(),
        }
    }

    // ---------------------------------------------------------- constants

    fn float_lit(bits: u64, width: u32) -> String {
        let v = if width == 16 {
            half_to_f32(bits as u16)
        } else if width == 64 {
            f64::from_bits(bits) as f32
        } else {
            f32::from_bits(bits as u32)
        };
        if v.is_nan() {
            return "uintBitsToFloat(0x7fc00000u)".into();
        }
        if v.is_infinite() {
            return if v > 0.0 { "uintBitsToFloat(0x7f800000u)".into() } else { "uintBitsToFloat(0xff800000u)".into() };
        }
        let mut s = format!("{v:?}");
        if !s.contains('.') && !s.contains('e') && !s.contains("inf") {
            s.push_str(".0");
        }
        if s.contains('e') && !s.contains('.') {
            // "1e-5" is valid GLSL, keep it.
        }
        if v.is_sign_negative() {
            format!("({s})")
        } else {
            s
        }
    }

    fn constant(&self, id: Id) -> Option<String> {
        let c = self.m.constants.get(&id)?;
        Some(match c {
            Constant::Bool { value, .. } => value.to_string(),
            Constant::Scalar { ty, bits } => match self.m.ty(*ty) {
                Type::Float { width } => Self::float_lit(*bits, *width),
                Type::Int { signed: true, width } => {
                    let v = if *width == 16 { *bits as u16 as i16 as i64 } else { *bits as u32 as i32 as i64 };
                    if v == i32::MIN as i64 {
                        "int(0x80000000u)".into()
                    } else if v < 0 {
                        format!("({v})")
                    } else {
                        v.to_string()
                    }
                }
                Type::Int { signed: false, width } => {
                    let v = if *width == 16 { *bits as u16 as u64 } else { *bits as u32 as u64 };
                    format!("{v}u")
                }
                _ => "0".into(),
            },
            Constant::Composite { ty, parts } => {
                let p: Vec<String> = parts.iter().map(|&x| self.operand(x)).collect();
                format!("{}({})", self.ty_name(*ty), p.join(", "))
            }
            Constant::Null { ty } | Constant::Undef { ty } => self.zero(*ty),
        })
    }

    fn operand(&self, id: Id) -> String {
        if let Some(e) = self.expr.get(&id) {
            return e.clone();
        }
        if let Some(c) = self.constant(id) {
            return c;
        }
        format!("_{id}")
    }

    fn type_of(&self, id: Id) -> Id {
        if let Some(t) = self.m.result_types.get(&id) {
            return *t;
        }
        self.m.constants.get(&id).map(|c| c.ty()).unwrap_or(0)
    }

    /// Operand converted to the scalar kind of `target` (int/uint/float/bool) when it differs.
    fn as_kind(&self, id: Id, target: Id) -> String {
        let src = self.type_of(id);
        let e = self.operand(id);
        if self.kind(src) == self.kind(target) {
            return e;
        }
        let n = self.m.component_count(src);
        let s = self.scalar_name(self.m.scalar_of(target));
        let t = if n == 1 {
            s.to_string()
        } else {
            let p = match s {
                "int" => "i",
                "uint" => "u",
                "bool" => "b",
                _ => "",
            };
            format!("{p}vec{n}")
        };
        format!("{t}({e})")
    }

    fn kind(&self, ty: Id) -> u8 {
        match self.m.ty(self.m.scalar_of(ty)) {
            Type::Bool => 0,
            Type::Int { signed: true, .. } => 1,
            Type::Int { signed: false, .. } => 2,
            _ => 3,
        }
    }

    fn with_kind(&self, ty: Id, kind: &str) -> String {
        let n = self.m.component_count(ty);
        if n == 1 {
            kind.into()
        } else {
            let p = match kind {
                "int" => "i",
                "uint" => "u",
                "bool" => "b",
                _ => "",
            };
            format!("{p}vec{n}")
        }
    }

    // ---------------------------------------------------------- access chains

    fn member_name(&self, st: Id, i: u32) -> String {
        self.member_names.get(&st).and_then(|v| v.get(i as usize).cloned()).unwrap_or_else(|| format!("m{i}"))
    }

    fn access_chain(&self, base: Id, idx: &[Id]) -> Result<String> {
        let mut ty = self.m.pointee(self.type_of(base));
        let mut e = self.operand(base);
        let mut start = 0;
        if self.builtin_vars.contains(&base) {
            let k = self.m.const_u32(idx[0]).ok_or_else(|| err("dynamic builtin block index"))?;
            let bi = self.m.member_decoration(ty, k, DEC_BUILTIN).and_then(|a| a.first().copied()).unwrap_or(99);
            e = match bi {
                BI_POSITION => "gl_Position".into(),
                BI_POINT_SIZE => "gl_PointSize".into(),
                _ => "spv_unused_builtin".into(),
            };
            if let Type::Struct { members } = self.m.ty(ty) {
                ty = members[k as usize];
            }
            start = 1;
        }
        for &i in &idx[start..] {
            match self.m.ty(ty).clone() {
                Type::Struct { members } => {
                    let k = self.m.const_u32(i).ok_or_else(|| err("dynamic struct index"))?;
                    let _ = write!(e, ".{}", self.member_name(ty, k));
                    ty = members[k as usize];
                }
                Type::Vector { elem, .. } => {
                    match self.m.const_u32(i) {
                        Some(k) if k < 4 => {
                            let _ = write!(e, ".{}", SWZ[k as usize]);
                        }
                        _ => {
                            let _ = write!(e, "[{}]", self.operand(i));
                        }
                    }
                    ty = elem;
                }
                Type::Matrix { col, .. } => {
                    let _ = write!(e, "[{}]", self.operand(i));
                    ty = col;
                }
                Type::Array { elem, .. } | Type::RuntimeArray { elem } => {
                    let _ = write!(e, "[{}]", self.operand(i));
                    ty = elem;
                }
                _ => return Err(err("access chain into non-composite")),
            }
        }
        Ok(e)
    }

    fn extract_path(&self, mut ty: Id, path: &[u32]) -> Result<String> {
        let mut e = String::new();
        for &k in path {
            match self.m.ty(ty).clone() {
                Type::Struct { members } => {
                    let _ = write!(e, ".{}", self.member_name(ty, k));
                    ty = members[k as usize];
                }
                Type::Vector { elem, .. } => {
                    let _ = write!(e, ".{}", SWZ[k as usize]);
                    ty = elem;
                }
                Type::Matrix { col, .. } => {
                    let _ = write!(e, "[{k}]");
                    ty = col;
                }
                Type::Array { elem, .. } => {
                    let _ = write!(e, "[{k}]");
                    ty = elem;
                }
                _ => return Err(err("extract from non-composite")),
            }
        }
        Ok(e)
    }

    // ---------------------------------------------------------- instructions

    fn needs_temp(&self, inst: &Inst) -> bool {
        let Some(ty) = inst.ty else { return false };
        if matches!(inst.op, OP_ACCESS_CHAIN | OP_IN_BOUNDS_ACCESS_CHAIN | OP_VARIABLE | OP_SAMPLED_IMAGE | OP_IMAGE) {
            return false;
        }
        if matches!(self.m.ty(ty), Type::Void | Type::Pointer { .. }) {
            return false;
        }
        !self.m.is_opaque(ty)
    }

    fn assign(&mut self, id: Id, rhs: &str) {
        let s = format!("_{id} = {rhs};");
        self.line(&s);
    }

    fn bin(&self, inst: &Inst, op: &str) -> String {
        let t = inst.ty.unwrap();
        let a = self.as_kind(inst.args[0], t);
        let b = self.as_kind(inst.args[1], t);
        format!("{a} {op} {b}")
    }

    fn cmp(&self, inst: &Inst, scalar_op: &str, vec_fn: &str, kind: Option<&str>) -> String {
        let a_ty = self.type_of(inst.args[0]);
        let (a, b) = match kind {
            Some(k) => {
                let t = self.with_kind(a_ty, k);
                let conv = |id: Id| {
                    let e = self.operand(id);
                    let st = self.type_of(id);
                    if self.with_kind(st, k) == self.ty_name(st) {
                        e
                    } else {
                        format!("{t}({e})")
                    }
                };
                (conv(inst.args[0]), conv(inst.args[1]))
            }
            None => (self.operand(inst.args[0]), self.operand(inst.args[1])),
        };
        if self.m.component_count(a_ty) > 1 {
            format!("{vec_fn}({a}, {b})")
        } else {
            format!("{a} {scalar_op} {b}")
        }
    }

    fn emit_inst(&mut self, inst: &Inst) -> Result<()> {
        let a = &inst.args;
        let id = inst.id.unwrap_or(0);
        let rt = inst.ty.unwrap_or(0);
        let o = |w: &Self, i: usize| w.operand(a[i]);
        match inst.op {
            OP_NOP | OP_LINE | OP_NO_LINE | OP_LOOP_MERGE | OP_SELECTION_MERGE => {}
            OP_UNDEF => {
                let z = self.zero(rt);
                self.assign(id, &z);
            }
            OP_VARIABLE => {
                // Function-scope variables are declared at the top of the function.
                if let Some(&init) = a.get(1) {
                    let s = format!("_{id} = {};", self.operand(init));
                    self.line(&s);
                }
            }
            OP_LOAD => {
                let ptr = self.operand(a[0]);
                if self.m.is_opaque(rt) {
                    self.expr.insert(id, ptr);
                } else {
                    self.assign(id, &ptr);
                }
            }
            OP_STORE => {
                let p = self.operand(a[0]);
                if p.starts_with("spv_unused_builtin") {
                    return Ok(());
                }
                if p == "gl_Position" {
                    self.writes_position = true;
                }
                let v = self.operand(a[1]);
                self.line(&format!("{p} = {v};"));
            }
            OP_COPY_MEMORY => {
                let (d, s) = (self.operand(a[0]), self.operand(a[1]));
                self.line(&format!("{d} = {s};"));
            }
            OP_ACCESS_CHAIN | OP_IN_BOUNDS_ACCESS_CHAIN => {
                let e = self.access_chain(a[0], &a[1..])?;
                if e.starts_with("gl_Position") {
                    self.writes_position = true;
                }
                self.expr.insert(id, e);
            }
            OP_SAMPLED_IMAGE => return Err(err("separate samplers (OpSampledImage)")),
            OP_IMAGE => {
                let e = self.operand(a[0]);
                self.expr.insert(id, e);
            }
            OP_COPY_OBJECT => {
                let v = o(self, 0);
                if self.m.is_opaque(rt) {
                    self.expr.insert(id, v);
                } else {
                    self.assign(id, &v);
                }
            }
            OP_COPY_LOGICAL => {
                let e = self.copy_logical(&self.operand(a[0]), self.type_of(a[0]), rt);
                self.assign(id, &e);
            }
            OP_COMPOSITE_CONSTRUCT => {
                let parts: Vec<String> = a.iter().map(|&x| self.operand(x)).collect();
                let e = format!("{}({})", self.ty_name(rt), parts.join(", "));
                self.assign(id, &e);
            }
            OP_COMPOSITE_EXTRACT => {
                let path = self.extract_path(self.type_of(a[0]), &a[1..])?;
                let e = format!("{}{path}", o(self, 0));
                self.assign(id, &e);
            }
            OP_COMPOSITE_INSERT => {
                let path = self.extract_path(rt, &a[2..])?;
                let s1 = format!("_{id} = {};", o(self, 1));
                let s2 = format!("_{id}{path} = {};", o(self, 0));
                self.line(&s1);
                self.line(&s2);
            }
            OP_VECTOR_EXTRACT_DYNAMIC => {
                let e = format!("{}[{}]", o(self, 0), o(self, 1));
                self.assign(id, &e);
            }
            OP_VECTOR_INSERT_DYNAMIC => {
                let s1 = format!("_{id} = {};", o(self, 0));
                let s2 = format!("_{id}[{}] = {};", o(self, 2), o(self, 1));
                self.line(&s1);
                self.line(&s2);
            }
            OP_VECTOR_SHUFFLE => {
                let (v1, v2) = (a[0], a[1]);
                let n1 = self.m.component_count(self.type_of(v1));
                let comps = &a[2..];
                let all_first = comps.iter().all(|&c| c < n1 || c == u32::MAX);
                let all_second = comps.iter().all(|&c| (c >= n1 && c != u32::MAX) || c == u32::MAX);
                let e = if all_first && comps.iter().all(|&c| c != u32::MAX) && n1 <= 4 {
                    let s: String = comps.iter().map(|&c| SWZ[c as usize]).collect();
                    format!("{}.{s}", self.operand(v1))
                } else if all_second && comps.iter().all(|&c| c != u32::MAX) {
                    let s: String = comps.iter().map(|&c| SWZ[(c - n1) as usize]).collect();
                    format!("{}.{s}", self.operand(v2))
                } else {
                    let elem = self.m.scalar_of(rt);
                    let parts: Vec<String> = comps
                        .iter()
                        .map(|&c| {
                            if c == u32::MAX {
                                self.zero(elem)
                            } else if c < n1 {
                                format!("{}.{}", self.operand(v1), SWZ[c as usize])
                            } else {
                                format!("{}.{}", self.operand(v2), SWZ[(c - n1) as usize])
                            }
                        })
                        .collect();
                    format!("{}({})", self.ty_name(rt), parts.join(", "))
                };
                self.assign(id, &e);
            }
            OP_TRANSPOSE => {
                let e = format!("transpose({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_CONVERT_F_TO_U | OP_CONVERT_F_TO_S | OP_CONVERT_S_TO_F | OP_CONVERT_U_TO_F | OP_U_CONVERT | OP_S_CONVERT => {
                let e = format!("{}({})", self.ty_name(rt), o(self, 0));
                self.assign(id, &e);
            }
            OP_F_CONVERT => {
                let v = o(self, 0);
                self.assign(id, &v);
            }
            OP_BITCAST => {
                let src = self.type_of(a[0]);
                let (sk, dk) = (self.kind(src), self.kind(rt));
                let v = o(self, 0);
                let e = match (sk, dk) {
                    (3, 1) => format!("floatBitsToInt({v})"),
                    (3, 2) => format!("floatBitsToUint({v})"),
                    (1, 3) => format!("intBitsToFloat({v})"),
                    (2, 3) => format!("uintBitsToFloat({v})"),
                    (x, y) if x == y => v,
                    _ => format!("{}({v})", self.ty_name(rt)),
                };
                self.assign(id, &e);
            }
            OP_S_NEGATE | OP_F_NEGATE => {
                let e = format!("-{}", self.as_kind(a[0], rt));
                self.assign(id, &e);
            }
            OP_NOT => {
                let e = format!("~{}", self.as_kind(a[0], rt));
                self.assign(id, &e);
            }
            OP_I_ADD | OP_F_ADD => {
                let e = self.bin(inst, "+");
                self.assign(id, &e);
            }
            OP_I_SUB | OP_F_SUB => {
                let e = self.bin(inst, "-");
                self.assign(id, &e);
            }
            OP_I_MUL | OP_F_MUL => {
                let e = self.bin(inst, "*");
                self.assign(id, &e);
            }
            OP_U_DIV | OP_S_DIV | OP_F_DIV => {
                let e = self.bin(inst, "/");
                self.assign(id, &e);
            }
            OP_U_MOD | OP_S_REM | OP_S_MOD => {
                let e = self.bin(inst, "%");
                self.assign(id, &e);
            }
            OP_F_MOD => {
                let e = format!("mod({}, {})", o(self, 0), o(self, 1));
                self.assign(id, &e);
            }
            OP_F_REM => {
                let (x, y) = (o(self, 0), o(self, 1));
                let e = format!("({x} - {y} * trunc({x} / {y}))");
                self.assign(id, &e);
            }
            OP_VECTOR_TIMES_SCALAR | OP_MATRIX_TIMES_SCALAR | OP_VECTOR_TIMES_MATRIX | OP_MATRIX_TIMES_VECTOR | OP_MATRIX_TIMES_MATRIX => {
                let e = format!("{} * {}", o(self, 0), o(self, 1));
                self.assign(id, &e);
            }
            OP_OUTER_PRODUCT => {
                let e = format!("outerProduct({}, {})", o(self, 0), o(self, 1));
                self.assign(id, &e);
            }
            OP_DOT => {
                let e = format!("dot({}, {})", o(self, 0), o(self, 1));
                self.assign(id, &e);
            }
            OP_ANY | OP_ALL => {
                let f = if inst.op == OP_ANY { "any" } else { "all" };
                let e = format!("{f}({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_IS_NAN | OP_IS_INF => {
                let f = if inst.op == OP_IS_NAN { "isnan" } else { "isinf" };
                let e = format!("{f}({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_LOGICAL_EQUAL => {
                let e = self.cmp(inst, "==", "equal", None);
                self.assign(id, &e);
            }
            OP_LOGICAL_NOT_EQUAL => {
                let e = self.cmp(inst, "!=", "notEqual", None);
                self.assign(id, &e);
            }
            OP_LOGICAL_OR | OP_LOGICAL_AND => {
                let opn = if inst.op == OP_LOGICAL_OR { "||" } else { "&&" };
                let n = self.m.component_count(rt);
                let e = if n == 1 {
                    format!("{} {opn} {}", o(self, 0), o(self, 1))
                } else {
                    let parts: Vec<String> = (0..n as usize).map(|k| format!("{}.{} {opn} {}.{}", o(self, 0), SWZ[k], o(self, 1), SWZ[k])).collect();
                    format!("bvec{n}({})", parts.join(", "))
                };
                self.assign(id, &e);
            }
            OP_LOGICAL_NOT => {
                let e = if self.m.component_count(rt) > 1 { format!("not({})", o(self, 0)) } else { format!("!{}", o(self, 0)) };
                self.assign(id, &e);
            }
            OP_SELECT => {
                let cty = self.type_of(a[0]);
                let n = self.m.component_count(cty);
                let e = if n == 1 {
                    format!("{} ? {} : {}", o(self, 0), o(self, 1), o(self, 2))
                } else if self.m.is_float(rt) {
                    format!("mix({}, {}, {})", o(self, 2), o(self, 1), o(self, 0))
                } else {
                    let parts: Vec<String> =
                        (0..n as usize).map(|k| format!("{}.{} ? {}.{} : {}.{}", o(self, 0), SWZ[k], o(self, 1), SWZ[k], o(self, 2), SWZ[k])).collect();
                    format!("{}({})", self.ty_name(rt), parts.join(", "))
                };
                self.assign(id, &e);
            }
            OP_I_EQUAL => {
                let k = if self.m.is_signed(self.type_of(a[0])) { "int" } else { "uint" };
                let e = self.cmp(inst, "==", "equal", Some(k));
                self.assign(id, &e);
            }
            OP_I_NOT_EQUAL => {
                let k = if self.m.is_signed(self.type_of(a[0])) { "int" } else { "uint" };
                let e = self.cmp(inst, "!=", "notEqual", Some(k));
                self.assign(id, &e);
            }
            OP_U_GREATER_THAN | OP_S_GREATER_THAN | OP_U_GREATER_THAN_EQUAL | OP_S_GREATER_THAN_EQUAL | OP_U_LESS_THAN | OP_S_LESS_THAN
            | OP_U_LESS_THAN_EQUAL | OP_S_LESS_THAN_EQUAL => {
                let signed = matches!(inst.op, OP_S_GREATER_THAN | OP_S_GREATER_THAN_EQUAL | OP_S_LESS_THAN | OP_S_LESS_THAN_EQUAL);
                let (sop, vf) = match inst.op {
                    OP_U_GREATER_THAN | OP_S_GREATER_THAN => (">", "greaterThan"),
                    OP_U_GREATER_THAN_EQUAL | OP_S_GREATER_THAN_EQUAL => (">=", "greaterThanEqual"),
                    OP_U_LESS_THAN | OP_S_LESS_THAN => ("<", "lessThan"),
                    _ => ("<=", "lessThanEqual"),
                };
                let e = self.cmp(inst, sop, vf, Some(if signed { "int" } else { "uint" }));
                self.assign(id, &e);
            }
            OP_F_ORD_EQUAL | OP_F_UNORD_EQUAL => {
                let e = self.cmp(inst, "==", "equal", None);
                self.assign(id, &e);
            }
            OP_F_ORD_NOT_EQUAL | OP_F_UNORD_NOT_EQUAL => {
                let e = self.cmp(inst, "!=", "notEqual", None);
                self.assign(id, &e);
            }
            OP_F_ORD_LESS_THAN | OP_F_UNORD_LESS_THAN => {
                let e = self.cmp(inst, "<", "lessThan", None);
                self.assign(id, &e);
            }
            OP_F_ORD_GREATER_THAN | OP_F_UNORD_GREATER_THAN => {
                let e = self.cmp(inst, ">", "greaterThan", None);
                self.assign(id, &e);
            }
            OP_F_ORD_LESS_THAN_EQUAL | OP_F_UNORD_LESS_THAN_EQUAL => {
                let e = self.cmp(inst, "<=", "lessThanEqual", None);
                self.assign(id, &e);
            }
            OP_F_ORD_GREATER_THAN_EQUAL | OP_F_UNORD_GREATER_THAN_EQUAL => {
                let e = self.cmp(inst, ">=", "greaterThanEqual", None);
                self.assign(id, &e);
            }
            OP_SHIFT_RIGHT_LOGICAL | OP_SHIFT_RIGHT_ARITHMETIC | OP_SHIFT_LEFT_LOGICAL => {
                let opn = if inst.op == OP_SHIFT_LEFT_LOGICAL { "<<" } else { ">>" };
                // Logical vs arithmetic shift follows the operand's signedness in GLSL.
                let base_kind = if inst.op == OP_SHIFT_RIGHT_LOGICAL {
                    "uint"
                } else if inst.op == OP_SHIFT_RIGHT_ARITHMETIC {
                    "int"
                } else {
                    self.scalar_name(self.m.scalar_of(rt))
                };
                let at = self.type_of(a[0]);
                let lhs = if self.with_kind(at, base_kind) == self.ty_name(at) { o(self, 0) } else { format!("{}({})", self.with_kind(at, base_kind), o(self, 0)) };
                let shifted = format!("({lhs} {opn} {})", o(self, 1));
                let e = if self.with_kind(rt, base_kind) == self.ty_name(rt) { shifted } else { format!("{}({shifted})", self.ty_name(rt)) };
                self.assign(id, &e);
            }
            OP_BITWISE_OR | OP_BITWISE_XOR | OP_BITWISE_AND => {
                let opn = match inst.op {
                    OP_BITWISE_OR => "|",
                    OP_BITWISE_XOR => "^",
                    _ => "&",
                };
                let e = self.bin(inst, opn);
                self.assign(id, &e);
            }
            OP_DPDX | OP_DPDX_FINE | OP_DPDX_COARSE => {
                let e = format!("dFdx({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_DPDY | OP_DPDY_FINE | OP_DPDY_COARSE => {
                let e = format!("dFdy({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_FWIDTH | OP_FWIDTH_FINE | OP_FWIDTH_COARSE => {
                let e = format!("fwidth({})", o(self, 0));
                self.assign(id, &e);
            }
            OP_EXT_INST => {
                let e = self.ext_inst(inst)?;
                if let Some(e) = e {
                    self.assign(id, &e);
                }
            }
            OP_IMAGE_SAMPLE_IMPLICIT_LOD
            | OP_IMAGE_SAMPLE_EXPLICIT_LOD
            | OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD
            | OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD
            | OP_IMAGE_SAMPLE_PROJ_IMPLICIT_LOD
            | OP_IMAGE_SAMPLE_PROJ_EXPLICIT_LOD
            | OP_IMAGE_SAMPLE_PROJ_DREF_IMPLICIT_LOD
            | OP_IMAGE_SAMPLE_PROJ_DREF_EXPLICIT_LOD
            | OP_IMAGE_FETCH
            | OP_IMAGE_GATHER
            | OP_IMAGE_QUERY_SIZE_LOD
            | OP_IMAGE_QUERY_SIZE
            | OP_IMAGE_QUERY_LOD => {
                let e = self.image_op(inst)?;
                self.assign(id, &e);
            }
            OP_IMAGE_QUERY_LEVELS => return Err(err("textureQueryLevels is not in GLSL ES 3.00")),
            OP_IMAGE_READ | OP_IMAGE_WRITE => return Err(err("storage images (no image load/store in WebGL2)")),
            OP_FUNCTION_CALL => return Err(err("function calls (all official shaders are inlined)")),
            OP_CONTROL_BARRIER | OP_MEMORY_BARRIER => return Err(err("barriers (compute only)")),
            op => return Err(err(format!("opcode {op}"))),
        }
        Ok(())
    }

    fn copy_logical(&self, src: &str, from: Id, to: Id) -> String {
        match (self.m.ty(from).clone(), self.m.ty(to).clone()) {
            (Type::Struct { members: fm }, Type::Struct { members: tm }) => {
                let parts: Vec<String> =
                    tm.iter().enumerate().map(|(i, &t)| self.copy_logical(&format!("{src}.{}", self.member_name(from, i as u32)), fm[i], t)).collect();
                format!("{}({})", self.ty_name(to), parts.join(", "))
            }
            (Type::Array { elem: fe, len }, Type::Array { elem: te, .. }) => {
                let n = self.m.const_u32(len).unwrap_or(1);
                let parts: Vec<String> = (0..n).map(|i| self.copy_logical(&format!("{src}[{i}]"), fe, te)).collect();
                format!("{}({})", self.ty_name(to), parts.join(", "))
            }
            _ => src.to_string(),
        }
    }

    fn ext_inst(&mut self, inst: &Inst) -> Result<Option<String>> {
        let a = &inst.args;
        let rt = inst.ty.unwrap();
        let op = a[1];
        let args: Vec<Id> = a[2..].to_vec();
        let p = |w: &Self, i: usize| w.operand(args[i]);
        let k = |w: &Self, i: usize| w.as_kind(args[i], rt);
        let f1 = |w: &Self, f: &str| format!("{f}({})", p(w, 0));
        Ok(Some(match op {
            1 => f1(self, "round"),
            2 => f1(self, "roundEven"),
            3 => f1(self, "trunc"),
            4 | 5 => format!("abs({})", k(self, 0)),
            6 | 7 => format!("sign({})", k(self, 0)),
            8 => f1(self, "floor"),
            9 => f1(self, "ceil"),
            10 => f1(self, "fract"),
            11 => f1(self, "radians"),
            12 => f1(self, "degrees"),
            13 => f1(self, "sin"),
            14 => f1(self, "cos"),
            15 => f1(self, "tan"),
            16 => f1(self, "asin"),
            17 => f1(self, "acos"),
            18 => f1(self, "atan"),
            19 => f1(self, "sinh"),
            20 => f1(self, "cosh"),
            21 => f1(self, "tanh"),
            22 => f1(self, "asinh"),
            23 => f1(self, "acosh"),
            24 => f1(self, "atanh"),
            25 => format!("atan({}, {})", p(self, 0), p(self, 1)),
            26 => format!("pow({}, {})", p(self, 0), p(self, 1)),
            27 => f1(self, "exp"),
            28 => f1(self, "log"),
            29 => f1(self, "exp2"),
            30 => f1(self, "log2"),
            31 => f1(self, "sqrt"),
            32 => f1(self, "inversesqrt"),
            33 => f1(self, "determinant"),
            34 => f1(self, "inverse"),
            35 => format!("modf({}, {})", p(self, 0), p(self, 1)),
            37 | 38 | 39 | 79 => format!("min({}, {})", k(self, 0), k(self, 1)),
            40 | 41 | 42 | 80 => format!("max({}, {})", k(self, 0), k(self, 1)),
            43 | 44 | 45 | 81 => format!("clamp({}, {}, {})", k(self, 0), k(self, 1), k(self, 2)),
            46 => format!("mix({}, {}, {})", p(self, 0), p(self, 1), p(self, 2)),
            48 => format!("step({}, {})", p(self, 0), p(self, 1)),
            49 => format!("smoothstep({}, {}, {})", p(self, 0), p(self, 1), p(self, 2)),
            50 => format!("(({}) * ({}) + ({}))", p(self, 0), p(self, 1), p(self, 2)),
            53 => format!("({} * exp2(float({})))", p(self, 0), p(self, 1)),
            54 => {
                self.helpers.insert("packSnorm4x8");
                format!("spvPackSnorm4x8({})", p(self, 0))
            }
            55 => {
                self.helpers.insert("packUnorm4x8");
                format!("spvPackUnorm4x8({})", p(self, 0))
            }
            56 => f1(self, "packSnorm2x16"),
            57 => f1(self, "packUnorm2x16"),
            58 => f1(self, "packHalf2x16"),
            60 => f1(self, "unpackSnorm2x16"),
            61 => f1(self, "unpackUnorm2x16"),
            62 => f1(self, "unpackHalf2x16"),
            63 => {
                self.helpers.insert("unpackSnorm4x8");
                format!("spvUnpackSnorm4x8({})", p(self, 0))
            }
            64 => {
                self.helpers.insert("unpackUnorm4x8");
                format!("spvUnpackUnorm4x8({})", p(self, 0))
            }
            66 => f1(self, "length"),
            67 => format!("distance({}, {})", p(self, 0), p(self, 1)),
            68 => format!("cross({}, {})", p(self, 0), p(self, 1)),
            69 => f1(self, "normalize"),
            70 => format!("faceforward({}, {}, {})", p(self, 0), p(self, 1), p(self, 2)),
            71 => format!("reflect({}, {})", p(self, 0), p(self, 1)),
            72 => format!("refract({}, {}, {})", p(self, 0), p(self, 1), p(self, 2)),
            73..=75 => {
                self.helpers.insert("findMSB");
                let f = if op == 73 { "spvFindLSB" } else { "spvFindMSB" };
                format!("{}({f}({}))", self.ty_name(rt), self.as_kind_named(args[0], "uint"))
            }
            x => return Err(err(format!("GLSL.std.450 instruction {x}"))),
        }))
    }

    fn as_kind_named(&self, id: Id, kind: &str) -> String {
        let t = self.type_of(id);
        let want = self.with_kind(t, kind);
        if want == self.ty_name(t) {
            self.operand(id)
        } else {
            format!("{want}({})", self.operand(id))
        }
    }

    fn image_op(&mut self, inst: &Inst) -> Result<String> {
        let a = &inst.args;
        let s = self.operand(a[0]);
        let sty = self.type_of(a[0]);
        let img = match self.m.ty(sty) {
            Type::SampledImage { image } => *image,
            _ => sty,
        };
        let (dim, arrayed) = match self.m.ty(img) {
            Type::Image { dim, arrayed, .. } => (*dim, *arrayed != 0),
            _ => (DIM_2D, false),
        };
        let coord_n = match dim {
            DIM_3D | DIM_CUBE => 3,
            _ => 2,
        } + arrayed as u32;
        let rt = inst.ty.unwrap();
        match inst.op {
            OP_IMAGE_QUERY_SIZE_LOD | OP_IMAGE_QUERY_SIZE => {
                let lod = if inst.op == OP_IMAGE_QUERY_SIZE_LOD { self.as_kind_named(a[1], "int") } else { "0".into() };
                let e = format!("textureSize({s}, {lod})");
                return Ok(if self.kind(rt) == 2 { format!("{}({e})", self.ty_name(rt)) } else { e });
            }
            OP_IMAGE_QUERY_LOD => return Ok(format!("vec2(0.0)")),
            OP_IMAGE_FETCH => {
                let c = self.as_kind_named(a[1], "int");
                let (mask, ops) = (a.get(2).copied().unwrap_or(0), &a[3.min(a.len())..]);
                let mut it = ops.iter();
                let lod = if mask & IMOP_LOD != 0 { self.as_kind_named(*it.next().unwrap(), "int") } else { "0".into() };
                if mask & IMOP_CONST_OFFSET != 0 {
                    let off = self.operand(*it.next().unwrap());
                    return Ok(format!("texelFetchOffset({s}, {c}, {lod}, {off})"));
                }
                return Ok(format!("texelFetch({s}, {c}, {lod})"));
            }
            OP_IMAGE_GATHER => {
                self.helpers.insert("gather");
                let comp = self.m.const_u32(a[2]).unwrap_or(0);
                // Optional image operands: ConstOffset / Offset shift the 2×2 footprint.
                let mask = a.get(3).copied().unwrap_or(0);
                if mask & !(IMOP_CONST_OFFSET | IMOP_OFFSET) != 0 {
                    return Err(err("gather image operands other than ConstOffset/Offset"));
                }
                let off = if mask & (IMOP_CONST_OFFSET | IMOP_OFFSET) != 0 { self.as_kind_named(a[4], "int") } else { "ivec2(0)".into() };
                return Ok(format!("spvGather({s}, {}, {comp}, {off})", self.operand(a[1])));
            }
            _ => {}
        }
        let dref = matches!(inst.op, OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD | OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD | OP_IMAGE_SAMPLE_PROJ_DREF_IMPLICIT_LOD | OP_IMAGE_SAMPLE_PROJ_DREF_EXPLICIT_LOD);
        let proj = matches!(inst.op, OP_IMAGE_SAMPLE_PROJ_IMPLICIT_LOD | OP_IMAGE_SAMPLE_PROJ_EXPLICIT_LOD | OP_IMAGE_SAMPLE_PROJ_DREF_IMPLICIT_LOD | OP_IMAGE_SAMPLE_PROJ_DREF_EXPLICIT_LOD);
        let mut coord = self.operand(a[1]);
        let cn = self.m.component_count(self.type_of(a[1]));
        let mut i = 2;
        if dref {
            let d = self.operand(a[2]);
            i = 3;
            let n = coord_n + 1 + proj as u32;
            let base: String = if cn > coord_n + proj as u32 { format!("{coord}.{}", &"xyzw"[..(coord_n + proj as u32) as usize]) } else { coord.clone() };
            coord = format!("vec{n}({base}, {d})");
        } else if cn > coord_n + proj as u32 {
            coord = format!("{coord}.{}", &"xyzw"[..(coord_n + proj as u32) as usize]);
        }
        let mask = a.get(i).copied().unwrap_or(0);
        let mut ops = a.get(i + 1..).unwrap_or(&[]).iter();
        let mut bias = None;
        let mut lod = None;
        let mut grad = None;
        let mut offset = None;
        if mask & IMOP_BIAS != 0 {
            bias = Some(self.operand(*ops.next().unwrap()));
        }
        if mask & IMOP_LOD != 0 {
            lod = Some(self.operand(*ops.next().unwrap()));
        }
        if mask & IMOP_GRAD != 0 {
            let dx = self.operand(*ops.next().unwrap());
            let dy = self.operand(*ops.next().unwrap());
            grad = Some((dx, dy));
        }
        if mask & IMOP_CONST_OFFSET != 0 {
            offset = Some(self.operand(*ops.next().unwrap()));
        }
        if mask & (IMOP_OFFSET | IMOP_CONST_OFFSETS | IMOP_SAMPLE | IMOP_MIN_LOD) != 0 {
            return Err(err("image operands Offset/ConstOffsets/Sample/MinLod"));
        }
        let pj = if proj { "Proj" } else { "" };
        Ok(match (lod, grad, offset) {
            (Some(l), _, None) => format!("texture{pj}Lod({s}, {coord}, {l})"),
            (Some(l), _, Some(o)) => format!("texture{pj}LodOffset({s}, {coord}, {l}, {o})"),
            (None, Some((dx, dy)), None) => format!("texture{pj}Grad({s}, {coord}, {dx}, {dy})"),
            (None, Some((dx, dy)), Some(o)) => format!("texture{pj}GradOffset({s}, {coord}, {dx}, {dy}, {o})"),
            (None, None, Some(o)) => match bias {
                Some(b) => format!("texture{pj}Offset({s}, {coord}, {o}, {b})"),
                None => format!("texture{pj}Offset({s}, {coord}, {o})"),
            },
            (None, None, None) => match bias {
                Some(b) => format!("texture{pj}({s}, {coord}, {b})"),
                None => format!("texture{pj}({s}, {coord})"),
            },
        })
    }

    // ---------------------------------------------------------- control flow

    fn block(&self, label: Id) -> &'a Block {
        let f = self.func.unwrap();
        f.block(label)
    }

    fn phi_copies(&mut self, from: Id, to: Id) {
        let target = self.block(to);
        let mut copies: Vec<(Id, Id)> = Vec::new();
        for phi in &target.phis {
            let pairs = &phi.args;
            for c in pairs.chunks_exact(2) {
                if c[1] == from {
                    copies.push((phi.id.unwrap(), c[0]));
                }
            }
        }
        if copies.is_empty() {
            return;
        }
        let dsts: HashSet<Id> = copies.iter().map(|c| c.0).collect();
        let conflict = copies.len() > 1 && copies.iter().any(|c| dsts.contains(&c.1));
        if conflict {
            for (d, s) in &copies {
                let line = format!("{} = {};", self.decl(self.type_of(*d), &format!("_{d}_next")), self.operand(*s));
                self.line(&line);
            }
            for (d, _) in &copies {
                self.line(&format!("_{d} = _{d}_next;"));
            }
        } else {
            for (d, s) in &copies {
                let line = format!("_{d} = {};", self.operand(*s));
                self.line(&line);
            }
        }
    }

    fn body(&mut self, b: &Block) -> Result<()> {
        for inst in &b.body {
            self.emit_inst(inst)?;
        }
        Ok(())
    }

    /// Emit the jump `from → to`; returns `Some(next)` when control simply falls through to `next`.
    fn jump(&mut self, from: Id, to: Id) -> Result<Option<Id>> {
        if let Some(lp) = self.loops.last() {
            let (header, merge, cont) = (lp.header, lp.merge, lp.cont);
            if to == merge {
                self.phi_copies(from, to);
                self.line("break;");
                return Ok(None);
            }
            if to == header {
                self.phi_copies(from, to);
                self.line("continue;");
                return Ok(None);
            }
            if to == cont {
                self.phi_copies(from, to);
                self.emit_continue_construct(cont, header, merge)?;
                return Ok(None);
            }
        }
        if self.loops.iter().rev().skip(1).any(|l| l.merge == to || l.cont == to) {
            return Err(err("branch to an outer loop (labelled break/continue)"));
        }
        self.phi_copies(from, to);
        Ok(Some(to))
    }

    fn emit_continue_construct(&mut self, cont: Id, header: Id, merge: Id) -> Result<()> {
        let b = self.block(cont);
        self.body(b)?;
        match b.term.op {
            OP_BRANCH if b.term.args[0] == header => {
                self.phi_copies(cont, header);
                self.line("continue;");
            }
            OP_BRANCH_CONDITIONAL => {
                let (c, t, f) = (b.term.args[0], b.term.args[1], b.term.args[2]);
                let cond = self.operand(c);
                let (back, exit, negate) = if t == header && f == merge {
                    (t, f, false)
                } else if f == header && t == merge {
                    (f, t, true)
                } else {
                    return Err(err("complex continue construct"));
                };
                self.line(&format!("if ({}{cond}) {{", if negate { "!" } else { "" }));
                self.indent += 1;
                self.phi_copies(cont, back);
                self.line("continue;");
                self.indent -= 1;
                self.line("}");
                self.phi_copies(cont, exit);
                self.line("break;");
            }
            _ => return Err(err("complex continue construct")),
        }
        Ok(())
    }

    /// Edge inside a selection: stop at `merge`.
    fn edge(&mut self, from: Id, to: Id, merge: Id) -> Result<()> {
        if to == merge {
            self.phi_copies(from, to);
            return Ok(());
        }
        if let Some(next) = self.jump(from, to)? {
            self.seq(next, Some(merge))?;
        }
        Ok(())
    }

    fn is_special(&self, to: Id) -> bool {
        self.loops.last().map(|l| to == l.merge || to == l.header || to == l.cont).unwrap_or(false)
    }

    /// Emit blocks starting at `label` until reaching `stop`.
    fn seq(&mut self, label: Id, stop: Option<Id>) -> Result<()> {
        let mut cur = label;
        let mut guard = 0;
        loop {
            guard += 1;
            if guard > 100_000 {
                return Err(err("control flow did not converge"));
            }
            if Some(cur) == stop {
                return Ok(());
            }
            // Falling into the innermost loop's merge/continue/header (phi copies were
            // already emitted on the incoming edge): leave or continue the loop.
            if let Some(lp) = self.loops.last() {
                let (header, merge, cont) = (lp.header, lp.merge, lp.cont);
                if cur == merge {
                    self.line("break;");
                    return Ok(());
                }
                if cur == header {
                    self.line("continue;");
                    return Ok(());
                }
                if cur == cont {
                    self.emit_continue_construct(cont, header, merge)?;
                    return Ok(());
                }
            }
            let b = self.block(cur);
            if let Some(Merge::Loop { merge, cont }) = b.merge {
                self.line("for (;;) {");
                self.indent += 1;
                self.loops.push(LoopCtx { header: cur, merge, cont });
                self.body(b)?;
                if let Some(next) = self.term(b)? {
                    self.seq(next, None)?;
                }
                self.loops.pop();
                self.indent -= 1;
                self.line("}");
                cur = merge;
                continue;
            }
            self.body(b)?;
            match self.term(b)? {
                Some(n) => cur = n,
                None => return Ok(()),
            }
        }
    }

    fn term(&mut self, b: &Block) -> Result<Option<Id>> {
        let t = &b.term;
        match t.op {
            OP_BRANCH => self.jump(b.label, t.args[0]),
            OP_BRANCH_CONDITIONAL => {
                let (c, tt, ff) = (t.args[0], t.args[1], t.args[2]);
                let cond = self.operand(c);
                if let Some(Merge::Selection { merge }) = b.merge {
                    self.line(&format!("if ({cond}) {{"));
                    self.indent += 1;
                    self.edge(b.label, tt, merge)?;
                    self.indent -= 1;
                    if ff != merge || self.block(merge).phis.iter().any(|p| p.args.chunks_exact(2).any(|x| x[1] == b.label)) {
                        self.line("} else {");
                        self.indent += 1;
                        self.edge(b.label, ff, merge)?;
                        self.indent -= 1;
                    }
                    self.line("}");
                    return Ok(Some(merge));
                }
                // No selection merge: one side must leave/continue the loop.
                let (ts, fs) = (self.is_special(tt), self.is_special(ff));
                if ts && !fs {
                    self.line(&format!("if ({cond}) {{"));
                    self.indent += 1;
                    self.jump(b.label, tt)?;
                    self.indent -= 1;
                    self.line("}");
                    self.jump(b.label, ff)
                } else if fs && !ts {
                    self.line(&format!("if (!({cond})) {{"));
                    self.indent += 1;
                    self.jump(b.label, ff)?;
                    self.indent -= 1;
                    self.line("}");
                    self.jump(b.label, tt)
                } else if ts && fs {
                    self.line(&format!("if ({cond}) {{"));
                    self.indent += 1;
                    self.jump(b.label, tt)?;
                    self.indent -= 1;
                    self.line("} else {");
                    self.indent += 1;
                    self.jump(b.label, ff)?;
                    self.indent -= 1;
                    self.line("}");
                    Ok(None)
                } else {
                    Err(err("unstructured conditional branch"))
                }
            }
            OP_SWITCH => {
                let Some(Merge::Selection { merge }) = b.merge else { return Err(err("switch without merge")) };
                let sel = self.operand(t.args[0]);
                let default = t.args[1];
                let mut groups: Vec<(Id, Vec<u32>)> = Vec::new();
                for c in t.args[2..].chunks_exact(2) {
                    match groups.iter_mut().find(|g| g.0 == c[1]) {
                        Some(g) => g.1.push(c[0]),
                        None => groups.push((c[1], vec![c[0]])),
                    }
                }
                let sty = self.type_of(t.args[0]);
                let lit = |v: u32| if self.m.is_signed(sty) { format!("{}", v as i32) } else { format!("{v}u") };
                let mut first = true;
                for (target, lits) in &groups {
                    let cond: Vec<String> = lits.iter().map(|&v| format!("{sel} == {}", lit(v))).collect();
                    self.line(&format!("{}if ({}) {{", if first { "" } else { "} else " }, cond.join(" || ")));
                    first = false;
                    self.indent += 1;
                    self.edge(b.label, *target, merge)?;
                    self.indent -= 1;
                }
                if first {
                    self.edge(b.label, default, merge)?;
                } else {
                    self.line("} else {");
                    self.indent += 1;
                    self.edge(b.label, default, merge)?;
                    self.indent -= 1;
                    self.line("}");
                }
                Ok(Some(merge))
            }
            OP_RETURN => {
                self.line("return;");
                Ok(None)
            }
            OP_RETURN_VALUE => {
                let v = self.operand(t.args[0]);
                self.line(&format!("return {v};"));
                Ok(None)
            }
            OP_KILL | OP_TERMINATE_INVOCATION => {
                self.line("discard;");
                Ok(None)
            }
            OP_UNREACHABLE => Ok(None),
            op => Err(err(format!("terminator {op}"))),
        }
    }
}

fn half_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s << 31
        } else {
            let mut e = -14;
            let mut m = m;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            (s << 31) | (((e + 127) as u32) << 23) | ((m & 0x3ff) << 13)
        }
    } else if e == 31 {
        (s << 31) | 0x7f80_0000 | (m << 13)
    } else {
        (s << 31) | (((e - 15 + 127) as u32) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

// ------------------------------------------------------------------ std140

fn std140_align_size(m: &Module, ty: Id, row_major: bool) -> (u32, u32) {
    match m.ty(ty) {
        Type::Bool | Type::Int { .. } | Type::Float { .. } => (4, 4),
        Type::Vector { n, .. } => match n {
            2 => (8, 8),
            3 => (16, 12),
            _ => (16, 16),
        },
        Type::Matrix { col, n } => {
            let rows = m.component_count(*col);
            let count = if row_major { rows } else { *n };
            (16, 16 * count)
        }
        Type::Array { elem, len } => {
            let (a, s) = std140_align_size(m, *elem, row_major);
            let stride = s.max(a).div_ceil(16) * 16;
            (16.max(a), stride * m.const_u32(*len).unwrap_or(1))
        }
        Type::Struct { members } => {
            let mut off: u32 = 0;
            let mut al: u32 = 16;
            for &t in members {
                let (a, s) = std140_align_size(m, t, false);
                off = off.div_ceil(a) * a + s;
                al = al.max(a);
            }
            (al, off.div_ceil(16) * 16)
        }
        _ => (4, 4),
    }
}

// ------------------------------------------------------------------ stage translation

const HELPERS: &[(&str, &str)] = &[
    ("packUnorm4x8", "uint spvPackUnorm4x8(vec4 v) { uvec4 u = uvec4(round(clamp(v, 0.0, 1.0) * 255.0)); return u.x | (u.y << 8) | (u.z << 16) | (u.w << 24); }"),
    ("unpackUnorm4x8", "vec4 spvUnpackUnorm4x8(uint p) { return vec4(uvec4(p, p >> 8, p >> 16, p >> 24) & 255u) / 255.0; }"),
    ("packSnorm4x8", "uint spvPackSnorm4x8(vec4 v) { ivec4 i = ivec4(round(clamp(v, -1.0, 1.0) * 127.0)) & 255; return uint(i.x | (i.y << 8) | (i.z << 16) | (i.w << 24)); }"),
    ("unpackSnorm4x8", "vec4 spvUnpackSnorm4x8(uint p) { ivec4 i = ivec4(int(p << 24) >> 24, int(p << 16) >> 24, int(p << 8) >> 24, int(p) >> 24); return clamp(vec4(i) / 127.0, -1.0, 1.0); }"),
    ("findMSB", "int spvFindMSB(uint v) { if (v == 0u) return -1; int r = 0; for (int i = 31; i >= 0; --i) { if ((v >> uint(i)) != 0u) { r = i; break; } } return r; }\nint spvFindLSB(uint v) { if (v == 0u) return -1; int r = 0; for (int i = 0; i < 32; ++i) { if (((v >> uint(i)) & 1u) != 0u) { r = i; break; } } return r; }"),
    ("gather", "vec4 spvGather(sampler2D s, vec2 uv, int c, ivec2 o) { vec2 sz = vec2(textureSize(s, 0)); vec2 p = uv * sz - 0.5; ivec2 i = ivec2(floor(p)) + o; ivec2 m = ivec2(sz) - 1; vec4 a = texelFetch(s, clamp(i + ivec2(0, 1), ivec2(0), m), 0); vec4 b = texelFetch(s, clamp(i + ivec2(1, 1), ivec2(0), m), 0); vec4 d = texelFetch(s, clamp(i + ivec2(1, 0), ivec2(0), m), 0); vec4 e = texelFetch(s, clamp(i, ivec2(0), m), 0); return vec4(a[c], b[c], d[c], e[c]); }"),
];

pub fn translate_stage(m: &Module, opts: &StageOptions) -> Result<StageOutput> {
    let model = match opts.stage {
        Stage::Vertex => EXEC_VERTEX,
        Stage::Fragment => EXEC_FRAGMENT,
    };
    let ep = m.entry(model).ok_or_else(|| err("no entry point for stage"))?;
    if m.functions.len() != 1 {
        return Err(err(format!("{} functions (only fully inlined shaders are supported)", m.functions.len())));
    }
    let func = m.function(ep.func).ok_or_else(|| err("entry function missing"))?;
    let tag = opts.stage.tag();
    let mut w = Writer::bare(m);
    w.stage = opts.stage;
    w.func = Some(func);

    let mut decls = String::new();
    let mut ubos = Vec::new();
    let mut samplers = Vec::new();
    let mut attribs = Vec::new();
    let mut frag_outputs = Vec::new();
    let mut struct_order: Vec<Id> = Vec::new();

    // Struct member names for UBO blocks from .ref.
    let refl = opts.refl;
    for g in &m.globals {
        let ty = m.pointee(g.ptr_ty);
        match g.storage {
            SC_UNIFORM | SC_STORAGE_BUFFER => {
                if g.storage == SC_STORAGE_BUFFER || m.has_decoration(ty, DEC_BUFFER_BLOCK) {
                    return Err(err("storage buffers (no SSBO in WebGL2)"));
                }
                let set = m.decoration(g.id, DEC_DESCRIPTOR_SET).and_then(|a| a.first().copied()).unwrap_or(0);
                let binding = m.decoration(g.id, DEC_BINDING).and_then(|a| a.first().copied()).unwrap_or(0);
                let ref_ubo = refl.and_then(|r| r.ubo_at_binding(binding));
                let ref_name = ref_ubo.map(|u| u.name.clone()).unwrap_or_else(|| format!("Block{binding}"));
                let ref_block = refl.and_then(|r| r.block(&ref_name));
                let Type::Struct { members } = m.ty(ty).clone() else { return Err(err("uniform that is not a block")) };
                let mut names = Vec::new();
                let mut used = HashSet::new();
                let mut member_info = Vec::new();
                for (i, _) in members.iter().enumerate() {
                    let off = m.member_decoration(ty, i as u32, DEC_OFFSET).and_then(|a| a.first().copied()).unwrap_or(0);
                    let mut n = ref_block.and_then(|b| b.members.iter().find(|x| x.offset == off)).map(|x| sanitize(&x.name)).unwrap_or_else(|| format!("m{i}"));
                    while !used.insert(n.clone()) {
                        n.push('_');
                    }
                    member_info.push((ref_block.and_then(|b| b.members.iter().find(|x| x.offset == off)).map(|x| x.name.clone()).unwrap_or(n.clone()), off));
                    names.push(n);
                }
                w.member_names.insert(ty, names);
                let block = format!("{}_{tag}{binding}", sanitize(&ref_name));
                let inst = format!("ub_{tag}{binding}");
                w.expr.insert(g.id, inst.clone());
                let size = std140_align_size(m, ty, false).1;
                ubos.push(UboBinding { block, ref_name, set, binding, size, members: member_info });
            }
            SC_UNIFORM_CONSTANT => {
                if !m.is_opaque(ty) {
                    return Err(err("non-opaque uniform constant"));
                }
                let set = m.decoration(g.id, DEC_DESCRIPTOR_SET).and_then(|a| a.first().copied()).unwrap_or(0);
                let binding = m.decoration(g.id, DEC_BINDING).and_then(|a| a.first().copied()).unwrap_or(0);
                if matches!(m.ty(ty), Type::Image { .. }) {
                    return Err(err("separate image without sampler"));
                }
                let name = refl
                    .and_then(|r| r.samplers.iter().find(|s| s.binding as u32 == binding))
                    .map(|s| sanitize(&s.name))
                    .unwrap_or_else(|| format!("s{set}_{binding}"));
                w.expr.insert(g.id, name.clone());
                samplers.push(SamplerBinding { name, set, binding, kind: w.sampler_name(ty) });
            }
            SC_INPUT | SC_OUTPUT => {
                if let Type::Struct { members } = m.ty(ty) {
                    if (0..members.len()).any(|i| m.member_decoration(ty, i as u32, DEC_BUILTIN).is_some()) {
                        w.builtin_blocks.insert(ty);
                        w.builtin_vars.insert(g.id);
                        w.expr.insert(g.id, "spv_builtin_block".into());
                        continue;
                    }
                }
                if let Some(bi) = m.decoration(g.id, DEC_BUILTIN).and_then(|a| a.first().copied()) {
                    let name = match bi {
                        BI_POSITION => "gl_Position",
                        BI_POINT_SIZE => "gl_PointSize",
                        BI_FRAG_COORD => "gl_FragCoord",
                        BI_FRONT_FACING => "gl_FrontFacing",
                        BI_FRAG_DEPTH => "gl_FragDepth",
                        BI_POINT_COORD => "gl_PointCoord",
                        BI_VERTEX_INDEX | BI_VERTEX_ID => "gl_VertexID",
                        BI_INSTANCE_INDEX | BI_INSTANCE_ID => "gl_InstanceID",
                        x => return Err(err(format!("builtin {x}"))),
                    };
                    w.expr.insert(g.id, name.into());
                    continue;
                }
                let loc = m.decoration(g.id, DEC_LOCATION).and_then(|a| a.first().copied()).ok_or_else(|| err("interface variable without location"))?;
                let comps = m.component_count(ty);
                match (opts.stage, g.storage) {
                    (Stage::Vertex, SC_INPUT) => {
                        let ri = refl.and_then(|r| r.inputs.iter().find(|i| i.location as u32 == loc));
                        let name = ri.map(|i| sanitize(&i.name)).unwrap_or_else(|| format!("a_loc{loc}"));
                        let _ = writeln!(decls, "layout(location = {loc}) in {};", w.decl(ty, &name));
                        w.expr.insert(g.id, name.clone());
                        attribs.push(AttribBinding { location: loc, name, semantic: ri.map(|i| i.semantic).unwrap_or(0), comps, is_int: m.is_int(ty) });
                    }
                    (Stage::Vertex, SC_OUTPUT) => {
                        w.expr.insert(g.id, format!("v_loc{loc}"));
                    }
                    (Stage::Fragment, SC_INPUT) => {
                        let v = opts.varyings.get(&loc).ok_or_else(|| err(format!("varying {loc} not linked")))?;
                        let e = if comps < v.comps {
                            format!("v_loc{loc}.{}", &"xyzw"[..comps as usize])
                        } else if comps > v.comps {
                            // The vertex stage writes fewer components; the rest read as 0.
                            let pad = vec!["0.0"; (comps - v.comps) as usize].join(", ");
                            format!("{}(v_loc{loc}, {pad})", w.ty_name(ty))
                        } else {
                            format!("v_loc{loc}")
                        };
                        w.expr.insert(g.id, e);
                    }
                    (Stage::Fragment, SC_OUTPUT) => {
                        let name = format!("o_frag{loc}");
                        let _ = writeln!(decls, "layout(location = {loc}) out {};", w.decl(ty, &name));
                        w.expr.insert(g.id, name);
                        frag_outputs.push(loc);
                    }
                    _ => {}
                }
            }
            SC_PRIVATE | SC_WORKGROUP => {
                if g.storage == SC_WORKGROUP {
                    return Err(err("workgroup memory"));
                }
                let name = format!("g_{}", g.id);
                w.expr.insert(g.id, name);
            }
            SC_PUSH_CONSTANT => return Err(err("push constants")),
            _ => {}
        }
    }

    // Varyings (identical declarations on both sides).
    let mut vary_decls = String::new();
    for (loc, v) in &opts.varyings {
        let q = format!("{}{}", if v.flat { "flat " } else { "" }, if v.centroid { "centroid " } else { "" });
        let dir = if opts.stage == Stage::Vertex { "out" } else { "in" };
        let _ = writeln!(vary_decls, "{q}{dir} {} v_loc{loc};", v.ty);
    }

    // Struct declarations in dependency order.
    fn collect(m: &Module, ty: Id, out: &mut Vec<Id>, builtin: &HashSet<Id>) {
        match m.ty(ty) {
            Type::Struct { members } => {
                for &t in members {
                    collect(m, t, out, builtin);
                }
                if !out.contains(&ty) && !builtin.contains(&ty) {
                    out.push(ty);
                }
            }
            Type::Array { elem, .. } | Type::RuntimeArray { elem } => collect(m, *elem, out, builtin),
            Type::Pointer { pointee, .. } => collect(m, *pointee, out, builtin),
            _ => {}
        }
    }
    let block_types: HashSet<Id> = m.globals.iter().filter(|g| g.storage == SC_UNIFORM).map(|g| m.pointee(g.ptr_ty)).collect();
    for g in &m.globals {
        collect(m, g.ptr_ty, &mut struct_order, &w.builtin_blocks);
    }
    for (&id, &t) in &m.result_types {
        let _ = id;
        collect(m, t, &mut struct_order, &w.builtin_blocks);
    }
    let mut struct_decls = String::new();
    for &st in &struct_order {
        if block_types.contains(&st) {
            continue;
        }
        let Type::Struct { members } = m.ty(st).clone() else { continue };
        let _ = writeln!(struct_decls, "struct S{st} {{");
        for (i, &t) in members.iter().enumerate() {
            let _ = writeln!(struct_decls, "    {};", w.decl(t, &w.member_name(st, i as u32)));
        }
        let _ = writeln!(struct_decls, "}};");
    }

    // Uniform blocks with explicit std140 padding to match SPIR-V offsets.
    let mut block_decls = String::new();
    for g in &m.globals {
        if g.storage != SC_UNIFORM {
            continue;
        }
        let ty = m.pointee(g.ptr_ty);
        let binding = m.decoration(g.id, DEC_BINDING).and_then(|a| a.first().copied()).unwrap_or(0);
        let ub = ubos.iter().find(|u| u.binding == binding).unwrap();
        let Type::Struct { members } = m.ty(ty).clone() else { continue };
        let _ = writeln!(block_decls, "layout(std140) uniform {} {{", ub.block);
        let mut cur = 0u32;
        let mut pad = 0;
        for (i, &t) in members.iter().enumerate() {
            let off = m.member_decoration(ty, i as u32, DEC_OFFSET).and_then(|a| a.first().copied()).unwrap_or(cur);
            let row_major = m.member_decoration(ty, i as u32, DEC_ROW_MAJOR).is_some();
            let (al, sz) = std140_align_size(m, t, row_major);
            let natural = cur.div_ceil(al) * al;
            if off < natural {
                return Err(err(format!("uniform member at offset {off} is not std140-compatible (natural {natural})")));
            }
            while cur < off {
                // Pad with floats until the next member lands at its SPIR-V offset.
                let next_natural = cur.div_ceil(al) * al;
                if next_natural == off {
                    break;
                }
                let _ = writeln!(block_decls, "    float _pad{pad};");
                pad += 1;
                cur += 4;
            }
            let q = if row_major { "layout(row_major) " } else { "" };
            let _ = writeln!(block_decls, "    {q}{};", w.decl(t, &w.member_name(ty, i as u32)));
            cur = off + sz;
        }
        let inst = w.expr[&g.id].clone();
        let _ = writeln!(block_decls, "}} {inst};");
    }

    let mut sampler_decls = String::new();
    let mut seen = HashSet::new();
    for s in &samplers {
        if seen.insert(s.name.clone()) {
            let _ = writeln!(sampler_decls, "uniform highp {} {};", s.kind, s.name);
        }
    }
    let mut private_decls = String::new();
    for g in &m.globals {
        if g.storage == SC_PRIVATE {
            let ty = m.pointee(g.ptr_ty);
            let init = g.init.map(|i| format!(" = {}", w.operand(i))).unwrap_or_default();
            let _ = writeln!(private_decls, "{}{init};", w.decl(ty, &format!("g_{}", g.id)));
        }
    }

    // Function body.
    let mut temps = String::new();
    let mut declared = HashSet::new();
    for b in &func.blocks {
        for inst in b.phis.iter().chain(b.body.iter()) {
            let Some(id) = inst.id else { continue };
            if inst.op == OP_VARIABLE {
                let ty = m.pointee(inst.ty.unwrap());
                if declared.insert(id) {
                    let _ = writeln!(temps, "    {};", w.decl(ty, &format!("_{id}")));
                }
                w.expr.insert(id, format!("_{id}"));
                continue;
            }
            if w.needs_temp(inst) && declared.insert(id) {
                let _ = writeln!(temps, "    {};", w.decl(inst.ty.unwrap(), &format!("_{id}")));
            }
        }
    }
    w.indent = 1;
    if opts.stage == Stage::Vertex {
        // Locations the fragment stage reads but this stage never writes.
        let written: HashSet<u32> = m
            .globals
            .iter()
            .filter(|g| g.storage == SC_OUTPUT)
            .filter_map(|g| m.decoration(g.id, DEC_LOCATION).and_then(|a| a.first().copied()))
            .collect();
        for (loc, v) in &opts.varyings {
            if !written.contains(loc) {
                let z = format!("v_loc{loc} = {}(0);", v.ty);
                w.line(&z);
            }
        }
    }
    w.seq(func.blocks[0].label, None)?;
    let body = std::mem::take(&mut w.out);

    let mut src = String::new();
    src.push_str("#version 300 es\n");
    src.push_str("precision highp float;\nprecision highp int;\n");
    for t in ["sampler2D", "sampler3D", "samplerCube", "sampler2DArray", "sampler2DShadow", "samplerCubeShadow", "sampler2DArrayShadow", "isampler2D", "usampler2D", "isampler3D", "usampler3D"] {
        let _ = writeln!(src, "precision highp {t};");
    }
    let _ = writeln!(src, "// Machine-translated from official SPIR-V by sky-spirv. Do not edit.");
    src.push_str(&struct_decls);
    src.push_str(&block_decls);
    src.push_str(&sampler_decls);
    src.push_str(&decls);
    src.push_str(&vary_decls);
    src.push_str(&private_decls);
    for (k, code) in HELPERS {
        if w.helpers.contains(k) {
            src.push_str(code);
            src.push('\n');
        }
    }
    src.push_str("void spv_main() {\n");
    src.push_str(&temps);
    src.push_str(&body);
    src.push_str("}\n");
    src.push_str("void main() {\n    spv_main();\n");
    if opts.stage == Stage::Vertex && w.writes_position {
        // Vulkan clip space (z in [0, w]) → GL (z in [-w, w]). Y and gl_FragCoord
        // stay in Vulkan orientation; the presenter flips the final image.
        src.push_str("    gl_Position.z = 2.0 * gl_Position.z - gl_Position.w;\n");
    }
    src.push_str("}\n");
    let _ = ep;
    Ok(StageOutput { source: src, ubos, samplers, attribs, frag_outputs })
}
