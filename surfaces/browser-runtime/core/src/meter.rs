//! Deterministic fuel metering by module rewrite.
//!
//! Browser engines have no fuel or interrupt API, so the limit has to live in
//! the module. Every straight-line run of operators charges its length on
//! entry to a private mutable global, and traps when the global goes negative.
//! Loops, branches and calls always start a new run, so no unbounded path can
//! execute without paying. The rewrite happens inside the runtime after
//! admission. `/code/bin/step.wasm` and its hash never change.
//!
//! Bulk memory and table operators also pay for their length, read from the
//! operand stack just before they run.
use std::convert::Infallible;
use wasm_encoder::reencode::{Error, Reencode};
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, ExportKind, ExportSection, Function, GlobalSection,
    GlobalType, Instruction as I, Module, ValType,
};
use wasmparser::{FunctionBody, Operator as O, Parser, Payload, TypeRef};

/// Export through which the host reads and refills fuel. Admission has already
/// run, so a guest that exports the same name is refused here.
pub const FUEL_EXPORT: &str = "__coglet_fuel";

/// Bytes, or table elements, that one unit of fuel moves in a bulk operator.
const BULK_SHIFT: i64 = 4;

struct Meter {
    fuel: u32,
    has_globals: bool,
    /// Parameter counts of the module's own functions still to be rewritten.
    params: std::vec::IntoIter<u32>,
}

/// Operators whose top operand is the number of bytes or elements to touch.
fn is_bulk(op: &O<'_>) -> bool {
    matches!(
        op,
        O::MemoryFill { .. }
            | O::MemoryCopy { .. }
            | O::MemoryInit { .. }
            | O::TableFill { .. }
            | O::TableCopy { .. }
            | O::TableInit { .. }
            | O::TableGrow { .. }
    )
}

/// Operators after which control may arrive from, or go to, somewhere else.
fn ends_run(op: &O<'_>) -> bool {
    matches!(
        op,
        O::Loop { .. }
            | O::If { .. }
            | O::Else
            | O::End
            | O::Br { .. }
            | O::BrIf { .. }
            | O::BrTable { .. }
            | O::Return
            | O::Unreachable
            | O::Call { .. }
            | O::CallIndirect { .. }
    )
}

fn charge(f: &mut Function, fuel: u32, cost: i64) {
    f.instruction(&I::GlobalGet(fuel));
    f.instruction(&I::I64Const(cost));
    settle(f, fuel);
}

/// Charge for the length on top of the stack, and leave it there.
fn charge_bulk(f: &mut Function, fuel: u32, length: u32) {
    f.instruction(&I::LocalSet(length));
    f.instruction(&I::GlobalGet(fuel));
    f.instruction(&I::LocalGet(length));
    f.instruction(&I::I64ExtendI32U);
    f.instruction(&I::I64Const(BULK_SHIFT));
    f.instruction(&I::I64ShrU);
    settle(f, fuel);
    f.instruction(&I::LocalGet(length));
}

/// Subtract the cost on the stack from the fuel below it, and trap if spent.
fn settle(f: &mut Function, fuel: u32) {
    f.instruction(&I::I64Sub);
    f.instruction(&I::GlobalSet(fuel));
    f.instruction(&I::GlobalGet(fuel));
    f.instruction(&I::I64Const(0));
    f.instruction(&I::I64LtS);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::Unreachable);
    f.instruction(&I::End);
}

impl Meter {
    fn fuel_global(&self, globals: &mut GlobalSection) {
        globals.global(
            GlobalType {
                val_type: ValType::I64,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i64_const(0),
        );
    }
}

impl Reencode for Meter {
    type Error = Infallible;

    fn parse_global_section(
        &mut self,
        globals: &mut GlobalSection,
        section: wasmparser::GlobalSectionReader<'_>,
    ) -> Result<(), Error<Infallible>> {
        for global in section {
            self.parse_global(globals, global?)?;
        }
        self.fuel_global(globals);
        Ok(())
    }

    fn parse_export_section(
        &mut self,
        exports: &mut ExportSection,
        section: wasmparser::ExportSectionReader<'_>,
    ) -> Result<(), Error<Infallible>> {
        for export in section {
            self.parse_export(exports, export?)?;
        }
        exports.export(FUEL_EXPORT, ExportKind::Global, self.fuel);
        Ok(())
    }

    fn intersperse_section_hook(
        &mut self,
        module: &mut Module,
        _after: Option<wasm_encoder::SectionId>,
        before: Option<wasm_encoder::SectionId>,
    ) -> Result<(), Error<Infallible>> {
        // A module without its own globals still needs the section, in order.
        if before == Some(wasm_encoder::SectionId::Export) && !self.has_globals {
            let mut globals = GlobalSection::new();
            self.fuel_global(&mut globals);
            module.section(&globals);
        }
        Ok(())
    }

    fn parse_function_body(
        &mut self,
        code: &mut CodeSection,
        body: FunctionBody<'_>,
    ) -> Result<(), Error<Infallible>> {
        let mut locals = Vec::new();
        for local in body.get_locals_reader()? {
            let (count, ty) = local?;
            locals.push((count, self.val_type(ty)?));
        }
        let params = self.params.next().unwrap_or(0);
        let length = params + locals.iter().map(|(count, _)| count).sum::<u32>();
        locals.push((1, ValType::I32));
        let mut f = Function::new(locals);
        let mut run = Vec::new();
        for op in body.get_operators_reader()? {
            let op = op?;
            let bulk = is_bulk(&op);
            let last = bulk || ends_run(&op);
            run.push(self.instruction(op)?);
            if last {
                charge(&mut f, self.fuel, run.len() as i64);
                let end = run.pop();
                for instruction in run.drain(..) {
                    f.instruction(&instruction);
                }
                if bulk {
                    charge_bulk(&mut f, self.fuel, length);
                }
                end.iter().for_each(|i| {
                    f.instruction(i);
                });
            }
        }
        // A body always finishes with `end`, which flushes the last run.
        debug_assert!(run.is_empty());
        code.function(&f);
        Ok(())
    }
}

/// Rewrite an admitted module. The result is only ever handed to the engine.
pub fn meter(wasm: &[u8]) -> Result<Vec<u8>, String> {
    let mut globals = 0;
    let mut has_globals = false;
    let mut types = Vec::new();
    let mut params = Vec::new();
    let text = |e: wasmparser::BinaryReaderError| e.to_string();
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.map_err(|e| e.to_string())? {
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    types.push(ty.map_err(text)?.params().len() as u32);
                }
            }
            Payload::FunctionSection(section) => {
                for ty in section {
                    let ty = ty.map_err(text)? as usize;
                    params.push(*types.get(ty).ok_or("unknown function type")?);
                }
            }
            Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    if matches!(import.map_err(|e| e.to_string())?.ty, TypeRef::Global(_)) {
                        globals += 1;
                    }
                }
            }
            Payload::GlobalSection(section) => {
                has_globals = true;
                globals += section.count();
            }
            Payload::ExportSection(exports) => {
                for export in exports {
                    if export.map_err(|e| e.to_string())?.name == FUEL_EXPORT {
                        return Err("guest exports the reserved fuel global".into());
                    }
                }
            }
            _ => {}
        }
    }
    let mut module = Module::new();
    Meter {
        fuel: globals,
        has_globals,
        params: params.into_iter(),
    }
    .parse_core_module(&mut module, Parser::new(0), wasm)
    .map_err(|e| e.to_string())?;
    Ok(module.finish())
}
