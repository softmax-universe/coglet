//! Deterministic fuel metering by module rewrite.
//!
//! Browser engines have no fuel or interrupt API, so the limit has to live in
//! the module. Every straight-line run of operators charges its length on
//! entry to a private mutable global, and traps when the global goes negative.
//! Loops, branches and calls always start a new run, so no unbounded path can
//! execute without paying. The rewrite happens inside the runtime after
//! admission. `/code/bin/step.wasm` and its hash never change.
//!
//! Known gap: bulk memory operators cost one unit whatever their length. They
//! are bounded by linear memory size, but a guest can still make each unit
//! expensive.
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

struct Meter {
    fuel: u32,
    has_globals: bool,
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
        let mut f = Function::new(locals);
        let mut run = Vec::new();
        for op in body.get_operators_reader()? {
            let op = op?;
            let last = ends_run(&op);
            run.push(self.instruction(op)?);
            if last {
                charge(&mut f, self.fuel, run.len() as i64);
                run.drain(..).for_each(|i| {
                    f.instruction(&i);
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
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.map_err(|e| e.to_string())? {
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
    }
    .parse_core_module(&mut module, Parser::new(0), wasm)
    .map_err(|e| e.to_string())?;
    Ok(module.finish())
}
