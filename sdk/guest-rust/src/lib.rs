//! Guest ABI 1.0. Successful imports stage effects, not external completion.
//! No ambient time or randomness is used; contexts receive recorded runtime inputs.
pub mod attention_context;
pub mod belief_ledger;
pub mod calibration_records;
pub mod cbor;
pub mod chat;
#[cfg(feature = "database")]
pub mod database;
pub mod explicit_state;
pub mod last_seen;
pub mod narrator_diary;
pub mod planning_prompt;
pub mod reader_perspective;
pub mod speech_act;

pub mod r#box;
pub mod composite_score;
pub mod decision;
pub mod noul_screen;
pub mod paired_choice_eval;
pub mod prefix_compaction;
pub mod prompt_prefix_lint;
pub mod recall_reinforcement;
pub mod recall_selection;
pub mod recorded_choice;
pub mod recorded_score;
pub mod retention_decay;
pub mod score;
pub mod skill_capsule;
pub mod tool_deferral;
pub mod tool_overhead;
pub mod unbidden_recall;
pub mod watch_expr;
pub mod weighted_score;

#[cfg(feature = "async-read")]
pub mod read_reply;
#[cfg(feature = "async-read")]
pub use coglet_types::staged_read::Request as ReadRequest;

pub use coglet_types::{Action, Event, LlmRequest, LogEntry, TimerRequest};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    InvalidArgument,
    PermissionDenied,
    ResourceExhausted,
    Conflict,
    Reserved(i32),
    Encoding(String),
    FileSystem(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Timer,
    Emit,
    Llm,
    Log,
}

/// Host boundary. Implementations copy the argument before reentry.
pub trait Host {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32;
    /// Hosts must explicitly implement ABI 1.2; old hosts deny without effects.
    #[cfg(feature = "async-read")]
    fn stage_read(&mut self, _bytes: &[u8]) -> i32 {
        2
    }
    /// Native engines supply a transactional overlay, never an ambient host path.
    fn read_file(&mut self, _path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Err(HostError::PermissionDenied)
    }
    /// Optional bounded filesystem read, using the existing filesystem ABI.
    /// Hosts which cannot support it deny, never read an unbounded file first.
    fn read_file_range(
        &mut self,
        _path: &str,
        _offset: u64,
        _limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Err(HostError::PermissionDenied)
    }
    fn write_file(&mut self, _path: &str, _bytes: &[u8]) -> Result<(), HostError> {
        Err(HostError::PermissionDenied)
    }
    /// Removes a file, if it is there. Part of the same transaction as writes.
    fn remove_file(&mut self, _path: &str) -> Result<(), HostError> {
        Err(HostError::PermissionDenied)
    }
}

pub use coglet_guest_macros::coglet;

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod __private {
    use super::*;
    use std::cell::RefCell;

    // wasi-libc's futex timeout slow path otherwise retains a clock import,
    // even for a single-threaded guest that never asks for time. Bind that
    // symbol to a deterministic trap: a dependency requesting ambient time
    // must abort, never observe or synthesize a timestamp.
    #[unsafe(no_mangle)]
    pub extern "C" fn __imported_wasi_snapshot_preview1_clock_time_get(
        _clock: u32,
        _precision: u64,
        _result: u32,
    ) -> u32 {
        std::arch::wasm32::unreachable()
    }
    thread_local! { static BUFFERS: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) }; }

    #[link(wasm_import_module = "coglet_v0")]
    unsafe extern "C" {
        fn timer(ptr: u32, len: u32) -> i32;
        fn emit(ptr: u32, len: u32) -> i32;
        fn llm(ptr: u32, len: u32) -> i32;
        fn log(ptr: u32, len: u32) -> i32;
        #[cfg(feature = "async-read")]
        fn read(ptr: u32, len: u32) -> i32;
    }
    pub struct Imports;
    impl Host for Imports {
        #[cfg(feature = "async-read")]
        fn stage_read(&mut self, bytes: &[u8]) -> i32 {
            let Ok(len) = u32::try_from(bytes.len()) else {
                return 1;
            };
            // SAFETY: synchronous staging copies bytes before returning.
            unsafe { read(bytes.as_ptr() as u32, len) }
        }
        fn read_file_range(
            &mut self,
            path: &str,
            offset: u64,
            limit: usize,
        ) -> Result<Option<Vec<u8>>, HostError> {
            use std::io::{Read, Seek, SeekFrom};
            if limit > 8 * 1024 * 1024 {
                return Err(HostError::ResourceExhausted);
            }
            let mut file = match std::fs::File::open(path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(HostError::FileSystem(e.to_string())),
            };
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| HostError::FileSystem(e.to_string()))?;
            let mut out = Vec::new();
            file.take(limit as u64)
                .read_to_end(&mut out)
                .map_err(|e| HostError::FileSystem(e.to_string()))?;
            Ok(Some(out))
        }
        fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
            match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(HostError::FileSystem(error.to_string())),
            }
        }
        fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
            std::fs::write(path, bytes).map_err(|error| HostError::FileSystem(error.to_string()))
        }
        fn remove_file(&mut self, path: &str) -> Result<(), HostError> {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(HostError::FileSystem(error.to_string()))
                }
                _ => Ok(()),
            }
        }
        fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
            let Ok(len) = u32::try_from(bytes.len()) else {
                return 1;
            };
            let ptr = bytes.as_ptr() as u32;
            // SAFETY: each import is synchronous and must copy these live bytes.
            unsafe {
                match operation {
                    Operation::Timer => timer(ptr, len),
                    Operation::Emit => emit(ptr, len),
                    Operation::Llm => llm(ptr, len),
                    Operation::Log => log(ptr, len),
                }
            }
        }
    }
    pub fn allocate(len: u32) -> u32 {
        let bytes = vec![0; len as usize];
        let ptr = bytes.as_ptr() as u32;
        BUFFERS.with(|buffers| buffers.borrow_mut().push(bytes));
        ptr
    }
    pub fn invoke<F>(ptr: u32, len: u32, step: u64, time: u64, seed: u64, function: F) -> i32
    where
        F: FnOnce(&mut Context<'_, Imports>, &[Event]) -> Result<(), HostError>,
    {
        invoke_raw(ptr, len, step, time, seed, |ctx, bytes| {
            function(ctx, &decode_events(bytes)?)
        })
    }
    pub fn invoke_raw<F>(ptr: u32, len: u32, step: u64, time: u64, seed: u64, function: F) -> i32
    where
        F: FnOnce(&mut Context<'_, Imports>, &[u8]) -> Result<(), HostError>,
    {
        // Take the buffer out rather than copy it; the rest are dropped below.
        let input = BUFFERS.with(|cell| {
            let mut buffers = cell.borrow_mut();
            let (index, offset, end) = buffers.iter().enumerate().find_map(|(index, b)| {
                let offset = ptr.checked_sub(b.as_ptr() as u32)? as usize;
                let end = offset.checked_add(len as usize)?;
                (end <= b.len()).then_some((index, offset, end))
            })?;
            Some((buffers.swap_remove(index), offset, end))
        });
        let result = input
            .ok_or(HostError::InvalidArgument)
            .and_then(|(buffer, offset, end)| {
                function(
                    &mut Context::new(&mut Imports, step, time, seed),
                    &buffer[offset..end],
                )
            });
        BUFFERS.with(|buffers| buffers.borrow_mut().clear());
        if result.is_ok() { 0 } else { 1 }
    }
}

pub struct Context<'a, H: Host> {
    host: &'a mut H,
    pub step: u64,
    pub logical_time: u64,
    pub seed: u64,
    index: u64,
}
impl<'a, H: Host> Context<'a, H> {
    pub fn new(host: &'a mut H, step: u64, logical_time: u64, seed: u64) -> Self {
        Self {
            host,
            step,
            logical_time,
            seed,
            index: 0,
        }
    }
    /// Deterministic 128-bit effect ID; the host still enforces lifetime uniqueness.
    /// Trace-local steps/seeds can repeat: use a persistent generation in the seed
    /// policy or a persistent guest ID ledger across trace resets.
    pub fn next_id(&mut self) -> Result<String, HostError> {
        let index = self.index;
        self.index = index.checked_add(1).ok_or(HostError::ResourceExhausted)?;
        let mut hash = Sha256::new();
        hash.update(b"coglet-guest-id-v0");
        hash.update(self.seed.to_be_bytes());
        hash.update(self.step.to_be_bytes());
        hash.update(index.to_be_bytes());
        Ok(hash.finalize()[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }
    fn send<T: Serialize>(
        &mut self,
        op: Operation,
        rule: &str,
        value: &T,
    ) -> Result<(), HostError> {
        let bytes = coglet_types::encode_typed(rule, value).map_err(HostError::Encoding)?;
        self.send_bytes(op, &bytes)
    }
    fn send_bytes(&mut self, op: Operation, bytes: &[u8]) -> Result<(), HostError> {
        match self.host.call(op, bytes) {
            0 => Ok(()),
            1 => Err(HostError::InvalidArgument),
            2 => Err(HostError::PermissionDenied),
            3 => Err(HostError::ResourceExhausted),
            4 => Err(HostError::Conflict),
            n => Err(HostError::Reserved(n)),
        }
    }
    pub fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.host.read_file(path)
    }
    pub fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        if limit > 8 * 1024 * 1024 {
            return Err(HostError::ResourceExhausted);
        }
        self.host.read_file_range(path, offset, limit)
    }
    pub fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.host.write_file(path, bytes)
    }
    pub fn remove_file(&mut self, path: &str) -> Result<(), HostError> {
        self.host.remove_file(path)
    }
    pub fn timer(&mut self, id: &str, at: u64) -> Result<(), HostError> {
        self.send(
            Operation::Timer,
            "abi::timer-request",
            &TimerRequest {
                id: id.to_owned(),
                at,
            },
        )
    }
    pub fn emit(&mut self, action: &Action) -> Result<(), HostError> {
        self.send(Operation::Emit, "common::action", action)
    }
    /// Emit an action whose `args` map is already encoded, and return its fresh
    /// id. Checks nothing itself: the host refuses a malformed action.
    pub fn emit_raw(
        &mut self,
        coglet: &str,
        capability: &str,
        args: &[u8],
        deadline: u64,
        correlation_id: &str,
    ) -> Result<String, HostError> {
        let id = self.next_id()?;
        let mut action = cbor::Writer::new();
        action.map(6).text("id").text(&id);
        action.text("args").raw(args);
        action.text("coglet").text(coglet);
        action.text("deadline").uint(deadline);
        action.text("capability").text(capability);
        action.text("correlation_id").text(correlation_id);
        self.send_bytes(Operation::Emit, &action.into_bytes())?;
        Ok(id)
    }
    pub fn llm(&mut self, request: &LlmRequest) -> Result<(), HostError> {
        if !matches!(request.capability.as_str(), "llm.complete" | "llm.chat") {
            return Err(HostError::InvalidArgument);
        }
        self.send(Operation::Llm, "abi::llm-request", request)
    }
    /// Stage an ABI 1.2 asynchronous read, never sample or await an adapter.
    /// The embedding runtime must independently opt into the versioned profile.
    #[cfg(feature = "async-read")]
    pub fn read(&mut self, request: &ReadRequest) -> Result<(), HostError> {
        let bytes = request.encode().map_err(HostError::Encoding)?;
        match self.host.stage_read(&bytes) {
            0 => Ok(()),
            1 => Err(HostError::InvalidArgument),
            2 => Err(HostError::PermissionDenied),
            3 => Err(HostError::ResourceExhausted),
            4 => Err(HostError::Conflict),
            n => Err(HostError::Reserved(n)),
        }
    }
    pub fn log(&mut self, entry: &LogEntry) -> Result<(), HostError> {
        self.send(Operation::Log, "abi::log-entry", entry)
    }
}

/// Decode and validate a nonempty batch; preserve unsigned 64-bit inputs exactly.
pub fn decode_events(bytes: &[u8]) -> Result<Vec<Event>, HostError> {
    let value = coglet_types::decode_profile(bytes).map_err(HostError::Encoding)?;
    let coglet_types::Value::Array(events) = value else {
        return Err(HostError::InvalidArgument);
    };
    if events.is_empty() {
        return Err(HostError::InvalidArgument);
    }
    events
        .into_iter()
        .map(|event| {
            coglet_types::validate("common::event", &event).map_err(HostError::Encoding)?;
            event
                .deserialized()
                .map_err(|e| HostError::Encoding(e.to_string()))
        })
        .collect()
}
