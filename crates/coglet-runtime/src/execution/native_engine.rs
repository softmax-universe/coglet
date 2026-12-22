//! Opt-in, qualified interpreter route. No ambient host I/O.
use crate::{Engine, EngineReport, Result, StepHost, cbor, digest, validate};
use coglet_engine::{
    Engine as SharedEngine, GuestMemory, Host, Instance, Limits, StepBudget, StepInput,
};
use coglet_engine_wamr::{EntryError, Wamr};
use coglet_wasi::Wasi;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const PRE_ENTRY_DEADLINE: &str = "native engine deadline expired before guest entry";
const APP_GUEST_TRAP: &str = "app guest trapped (recorded in WAL)";
type NativeWake = Box<dyn FnOnce() -> Result<()> + Send>;

#[derive(Default, PartialEq, Eq)]
pub(super) enum AppGuestFault {
    #[default]
    Disabled,
    Armed,
    Trapped,
}

pub struct NativeEngine {
    code: Vec<u8>,
    read_profile: bool,
    rehearsal_reads: Option<Vec<String>>,
    admission_budgets: Value,
    /// Immutable admission proof for `code`; every step still gets a fresh native instance.
    module: coglet_engine_wamr::Module,
    runtime_bytes: u32,
    stack_bytes: u32,
    work_cutoff: Option<Instant>,
    prepared: Option<(coglet_engine_wamr::WamrInstance, StepInput, Instant, u32)>,
    #[cfg(test)]
    test_before_wamr: Option<Box<dyn FnOnce(Instant) + Send>>,
}
impl NativeEngine {
    pub fn new(
        code: Vec<u8>,
        budgets: &Value,
        runtime_bytes: u32,
        stack_bytes: u32,
    ) -> Result<Self> {
        Self::with_profile(code, budgets, runtime_bytes, stack_bytes, false)
    }
    pub(super) fn with_profile(
        code: Vec<u8>,
        budgets: &Value,
        runtime_bytes: u32,
        stack_bytes: u32,
        read_profile: bool,
    ) -> Result<Self> {
        // ABI 1.2 has one execution policy, shared with standalone replay.
        // Native pool/stack limits affect guest success and cannot silently be
        // changed by the offline verifier (they are not archive fields).
        if read_profile && (runtime_bytes != 8_388_608 || stack_bytes != 65_536) {
            return Err(
                "guest-read-1.2 requires runtime_bytes=8388608 and stack_bytes=65536".into(),
            );
        }
        let limits = Self::limits_for(budgets, runtime_bytes, stack_bytes, Instant::now())?;
        let module = Self::interpreter(read_profile)
            .load(&code, &limits)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            code,
            read_profile,
            rehearsal_reads: None,
            admission_budgets: budgets.clone(),
            module,
            runtime_bytes,
            stack_bytes,
            work_cutoff: None,
            prepared: None,
            #[cfg(test)]
            test_before_wamr: None,
        })
    }
    /// Offline Factory rehearsal: trap filesystem observations outside declared paths.
    /// Does not change ordinary execution or authorize any live effects.
    pub fn with_rehearsal_reads(mut self, paths: Vec<String>) -> Self {
        self.rehearsal_reads = Some(paths);
        self
    }
    fn interpreter(read_profile: bool) -> Wamr {
        let engine = Wamr::interpreter();
        if read_profile {
            engine.allow_read()
        } else {
            engine
        }
    }
    fn limits(&self, budgets: &Value, started: Instant) -> Result<Limits> {
        let mut limits = Self::limits_for(budgets, self.runtime_bytes, self.stack_bytes, started)?;
        if let Some(cutoff) = self.work_cutoff {
            limits.deadline = limits.deadline.min(cutoff);
        }
        Ok(limits)
    }
    fn limits_for(
        budgets: &Value,
        runtime_bytes: u32,
        stack_bytes: u32,
        started: Instant,
    ) -> Result<Limits> {
        validate("budgets", budgets)?;
        Ok(Limits {
            compute_mode: budgets["compute_mode"]
                .as_str()
                .ok_or("compute mode")?
                .into(),
            compute: budgets["compute"].as_u64().ok_or("compute")?,
            memory_pages: u32::try_from(budgets["memory_pages"].as_u64().ok_or("memory pages")?)
                .map_err(|_| "memory pages overflow")?,
            host_bytes: budgets["host_bytes"].as_u64().ok_or("host bytes")?,
            runtime_bytes,
            stack_bytes,
            deadline: started
                .checked_add(Duration::from_micros(
                    budgets["wall_time_us"].as_u64().ok_or("wall time")?,
                ))
                .ok_or("deadline overflow")?,
        })
    }
}
struct TransactionHost<'a> {
    host: &'a mut StepHost,
    wasi: Wasi,
}
impl TransactionHost<'_> {
    fn new(host: &mut StepHost) -> Result<TransactionHost<'_>> {
        let wasi = host.files.begin_step()?;
        Ok(TransactionHost { host, wasi })
    }
    fn commit(self) -> Result<()> {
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
impl Engine for NativeEngine {
    fn metadata(&self) -> Option<Value> {
        let metadata = Wamr::interpreter().metadata();
        Some(json!({"build":metadata.build,"policy":metadata.compute_mode}))
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.prepared = None;
        let started = Instant::now();
        if !host
            .files
            .decoded_fs()?
            .read("/code/bin/step.wasm")
            .is_ok_and(|bytes| bytes == self.code.as_slice())
        {
            return Err("native engine code pin mismatch".into());
        }
        let limits = self.limits(&inputs["budgets"], started)?;
        let memory_pages = limits.memory_pages;
        if self.read_profile != host.read_context.is_some() {
            return Err("native engine execution profile mismatch".into());
        }
        let engine = Self::interpreter(self.read_profile);
        // Admission failures return before any guest attempt/batch consumption.
        // The engine rechecks static policy if it differs from the cached proof and
        // always checks mode/compute/deadline; the instance is fresh every step.
        let instance = engine
            .instantiate(&self.module, limits)
            .map_err(|e| e.to_string())?;
        let input = StepInput {
            events: cbor(&inputs["events"])?,
            step: inputs["step"].as_u64().ok_or("step")?,
            logical_time: inputs["logical_time"].as_u64().ok_or("logical time")?,
            seed: inputs["seed"].as_u64().ok_or("seed")?,
        };
        self.prepared = Some((instance, input, started, memory_pages));
        Ok(())
    }
    fn execute(&mut self, _inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        self.execute_prepared(host, None)
    }
}

impl NativeEngine {
    fn execute_at_entry(
        &mut self,
        _inputs: &Value,
        host: &mut StepHost,
        enter: &dyn Fn() -> Result<()>,
    ) -> Result<EngineReport> {
        self.execute_prepared(host, Some(enter))
    }

    fn execute_prepared(
        &mut self,
        host: &mut StepHost,
        enter: Option<&dyn Fn() -> Result<()>>,
    ) -> Result<EngineReport> {
        let (instance, input, started, memory_pages) = self
            .prepared
            .take()
            .ok_or("native execution requires successful admission")?;
        let mut tx = TransactionHost::new(host)?;
        if let Some(paths) = &self.rehearsal_reads {
            tx.wasi.restrict_reads(paths.clone());
        }
        #[cfg(test)]
        if let Some(hook) = self.test_before_wamr.take() {
            hook(started);
        }
        let outcome = match enter {
            // Both errors precede guest execution. Propagate them so detached
            // execution leaves the batch queued instead of recording an abort.
            Some(enter) => instance
                .handle_at_entry(input, &mut tx, enter)
                .map_err(|error| match error {
                    EntryError::Setup(coglet_engine::Error::DeadlineExceeded) => {
                        PRE_ENTRY_DEADLINE.into()
                    }
                    EntryError::Setup(error) => error.to_string(),
                    EntryError::Refused(error) => error,
                })?,
            None => instance.handle(input, &mut tx),
        };
        let failure = outcome.result.err().map(engine_failure);
        if failure.is_none() {
            tx.commit()?;
        }
        Ok(EngineReport {
            // Engine API exposes copied bytes/compute, not peak linear pages.
            // Report the conservative admitted page bound, never invented RSS.
            usage: json!({"compute":outcome.compute_used,"host_bytes":outcome.host_bytes_used,
                "memory_pages":memory_pages,"wall_time_us":u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)}),
            failure,
        })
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

#[cfg(test)]
#[path = "../browser_guest_wasi_tests.rs"]
mod browser_guest_wasi_tests;

#[cfg(test)]
#[path = "../native_expiry_tests.rs"]
mod expiry;

#[cfg(test)]
#[path = "../native_cache_tests.rs"]
mod cache_tests;

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn pin_fixture() -> (NativeEngine, Value, StepHost) {
        let code = wat::parse_str(
            "(module (memory (export \"memory\") 1 2)
                (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0)
                (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))",
        )
        .unwrap();
        let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,
            "compute":100_000,"memory_pages":2,"host_bytes":1_000_000,
            "wall_time_us":5_000_000,"max_events":1});
        let inputs = json!({"budgets":budgets,"events":[],"step":0,"logical_time":0,"seed":7});
        let files = crate::Snapshot::new(std::collections::BTreeMap::from([(
            "/code/bin/step.wasm".into(),
            hex::encode(&code),
        )]))
        .unwrap();
        let host = StepHost::new(
            files,
            Default::default(),
            &inputs,
            crate::ContractProfile::Surface01,
        );
        let engine = NativeEngine::new(code, &budgets, 8_388_608, 65_536).unwrap();
        (engine, inputs, host)
    }

    #[test]
    fn rejected_zero_byte_imports_abort_with_bounded_diagnostics() {
        let (_, mut inputs, _) = pin_fixture();
        let code = wat::parse_str(
            "(module
                (import \"coglet_v0\" \"log\" (func $log (param i32 i32) (result i32)))
                (memory (export \"memory\") 1 2)
                (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0)
                (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32)
                    (loop $again i32.const 0 i32.const 0 call $log drop br $again)
                    i32.const 0))",
        )
        .unwrap();
        inputs["budgets"]["host_bytes"] = json!(128);
        let mut host = StepHost::new(
            crate::Snapshot::new(std::collections::BTreeMap::from([(
                "/code/bin/step.wasm".into(),
                hex::encode(&code),
            )]))
            .unwrap(),
            Default::default(),
            &inputs,
            crate::ContractProfile::Surface01,
        );
        let mut engine = NativeEngine::new(code, &inputs["budgets"], 8_388_608, 65_536).unwrap();
        engine.admit(&inputs, &host).unwrap();
        let report = engine.execute(&inputs, &mut host).unwrap();
        assert_eq!(report.failure.unwrap()["kind"], "host_bytes");
        assert!(!host.calls.is_empty());
        let bytes: usize = host
            .calls
            .iter()
            .map(|call| crate::cbor_size(call).unwrap())
            .sum();
        assert!(bytes <= 4 * 128);
        assert!(host.calls.iter().all(|call| call["result"] == 1));
    }

    #[test]
    fn work_native_absolute_cutoff_is_not_renewed_at_admission() {
        let (mut engine, inputs, host) = pin_fixture();
        engine.admit(&inputs, &host).unwrap();
        let cutoff = Instant::now();
        engine.work_cutoff = Some(cutoff);
        let later = cutoff + Duration::from_secs(4);
        assert_eq! { engine.limits(&inputs["budgets"], later).unwrap().deadline, cutoff };
        assert!(engine.admit(&inputs, &host).is_err());
        assert!(engine.prepared.is_none());
    }
    #[test]
    fn decoded_code_pin_accepts_exact_bytes_with_cold_and_reused_snapshots() {
        let (mut engine, inputs, mut host) = pin_fixture();
        engine.admit(&inputs, &host).unwrap();
        assert!(
            engine
                .execute(&inputs, &mut host)
                .unwrap()
                .failure
                .is_none()
        );
        // Exercise the immutable decoded cache and an unchanged projection.
        let decoded = host.files.decoded_fs().unwrap().clone();
        host.files = host.files.project_fs(decoded).unwrap();
        for _ in 0..2 {
            engine.admit(&inputs, &host).unwrap();
            assert!(
                engine
                    .execute(&inputs, &mut host)
                    .unwrap()
                    .failure
                    .is_none()
            );
        }
    }

    #[test]
    fn decoded_code_pin_rejects_same_length_foreign_bytes_after_cached_projection() {
        let (mut engine, inputs, mut host) = pin_fixture();
        engine.admit(&inputs, &host).unwrap();
        let original = host.files.clone();
        let mut files = original
            .decoded_fs()
            .unwrap()
            .files()
            .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let foreign = files.get_mut("/code/bin/step.wasm").unwrap();
        foreign[0] ^= 1;
        assert_eq!(foreign.len(), engine.code.len());
        assert_ne!(foreign.as_slice(), engine.code.as_slice());
        host.files = original
            .project_fs(coglet_fs::Snapshot::from_files(files).unwrap())
            .unwrap();
        assert_eq!(
            engine.admit(&inputs, &host).unwrap_err(),
            "native engine code pin mismatch"
        );
        assert_eq!(
            engine.execute(&inputs, &mut host).err().unwrap(),
            "native execution requires successful admission"
        );
        // A rejected replacement cannot poison the original immutable snapshot.
        host.files = original;
        engine.admit(&inputs, &host).unwrap();
    }

    #[test]
    fn decoded_code_pin_rejects_missing_code_after_cached_projection() {
        let (mut engine, inputs, mut host) = pin_fixture();
        engine.admit(&inputs, &host).unwrap();
        let mut files = host
            .files
            .decoded_fs()
            .unwrap()
            .files()
            .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
            .collect::<std::collections::BTreeMap<_, _>>();
        files.remove("/code/bin/step.wasm");
        host.files = host
            .files
            .project_fs(coglet_fs::Snapshot::from_files(files).unwrap())
            .unwrap();
        assert_eq!(
            engine.admit(&inputs, &host).unwrap_err(),
            "native engine code pin mismatch"
        );
        assert!(engine.prepared.is_none());
    }

    #[test]
    fn decoded_code_pin_preserves_snapshot_hex_validation() {
        let (engine, _, _) = pin_fixture();
        let upper = hex::encode_upper(&engine.code);
        assert_ne!(upper, hex::encode(&engine.code));
        // Uppercase is NOT schema-equivalent here: Snapshot requires lowercase.
        for encoded in ["0".to_owned(), "gg".to_owned(), upper] {
            let files =
                std::collections::BTreeMap::from([("/code/bin/step.wasm".to_owned(), encoded)]);
            assert_eq!(
                crate::Snapshot::new(files.clone()).unwrap_err(),
                "snapshot requires lowercase even-length hex"
            );
            assert!(serde_json::from_value::<crate::Snapshot>(json!(files)).is_err());
        }
    }

    #[test]
    fn decoded_code_pin_does_not_bypass_reused_admission_budget_checks() {
        let (mut engine, inputs, host) = pin_fixture();
        for (field, value) in [
            ("compute_mode", json!("unqualified")),
            ("compute", json!(0)),
            ("memory_pages", json!(1)),
            ("wall_time_us", json!(0)),
            ("compute", json!("malformed")),
        ] {
            engine.admit(&inputs, &host).unwrap();
            let mut invalid = inputs.clone();
            invalid["budgets"][field] = value;
            assert!(engine.admit(&invalid, &host).is_err(), "{field}");
            assert!(engine.prepared.is_none());
        }
        engine.admit(&inputs, &host).unwrap();
    }

    #[test]
    fn guest_exit_is_guest_return_abort_including_zero_status() {
        // Mapping proof only: proc_exit is intercepted before the file host.
        for code in [0, 1, u32::MAX] {
            let failure = engine_failure(coglet_engine::Error::GuestExit(code));
            assert_eq!(failure["kind"], "guest_return");
            assert_eq!(failure["error"]["code"], "invalid_argument");
            assert_eq!(failure["error"]["retryable"], false);
        }
    }
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSchedule {
    pub trace_id: String,
    pub seed: u64,
    pub runtime_bytes: u32,
    pub stack_bytes: u32,
}
impl crate::RuntimeService {
    pub(crate) fn native_enabled(&self) -> bool {
        self.native.is_some() && self.managed_running()
    }
    pub fn enable_native(&mut self, mut config: NativeSchedule) -> Result<()> {
        if self.state.runtime.manifest["version"] == "1.1" {
            return Err("database targets require DatabaseStep execution".into());
        }
        self.guard_gateway_trace(&json!(config.trace_id))?;
        Self::validate_gateway_origin(
            &self.state,
            self.store.record_heads(),
            self.gateway_origin.as_ref(),
        )?;
        if self.detached_execution {
            return Err("runtime execution already reserved".into());
        }
        if self
            .state
            .completed_segments
            .iter()
            .any(|s| s.code_revision.is_some() || s.hash_upgrade)
        {
            config.trace_id = self
                .state
                .runtime
                .trace_id
                .as_ref()
                .and_then(Value::as_str)
                .ok_or("missing live code trace")?
                .to_owned();
        }
        validate("correlation-id", &json!(config.trace_id))?;
        if self
            .state
            .runtime
            .trace_id
            .as_ref()
            .is_some_and(|id| id != &config.trace_id)
        {
            return Err("native schedule trace identity mismatch".into());
        }
        let code = hex::decode(&self.state.runtime.files.files()["/code/bin/step.wasm"])
            .map_err(|e| e.to_string())?;
        // Repeated managed steps restore this engine after detached execution.
        // Reuse only an exact admission: code, schedule, budgets and ABI profile.
        // All gateway/trace/reservation checks above still run on cache hits.
        if let Some((previous, engine)) = &self.native
            && previous == &config
            && engine.code == code
            && engine.admission_budgets == self.state.runtime.manifest["budgets"]
            && engine.read_profile == crate::guest_read::selected(&self.state.runtime.manifest)
        {
            return Ok(());
        }
        let engine = NativeEngine::with_profile(
            code,
            &self.state.runtime.manifest["budgets"],
            config.runtime_bytes,
            config.stack_bytes,
            crate::guest_read::selected(&self.state.runtime.manifest),
        )?;
        self.native = Some((config, engine));
        Ok(())
    }
    pub(crate) fn run_native(
        service: &std::sync::Arc<std::sync::Mutex<Self>>,
        session: &crate::SurfaceSession,
        now: u64,
    ) -> Result<()> {
        if let Some(run) = Self::prepare_native(service, session, now)? {
            run()?;
        }
        Ok(())
    }

    pub(crate) fn spawn_native(
        service: &std::sync::Arc<std::sync::Mutex<Self>>,
        session: &crate::SurfaceSession,
        now: u64,
    ) -> Result<Option<std::thread::JoinHandle<Result<()>>>> {
        // Establish the worker BEFORE moving the engine out of coordinator
        // custody. Thread exhaustion must not drop a prepared native engine or
        // strand a detached reservation. The idle worker has no runtime locks.
        let (send, receive) = std::sync::mpsc::sync_channel::<NativeWake>(1);
        let worker = std::thread::Builder::new()
            .name("browser-native-wake".into())
            .spawn(move || match receive.recv() {
                Ok(run) => run(),
                Err(_) => Ok(()),
            })
            .map_err(|_| "unavailable: native wake spawn")?;
        let Some(run) = Self::prepare_native(service, session, now)? else {
            return Ok(None);
        };
        send.send(run)
            .map_err(|_| "unavailable: native wake worker")?;
        Ok(Some(worker))
    }

    /// Capture before starting listeners; firing never waits for coordinator custody.
    /// One-way, process-local entry fence, not a durable recovery record.
    pub fn native_shutdown_trigger(&self) -> impl Fn() + Send + Sync + use<> {
        let stopping = self.native_stopping.clone();
        move || stopping.store(true, std::sync::atomic::Ordering::Release)
    }

    /// Stop new native entries without discarding an original worker's return.
    /// Call repeatedly from the app supervisor until true, under a bounded grace.
    /// This is ephemeral process state, never a recovery record or a WAL reset.
    pub fn begin_native_shutdown(&mut self) -> bool {
        self.native_stopping
            .store(true, std::sync::atomic::Ordering::Release);
        !self.detached_execution && !self.recovery_in_progress()
    }

    fn prepare_native(
        service: &std::sync::Arc<std::sync::Mutex<Self>>,
        session: &crate::SurfaceSession,
        now: u64,
    ) -> Result<Option<NativeWake>> {
        let authority = crate::entry_authority::EntryAuthority::capture(service)?;
        let Some((run, config, mut engine, source_pins, authority_until)) = authority.with(|recheck| {
            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
            authority.check_target(&locked)?;
            recheck()?;
            locked.check_app_guest_fault()?;
            // The gate is not held across a native step, so read publication or
            // another link can write between the pump's gate and this lock.
            let mut now = now.max(locked.state.runtime.time);
            if crate::guest_read::selected(&locked.state.runtime.manifest) {
                now = locked.read_publication_now(now)?;
            }
            locked.refresh_execution_source(session, now)?;
            if locked.native_stopping.load(std::sync::atomic::Ordering::Acquire)
                || !locked.managed_running()
                || locked.managed_paused()
                || locked.code_pending()
                || locked.receiver_pending_for_execution()
                || locked.native.is_none()
                || locked.detached_execution
                || locked.state.runtime.unresolved_attempt.is_some()
                || locked.surface_epoch(session.surface()) != session.grant_epoch()
            {
                Ok(None)
            } else {
                let manifest = &locked.state.runtime.manifest;
                let authority = match locked.native_execution_grants(now)? {
                    Some(grants) => Some(grants),
                    None if crate::guest_read::selected(manifest)
                        && session
                            .check_reconciliation_binding(
                                manifest["id"].as_str().ok_or("manifest id")?,
                                now,
                            )
                            .is_ok()
                        && locked.negative_guest_read_wake()? =>
                    {
                        Some((vec![], vec![]))
                    }
                    _ => None,
                };
                if let Some((grants, source_pins)) = authority {
                    // Heartbeats may refresh live leases, never this already
                    // prepared reservation's original absolute allowance.
                    let authority_until = source_pins
                        .iter()
                        .map(|pin| locked.execution_sources[&pin.surface].until)
                        .min();
                    let config = &locked.native.as_ref().unwrap().0;
                    let seed_bytes = cbor(&json!([config.seed, locked.state.runtime.step]))?;
                    let seed = u64::from_str_radix(&digest(&seed_bytes)[..16], 16)
                        .map_err(|e| e.to_string())?;
                    let mut context = json!({"trace_id":config.trace_id,"logical_time":now,"seed":seed,
                        "budgets":manifest["budgets"],"grants":grants,"boundary":[]});
                    if crate::guest_read::selected(manifest) {
                        let sources = source_pins
                            .iter()
                            .map(|pin| {
                                let lease = &locked.execution_sources[&pin.surface];
                                (
                                    pin.surface.clone(),
                                    crate::guest_read::Source {
                                        pin: pin.clone(),
                                        expires: lease.until,
                                        reads: lease.reads.clone(),
                                    },
                                )
                            })
                            .collect();
                        context["read_context"] = json!(crate::guest_read::Context {
                            profile: coglet_types::staged_read::PROFILE.into(),
                            code_hash: digest(
                                &hex::decode(
                                    &locked.state.runtime.files.files()["/code/bin/step.wasm"]
                                )
                                .map_err(|_| "invalid step code")?
                            ),
                            manifest_hash: digest(&cbor(manifest)?),
                            installed_revision: locked.guest_read_installed_revision()?,
                            sources,
                        });
                    }
                    #[cfg(unix)]
                    let native_mcp = source_pins
                        .iter()
                        .filter_map(|pin| {
                            locked.execution_sources[&pin.surface].native_mcp.as_ref()
                        })
                        .chain(session.native_mcp_approval())
                        .cloned()
                        .collect();
                    let mut cleanup_wall = None;
                    let mut work_cutoff = if let Some((_, deadline)) = locked.current_work_entry()? {
                        let started = Instant::now();
                        let fresh = locked.supervised_now()?;
                        let cleanup = locked.current_work_cleanup()?;
                        let remaining = if cleanup { 500_000 } else {
                            deadline.checked_sub(fresh).filter(|n| *n > 0)
                                .ok_or("permission_denied: Work deadline expired")?
                        };
                        let wall = context["budgets"]["wall_time_us"].as_u64().ok_or("wall time")?;
                        context["budgets"]["wall_time_us"] = json!(wall.min(remaining));
                        context["grants"] = json!(grants.iter().filter(|g|
                            matches!(g.as_str(), "intent.assign" | "intent.complete" | "llm.complete")).collect::<Vec<_>>());
                        if cleanup {
                            context["grants"] = json!([]);
                            cleanup_wall = Some(wall.min(remaining));
                        }
                        context["budgets"]["max_events"] = json!(1);
                        Some(started.checked_add(Duration::from_micros(remaining)).ok_or("Work native cutoff overflow")?)
                    } else { None };
                    locked.calibrated_native_prepare = true;
                    let prepared = locked.prepare_detached_batch_current(&context, authority_until.is_none(), recheck);
                    locked.calibrated_native_prepare = false;
                    let run = prepared?;
                    // Timer-only cleanup has no live Work deadline to preserve.
                    // Start its bounded native window after durable preparation;
                    // ordinary Work retains the original absolute cutoff above.
                    if let Some(wall) = cleanup_wall {
                        work_cutoff = Some(Instant::now().checked_add(Duration::from_micros(wall))
                            .ok_or("Work native cutoff overflow")?);
                    }
                    #[cfg(unix)]
                    let run = run.map(|mut run| {
                        run.native_mcp = native_mcp;
                        run
                    });
                    Ok(run.map(|run| {
                        let (config, mut engine) = locked.native.take().unwrap();
                        engine.work_cutoff = work_cutoff;
                        (run, config, engine, source_pins, authority_until)
                    }))
                } else {
                    Ok(None)
                }
            }
        })? else {
            return Ok(None);
        };
        let binding = session.native_entry_binding();
        let service = service.clone();
        Ok(Some(Box::new(move || {
            // Test-only barrier after production preparation, outside coordinator
            // custody. It changes no inputs, grants, deadline or entry predicate.
            #[cfg(test)]
            {
                let hook = service
                    .lock()
                    .map_err(|_| "runtime service poisoned")?
                    .test_native_prepared
                    .take();
                if let Some(hook) = hook {
                    hook();
                }
            }
            #[cfg(unix)]
            let execute_at_entry = (authority.is_bound() || !run.native_mcp.is_empty())
                .then_some(NativeEngine::execute_at_entry as _);
            #[cfg(not(unix))]
            let execute_at_entry = authority
                .is_bound()
                .then_some(NativeEngine::execute_at_entry as _);
            let result = Self::execute_detached_with_entry(
                &service,
                run,
                &mut engine,
                &|fence| fence(),
                &|locked, inputs| {
                    if locked.surface_epoch(&binding.surface) != binding.epoch {
                        return Err("permission_denied".into());
                    }
                    let fresh = locked.supervised_now()?;
                    binding.check_transport().map_err(|_| "permission_denied")?;
                    let Some(authority_until) = authority_until else {
                        binding
                            .check_reconciliation(
                                inputs["coglet"].as_str().ok_or("manifest id")?,
                                fresh,
                            )
                            .map_err(|_| "permission_denied")?;
                        return if locked.negative_guest_read_wake()? {
                            Ok(())
                        } else {
                            Err("permission_denied".into())
                        };
                    };
                    if !locked.native_execution_authorized(
                        fresh,
                        &inputs["grants"],
                        &source_pins,
                        authority_until,
                    )? {
                        return Err("permission_denied".into());
                    }
                    Ok(())
                },
                execute_at_entry,
            );
            let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
            engine.work_cutoff = None;
            locked.native = Some((config, engine));
            locked.detached_execution = false;
            // A pre-entry deadline or authority refusal leaves the batch available
            // for the next pump on the same connection.
            if result.as_ref().is_err_and(|e| {
                matches!(
                    e.as_str(),
                    "permission_denied"
                        | "detached attempt reservation changed"
                        | PRE_ENTRY_DEADLINE
                )
            }) && locked.state.runtime.unresolved_attempt.is_none()
            {
                return Ok(());
            }
            result?;
            locked.check_app_guest_fault()
        })))
    }

    /// Only the bundled app supervisor treats a guest trap as a terminal
    /// connection fault. Opening a fresh service clears the in-memory latch.
    pub fn close_app_links_on_guest_trap(&mut self) {
        if self.app_guest_fault == AppGuestFault::Disabled {
            self.app_guest_fault = AppGuestFault::Armed;
        }
    }

    pub(super) fn observe_durable_guest_result(&mut self, record: &Value) {
        if self.app_guest_fault == AppGuestFault::Armed
            && record["status"] == "aborted"
            && record["failure"]["kind"] == "trap"
        {
            self.app_guest_fault = AppGuestFault::Trapped;
        }
    }

    fn check_app_guest_fault(&self) -> Result<()> {
        if self.app_guest_fault == AppGuestFault::Trapped {
            return Err(APP_GUEST_TRAP.into());
        }
        Ok(())
    }
}
