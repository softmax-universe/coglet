//! Engine-neutral host seam for one attempt: ABI imports go to the staged
//! `StepHost`, WASI file calls to a copy-on-write overlay. No ambient host I/O.
use crate::{Result, StepHost};
use coglet_engine::{GuestMemory, Host, StepBudget};
use coglet_wasi::Wasi;
use serde_json::{Value, json};

pub(super) struct TransactionHost<'a> {
    host: &'a mut StepHost,
    pub(super) wasi: Wasi,
}
impl TransactionHost<'_> {
    pub(super) fn new(host: &mut StepHost) -> Result<TransactionHost<'_>> {
        let wasi = host.files.begin_step()?;
        Ok(TransactionHost { host, wasi })
    }
    pub(super) fn commit(self) -> Result<()> {
        self.host.files.commit_step(self.wasi)
    }
}
impl Host for TransactionHost<'_> {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        budget: &mut StepBudget,
    ) -> coglet_engine::Result<u32> {
        budget.check_deadline()?;
        if module == "coglet_v0"
            && (["emit", "timer", "llm", "log"].contains(&name)
                || (name == "read" && self.host.read_context.is_some()))
            && args.len() == 2
        {
            let ptr = u32::try_from(args[0]).map_err(|_| coglet_engine::Error::InvalidPointer)?;
            let len = u32::try_from(args[1]).map_err(|_| coglet_engine::Error::InvalidPointer)?;
            let raw = memory.read(ptr, len)?;
            let result = self.host.import(name, &raw).map_err(|error| {
                if error == "resource_exhausted: host call diagnostics" {
                    coglet_engine::Error::HostBytesExhausted
                } else {
                    coglet_engine::Error::Trap(error)
                }
            })?;
            if name == "log" && result == 0 {
                self.host
                    .files
                    .sync_events_log(&mut self.wasi)
                    .map_err(coglet_engine::Error::Trap)?;
            }
            budget.check_deadline()?;
            return Ok(result as u32);
        }
        if module == "wasi_snapshot_preview1" {
            let result = self.wasi.call(name, args, memory, budget);
            self.host.log_stream.extend(self.wasi.take_appends());
            return result;
        }
        Err(coglet_engine::Error::UnqualifiedModule)
    }
}

pub(super) fn engine_failure(error: coglet_engine::Error) -> Value {
    use coglet_engine::Error::*;
    let (kind, code) = match &error {
        ComputeExhausted => ("compute", "resource_exhausted"),
        MemoryExhausted => ("memory", "resource_exhausted"),
        HostBytesExhausted => ("host_bytes", "resource_exhausted"),
        DeadlineExceeded => ("wall", "deadline_exceeded"),
        InvalidPointer | InvalidArgument => ("invalid_argument", "invalid_argument"),
        GuestReturn(_) | GuestExit(_) => ("guest_return", "invalid_argument"),
        _ => ("trap", "unavailable"),
    };
    json!({"kind":kind,"error":{"code":code,"message":error.to_string(),"retryable":false}})
}
