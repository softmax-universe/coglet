//! Pure original→output rewrite. No keys, network, registry or clock.
use crate::{
    F32_CANON, F64_CANON, PROFILE, Refuse, profile_bytes, sha256_hex, transform_source_bytes,
};
use wasm_encoder::reencode::{Error as ReencodeError, Reencode};
use wasm_encoder::{CodeSection, Function, Ieee32, Ieee64, Instruction as I, Module, ValType};
use wasmparser::{Encoding, FuncType, Parser, Payload, TypeRef, Validator, WasmFeatures};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pins {
    pub profile: String,
    pub max_bytes: usize,
    pub max_ops: u32,
    pub max_locals: u32,
}

impl Default for Pins {
    fn default() -> Self {
        Self {
            profile: PROFILE.into(),
            max_bytes: 1_048_576,
            max_ops: 100_000,
            max_locals: 4096,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestRecord {
    pub parameters: Pins,
    pub profile: String,
    pub original_sha256: String,
    pub output_sha256: String,
    pub transform_source_sha256: String,
    pub profile_bytes_sha256: String,
    pub wrapped: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    pub original: Vec<u8>,
    pub output: Vec<u8>,
    pub record: DigestRecord,
}

pub fn rewrite(original: &[u8], pins: &Pins) -> Result<Rewrite, Refuse> {
    if pins.profile != PROFILE && pins.profile != crate::READ_PROFILE {
        return Err(Refuse::Unsupported("profile"));
    }
    if original.len() > pins.max_bytes {
        return Err(Refuse::Limit);
    }
    admit_subset(original, pins)?;
    let wrapped = count_wraps(original)?;
    if wrapped > pins.max_ops {
        return Err(Refuse::Limit);
    }
    let output = if wrapped == 0 {
        original.to_vec()
    } else {
        canonicalize(original)?
    };
    if output.len() > pins.max_bytes {
        return Err(Refuse::Limit);
    }
    admit_subset(&output, pins)?;
    let record = DigestRecord {
        parameters: pins.clone(),
        profile: pins.profile.clone(),
        original_sha256: sha256_hex(original),
        output_sha256: sha256_hex(&output),
        transform_source_sha256: sha256_hex(transform_source_bytes()),
        profile_bytes_sha256: sha256_hex(if pins.profile == crate::READ_PROFILE {
            include_bytes!("../READ_PROFILE.md").as_slice()
        } else {
            profile_bytes()
        }),
        wrapped,
    };
    Ok(Rewrite {
        original: original.to_vec(),
        output,
        record,
    })
}

fn features() -> WasmFeatures {
    WasmFeatures::MUTABLE_GLOBAL
        | WasmFeatures::SIGN_EXTENSION
        | WasmFeatures::SATURATING_FLOAT_TO_INT
        | WasmFeatures::MULTI_VALUE
        | WasmFeatures::BULK_MEMORY
        | WasmFeatures::REFERENCE_TYPES
        | WasmFeatures::FLOATS
}

fn admit_subset(bytes: &[u8], pins: &Pins) -> Result<(), Refuse> {
    Validator::new_with_features(features())
        .validate_all(bytes)
        .map_err(|_| Refuse::Malformed)?;
    let mut types = Vec::new();
    let mut ops = 0u32;
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(|_| Refuse::Malformed)? {
            Payload::Version { encoding, .. } => {
                if encoding != Encoding::Module {
                    return Err(Refuse::Unsupported("component"));
                }
            }
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    types.push(ty.map_err(|_| Refuse::Unsupported("gc"))?);
                }
            }
            Payload::ImportSection(section) => {
                for import in section.into_imports() {
                    let import = import.map_err(|_| Refuse::Malformed)?;
                    let TypeRef::Func(index) = import.ty else {
                        return Err(Refuse::Unsupported("non-func-import"));
                    };
                    let ty = types.get(index as usize).ok_or(Refuse::Malformed)?;
                    if !allowed_import(
                        import.module,
                        import.name,
                        ty,
                        pins.profile == crate::READ_PROFILE,
                    ) {
                        return Err(Refuse::Unsupported("import"));
                    }
                }
            }
            Payload::MemorySection(section) => {
                for memory in section {
                    let m = memory.map_err(|_| Refuse::Malformed)?;
                    if m.shared {
                        return Err(Refuse::Unsupported("shared-memory"));
                    }
                    if m.memory64 {
                        return Err(Refuse::Unsupported("memory64"));
                    }
                }
            }
            Payload::StartSection { .. } => return Err(Refuse::Unsupported("start")),
            Payload::CodeSectionEntry(body) => {
                let mut locals = 0u32;
                for local in body.get_locals_reader().map_err(|_| Refuse::Malformed)? {
                    let (count, _) = local.map_err(|_| Refuse::Malformed)?;
                    locals = locals.checked_add(count).ok_or(Refuse::Limit)?;
                    if locals > pins.max_locals {
                        return Err(Refuse::Limit);
                    }
                }
                let reader = body.get_operators_reader().map_err(|_| Refuse::Malformed)?;
                for op in reader {
                    let op = op.map_err(|_| Refuse::Malformed)?;
                    ops = ops.checked_add(1).ok_or(Refuse::Limit)?;
                    if ops > pins.max_ops {
                        return Err(Refuse::Limit);
                    }
                    let _ = op;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn allowed_import(module: &str, name: &str, ty: &FuncType, allow_read: bool) -> bool {
    use wasmparser::ValType::I32;
    let sig = |p: &[wasmparser::ValType], r: &[wasmparser::ValType]| {
        ty.params() == p && ty.results() == r
    };
    if module == "coglet_v0" {
        return (["timer", "emit", "llm", "log"].contains(&name) || (allow_read && name == "read"))
            && sig(&[I32, I32], &[I32]);
    }
    if module != "wasi_snapshot_preview1" {
        return false;
    }
    // This profile intentionally admits a strict subset of frozen R4, but never
    // relaxes its signatures. Keep the table cross-tested against Engine loading.
    use wasmparser::ValType::I64;
    let params: &[wasmparser::ValType] = match name {
        "args_get" | "args_sizes_get" | "environ_get" | "environ_sizes_get" | "fd_fdstat_get"
        | "fd_filestat_get" | "fd_prestat_get" => &[I32, I32],
        "fd_close" | "fd_datasync" | "fd_sync" => &[I32],
        "fd_prestat_dir_name"
        | "path_create_directory"
        | "path_remove_directory"
        | "path_unlink_file" => &[I32, I32, I32],
        "fd_read" | "fd_write" => &[I32, I32, I32, I32],
        "fd_seek" => &[I32, I64, I32, I32],
        "path_open" => &[I32, I32, I32, I32, I32, I64, I64, I32, I32],
        "proc_exit" => return sig(&[I32], &[]),
        _ => return false,
    };
    sig(params, &[I32])
}

fn wrap_kind(op: &wasmparser::Operator<'_>) -> Option<u8> {
    use wasmparser::Operator::*;
    match op {
        F32Add | F32Sub | F32Mul | F32Div | F32Sqrt | F32Ceil | F32Floor | F32Trunc
        | F32Nearest | F32Min | F32Max | F32DemoteF64 => Some(32),
        F64Add | F64Sub | F64Mul | F64Div | F64Sqrt | F64Ceil | F64Floor | F64Trunc
        | F64Nearest | F64Min | F64Max | F64PromoteF32 => Some(64),
        _ => None,
    }
}

fn count_wraps(bytes: &[u8]) -> Result<u32, Refuse> {
    let mut n = 0u32;
    for payload in Parser::new(0).parse_all(bytes) {
        if let Payload::CodeSectionEntry(body) = payload.map_err(|_| Refuse::Malformed)? {
            let reader = body.get_operators_reader().map_err(|_| Refuse::Malformed)?;
            for op in reader {
                if wrap_kind(&op.map_err(|_| Refuse::Malformed)?).is_some() {
                    n += 1;
                }
            }
        }
    }
    Ok(n)
}

fn param_counts(bytes: &[u8]) -> Result<Vec<u32>, Refuse> {
    let mut types = Vec::new();
    let mut fn_types = Vec::new();
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(|_| Refuse::Malformed)? {
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    types.push(ty.map_err(|_| Refuse::Malformed)?.params().len() as u32);
                }
            }
            Payload::FunctionSection(section) => {
                for t in section {
                    fn_types.push(t.map_err(|_| Refuse::Malformed)?);
                }
            }
            _ => {}
        }
    }
    fn_types
        .into_iter()
        .map(|t| types.get(t as usize).copied().ok_or(Refuse::Malformed))
        .collect()
}

struct Canon {
    nparams: Vec<u32>,
    next: usize,
}

impl Reencode for Canon {
    type Error = std::convert::Infallible;

    fn parse_function_body(
        &mut self,
        code: &mut CodeSection,
        func: wasmparser::FunctionBody<'_>,
    ) -> Result<(), ReencodeError<Self::Error>> {
        let mut n = self.nparams[self.next];
        self.next += 1;
        let mut locals = Vec::new();
        for local in func.get_locals_reader()? {
            let (c, t) = local?;
            n += c;
            locals.push((c, self.val_type(t)?));
        }
        let needs = {
            let mut yes = false;
            for op in func.get_operators_reader()? {
                if wrap_kind(&op?).is_some() {
                    yes = true;
                    break;
                }
            }
            yes
        };
        if needs {
            locals.push((1, ValType::F32));
            locals.push((1, ValType::F64));
        }
        let (t32, t64) = (n, n + 1);
        let mut f = Function::new(locals);
        for op in func.get_operators_reader()? {
            let op = op?;
            let kind = wrap_kind(&op);
            f.instruction(&self.instruction(op)?);
            match kind {
                Some(32) => {
                    f.instruction(&I::LocalSet(t32));
                    f.instruction(&I::LocalGet(t32));
                    f.instruction(&I::F32Const(Ieee32::from(f32::from_bits(F32_CANON))));
                    f.instruction(&I::LocalGet(t32));
                    f.instruction(&I::LocalGet(t32));
                    f.instruction(&I::F32Eq);
                    f.instruction(&I::Select);
                }
                Some(64) => {
                    f.instruction(&I::LocalSet(t64));
                    f.instruction(&I::LocalGet(t64));
                    f.instruction(&I::F64Const(Ieee64::from(f64::from_bits(F64_CANON))));
                    f.instruction(&I::LocalGet(t64));
                    f.instruction(&I::LocalGet(t64));
                    f.instruction(&I::F64Eq);
                    f.instruction(&I::Select);
                }
                _ => {}
            }
        }
        code.function(&f);
        Ok(())
    }
}

fn canonicalize(bytes: &[u8]) -> Result<Vec<u8>, Refuse> {
    let nparams = param_counts(bytes)?;
    let mut c = Canon { nparams, next: 0 };
    let mut module = Module::new();
    c.parse_core_module(&mut module, Parser::new(0), bytes)
        .map_err(|_| Refuse::Malformed)?;
    Ok(module.finish())
}
