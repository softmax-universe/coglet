//! Step execution over any caller-supplied `coglet_engine::Engine`.
//!
//! `NativeEngine` stays the only production route on devices. This adapter lets
//! an embedding host that owns a different engine, such as a browser, run the
//! same coordinator, filesystem overlay, effect staging and journal. It admits
//! and executes exactly like the native route but has no Work, ABI 1.2 read or
//! database support: those manifests are refused.
use super::transaction_host::{TransactionHost, engine_failure};
use crate::{Engine, EngineReport, Result, StepHost, cbor, validate};
use coglet_engine::{Engine as SharedEngine, Instance, Limits, StepInput};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const RUNTIME_BYTES: u32 = 8 * 1024 * 1024;
const STACK_BYTES: u32 = 64 * 1024;

pub struct PortableEngine<E: SharedEngine> {
    engine: E,
    code: Vec<u8>,
    module: E::Module,
    prepared: Option<(E::Instance, StepInput, Instant, u32)>,
}

fn limits(budgets: &Value, started: Instant) -> Result<Limits> {
    validate("budgets", budgets)?;
    let field = |name: &str| budgets[name].as_u64().ok_or(format!("missing {name}"));
    Ok(Limits {
        compute_mode: budgets["compute_mode"]
            .as_str()
            .ok_or("missing compute_mode")?
            .into(),
        compute: field("compute")?,
        memory_pages: u32::try_from(field("memory_pages")?).map_err(|e| e.to_string())?,
        host_bytes: field("host_bytes")?,
        runtime_bytes: RUNTIME_BYTES,
        stack_bytes: STACK_BYTES,
        deadline: started
            .checked_add(Duration::from_micros(field("wall_time_us")?))
            .ok_or("deadline overflow")?,
    })
}

impl<E: SharedEngine> PortableEngine<E> {
    pub fn new(engine: E, code: Vec<u8>, budgets: &Value) -> Result<Self> {
        let module = engine
            .load(&code, &limits(budgets, Instant::now())?)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            engine,
            code,
            module,
            prepared: None,
        })
    }
}

impl<E: SharedEngine> Engine for PortableEngine<E> {
    fn metadata(&self) -> Option<Value> {
        let metadata = self.engine.metadata();
        Some(json!({"build":metadata.build,"policy":metadata.compute_mode}))
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.prepared = None;
        let started = Instant::now();
        if host.read_context.is_some() {
            return Err("portable engine does not support ABI 1.2 reads".into());
        }
        if !host
            .files
            .decoded_fs()?
            .read("/code/bin/step.wasm")
            .is_ok_and(|bytes| bytes == self.code.as_slice())
        {
            return Err("portable engine code pin mismatch".into());
        }
        let limits = limits(&inputs["budgets"], started)?;
        let pages = limits.memory_pages;
        let instance = self
            .engine
            .instantiate(&self.module, limits)
            .map_err(|e| e.to_string())?;
        let field = |name: &str| inputs[name].as_u64().ok_or(format!("missing {name}"));
        let input = StepInput {
            events: cbor(&inputs["events"])?,
            step: field("step")?,
            logical_time: field("logical_time")?,
            seed: field("seed")?,
        };
        self.prepared = Some((instance, input, started, pages));
        Ok(())
    }
    fn execute(&mut self, _inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        let (instance, input, started, pages) = self
            .prepared
            .take()
            .ok_or("portable execution requires successful admission")?;
        let mut tx = TransactionHost::new(host)?;
        let outcome = instance.handle(input, &mut tx);
        let failure = outcome.result.err().map(engine_failure);
        if failure.is_none() {
            tx.commit()?;
        }
        Ok(EngineReport {
            usage: json!({"compute":outcome.compute_used,"host_bytes":outcome.host_bytes_used,
                "memory_pages":pages,
                "wall_time_us":u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)}),
            failure,
        })
    }
}
