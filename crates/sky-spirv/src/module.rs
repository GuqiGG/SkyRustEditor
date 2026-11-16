//! SPIR-V binary → in-memory module (types, constants, decorations, functions).

use std::collections::HashMap;

use sky_core::{Error, Result};

use crate::spv::*;

pub type Id = u32;

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Void,
    Bool,
    Int { width: u32, signed: bool },
    Float { width: u32 },
    Vector { elem: Id, n: u32 },
    Matrix { col: Id, n: u32 },
    Array { elem: Id, len: Id },
    RuntimeArray { elem: Id },
    Struct { members: Vec<Id> },
    Pointer { storage: u32, pointee: Id },
    Function { ret: Id, params: Vec<Id> },
    Image { sampled: Id, dim: u32, depth: u32, arrayed: u32, ms: u32 },
    SampledImage { image: Id },
    Sampler,
}

#[derive(Debug, Clone)]
pub enum Constant {
    /// Raw bits; 64-bit only for doubles (unused by the game).
    Scalar { ty: Id, bits: u64 },
    Bool { ty: Id, value: bool },
    Composite { ty: Id, parts: Vec<Id> },
    Null { ty: Id },
    Undef { ty: Id },
}

impl Constant {
    pub fn ty(&self) -> Id {
        match self {
            Constant::Scalar { ty, .. }
            | Constant::Bool { ty, .. }
            | Constant::Composite { ty, .. }
            | Constant::Null { ty }
            | Constant::Undef { ty } => *ty,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Inst {
    pub op: u32,
    /// Result type id, if the instruction has one.
    pub ty: Option<Id>,
    /// Result id, if the instruction has one.
    pub id: Option<Id>,
    /// Remaining operands.
    pub args: Vec<u32>,
}

#[derive(Debug, Clone)]
pub enum Merge {
    Selection { merge: Id },
    Loop { merge: Id, cont: Id },
}

#[derive(Debug, Clone)]
pub struct Block {
    pub label: Id,
    pub phis: Vec<Inst>,
    pub body: Vec<Inst>,
    pub merge: Option<Merge>,
    pub term: Inst,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub id: Id,
    pub ret: Id,
    pub params: Vec<(Id, Id)>,
    pub blocks: Vec<Block>,
    pub block_index: HashMap<Id, usize>,
}

impl Function {
    pub fn block(&self, label: Id) -> &Block {
        &self.blocks[self.block_index[&label]]
    }
}

#[derive(Debug, Clone)]
pub struct Variable {
    pub id: Id,
    pub ptr_ty: Id,
    pub storage: u32,
    pub init: Option<Id>,
}

#[derive(Debug, Clone)]
pub struct EntryPoint {
    pub model: u32,
    pub func: Id,
    pub name: String,
    pub interface: Vec<Id>,
}

#[derive(Debug, Default)]
pub struct Module {
    pub version: u32,
    pub bound: u32,
    pub capabilities: Vec<u32>,
    pub glsl_ext: Option<Id>,
    pub types: HashMap<Id, Type>,
    pub constants: HashMap<Id, Constant>,
    pub globals: Vec<Variable>,
    pub decorations: HashMap<Id, Vec<(u32, Vec<u32>)>>,
    pub member_decorations: HashMap<(Id, u32), Vec<(u32, Vec<u32>)>>,
    pub names: HashMap<Id, String>,
    pub entry_points: Vec<EntryPoint>,
    pub execution_modes: Vec<(Id, u32, Vec<u32>)>,
    pub functions: Vec<Function>,
    /// Result id → result type id, for every instruction in every function.
    pub result_types: HashMap<Id, Id>,
}

fn string_operand(words: &[u32]) -> (String, usize) {
    let mut bytes = Vec::new();
    let mut used = 0;
    'outer: for &w in words {
        used += 1;
        for b in w.to_le_bytes() {
            if b == 0 {
                break 'outer;
            }
            bytes.push(b);
        }
    }
    (String::from_utf8_lossy(&bytes).into_owned(), used)
}

/// Does this opcode produce a result type + result id?
fn has_result(op: u32) -> (bool, bool) {
    // (has_type, has_id)
    match op {
        OP_NOP | OP_SOURCE | OP_SOURCE_EXTENSION | OP_NAME | OP_MEMBER_NAME | OP_LINE | OP_NO_LINE | OP_EXTENSION
        | OP_MEMORY_MODEL | OP_ENTRY_POINT | OP_EXECUTION_MODE | OP_CAPABILITY | OP_DECORATE | OP_MEMBER_DECORATE
        | OP_STORE | OP_COPY_MEMORY | OP_LOOP_MERGE | OP_SELECTION_MERGE | OP_BRANCH | OP_BRANCH_CONDITIONAL
        | OP_SWITCH | OP_KILL | OP_RETURN | OP_RETURN_VALUE | OP_UNREACHABLE | OP_TERMINATE_INVOCATION
        | OP_FUNCTION_END | OP_IMAGE_WRITE | OP_SOURCE_CONTINUED | OP_MODULE_PROCESSED | OP_DECORATE_STRING
        | OP_MEMBER_DECORATE_STRING | OP_EXECUTION_MODE_ID | OP_DECORATE_ID | OP_CONTROL_BARRIER | OP_MEMORY_BARRIER => (false, false),
        OP_STRING | OP_EXT_INST_IMPORT | OP_LABEL => (false, true),
        OP_TYPE_VOID..=OP_TYPE_FORWARD_POINTER => (false, true),
        _ => (true, true),
    }
}

impl Module {
    pub fn parse(bytes: &[u8]) -> Result<Module> {
        if bytes.len() < 20 || bytes.len() % 4 != 0 {
            return Err(Error::invalid("SPIR-V size is not a multiple of 4"));
        }
        let words = sky_core::reader::words(bytes);
        if words[0] != SPIRV_MAGIC {
            return Err(Error::bad_magic("SPIR-V magic 0x07230203", format_args!("{:#010x}", words[0])));
        }
        let mut m = Module { version: words[1], bound: words[3], ..Default::default() };

        let mut cur_fn: Option<Function> = None;
        let mut cur_block: Option<(Id, Vec<Inst>, Vec<Inst>, Option<Merge>)> = None;

        let mut i = 5;
        while i < words.len() {
            let op = words[i] & 0xffff;
            let n = (words[i] >> 16) as usize;
            if n == 0 || i + n > words.len() {
                return Err(Error::invalid(format!("bad instruction length at word {i}")));
            }
            let w = &words[i + 1..i + n];
            i += n;

            match op {
                OP_CAPABILITY => m.capabilities.push(w[0]),
                OP_EXT_INST_IMPORT => {
                    let (name, _) = string_operand(&w[1..]);
                    if name == "GLSL.std.450" {
                        m.glsl_ext = Some(w[0]);
                    } else {
                        return Err(Error::unsupported(format!("extended instruction set {name}")));
                    }
                }
                OP_NAME => {
                    m.names.insert(w[0], string_operand(&w[1..]).0);
                }
                OP_ENTRY_POINT => {
                    let (name, used) = string_operand(&w[2..]);
                    m.entry_points.push(EntryPoint { model: w[0], func: w[1], name, interface: w[2 + used..].to_vec() });
                }
                OP_EXECUTION_MODE => m.execution_modes.push((w[0], w[1], w[2..].to_vec())),
                OP_DECORATE => m.decorations.entry(w[0]).or_default().push((w[1], w[2..].to_vec())),
                OP_MEMBER_DECORATE => m.member_decorations.entry((w[0], w[1])).or_default().push((w[2], w[3..].to_vec())),
                OP_TYPE_VOID => {
                    m.types.insert(w[0], Type::Void);
                }
                OP_TYPE_BOOL => {
                    m.types.insert(w[0], Type::Bool);
                }
                OP_TYPE_INT => {
                    m.types.insert(w[0], Type::Int { width: w[1], signed: w[2] != 0 });
                }
                OP_TYPE_FLOAT => {
                    m.types.insert(w[0], Type::Float { width: w[1] });
                }
                OP_TYPE_VECTOR => {
                    m.types.insert(w[0], Type::Vector { elem: w[1], n: w[2] });
                }
                OP_TYPE_MATRIX => {
                    m.types.insert(w[0], Type::Matrix { col: w[1], n: w[2] });
                }
                OP_TYPE_IMAGE => {
                    m.types.insert(w[0], Type::Image { sampled: w[1], dim: w[2], depth: w[3], arrayed: w[4], ms: w[5] });
                }
                OP_TYPE_SAMPLER => {
                    m.types.insert(w[0], Type::Sampler);
                }
                OP_TYPE_SAMPLED_IMAGE => {
                    m.types.insert(w[0], Type::SampledImage { image: w[1] });
                }
                OP_TYPE_ARRAY => {
                    m.types.insert(w[0], Type::Array { elem: w[1], len: w[2] });
                }
                OP_TYPE_RUNTIME_ARRAY => {
                    m.types.insert(w[0], Type::RuntimeArray { elem: w[1] });
                }
                OP_TYPE_STRUCT => {
                    m.types.insert(w[0], Type::Struct { members: w[1..].to_vec() });
                }
                OP_TYPE_POINTER => {
                    m.types.insert(w[0], Type::Pointer { storage: w[1], pointee: w[2] });
                }
                OP_TYPE_FUNCTION => {
                    m.types.insert(w[0], Type::Function { ret: w[1], params: w[2..].to_vec() });
                }
                OP_CONSTANT_TRUE | OP_CONSTANT_FALSE | OP_SPEC_CONSTANT_TRUE | OP_SPEC_CONSTANT_FALSE => {
                    let value = op == OP_CONSTANT_TRUE || op == OP_SPEC_CONSTANT_TRUE;
                    m.constants.insert(w[1], Constant::Bool { ty: w[0], value });
                }
                OP_CONSTANT | OP_SPEC_CONSTANT => {
                    let bits = if w.len() > 3 { (w[2] as u64) | ((w[3] as u64) << 32) } else { w[2] as u64 };
                    m.constants.insert(w[1], Constant::Scalar { ty: w[0], bits });
                }
                OP_CONSTANT_COMPOSITE | OP_SPEC_CONSTANT_COMPOSITE => {
                    m.constants.insert(w[1], Constant::Composite { ty: w[0], parts: w[2..].to_vec() });
                }
                OP_CONSTANT_NULL => {
                    m.constants.insert(w[1], Constant::Null { ty: w[0] });
                }
                OP_SPEC_CONSTANT_OP => return Err(Error::unsupported("OpSpecConstantOp")),
                OP_UNDEF if cur_fn.is_none() => {
                    m.constants.insert(w[1], Constant::Undef { ty: w[0] });
                }
                OP_VARIABLE if cur_fn.is_none() => {
                    let storage = w[2];
                    m.globals.push(Variable { id: w[1], ptr_ty: w[0], storage, init: w.get(3).copied() });
                    m.result_types.insert(w[1], w[0]);
                }
                OP_FUNCTION => {
                    cur_fn = Some(Function { id: w[1], ret: w[0], params: vec![], blocks: vec![], block_index: HashMap::new() });
                }
                OP_FUNCTION_PARAMETER => {
                    m.result_types.insert(w[1], w[0]);
                    cur_fn.as_mut().ok_or_else(|| Error::invalid("parameter outside function"))?.params.push((w[0], w[1]));
                }
                OP_FUNCTION_END => {
                    let f = cur_fn.take().ok_or_else(|| Error::invalid("OpFunctionEnd outside function"))?;
                    m.functions.push(f);
                }
                OP_LABEL => {
                    cur_block = Some((w[0], vec![], vec![], None));
                }
                OP_LOOP_MERGE | OP_SELECTION_MERGE => {
                    let b = cur_block.as_mut().ok_or_else(|| Error::invalid("merge outside block"))?;
                    b.3 = Some(if op == OP_LOOP_MERGE { Merge::Loop { merge: w[0], cont: w[1] } } else { Merge::Selection { merge: w[0] } });
                }
                OP_LINE | OP_NO_LINE | OP_SOURCE | OP_SOURCE_CONTINUED | OP_SOURCE_EXTENSION | OP_STRING
                | OP_MEMBER_NAME | OP_MODULE_PROCESSED | OP_MEMORY_MODEL | OP_EXTENSION | OP_NOP
                | OP_DECORATE_STRING | OP_MEMBER_DECORATE_STRING => {}
                _ => {
                    let Some(block) = cur_block.as_mut() else {
                        return Err(Error::unsupported(format!("opcode {op} at module scope")));
                    };
                    let (has_ty, has_id) = has_result(op);
                    let (ty, id, args) = match (has_ty, has_id) {
                        (true, true) => (Some(w[0]), Some(w[1]), w[2..].to_vec()),
                        (false, true) => (None, Some(w[0]), w[1..].to_vec()),
                        _ => (None, None, w.to_vec()),
                    };
                    if let (Some(t), Some(id)) = (ty, id) {
                        m.result_types.insert(id, t);
                    }
                    let inst = Inst { op, ty, id, args };
                    if is_terminator(op) {
                        let (label, phis, body, merge) = cur_block.take().unwrap();
                        let f = cur_fn.as_mut().ok_or_else(|| Error::invalid("block outside function"))?;
                        f.block_index.insert(label, f.blocks.len());
                        f.blocks.push(Block { label, phis, body, merge, term: inst });
                    } else if op == OP_PHI {
                        block.1.push(inst);
                    } else {
                        block.2.push(inst);
                    }
                }
            }
        }
        Ok(m)
    }

    pub fn ty(&self, id: Id) -> &Type {
        self.types.get(&id).unwrap_or(&Type::Void)
    }

    pub fn decoration(&self, id: Id, deco: u32) -> Option<&[u32]> {
        self.decorations.get(&id)?.iter().find(|(d, _)| *d == deco).map(|(_, a)| a.as_slice())
    }

    pub fn has_decoration(&self, id: Id, deco: u32) -> bool {
        self.decoration(id, deco).is_some()
    }

    pub fn member_decoration(&self, id: Id, member: u32, deco: u32) -> Option<&[u32]> {
        self.member_decorations.get(&(id, member))?.iter().find(|(d, _)| *d == deco).map(|(_, a)| a.as_slice())
    }

    pub fn const_u32(&self, id: Id) -> Option<u32> {
        match self.constants.get(&id)? {
            Constant::Scalar { bits, .. } => Some(*bits as u32),
            Constant::Null { .. } => Some(0),
            _ => None,
        }
    }

    pub fn pointee(&self, ptr_ty: Id) -> Id {
        match self.ty(ptr_ty) {
            Type::Pointer { pointee, .. } => *pointee,
            _ => ptr_ty,
        }
    }

    /// Element/scalar type at the bottom of vectors and matrices.
    pub fn scalar_of(&self, ty: Id) -> Id {
        match self.ty(ty) {
            Type::Vector { elem, .. } => *elem,
            Type::Matrix { col, .. } => self.scalar_of(*col),
            _ => ty,
        }
    }

    pub fn component_count(&self, ty: Id) -> u32 {
        match self.ty(ty) {
            Type::Vector { n, .. } => *n,
            _ => 1,
        }
    }

    pub fn is_float(&self, ty: Id) -> bool {
        matches!(self.ty(self.scalar_of(ty)), Type::Float { .. })
    }
    pub fn is_bool(&self, ty: Id) -> bool {
        matches!(self.ty(self.scalar_of(ty)), Type::Bool)
    }
    pub fn is_int(&self, ty: Id) -> bool {
        matches!(self.ty(self.scalar_of(ty)), Type::Int { .. })
    }
    pub fn is_signed(&self, ty: Id) -> bool {
        matches!(self.ty(self.scalar_of(ty)), Type::Int { signed: true, .. })
    }
    pub fn is_opaque(&self, ty: Id) -> bool {
        matches!(self.ty(ty), Type::Image { .. } | Type::SampledImage { .. } | Type::Sampler)
    }

    pub fn entry(&self, model: u32) -> Option<&EntryPoint> {
        self.entry_points.iter().find(|e| e.model == model)
    }

    pub fn function(&self, id: Id) -> Option<&Function> {
        self.functions.iter().find(|f| f.id == id)
    }
}

fn is_terminator(op: u32) -> bool {
    matches!(
        op,
        OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_KILL | OP_RETURN | OP_RETURN_VALUE | OP_UNREACHABLE | OP_TERMINATE_INVOCATION
    )
}
