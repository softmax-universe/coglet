//! Cooperative native simulation, NOT a Wasm interpreter or a native sandbox.
//!
//! Factories/closures are trusted: charge work explicitly and never block. Limits
//! on runtime/stack are declared simulated reservations, not native RSS/stack caps.
use coglet_engine::{
    Engine, Error, GuestMemory, Host, Instance, Limits, Metadata, Result, StepBudget, StepInput,
    StepOutcome,
};
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

pub const COMPUTE_MODE: &str = "coglet-simulation-explicit-v1";
const PAGE: usize = 65536;

/// A fresh guest is constructed inside the step deadline. Do not capture mutable
/// per-instance state in the factory: put it in the returned guest instead.
pub trait NativeGuest: Send {
    fn initialize(&mut self, _cx: &mut Context<'_>) -> Result<()> {
        Ok(())
    }
    fn allocate(&mut self, len: u32, cx: &mut Context<'_>) -> Result<u32> {
        cx.charge(1)?;
        cx.memory.range(0, len as usize)?;
        Ok(0)
    }
    fn handle(&mut self, events_ptr: u32, input: &StepInput, cx: &mut Context<'_>) -> Result<u32>;
}
/// Convenience guest for native Rust closures. Allocation/initialization can be
/// customized with NativeGuest when their simulated work needs separate charges.
pub struct ClosureGuest<F>(pub F);
impl<F> NativeGuest for ClosureGuest<F>
where
    F: FnMut(u32, &StepInput, &mut Context<'_>) -> Result<u32> + Send,
{
    fn handle(&mut self, ptr: u32, input: &StepInput, cx: &mut Context<'_>) -> Result<u32> {
        (self.0)(ptr, input, cx)
    }
}
type Factory = dyn Fn() -> Box<dyn NativeGuest> + Send + Sync;
#[derive(Clone)]
pub struct NativeModule {
    initial_pages: u32,
    maximum_pages: u32,
    factory: Arc<Factory>,
}
impl NativeModule {
    pub fn new(
        initial_pages: u32,
        maximum_pages: u32,
        factory: impl Fn() -> Box<dyn NativeGuest> + Send + Sync + 'static,
    ) -> Result<Self> {
        if initial_pages == 0 || maximum_pages < initial_pages || maximum_pages > 65536 {
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            initial_pages,
            maximum_pages,
            factory: Arc::new(factory),
        })
    }
}
/// Exact opaque module bytes select registered native factories. Unknown bytes
/// fail closed; load never parses or executes Wasm. Registry keys pin identity,
/// not a claim that the closure implements arbitrary Wasm semantics.
#[derive(Default)]
pub struct MockEngine {
    modules: BTreeMap<Vec<u8>, NativeModule>,
    allow_db: bool,
    allow_read: bool,
}
impl MockEngine {
    pub fn register(&mut self, identity: Vec<u8>, module: NativeModule) -> Result<()> {
        if identity.is_empty() || self.modules.contains_key(&identity) {
            return Err(Error::InvalidArgument);
        }
        self.modules.insert(identity, module);
        Ok(())
    }
    /// Explicit ABI 1.2 staged-read import; no adapter I/O.
    pub fn allow_read(&mut self) -> &mut Self {
        self.allow_read = true;
        self
    }
    /// Explicit ABI 0.2 `coglet_v0.db` import. Frozen ABI 0.1 engines never set this.
    pub fn allow_db(&mut self) -> &mut Self {
        self.allow_db = true;
        self
    }
}
/// Recorded simulation timing, not a measurement of model/GPU latency.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstantTiming {
    pub elapsed_us: u64,
    pub budget_us: u64,
}

/// One mock-only action tick. This is not the runtime journal or a frozen ABI.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstantStep {
    pub observation_digest: String,
    pub action: serde_json::Value,
    pub timing: InstantTiming,
}
impl InstantStep {
    /// A complete compact JSONL line, including its terminating LF.
    pub fn jsonl(&self) -> Result<String> {
        let mut line = serde_json::to_string(self).map_err(|_| Error::InvalidArgument)?;
        line.push('\n');
        Ok(line)
    }
}

// The mock tick format uses opaque observation bytes, not common event CBOR.
// Finite caps keep hashing, parsing and log serialization bounded independently
// of a caller granting very large Engine limits.
const INSTANT_BYTES: usize = 16 * 1024;
struct InstantHost {
    action: Option<serde_json::Value>,
}
impl Host for InstantHost {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        _budget: &mut StepBudget,
    ) -> Result<u32> {
        // No llm, timer, read, WASI or arbitrary Host passthrough. A second
        // action is an error, not a replacement for the first staged action.
        if module != "coglet_v0" || name != "emit" || args.len() != 2 || self.action.is_some() {
            return Err(Error::UnqualifiedModule);
        }
        let ptr = u32::try_from(args[0]).map_err(|_| Error::InvalidPointer)?;
        let len = u32::try_from(args[1]).map_err(|_| Error::InvalidPointer)?;
        if len == 0 || len as usize > INSTANT_BYTES {
            return Err(Error::InvalidArgument);
        }
        let bytes = memory.read(ptr, len)?;
        let action: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| Error::InvalidArgument)?;
        if !action.is_object() {
            return Err(Error::InvalidArgument);
        }
        self.action = Some(action);
        Ok(0)
    }
}
impl MockEngine {
    /// Execute one action-only tick through a registered native module. Missing
    /// observations fail before guest entry. Only a successful, exactly-one-emit
    /// step returns a log record; the staged action is never dispatched here.
    pub fn instant_tick(
        &self,
        identity: &[u8],
        observation: Option<&[u8]>,
        timing: InstantTiming,
        limits: Limits,
    ) -> Result<InstantStep> {
        use sha2::{Digest, Sha256};
        let observation = observation
            .filter(|bytes| !bytes.is_empty() && bytes.len() <= INSTANT_BYTES)
            .ok_or(Error::InvalidArgument)?;
        if timing.budget_us == 0 || timing.elapsed_us > timing.budget_us {
            return Err(Error::InvalidArgument);
        }
        let module = self.load(identity, &limits)?;
        let instance = self.instantiate(&module, limits)?;
        let mut host = InstantHost { action: None };
        let outcome = instance.handle(
            StepInput {
                events: observation.to_vec(),
                step: 0,
                logical_time: 0,
                seed: 0,
            },
            &mut host,
        );
        outcome.result?;
        let action = host.action.ok_or(Error::InvalidArgument)?;
        Ok(InstantStep {
            observation_digest: hex::encode(Sha256::digest(observation)),
            action,
            timing,
        })
    }

    /// Re-execute a tick from retained observation bytes and compare the entire
    /// JSONL record. The expected action never feeds the guest or Host. Timing is
    /// recorded simulation input; wall deadlines remain real safe-point checks.
    pub fn replay_instant_tick(
        &self,
        identity: &[u8],
        observation: Option<&[u8]>,
        line: &str,
        limits: Limits,
    ) -> Result<InstantStep> {
        if line.len() > INSTANT_BYTES * 8 || !line.ends_with('\n') {
            return Err(Error::ReplayDiverged);
        }
        let expected: InstantStep =
            serde_json::from_str(line).map_err(|_| Error::ReplayDiverged)?;
        let actual = self.instant_tick(identity, observation, expected.timing.clone(), limits)?;
        if actual != expected || actual.jsonl()? != line {
            return Err(Error::ReplayDiverged);
        }
        Ok(actual)
    }
}

fn validate(l: &Limits) -> Result<()> {
    if l.compute_mode != COMPUTE_MODE {
        return Err(Error::UnsupportedMode);
    }
    // Keep the simulation admission envelope compatible with the shared suite.
    if l.compute == 0
        || l.compute > i32::MAX as u64
        || l.memory_pages == 0
        || l.memory_pages > 65536
        || l.host_bytes == 0
        || l.runtime_bytes == 0
        || l.runtime_bytes > i32::MAX as u32
        || l.stack_bytes == 0
        || l.stack_bytes > i32::MAX as u32
    {
        return Err(Error::InvalidArgument);
    }
    StepBudget::new(l.compute, l.host_bytes, l.deadline)?.check_deadline()
}
fn admit(m: &NativeModule, l: &Limits) -> Result<()> {
    validate(l)?;
    if m.initial_pages > l.memory_pages || m.maximum_pages > l.memory_pages {
        return Err(Error::MemoryExhausted);
    }
    Ok(())
}
impl Engine for MockEngine {
    type Module = NativeModule;
    type Instance = NativeInstance;
    fn metadata(&self) -> Metadata {
        Metadata {
            engine: "native-mock",
            build: concat!("coglet-mock-", env!("CARGO_PKG_VERSION"), "-explicit-v1"),
            compute_mode: COMPUTE_MODE,
            deterministic_compute: true,
            deadline_interrupt: false,
        }
    }
    fn load(&self, bytes: &[u8], limits: &Limits) -> Result<NativeModule> {
        validate(limits)?;
        let m = self.modules.get(bytes).ok_or(Error::UnqualifiedModule)?;
        if self.allow_db && self.allow_read {
            return Err(Error::UnqualifiedModule);
        }
        admit(m, limits)?;
        Ok(m.clone())
    }
    fn instantiate(&self, module: &NativeModule, limits: Limits) -> Result<NativeInstance> {
        if self.allow_db && self.allow_read {
            return Err(Error::UnqualifiedModule);
        }
        admit(module, &limits)?;
        Ok(NativeInstance {
            module: module.clone(),
            limits,
            allow_db: self.allow_db,
            allow_read: self.allow_read,
        })
    }
}
pub struct NativeInstance {
    module: NativeModule,
    limits: Limits,
    allow_db: bool,
    allow_read: bool,
}
pub struct Memory {
    bytes: Vec<u8>,
    maximum_pages: u32,
}
impl Memory {
    fn new(initial: u32, maximum_pages: u32) -> Result<Self> {
        let len = (initial as usize)
            .checked_mul(PAGE)
            .ok_or(Error::MemoryExhausted)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| Error::MemoryExhausted)?;
        bytes.resize(len, 0);
        Ok(Self {
            bytes,
            maximum_pages,
        })
    }
    fn range(&self, ptr: u32, len: usize) -> Result<std::ops::Range<usize>> {
        let start = ptr as usize;
        let end = start.checked_add(len).ok_or(Error::InvalidPointer)?;
        if end > self.bytes.len() {
            return Err(Error::InvalidPointer);
        }
        Ok(start..end)
    }
    pub fn pages(&self) -> u32 {
        (self.bytes.len() / PAGE) as u32
    }
    /// Wasm-style growth: failure is -1, leaving memory unchanged.
    pub fn grow(&mut self, pages: u32) -> i64 {
        let old = self.pages();
        let Some(new) = old.checked_add(pages).filter(|n| *n <= self.maximum_pages) else {
            return -1;
        };
        let Some(len) = (new as usize).checked_mul(PAGE) else {
            return -1;
        };
        if self
            .bytes
            .try_reserve_exact(len - self.bytes.len())
            .is_err()
        {
            return -1;
        }
        self.bytes.resize(len, 0);
        old as i64
    }
}
impl GuestMemory for Memory {
    fn read(&self, ptr: u32, len: u32) -> Result<Vec<u8>> {
        Ok(self.bytes[self.range(ptr, len as usize)?].to_vec())
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<()> {
        let range = self.range(ptr, bytes.len())?;
        self.bytes[range].copy_from_slice(bytes);
        Ok(())
    }
    fn memory_len(&self) -> u64 {
        self.bytes.len() as u64
    }
}
// Host-visible copies are metered even when a Host ignores a returned error.
struct HostMemory<'a> {
    memory: &'a mut Memory,
    remaining: u64,
    used: std::cell::Cell<u64>,
    fault: std::cell::RefCell<Option<Error>>,
    deadline: std::time::Instant,
}
impl HostMemory<'_> {
    fn charge(&self, ptr: u32, len: usize) -> Result<()> {
        if let Some(e) = self.fault.borrow().clone() {
            return Err(e);
        }
        let result = (|| {
            if std::time::Instant::now() >= self.deadline {
                return Err(Error::DeadlineExceeded);
            }
            self.memory.range(ptr, len)?;
            let used = self
                .used
                .get()
                .checked_add(len as u64)
                .ok_or(Error::HostBytesExhausted)?;
            if used > self.remaining {
                return Err(Error::HostBytesExhausted);
            }
            self.used.set(used);
            Ok(())
        })();
        if let Err(e) = &result {
            *self.fault.borrow_mut() = Some(e.clone());
        }
        result
    }
}
impl GuestMemory for HostMemory<'_> {
    fn read(&self, ptr: u32, len: u32) -> Result<Vec<u8>> {
        self.charge(ptr, len as usize)?;
        self.memory.read(ptr, len)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<()> {
        self.charge(ptr, bytes.len())?;
        self.memory.write(ptr, bytes)
    }
    fn memory_len(&self) -> u64 {
        self.memory.bytes.len() as u64
    }
}
pub struct Context<'a> {
    pub memory: Memory,
    budget: &'a mut StepBudget,
    host: &'a mut dyn Host,
    runtime_remaining: u32,
    stack_limit: u32,
    failure: Option<Error>,
    allow_db: bool,
    allow_read: bool,
}
impl Context<'_> {
    fn checked<T>(&mut self, result: Result<T>) -> Result<T> {
        if let Some(e) = &self.failure {
            return Err(e.clone());
        }
        if let Err(e) = &result {
            self.failure = Some(e.clone());
        }
        result
    }
    fn boundary(&mut self) -> Result<()> {
        let result = self.budget.before_guest_call();
        self.checked(result)
    }
    pub fn charge(&mut self, units: u64) -> Result<()> {
        self.boundary()?;
        let result = self.budget.charge_compute(units);
        self.checked(result)
    }
    pub fn budget(&self) -> &StepBudget {
        self.budget
    }
    /// Reserve simulated non-linear-memory runtime storage, cumulatively.
    pub fn reserve_runtime(&mut self, bytes: u32) -> Result<()> {
        self.boundary()?;
        let result = self
            .runtime_remaining
            .checked_sub(bytes)
            .ok_or(Error::MemoryExhausted);
        self.runtime_remaining = self.checked(result)?;
        Ok(())
    }
    /// Explicit peak stack reservation. Does not inspect native stack frames.
    pub fn check_stack(&mut self, peak_bytes: u32) -> Result<()> {
        self.boundary()?;
        let result = if peak_bytes > self.stack_limit {
            Err(Error::MemoryExhausted)
        } else {
            Ok(())
        };
        self.checked(result)
    }
    /// Frozen ABI imports plus optional `coglet_v0.db` when the engine opted in.
    /// WASI and file policy belong to the trusted Host, not ambient native I/O.
    pub fn call(&mut self, module: &str, name: &str, args: &[u64]) -> Result<u32> {
        self.boundary()?;
        let result = self.call_inner(module, name, args);
        self.checked(result)
    }
    fn call_inner(&mut self, module: &str, name: &str, args: &[u64]) -> Result<u32> {
        if module == "wasi_snapshot_preview1" && name == "proc_exit" {
            let code = args.first().copied().ok_or(Error::InvalidArgument)?;
            return Err(Error::GuestExit(
                u32::try_from(code).map_err(|_| Error::InvalidArgument)?,
            ));
        }
        if module == "coglet_v0" {
            if name == "db" {
                if !self.allow_db || args.len() != 4 {
                    return Err(Error::UnqualifiedModule);
                }
                let in_ptr = args[0] as u32;
                let in_len = args[1] as u32;
                let out_ptr = args[2] as u32;
                let out_len = args[3] as u32;
                self.memory.range(in_ptr, in_len as usize)?;
                self.memory.range(out_ptr, out_len as usize)?;
            } else if !(matches!(name, "timer" | "emit" | "llm" | "log")
                || (name == "read" && self.allow_read))
                || args.len() != 2
            {
                return Err(Error::UnqualifiedModule);
            } else {
                let ptr = u32::try_from(args[0]).map_err(|_| Error::InvalidPointer)?;
                let len = u32::try_from(args[1]).map_err(|_| Error::InvalidPointer)?;
                self.memory.range(ptr, len as usize)?;
            }
        }
        let mut memory = HostMemory {
            memory: &mut self.memory,
            remaining: self.budget.host_bytes_remaining(),
            used: std::cell::Cell::new(0),
            fault: std::cell::RefCell::new(None),
            deadline: self.budget.deadline(),
        };
        let result = self.host.call(module, name, args, &mut memory, self.budget);
        self.budget.charge_host_bytes(memory.used.get())?;
        if let Some(error) = memory.fault.take() {
            return Err(error);
        }
        self.budget.before_guest_call()?;
        result
    }
}
impl Instance for NativeInstance {
    fn handle(self, input: StepInput, host: &mut dyn Host) -> StepOutcome {
        let mut budget = match StepBudget::new(
            self.limits.compute,
            self.limits.host_bytes,
            self.limits.deadline,
        ) {
            Ok(b) => b,
            Err(e) => {
                return StepOutcome {
                    result: Err(e),
                    compute_used: 0,
                    host_bytes_used: 0,
                };
            }
        };
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            budget.before_guest_call()?;
            let memory = Memory::new(self.module.initial_pages, self.module.maximum_pages)?;
            let mut guest = (self.module.factory)();
            let mut cx = Context {
                memory,
                budget: &mut budget,
                host,
                runtime_remaining: self.limits.runtime_bytes,
                stack_limit: self.limits.stack_bytes,
                failure: None,
                allow_db: self.allow_db,
                allow_read: self.allow_read,
            };
            cx.boundary()?;
            guest.initialize(&mut cx)?;
            cx.boundary()?;
            let len = u32::try_from(input.events.len()).map_err(|_| Error::InvalidPointer)?;
            let ptr = guest.allocate(len, &mut cx)?;
            cx.memory.range(ptr, input.events.len())?;
            cx.budget.charge_host_bytes(input.events.len() as u64)?;
            cx.memory.write(ptr, &input.events)?;
            cx.boundary()?;
            let code = guest.handle(ptr, &input, &mut cx)?;
            if let Some(error) = cx.failure {
                return Err(error);
            }
            cx.budget.check_deadline()?;
            if code != 0 {
                return Err(Error::GuestReturn(code));
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(Error::Trap("native guest panicked".into())));
        StepOutcome {
            result,
            compute_used: budget.compute_used(),
            host_bytes_used: budget.host_bytes_used(),
        }
    }
}

#[cfg(test)]
mod instant_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn limits() -> Limits {
        Limits {
            compute_mode: COMPUTE_MODE.into(),
            compute: 100,
            memory_pages: 1,
            host_bytes: 65536,
            runtime_bytes: 1024,
            stack_bytes: 1024,
            deadline: Instant::now() + Duration::from_secs(5),
        }
    }
    fn timing() -> InstantTiming {
        InstantTiming {
            elapsed_us: 30,
            budget_us: 200,
        }
    }
    fn engine(operation: &'static str) -> MockEngine {
        let mut engine = MockEngine::default();
        engine
            .register(
                b"instant-test".to_vec(),
                NativeModule::new(1, 1, move || {
                    Box::new(ClosureGuest(
                        move |ptr, input: &StepInput, cx: &mut Context<'_>| {
                            cx.charge(1)?;
                            let observation = cx.memory.read(ptr, input.events.len() as u32)?;
                            let action = serde_json::to_vec(&serde_json::json!({
                                "move": if observation[0] == b'L' { "left" } else { "right" }
                            }))
                            .unwrap();
                            cx.memory.write(32768, &action)?;
                            cx.call("coglet_v0", operation, &[32768, action.len() as u64])?;
                            Ok(0)
                        },
                    ))
                })
                .unwrap(),
            )
            .unwrap();
        engine
    }

    #[test]
    fn instant_mode_tick_emits_action_without_llm() {
        let engine = engine("emit");
        let llm = crate::llm::MockLlm::default();
        let step = engine
            .instant_tick(b"instant-test", Some(b"Left frame"), timing(), limits())
            .unwrap();
        assert_eq!(step.action, serde_json::json!({"move": "left"}));
        assert_eq!(step.timing, timing());
        assert!(llm.calls.is_empty());
        // The restricted Host also refuses a guest trying the LLM import.
        assert_eq!(
            self::engine("llm").instant_tick(b"instant-test", Some(b"L"), timing(), limits()),
            Err(Error::UnqualifiedModule)
        );
    }

    #[test]
    fn jsonl_step_log_replays_to_same_digests() {
        let engine = engine("emit");
        let observations: [&[u8]; 3] = [b"Left frame", b"Right frame", b"Left again"];
        let log: String = observations
            .iter()
            .map(|observation| {
                engine
                    .instant_tick(b"instant-test", Some(observation), timing(), limits())
                    .unwrap()
                    .jsonl()
                    .unwrap()
            })
            .collect();
        let replay: String = log
            .split_inclusive('\n')
            .zip(observations)
            .map(|(line, observation)| {
                engine
                    .replay_instant_tick(b"instant-test", Some(observation), line, limits())
                    .unwrap()
                    .jsonl()
                    .unwrap()
            })
            .collect();
        assert_eq!(log, replay);
        assert_eq!(log.lines().count(), 3);
        let first = log.split_inclusive('\n').next().unwrap();
        assert_eq!(
            engine.replay_instant_tick(b"instant-test", Some(b"changed"), first, limits()),
            Err(Error::ReplayDiverged)
        );
        let tampered = first.replace("left", "right");
        assert_eq!(
            engine.replay_instant_tick(b"instant-test", Some(observations[0]), &tampered, limits()),
            Err(Error::ReplayDiverged)
        );
        assert_eq!(
            engine.replay_instant_tick(
                b"instant-test",
                Some(observations[0]),
                first.trim_end(),
                limits()
            ),
            Err(Error::ReplayDiverged)
        );
    }

    #[test]
    fn missing_observation_refuses_closed() {
        let entered = Arc::new(AtomicUsize::new(0));
        let count = entered.clone();
        let mut engine = MockEngine::default();
        engine
            .register(
                b"missing".to_vec(),
                NativeModule::new(1, 1, move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    Box::new(ClosureGuest(|_, _: &StepInput, _: &mut Context<'_>| Ok(0)))
                })
                .unwrap(),
            )
            .unwrap();
        for observation in [None, Some(&b""[..]), Some(&vec![0; INSTANT_BYTES + 1][..])] {
            assert_eq!(
                engine.instant_tick(b"missing", observation, timing(), limits()),
                Err(Error::InvalidArgument)
            );
        }
        assert_eq!(entered.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn instant_tick_enforces_limits_and_atomic_staging() {
        let engine = engine("emit");
        let mut cap = limits();
        cap.compute = 1;
        assert_eq!(
            engine.instant_tick(b"instant-test", Some(b"L"), timing(), cap),
            Err(Error::ComputeExhausted)
        );
        let mut cap = limits();
        cap.host_bytes = 1;
        assert_eq!(
            engine.instant_tick(b"instant-test", Some(b"L"), timing(), cap),
            Err(Error::HostBytesExhausted)
        );
        let mut cap = limits();
        cap.deadline = Instant::now();
        assert_eq!(
            engine.instant_tick(b"instant-test", Some(b"L"), timing(), cap),
            Err(Error::DeadlineExceeded)
        );
        assert_eq!(
            engine.instant_tick(
                b"instant-test",
                Some(b"L"),
                InstantTiming {
                    elapsed_us: 201,
                    budget_us: 200
                },
                limits()
            ),
            Err(Error::InvalidArgument)
        );
        for emits in [0, 2] {
            let mut engine = MockEngine::default();
            engine
                .register(
                    b"bad".to_vec(),
                    NativeModule::new(1, 1, move || {
                        Box::new(ClosureGuest(
                            move |_, _: &StepInput, cx: &mut Context<'_>| {
                                cx.memory.write(0, b"{}")?;
                                for _ in 0..emits {
                                    let _ = cx.call("coglet_v0", "emit", &[0, 2]);
                                }
                                Ok(0)
                            },
                        ))
                    })
                    .unwrap(),
                )
                .unwrap();
            assert!(
                engine
                    .instant_tick(b"bad", Some(b"L"), timing(), limits())
                    .is_err()
            );
        }
    }
}
