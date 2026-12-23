//! Runs Coglets as the players of an in-process game.
//!
//! A `Seat` is one player: one package, one seed and one private `/data`. Each
//! `step` is an ordinary Coglet step (fresh instance, all effects or none), but
//! nothing is durable and nothing is sent: the game receives the staged actions
//! and model requests and decides what they do. Use `coglet-runtime` instead when
//! state must survive the process.
//!
//! Seats are independent. Any number of packages may be loaded, and different
//! seats may step on different threads at once, which `step_all` does.
#[doc(hidden)]
pub mod ffi;

use coglet_engine::{Engine, GuestMemory, Host, Instance, Limits, StepBudget, StepInput};
use coglet_engine_wasmtime::{Module, Wasmtime};
use coglet_fs::Snapshot;
use coglet_types::{AbiLlmRequest, AbiLogEntry, AbiManifest, CommonAction};
use coglet_wasi::Wasi;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

/// Compute charged for each import call, and for each byte of a record it passes,
/// about what they cost in time. File calls also charge for their own work.
/// Without this a guest could spend its whole wall time in calls while using almost
/// no compute.
const HOST_CALL_COMPUTE: u64 = 5_000;
const RECORD_BYTE_COMPUTE: u64 = 100;

/// Counted for each file in `/data` besides its path and bytes.
const FILE_BYTES: usize = 512;

/// The most characters of `Abort::reason`.
const REASON_CHARS: usize = 1_000;

/// The largest `step.wasm`, as in `coglet build`.
const MAX_CODE_BYTES: u32 = 4 << 20;

/// The largest result of `check_compile_cost`. The worst modules found under it take
/// about 7 seconds and 1 GB to compile. `coglets/echo` costs about 110 million, and
/// the same guest written with `#[coglet(raw)]` a tenth of that.
const MAX_COMPILE_COST: u64 = 150_000_000;
const MAX_LOOP_DEPTH: usize = 50;
const MAX_PARAMS: usize = 32;

const STAGED: u32 = 0;
const INVALID: u32 = 1;
const DENIED: u32 = 2;
const EXHAUSTED: u32 = 3;
const CONFLICT: u32 = 4;

/// What the game allows every Coglet it seats. These are the limits that apply;
/// a manifest can only lower `memory_pages`. Its compute budget is in the units
/// of another engine and is not used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Capabilities a Coglet may use in actions and model requests.
    pub grants: Vec<String>,
    /// Event kinds the game sends. A package may subscribe to no others.
    pub events: Vec<String>,
    /// Wasmtime fuel for one step. The deterministic limit on guest work.
    pub compute: u64,
    /// Wall-clock limit for one step. A backstop: set it well above what ordinary
    /// steps take, because where it stops a guest is not reproducible.
    pub wall_time_us: u64,
    pub memory_pages: u32,
    pub stack_bytes: u32,
    /// Bytes copied between host and guest in one step.
    pub host_bytes: u64,
    /// Actions and model requests together, in one step.
    pub outputs: usize,
    /// Total size of `/data` after a step. Each file counts for its path, its bytes
    /// and 512 more.
    pub data_bytes: usize,
    /// Log bytes kept from one step. The rest is dropped.
    pub log_bytes: usize,
}

impl Config {
    fn limits(&self, manifest: &AbiManifest, deadline: Instant) -> Limits {
        let pages = manifest.budgets.memory_pages.min(self.memory_pages.into());
        Limits {
            compute_mode: coglet_engine_wasmtime::COMPUTE_MODE.into(),
            compute: self.compute,
            memory_pages: pages as u32,
            host_bytes: self.host_bytes,
            runtime_bytes: 4 * MAX_CODE_BYTES,
            stack_bytes: self.stack_bytes,
            deadline,
        }
    }
}

/// A checked and compiled package. Loading the same bytes again while one is
/// still in use returns it instead of compiling a second copy.
pub struct Package {
    module: Module,
    manifest: AbiManifest,
    config: Config,
}

impl Package {
    /// Load the `step.wasm` and `manifest.json` that `coglet build` wrote.
    pub fn load(wasm: &[u8], manifest: &[u8], config: &Config) -> Result<Arc<Self>, String> {
        static LOADED: Mutex<Option<HashMap<[u8; 32], Weak<Package>>>> = Mutex::new(None);
        let config_json = serde_json::to_vec(config).map_err(|e| e.to_string())?;
        let mut key = Sha256::new();
        for part in [wasm, manifest, &config_json] {
            key.update((part.len() as u64).to_be_bytes());
            key.update(part);
        }
        let key = key.finalize().into();
        let loaded = || LOADED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(package) = loaded()
            .get_or_insert_default()
            .get(&key)
            .and_then(Weak::upgrade)
        {
            return Ok(package);
        }
        // Compile outside the lock, so different packages can load in parallel.
        let package = Arc::new(Self::compile(wasm, manifest, config)?);
        let mut loaded = loaded();
        let loaded = loaded.get_or_insert_default();
        loaded.retain(|_, package| package.strong_count() > 0);
        if let Some(first) = loaded.get(&key).and_then(Weak::upgrade) {
            return Ok(first);
        }
        loaded.insert(key, Arc::downgrade(&package));
        Ok(package)
    }

    fn compile(wasm: &[u8], manifest_json: &[u8], config: &Config) -> Result<Self, String> {
        let manifest: AbiManifest =
            serde_json::from_slice(manifest_json).map_err(|e| format!("manifest.json: {e}"))?;
        manifest
            .to_cbor()
            .map_err(|e| format!("manifest.json: {e}"))?;
        for (wanted, offered, what) in [
            (&manifest.required_capabilities, &config.grants, "requires"),
            (&manifest.subscriptions, &config.events, "subscribes to"),
        ] {
            if let Some(name) = wanted.iter().find(|name| !offered.contains(name)) {
                return Err(format!(
                    "the Coglet {what} `{name}`, which this game does not offer"
                ));
            }
        }
        check_compile_cost(wasm)?;
        // Compiling is not a step, so its deadline is only a last check at the end.
        let deadline = Instant::now() + Duration::from_secs(30);
        let limits = config.limits(&manifest, deadline);
        let module = Wasmtime::default()
            .load(wasm, &limits)
            .map_err(|error| match error {
                coglet_engine::Error::MemoryExhausted => format!(
                    "step.wasm must be at most {MAX_CODE_BYTES} bytes and declare a memory \
                     maximum of at most {} pages",
                    limits.memory_pages
                ),
                error => format!("step.wasm: {error}"),
            })?;
        Ok(Self {
            module,
            manifest,
            config: config.clone(),
        })
    }

    /// Whether the package asked for events of this kind.
    pub fn subscribes(&self, kind: &str) -> bool {
        self.manifest.subscriptions.iter().any(|name| name == kind)
    }
}

/// Effects of one committed step, in the order the guest staged them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// `common::action` records in CBOR. Shape, sender, capability and id are
    /// checked; the arguments are the game's to check.
    pub actions: Vec<Vec<u8>>,
    /// `abi::llm-request` records in CBOR, checked the same way.
    pub llm_requests: Vec<Vec<u8>>,
    /// Bytes written to stdout, stderr, `/logs` files and structured logs.
    pub logs: Vec<u8>,
}

/// Why a step had no effect. The seat stays usable: `/data` is as it was before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Abort {
    /// One line of bounded length. Parts of it may be the guest's own words.
    pub reason: String,
    /// Stopped by the clock at a point that another run would not repeat.
    pub wall_clock: bool,
    /// What the guest logged before it stopped, for its author to read.
    pub logs: Vec<u8>,
}

pub struct Seat {
    package: Arc<Package>,
    /// `/data` only. A step sees `/logs` empty.
    files: Snapshot,
    ids: Ids,
    seed: u64,
    step: u64,
    compute_used: u64,
    time_used: Duration,
}

#[derive(Default)]
struct Ids {
    actions: HashSet<String>,
    llm_requests: HashSet<String>,
}

impl Seat {
    pub fn new(package: Arc<Package>, seed: u64) -> Self {
        Self {
            package,
            files: Snapshot::default(),
            ids: Ids::default(),
            seed,
            step: 0,
            compute_used: 0,
            time_used: Duration::ZERO,
        }
    }

    pub fn package(&self) -> &Package {
        &self.package
    }

    /// Fuel used by the latest step.
    pub fn compute_used(&self) -> u64 {
        self.compute_used
    }

    /// Processor time of the latest step. Compute does not bound it well: a load that
    /// misses every cache costs as much compute as an addition and takes a hundred
    /// times as long. A game that must keep pace limits this over many steps.
    pub fn time_used(&self) -> Duration {
        self.time_used
    }

    /// The files the Coglet has kept.
    pub fn files(&self) -> &Snapshot {
        &self.files
    }

    /// Run one step. `events` is a nonempty CBOR array of `common::event` records
    /// that the game built, `logical_time` its own clock in microseconds.
    pub fn step(&mut self, events: &[u8], logical_time: u64) -> Result<Step, Abort> {
        let input = StepInput {
            events: events.to_vec(),
            step: self.step,
            logical_time,
            seed: self.seed,
        };
        self.step += 1;
        self.time_used = Duration::ZERO; // in case the host panics
        let start = thread_time();
        let result = self.attempt(input);
        self.time_used = thread_time().saturating_sub(start);
        result
    }

    fn attempt(&mut self, input: StepInput) -> Result<Step, Abort> {
        self.compute_used = 0;
        let config = &self.package.config;
        let deadline = Instant::now() + Duration::from_micros(config.wall_time_us);
        let limits = config.limits(&self.package.manifest, deadline);
        let mut host = SeatHost {
            package: &self.package,
            committed: &self.ids,
            wasi: Wasi::new(&self.files).metered(),
            staged: Ids::default(),
            out: Step::default(),
        };
        let mut result = match Wasmtime::default().instantiate(&self.package.module, limits) {
            Ok(instance) => {
                let outcome = instance.handle(input, &mut host);
                self.compute_used = outcome.compute_used;
                outcome.result
            }
            Err(error) => Err(error),
        }
        .map_err(|error| {
            (
                error.to_string(),
                error == coglet_engine::Error::DeadlineExceeded,
            )
        });
        let SeatHost {
            wasi, staged, out, ..
        } = host;
        let files = wasi.commit().without_logs();
        let size: usize = files
            .files()
            .map(|(path, bytes)| FILE_BYTES + path.len() + bytes.len())
            .sum();
        if result.is_ok() && size > config.data_bytes {
            let limit = config.data_bytes;
            result = Err((
                format!("/data would hold {size} bytes, over {limit}"),
                false,
            ));
        }
        if let Err((reason, wall_clock)) = result {
            let clean = |c: char| if c.is_control() { ' ' } else { c };
            return Err(Abort {
                reason: reason.chars().take(REASON_CHARS).map(clean).collect(),
                wall_clock,
                logs: out.logs,
            });
        }
        self.files = files;
        self.ids.actions.extend(staged.actions);
        self.ids.llm_requests.extend(staged.llm_requests);
        Ok(out)
    }
}

/// Processor time this thread has used, which waiting for a processor does not add to.
fn thread_time() -> Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is writable, and this clock exists on every Unix we build for.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

/// Step many seats, on as many threads as there are processors for this process.
/// Results are in the order of `turns`, and the same as from one thread.
pub fn step_all(turns: Vec<(&mut Seat, &[u8])>, logical_time: u64) -> Vec<Result<Step, Abort>> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(turns.len()));
    let mut results: Vec<_> = turns.iter().map(|_| None).collect();
    let work = Mutex::new(turns.into_iter().zip(&mut results));
    let next = || work.lock().unwrap_or_else(|e| e.into_inner()).next();
    let run = || {
        while let Some(((seat, events), result)) = next() {
            let step = catch_unwind(AssertUnwindSafe(|| seat.step(events, logical_time)));
            *result = Some(step.unwrap_or_else(|_| {
                Err(Abort {
                    reason: "panic in the host".into(),
                    wall_clock: false,
                    logs: Vec::new(),
                })
            }));
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // This thread does what is left if the system has no more threads.
            let _ = std::thread::Builder::new().spawn_scoped(scope, run);
        }
        run();
    });
    results.into_iter().flatten().collect()
}

struct SeatHost<'a> {
    package: &'a Package,
    committed: &'a Ids,
    wasi: Wasi,
    staged: Ids,
    out: Step,
}

impl SeatHost<'_> {
    fn log(&mut self, bytes: &[u8]) {
        let room = self.package.config.log_bytes - self.out.logs.len();
        self.out.logs.extend(&bytes[..bytes.len().min(room)]);
    }

    fn import(&mut self, name: &str, raw: Vec<u8>) -> u32 {
        match name {
            "emit" => {
                let Ok(action) = CommonAction::from_cbor(&raw) else {
                    return INVALID;
                };
                if action.coglet != self.package.manifest.id || !self.granted(&action.capability) {
                    return DENIED;
                }
                if self.committed.actions.contains(&action.id)
                    || self.staged.actions.contains(&action.id)
                {
                    return CONFLICT;
                }
                if self.full() {
                    return EXHAUSTED;
                }
                self.staged.actions.insert(action.id);
                self.out.actions.push(raw);
            }
            "llm" => {
                let Ok(request) = AbiLlmRequest::from_cbor(&raw) else {
                    return INVALID;
                };
                if !self.granted(&request.capability) {
                    return DENIED;
                }
                if self.committed.llm_requests.contains(&request.id)
                    || self.staged.llm_requests.contains(&request.id)
                {
                    return CONFLICT;
                }
                if self.full() {
                    return EXHAUSTED;
                }
                self.staged.llm_requests.insert(request.id);
                self.out.llm_requests.push(raw);
            }
            "log" => {
                let Ok(entry) = AbiLogEntry::from_cbor(&raw) else {
                    return INVALID;
                };
                self.log(format!("{}: {}", entry.level, entry.message).as_bytes());
                if !entry.fields.is_empty() {
                    let fields: BTreeMap<_, _> = entry.fields.iter().collect();
                    let fields = serde_json::to_string(&fields).unwrap_or_default();
                    self.log(format!(" {fields}").as_bytes());
                }
                self.log(b"\n");
            }
            // The game's own events are the clock.
            _ => return DENIED,
        }
        STAGED
    }

    fn granted(&self, capability: &String) -> bool {
        self.package.config.grants.contains(capability)
    }

    fn full(&self) -> bool {
        self.out.actions.len() + self.out.llm_requests.len() >= self.package.config.outputs
    }
}

impl Host for SeatHost<'_> {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[u64],
        memory: &mut dyn GuestMemory,
        budget: &mut StepBudget,
    ) -> coglet_engine::Result<u32> {
        budget.charge_compute(HOST_CALL_COMPUTE)?;
        if module == "wasi_snapshot_preview1" {
            let result = self.wasi.call(name, args, memory, budget);
            for append in self.wasi.take_appends() {
                self.log(&append.bytes);
            }
            return result;
        }
        let ("coglet_v0", "emit" | "timer" | "llm" | "log", &[ptr, len]) = (module, name, args)
        else {
            return Err(coglet_engine::Error::UnqualifiedModule);
        };
        budget.charge_compute((len as u32 as u64) * RECORD_BYTE_COMPUTE)?;
        // Wasm i32 arguments arrive zero-extended.
        let raw = memory.read(ptr as u32, len as u32)?;
        Ok(self.import(name, raw))
    }
}

/// Refuse code that would take the compiler very long or a lot of memory, because
/// it cannot be interrupted. Its cost was measured to grow with the size of the code,
/// more so in functions that are large or have many locals or deeply nested loops,
/// and with the length of signatures. This is an estimate: a host that takes packages
/// from strangers should first load each one in a process with limits of its own.
fn check_compile_cost(wasm: &[u8]) -> Result<(), String> {
    use wasmparser::{Operator, Parser, Payload};
    let invalid = |e| format!("step.wasm: {e}");
    let mut cost = 0u64;
    let mut params = Vec::new();
    // The parameters of each function that has a body, in order.
    let mut functions = Vec::new().into_iter();
    for payload in Parser::new(0).parse_all(wasm) {
        let body = match payload.map_err(invalid)? {
            Payload::TypeSection(section) => {
                for ty in section.into_iter_err_on_gc_types() {
                    let ty = ty.map_err(invalid)?;
                    if ty.params().len() > MAX_PARAMS || ty.results().len() > 1 {
                        return Err(format!(
                            "step.wasm has a function type of more than {MAX_PARAMS} \
                             parameters or more than one result"
                        ));
                    }
                    params.push(ty.params().len() as u64);
                }
                continue;
            }
            Payload::FunctionSection(section) => {
                let types: Result<Vec<_>, _> = section.into_iter().collect();
                functions = types.map_err(invalid)?.into_iter();
                continue;
            }
            Payload::CodeSectionEntry(body) => body,
            _ => continue,
        };
        let size = body.range().len() as u64;
        let ty = functions.next().and_then(|ty| params.get(ty as usize));
        let mut locals = ty.copied().unwrap_or_default();
        for group in body.get_locals_reader().map_err(invalid)? {
            locals = locals.saturating_add(group.map_err(invalid)?.0.into());
        }
        // Whether each open block is a loop, and how many are.
        let (mut blocks, mut loops) = (Vec::new(), 0);
        for op in body.get_operators_reader().map_err(invalid)? {
            match op.map_err(invalid)? {
                Operator::Loop { .. } => {
                    blocks.push(true);
                    loops += 1;
                }
                Operator::Block { .. } | Operator::If { .. } => blocks.push(false),
                Operator::End => loops -= usize::from(blocks.pop() == Some(true)),
                _ => {}
            }
            if loops > MAX_LOOP_DEPTH {
                return Err(format!(
                    "step.wasm nests loops more than {MAX_LOOP_DEPTH} deep"
                ));
            }
        }
        let per_byte = locals.saturating_add(size / 512).saturating_mul(6);
        let body = size.saturating_mul(per_byte.saturating_add(25));
        cost = cost.saturating_add(body).saturating_add(5_000);
    }
    if cost > MAX_COMPILE_COST {
        return Err(format!(
            "step.wasm would take too long to compile (cost {cost}, at most \
             {MAX_COMPILE_COST}). Make it smaller or split its largest functions"
        ));
    }
    Ok(())
}
