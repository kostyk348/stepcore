//! Binary decoder + structural validator for WebAssembly MVP (plus
//! sign-extension, bulk-memory, non-trapping float-to-int conversions).
//!
//! The decoder is total: any byte slice either parses into a `Module` or
//! returns a `Trap`; it never panics, never allocates unbounded memory based
//! on attacker-controlled lengths.

use std::collections::HashSet;
use std::rc::Rc;

use crate::{ExportKind, ImportFunc, Module, Trap, Val, ValType};

pub(crate) const NULL_FUNC: u32 = u32::MAX;
pub(crate) const MAX_LOCALS: u64 = 100_000;
pub(crate) const MAX_TABLE: u32 = 10_000_000;
pub(crate) const MAX_MEMORY_PAGES: u32 = 65536;
/// Engine safety limit on linear memory size (256 MiB): huge initial sizes or
/// growth requests fail cleanly with a trap / -1 instead of risking OOM.
pub(crate) const MAX_ENGINE_PAGES: u32 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FuncType {
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TableType {
    pub min: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MemoryType {
    pub min: u32,
    pub max: Option<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct GlobalDef {
    pub mutable: bool,
    pub init: Val,
}

#[derive(Debug, Clone)]
pub(crate) struct ElemSeg {
    pub offset: u32,
    pub funcs: Vec<u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct DataSeg {
    /// `None` = passive segment (usable via `memory.init`).
    pub offset: Option<u32>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct FuncBody {
    pub locals: Vec<ValType>,
    pub instrs: Vec<Instr>,
}

#[derive(Debug, Clone)]
pub(crate) enum Instr {
    Unreachable,
    Nop,
    Block {
        arity: u32,
        end: u32,
    },
    Loop {
        start: u32,
    },
    If {
        arity: u32,
        else_pc: u32,
        end: u32,
    },
    Else {
        end: u32,
    },
    End,
    Br(u32),
    BrIf(u32),
    BrTable(Vec<u32>, u32),
    Return,
    Call(u32),
    CallIndirect(u32),
    Drop,
    Select,
    LocalGet(u32),
    LocalSet(u32),
    LocalTee(u32),
    GlobalGet(u32),
    GlobalSet(u32),
    Load(u8, u32),
    Store(u8, u32),
    MemorySize,
    MemoryGrow,
    MemoryInit(u32),
    DataDrop(u32),
    MemoryCopy,
    MemoryFill,
    I32Const(i32),
    I64Const(i64),
    F32Const(f32),
    F64Const(f64),
    /// Numeric opcode: 0x45..0xC4 directly, or 0x100 | sub for 0xFC 0..7.
    Numeric(u32),
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn read_u8(&mut self) -> Result<u8, Trap> {
        if self.pos >= self.bytes.len() {
            return Err(Trap::new("unexpected end of input"));
        }
        let b = self.bytes[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], Trap> {
        if n > self.remaining() {
            return Err(Trap::new(
                "unexpected end of input: truncated section or immediate",
            ));
        }
        let s = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn read_u32_le(&mut self) -> Result<u32, Trap> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64_bytes(&mut self) -> Result<u64, Trap> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_u32(&mut self) -> Result<u32, Trap> {
        let mut result: u32 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self
                .read_u8()
                .map_err(|_| Trap::new("unexpected end of input in LEB128"))?;
            if shift == 28 {
                if b & 0x80 != 0 {
                    return Err(Trap::new("malformed LEB128: too many bytes"));
                }
                if b & 0x70 != 0 {
                    return Err(Trap::new("malformed LEB128: integer too large"));
                }
                result |= (b as u32) << 28;
                return Ok(result);
            }
            result |= ((b & 0x7F) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn read_i32(&mut self) -> Result<i32, Trap> {
        let mut result: i32 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self
                .read_u8()
                .map_err(|_| Trap::new("unexpected end of input in LEB128"))?;
            if shift == 28 {
                if b & 0x80 != 0 {
                    return Err(Trap::new("malformed LEB128: too many bytes"));
                }
                let sign = b & 0x78;
                if sign != 0 && sign != 0x78 {
                    return Err(Trap::new("malformed LEB128: integer too large"));
                }
                result |= ((b & 0x0F) as i32) << 28;
                return Ok(result);
            }
            result |= ((b & 0x7F) as i32) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                if b & 0x40 != 0 {
                    result |= !0i32 << shift;
                }
                return Ok(result);
            }
        }
    }

    fn read_i64(&mut self) -> Result<i64, Trap> {
        let mut result: i64 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self
                .read_u8()
                .map_err(|_| Trap::new("unexpected end of input in LEB128"))?;
            if shift == 63 {
                if b & 0x80 != 0 {
                    return Err(Trap::new("malformed LEB128: too many bytes"));
                }
                if b != 0x00 && b != 0x7F {
                    return Err(Trap::new("malformed LEB128: integer too large"));
                }
                result |= ((b & 1) as i64) << 63;
                return Ok(result);
            }
            result |= ((b & 0x7F) as i64) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                if b & 0x40 != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result);
            }
        }
    }

    /// Read an element count and reject counts that cannot possibly fit in the
    /// remaining bytes (each element is at least one byte). This bounds every
    /// allocation the decoder performs by the input length.
    fn read_count(&mut self) -> Result<usize, Trap> {
        let n = self.read_u32()? as usize;
        if n > self.remaining() {
            return Err(Trap::new("vector length exceeds remaining input"));
        }
        Ok(n)
    }

    fn read_name(&mut self) -> Result<String, Trap> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_bytes(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| Trap::new("invalid UTF-8 in name"))
    }

    fn read_valtype(&mut self) -> Result<ValType, Trap> {
        match self.read_u8()? {
            0x7F => Ok(ValType::I32),
            0x7E => Ok(ValType::I64),
            0x7D => Ok(ValType::F32),
            0x7C => Ok(ValType::F64),
            0x7B => Err(Trap::new("SIMD v128 value type is not supported")),
            0x70 | 0x6F => Err(Trap::new("reference value types are not supported")),
            b => Err(Trap::new(format!("invalid value type 0x{:02X}", b))),
        }
    }

    fn read_limits(&mut self) -> Result<(u32, Option<u32>), Trap> {
        match self.read_u8()? {
            0x00 => Ok((self.read_u32()?, None)),
            0x01 => {
                let min = self.read_u32()?;
                let max = self.read_u32()?;
                Ok((min, Some(max)))
            }
            flags => Err(Trap::new(format!(
                "invalid or unsupported limits flags 0x{:02X}",
                flags
            ))),
        }
    }
}

struct Ctx<'a> {
    types: &'a [FuncType],
    n_funcs: usize,
    n_globals: usize,
    globals_mutable: &'a [bool],
    has_table: bool,
    has_memory: bool,
    data_count: Option<u32>,
}

struct OpenBlock {
    kind: u8, // 0x02 block, 0x03 loop, 0x04 if
    idx: usize,
    else_idx: Option<usize>,
}

fn parse_type_section(payload: &[u8], types: &mut Vec<FuncType>) -> Result<(), Trap> {
    let mut r = Reader::new(payload);
    let n = r.read_count()?;
    for _ in 0..n {
        let form = r.read_u8()?;
        if form != 0x60 {
            return Err(Trap::new(format!(
                "invalid function type form 0x{:02X}",
                form
            )));
        }
        let np = r.read_count()?;
        let mut params = Vec::with_capacity(np);
        for _ in 0..np {
            params.push(r.read_valtype()?);
        }
        let nr = r.read_count()?;
        let mut results = Vec::with_capacity(nr);
        for _ in 0..nr {
            results.push(r.read_valtype()?);
        }
        types.push(FuncType { params, results });
    }
    if !r.eof() {
        return Err(Trap::new("trailing bytes in type section"));
    }
    Ok(())
}

fn parse_import_section(
    payload: &[u8],
    types: &[FuncType],
    imports: &mut Vec<ImportFunc>,
) -> Result<(), Trap> {
    let mut r = Reader::new(payload);
    let n = r.read_count()?;
    for _ in 0..n {
        let module = r.read_name()?;
        let name = r.read_name()?;
        match r.read_u8()? {
            0x00 => {
                let ti = r.read_u32()?;
                let ft = types
                    .get(ti as usize)
                    .ok_or_else(|| Trap::new("unknown type index in import section"))?;
                imports.push(ImportFunc {
                    module,
                    name,
                    params: ft.params.clone(),
                    results: ft.results.clone(),
                });
            }
            0x01 => return Err(Trap::new("imported tables are not supported")),
            0x02 => return Err(Trap::new("imported memories are not supported")),
            0x03 => return Err(Trap::new("imported globals are not supported")),
            k => return Err(Trap::new(format!("invalid import kind 0x{:02X}", k))),
        }
    }
    if !r.eof() {
        return Err(Trap::new("trailing bytes in import section"));
    }
    Ok(())
}

fn read_const_expr(r: &mut Reader, expect: ValType) -> Result<Val, Trap> {
    let op = r.read_u8()?;
    let v = match op {
        0x41 => Val::I32(r.read_i32()?),
        0x42 => Val::I64(r.read_i64()?),
        0x43 => Val::F32(f32::from_bits(r.read_u32_le()?)),
        0x44 => Val::F64(f64::from_bits(r.read_u64_bytes()?)),
        0x23 => {
            return Err(Trap::new(
                "global.get in constant expressions is not supported",
            ))
        }
        0xFD => return Err(Trap::new("SIMD instructions are not supported")),
        0xFE => return Err(Trap::new("atomic instructions are not supported")),
        0x06..=0x0A | 0x18 | 0x19 => {
            return Err(Trap::new(
                "exception handling instructions are not supported",
            ))
        }
        0x0B => return Err(Trap::new("empty constant expression")),
        other => {
            return Err(Trap::new(format!(
                "unsupported instruction 0x{:02X} in constant expression",
                other
            )))
        }
    };
    if v.ty() != expect {
        return Err(Trap::new("type mismatch in constant expression"));
    }
    let end = r.read_u8()?;
    if end != 0x0B {
        return Err(Trap::new("constant expression must end with end opcode"));
    }
    Ok(v)
}

fn read_block_type(r: &mut Reader) -> Result<u32, Trap> {
    match r.read_u8()? {
        0x40 => Ok(0),
        0x7F | 0x7E | 0x7D | 0x7C => Ok(1),
        0x7B => Err(Trap::new("SIMD v128 block types are not supported")),
        0x70 | 0x6F => Err(Trap::new("reference block types are not supported")),
        b if b & 0x80 != 0 => Err(Trap::new("invalid block type: multi-byte encoding")),
        _ => Err(Trap::new("multi-value block types are not supported")),
    }
}

fn check_label(depth: u32, blocks: &[OpenBlock]) -> Result<(), Trap> {
    if depth as usize > blocks.len() {
        return Err(Trap::new(format!("unknown label {} in branch", depth)));
    }
    Ok(())
}

fn decode_body(code: &[u8], param_count: usize, ctx: &Ctx) -> Result<FuncBody, Trap> {
    let mut r = Reader::new(code);
    let ngroups = r.read_count()?;
    let mut locals: Vec<ValType> = Vec::new();
    let mut total: u64 = 0;
    for _ in 0..ngroups {
        let count = r.read_u32()?;
        let ty = r.read_valtype()?;
        total += count as u64;
        if total > MAX_LOCALS {
            return Err(Trap::new("too many locals in function"));
        }
        locals.extend(std::iter::repeat(ty).take(count as usize));
    }
    let n_locals = param_count + locals.len();

    let mut instrs: Vec<Instr> = Vec::new();
    let mut blocks: Vec<OpenBlock> = Vec::new();

    loop {
        let op = r
            .read_u8()
            .map_err(|_| Trap::new("unexpected end of function body"))?;
        match op {
            0x00 => instrs.push(Instr::Unreachable),
            0x01 => instrs.push(Instr::Nop),
            0x02 | 0x03 | 0x04 => {
                let arity = read_block_type(&mut r)?;
                let idx = instrs.len();
                match op {
                    0x02 => instrs.push(Instr::Block {
                        arity,
                        end: u32::MAX,
                    }),
                    0x03 => instrs.push(Instr::Loop {
                        start: idx as u32 + 1,
                    }),
                    _ => instrs.push(Instr::If {
                        arity,
                        else_pc: u32::MAX,
                        end: u32::MAX,
                    }),
                }
                blocks.push(OpenBlock {
                    kind: op,
                    idx,
                    else_idx: None,
                });
            }
            0x05 => {
                let b = blocks
                    .last_mut()
                    .ok_or_else(|| Trap::new("else without matching if"))?;
                if b.kind != 0x04 || b.else_idx.is_some() {
                    return Err(Trap::new("else without matching if"));
                }
                let idx = instrs.len();
                b.else_idx = Some(idx);
                instrs.push(Instr::Else { end: u32::MAX });
            }
            0x0B => {
                let end_target = (instrs.len() + 1) as u32;
                match blocks.pop() {
                    Some(b) => {
                        match b.kind {
                            0x02 => {
                                if let Instr::Block { end, .. } = &mut instrs[b.idx] {
                                    *end = end_target;
                                }
                            }
                            0x04 => {
                                if let Instr::If { else_pc, end, .. } = &mut instrs[b.idx] {
                                    *end = end_target;
                                    if let Some(ei) = b.else_idx {
                                        *else_pc = (ei + 1) as u32;
                                        if let Instr::Else { end: e } = &mut instrs[ei] {
                                            *e = end_target;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        instrs.push(Instr::End);
                    }
                    None => {
                        if !r.eof() {
                            return Err(Trap::new("trailing bytes after function end"));
                        }
                        instrs.push(Instr::Return);
                        break;
                    }
                }
            }
            0x0C => {
                let d = r.read_u32()?;
                check_label(d, &blocks)?;
                instrs.push(Instr::Br(d));
            }
            0x0D => {
                let d = r.read_u32()?;
                check_label(d, &blocks)?;
                instrs.push(Instr::BrIf(d));
            }
            0x0E => {
                let n = r.read_count()?;
                let mut targets = Vec::with_capacity(n);
                for _ in 0..n {
                    let d = r.read_u32()?;
                    check_label(d, &blocks)?;
                    targets.push(d);
                }
                let default = r.read_u32()?;
                check_label(default, &blocks)?;
                instrs.push(Instr::BrTable(targets, default));
            }
            0x0F => instrs.push(Instr::Return),
            0x10 => {
                let f = r.read_u32()?;
                if f as usize >= ctx.n_funcs {
                    return Err(Trap::new(format!("unknown function index {}", f)));
                }
                instrs.push(Instr::Call(f));
            }
            0x11 => {
                let ti = r.read_u32()?;
                if ti as usize >= ctx.types.len() {
                    return Err(Trap::new(format!(
                        "unknown type index {} in call_indirect",
                        ti
                    )));
                }
                let table = r.read_u32()?;
                if !ctx.has_table || table != 0 {
                    return Err(Trap::new("unknown table in call_indirect"));
                }
                instrs.push(Instr::CallIndirect(ti));
            }
            0x12 | 0x13 => return Err(Trap::new("tail calls are not supported")),
            0x14 | 0x15 => return Err(Trap::new("typed function references are not supported")),
            0x1A => instrs.push(Instr::Drop),
            0x1B => instrs.push(Instr::Select),
            0x1C => return Err(Trap::new("typed select is not supported")),
            0x20 | 0x21 | 0x22 => {
                let l = r.read_u32()?;
                if l as usize >= n_locals {
                    return Err(Trap::new(format!("unknown local index {}", l)));
                }
                instrs.push(match op {
                    0x20 => Instr::LocalGet(l),
                    0x21 => Instr::LocalSet(l),
                    _ => Instr::LocalTee(l),
                });
            }
            0x23 => {
                let g = r.read_u32()?;
                if g as usize >= ctx.n_globals {
                    return Err(Trap::new(format!("unknown global index {}", g)));
                }
                instrs.push(Instr::GlobalGet(g));
            }
            0x24 => {
                let g = r.read_u32()?;
                if g as usize >= ctx.n_globals {
                    return Err(Trap::new(format!("unknown global index {}", g)));
                }
                if !ctx.globals_mutable[g as usize] {
                    return Err(Trap::new("global.set on an immutable global"));
                }
                instrs.push(Instr::GlobalSet(g));
            }
            0x28..=0x3E => {
                let _align = r.read_u32()?;
                let offset = r.read_u32()?;
                if !ctx.has_memory {
                    return Err(Trap::new("memory instruction without memory"));
                }
                if op <= 0x35 {
                    instrs.push(Instr::Load(op, offset));
                } else {
                    instrs.push(Instr::Store(op, offset));
                }
            }
            0x3F | 0x40 => {
                let zero = r.read_u8()?;
                if zero != 0x00 {
                    return Err(Trap::new("zero byte expected after memory.size/grow"));
                }
                if !ctx.has_memory {
                    return Err(Trap::new("memory instruction without memory"));
                }
                instrs.push(if op == 0x3F {
                    Instr::MemorySize
                } else {
                    Instr::MemoryGrow
                });
            }
            0x41 => instrs.push(Instr::I32Const(r.read_i32()?)),
            0x42 => instrs.push(Instr::I64Const(r.read_i64()?)),
            0x43 => instrs.push(Instr::F32Const(f32::from_bits(r.read_u32_le()?))),
            0x44 => instrs.push(Instr::F64Const(f64::from_bits(r.read_u64_bytes()?))),
            0x45..=0xBF => instrs.push(Instr::Numeric(op as u32)),
            0xC0..=0xC4 => instrs.push(Instr::Numeric(op as u32)),
            0xD0..=0xD2 => return Err(Trap::new("reference types instructions are not supported")),
            0xFD => return Err(Trap::new("SIMD instructions are not supported (0xFD)")),
            0xFE => return Err(Trap::new("atomic instructions are not supported (0xFE)")),
            0xFC => {
                let sub = r.read_u32()?;
                match sub {
                    0..=7 => instrs.push(Instr::Numeric(0x100 + sub)),
                    8 => {
                        let di = r.read_u32()?;
                        let mem = r.read_u8()?;
                        if mem != 0x00 {
                            return Err(Trap::new("unknown memory in memory.init"));
                        }
                        if !ctx.has_memory {
                            return Err(Trap::new("memory.init without memory"));
                        }
                        match ctx.data_count {
                            Some(dc) if di < dc => {}
                            Some(dc) => {
                                return Err(Trap::new(format!(
                                    "unknown data segment index {} (data count {})",
                                    di, dc
                                )))
                            }
                            None => {
                                return Err(Trap::new(
                                    "data count section required for memory.init/data.drop",
                                ))
                            }
                        }
                        instrs.push(Instr::MemoryInit(di));
                    }
                    9 => {
                        let di = r.read_u32()?;
                        match ctx.data_count {
                            Some(dc) if di < dc => {}
                            Some(dc) => {
                                return Err(Trap::new(format!(
                                    "unknown data segment index {} (data count {})",
                                    di, dc
                                )))
                            }
                            None => {
                                return Err(Trap::new(
                                    "data count section required for memory.init/data.drop",
                                ))
                            }
                        }
                        instrs.push(Instr::DataDrop(di));
                    }
                    10 => {
                        let m1 = r.read_u8()?;
                        let m2 = r.read_u8()?;
                        if m1 != 0 || m2 != 0 {
                            return Err(Trap::new("unknown memory in memory.copy"));
                        }
                        if !ctx.has_memory {
                            return Err(Trap::new("memory.copy without memory"));
                        }
                        instrs.push(Instr::MemoryCopy);
                    }
                    11 => {
                        let mem = r.read_u8()?;
                        if mem != 0x00 {
                            return Err(Trap::new("unknown memory in memory.fill"));
                        }
                        if !ctx.has_memory {
                            return Err(Trap::new("memory.fill without memory"));
                        }
                        instrs.push(Instr::MemoryFill);
                    }
                    other => {
                        return Err(Trap::new(format!("unknown 0xFC sub-opcode {}", other)));
                    }
                }
            }
            0x06..=0x0A | 0x18 | 0x19 => {
                return Err(Trap::new(
                    "exception handling instructions are not supported",
                ))
            }
            other => {
                return Err(Trap::new(format!("unknown opcode 0x{:02X}", other)));
            }
        }
    }

    Ok(FuncBody { locals, instrs })
}

fn parse_elem_section(
    payload: &[u8],
    n_funcs: usize,
    has_table: bool,
    elems: &mut Vec<ElemSeg>,
) -> Result<(), Trap> {
    let mut r = Reader::new(payload);
    let n = r.read_count()?;
    for _ in 0..n {
        let flags = r.read_u32()?;
        let (table_idx, elemkind_required) = match flags {
            0 => (0u32, false),
            2 => (r.read_u32()?, true),
            1 | 3 | 4 | 5 | 6 | 7 => {
                return Err(Trap::new(
                    "passive or declarative element segments are not supported",
                ))
            }
            _ => {
                return Err(Trap::new(format!(
                    "invalid element segment flags {}",
                    flags
                )))
            }
        };
        if !has_table || table_idx != 0 {
            return Err(Trap::new("unknown table in element segment"));
        }
        if elemkind_required {
            let ek = r.read_u8()?;
            if ek != 0x00 {
                return Err(Trap::new("invalid element kind in element segment"));
            }
        }
        let off = read_const_expr(&mut r, ValType::I32)?;
        let offset = off.as_i32().unwrap_or(0) as u32;
        let cnt = r.read_count()?;
        let mut funcs = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            let f = r.read_u32()?;
            if f as usize >= n_funcs {
                return Err(Trap::new(format!(
                    "unknown function index {} in element segment",
                    f
                )));
            }
            funcs.push(f);
        }
        elems.push(ElemSeg { offset, funcs });
    }
    if !r.eof() {
        return Err(Trap::new("trailing bytes in element section"));
    }
    Ok(())
}

fn parse_data_section(
    payload: &[u8],
    has_memory: bool,
    data: &mut Vec<DataSeg>,
) -> Result<(), Trap> {
    let mut r = Reader::new(payload);
    let n = r.read_count()?;
    for _ in 0..n {
        let flags = r.read_u32()?;
        let (offset, bytes) = match flags {
            0 => {
                if !has_memory {
                    return Err(Trap::new("active data segment without memory"));
                }
                let off = read_const_expr(&mut r, ValType::I32)?;
                let len = r.read_u32()? as usize;
                let bytes = r.read_bytes(len)?.to_vec();
                (Some(off.as_i32().unwrap_or(0) as u32), bytes)
            }
            1 => {
                let len = r.read_u32()? as usize;
                let bytes = r.read_bytes(len)?.to_vec();
                (None, bytes)
            }
            2 => {
                let midx = r.read_u32()?;
                if midx != 0 || !has_memory {
                    return Err(Trap::new("unknown memory in active data segment"));
                }
                let off = read_const_expr(&mut r, ValType::I32)?;
                let len = r.read_u32()? as usize;
                let bytes = r.read_bytes(len)?.to_vec();
                (Some(off.as_i32().unwrap_or(0) as u32), bytes)
            }
            _ => return Err(Trap::new(format!("invalid data segment flags {}", flags))),
        };
        data.push(DataSeg { offset, bytes });
    }
    if !r.eof() {
        return Err(Trap::new("trailing bytes in data section"));
    }
    Ok(())
}

pub(crate) fn parse_module(bytes: &[u8]) -> Result<Module, Trap> {
    let mut r = Reader::new(bytes);
    if r.remaining() < 8 {
        return Err(Trap::new("unexpected end of input: not a wasm binary"));
    }
    if r.read_bytes(4)? != b"\0asm" {
        return Err(Trap::new("bad magic: not a wasm binary"));
    }
    let version = r.read_u32_le()?;
    if version != 1 {
        return Err(Trap::new(format!(
            "unsupported wasm binary version {}",
            version
        )));
    }

    let mut types: Vec<FuncType> = Vec::new();
    let mut imports: Vec<ImportFunc> = Vec::new();
    let mut func_type_indices: Vec<u32> = Vec::new();
    let mut bodies: Vec<FuncBody> = Vec::new();
    let mut table: Option<TableType> = None;
    let mut memory: Option<MemoryType> = None;
    let mut globals: Vec<GlobalDef> = Vec::new();
    let mut exports: Vec<(String, ExportKind)> = Vec::new();
    let mut start: Option<u32> = None;
    let mut elems: Vec<ElemSeg> = Vec::new();
    let mut data: Vec<DataSeg> = Vec::new();
    let mut data_count: Option<u32> = None;

    let mut last_rank: u8 = 0;

    while !r.eof() {
        let id = r.read_u8()?;
        let size = r.read_u32()? as usize;
        let payload = r.read_bytes(size)?;
        if id == 0 {
            // custom section: ignored entirely
            continue;
        }
        let rank: u8 = match id {
            1 => 1,
            2 => 2,
            3 => 3,
            4 => 4,
            5 => 5,
            6 => 6,
            7 => 7,
            8 => 8,
            9 => 9,
            12 => 10,
            10 => 11,
            11 => 12,
            other => return Err(Trap::new(format!("unknown section id {}", other))),
        };
        if rank <= last_rank {
            return Err(Trap::new(format!(
                "section {} out of order or duplicated",
                id
            )));
        }
        last_rank = rank;

        match id {
            1 => parse_type_section(payload, &mut types)?,
            2 => parse_import_section(payload, &types, &mut imports)?,
            3 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                for _ in 0..n {
                    let ti = sr.read_u32()?;
                    if ti as usize >= types.len() {
                        return Err(Trap::new(format!(
                            "unknown type index {} in function section",
                            ti
                        )));
                    }
                    func_type_indices.push(ti);
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in function section"));
                }
            }
            4 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                for _ in 0..n {
                    let et = sr.read_u8()?;
                    if et != 0x70 {
                        if et == 0x6F || et == 0x7B {
                            return Err(Trap::new(
                                "only funcref tables are supported (no externref/SIMD)",
                            ));
                        }
                        return Err(Trap::new(format!(
                            "invalid table element type 0x{:02X}",
                            et
                        )));
                    }
                    let (min, max) = sr.read_limits()?;
                    if let Some(mx) = max {
                        if min > mx {
                            return Err(Trap::new("table limits: min > max"));
                        }
                    }
                    if min > MAX_TABLE {
                        return Err(Trap::new("table initial size too large"));
                    }
                    if table.is_some() {
                        return Err(Trap::new("multiple tables are not supported"));
                    }
                    table = Some(TableType { min });
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in table section"));
                }
            }
            5 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                for _ in 0..n {
                    let (min, max) = sr.read_limits()?;
                    if let Some(mx) = max {
                        if min > mx {
                            return Err(Trap::new("memory limits: min > max"));
                        }
                    }
                    if min > MAX_MEMORY_PAGES || max.map_or(false, |m| m > MAX_MEMORY_PAGES) {
                        return Err(Trap::new("memory limits exceed 65536 pages"));
                    }
                    if memory.is_some() {
                        return Err(Trap::new("multiple memories are not supported"));
                    }
                    memory = Some(MemoryType { min, max });
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in memory section"));
                }
            }
            6 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                for _ in 0..n {
                    let ty = sr.read_valtype()?;
                    let mutable = match sr.read_u8()? {
                        0x00 => false,
                        0x01 => true,
                        b => {
                            return Err(Trap::new(format!("invalid global mutability 0x{:02X}", b)))
                        }
                    };
                    let init = read_const_expr(&mut sr, ty)?;
                    globals.push(GlobalDef { mutable, init });
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in global section"));
                }
            }
            7 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                let mut names: HashSet<String> = HashSet::new();
                for _ in 0..n {
                    let name = sr.read_name()?;
                    let kind = sr.read_u8()?;
                    let idx = sr.read_u32()?;
                    let ek = match kind {
                        0x00 => {
                            if idx as usize >= imports.len() + func_type_indices.len() {
                                return Err(Trap::new(format!(
                                    "unknown function index {} in export",
                                    idx
                                )));
                            }
                            ExportKind::Func(idx)
                        }
                        0x01 => {
                            if idx != 0 || table.is_none() {
                                return Err(Trap::new("unknown table in export"));
                            }
                            ExportKind::Table
                        }
                        0x02 => {
                            if idx != 0 || memory.is_none() {
                                return Err(Trap::new("unknown memory in export"));
                            }
                            ExportKind::Memory
                        }
                        0x03 => {
                            if idx as usize >= globals.len() {
                                return Err(Trap::new(format!(
                                    "unknown global index {} in export",
                                    idx
                                )));
                            }
                            ExportKind::Global(idx)
                        }
                        k => return Err(Trap::new(format!("invalid export kind 0x{:02X}", k))),
                    };
                    if !names.insert(name.clone()) {
                        return Err(Trap::new(format!("duplicate export name {:?}", name)));
                    }
                    exports.push((name, ek));
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in export section"));
                }
            }
            8 => {
                let mut sr = Reader::new(payload);
                let idx = sr.read_u32()?;
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in start section"));
                }
                if idx as usize >= imports.len() + func_type_indices.len() {
                    return Err(Trap::new(format!(
                        "unknown function index {} in start",
                        idx
                    )));
                }
                // Resolve the start function's signature: imported or defined.
                let ft: Option<&FuncType> = if (idx as usize) < imports.len() {
                    // Imported functions carry their signature in `imports`.
                    None
                } else {
                    let def = idx as usize - imports.len();
                    types.get(func_type_indices[def] as usize)
                };
                let ok = match ft {
                    Some(t) => t.params.is_empty() && t.results.is_empty(),
                    None => {
                        let imp = &imports[idx as usize];
                        imp.params.is_empty() && imp.results.is_empty()
                    }
                };
                if !ok {
                    return Err(Trap::new("start function must have type [] -> []"));
                }
                start = Some(idx);
            }
            9 => parse_elem_section(
                payload,
                imports.len() + func_type_indices.len(),
                table.is_some(),
                &mut elems,
            )?,
            10 => {
                let mut sr = Reader::new(payload);
                let n = sr.read_count()?;
                if n != func_type_indices.len() {
                    return Err(Trap::new(
                        "function and code section have inconsistent lengths",
                    ));
                }
                let globals_mutable: Vec<bool> = globals.iter().map(|g| g.mutable).collect();
                for i in 0..n {
                    let body_size = sr.read_u32()? as usize;
                    let body_bytes = sr.read_bytes(body_size)?;
                    let ft = types
                        .get(func_type_indices[i] as usize)
                        .ok_or_else(|| Trap::new("unknown type index"))?;
                    let ctx = Ctx {
                        types: &types,
                        n_funcs: imports.len() + func_type_indices.len(),
                        n_globals: globals.len(),
                        globals_mutable: &globals_mutable,
                        has_table: table.is_some(),
                        has_memory: memory.is_some(),
                        data_count,
                    };
                    let body = decode_body(body_bytes, ft.params.len(), &ctx)?;
                    bodies.push(body);
                }
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in code section"));
                }
            }
            11 => parse_data_section(payload, memory.is_some(), &mut data)?,
            12 => {
                let mut sr = Reader::new(payload);
                let dc = sr.read_u32()?;
                if !sr.eof() {
                    return Err(Trap::new("trailing bytes in data count section"));
                }
                data_count = Some(dc);
            }
            _ => return Err(Trap::new("unreachable section id")),
        }
    }

    if bodies.len() != func_type_indices.len() {
        return Err(Trap::new(
            "function and code section have inconsistent lengths",
        ));
    }
    if let Some(dc) = data_count {
        if dc as usize != data.len() {
            return Err(Trap::new(
                "data count and data section have inconsistent lengths",
            ));
        }
    }

    // Initial memory: at least `min`, grown to cover active data segment ends.
    let mut initial_pages = memory.map(|m| m.min).unwrap_or(0);
    for seg in &data {
        if let Some(off) = seg.offset {
            if !seg.bytes.is_empty() {
                let end = off as u64 + seg.bytes.len() as u64;
                let pages = (end + 65535) / 65536;
                if pages > MAX_MEMORY_PAGES as u64 {
                    return Err(Trap::new("active data segment exceeds maximum memory size"));
                }
                if (pages as u32) > initial_pages {
                    initial_pages = pages as u32;
                }
            }
        }
    }
    if let Some(m) = memory {
        if let Some(mx) = m.max {
            if initial_pages > mx {
                return Err(Trap::new(
                    "active data segment exceeds declared memory maximum",
                ));
            }
        }
    }

    Ok(Module {
        types,
        imports,
        func_type_indices,
        bodies: bodies.into_iter().map(Rc::new).collect(),
        table,
        memory,
        globals,
        exports,
        start,
        elems,
        data,
        initial_pages,
    })
}
