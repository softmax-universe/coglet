//! The Coglet runtime core for a browser Worker.
//!
//! A thin JSON command layer over the ordinary `RuntimeService`: same WAL,
//! same filesystem and effect rules, same journal records as `cogletd`. Files
//! reach the WAL through the WASI host in `web/js/wasi.js`.
//!
//! The Worker is the trusted host here. It is trusted by this page only: a
//! person can always change what runs in their own browser, so the server must
//! treat everything a browser runtime reports as a claim.
#[cfg(target_arch = "wasm32")]
pub mod engine;
#[cfg(target_arch = "wasm32")]
mod graph;
#[cfg(target_arch = "wasm32")]
mod memcmp;
pub mod meter;
pub mod packaged;

use coglet_runtime::{CheckpointChange, Engine, RuntimeService, TrustedExtensionCatalog, digest};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, String>;

const QUEUE: usize = 128;
/// A journal keeps every step, and the browser holds it in memory. After this many steps, or
/// once its file has grown by [`JOURNAL_BYTES`], a coglet goes on in a new one.
pub const JOURNAL_STEPS: u64 = 32;
pub const JOURNAL_BYTES: u64 = 8 << 20;
/// What a coglet may do with the page. `web/js/coglet-runtime.js`
/// implements it.
const PAGE_CATALOG: &str = include_str!("page.catalog.json");

/// One hosted coglet. Generic so the native parity test drives the same code.
pub struct Hosted<E> {
    service: RuntimeService,
    engine: E,
    context: Value,
    source: String,
    seq: u64,
    catalog: TrustedExtensionCatalog,
    /// The manifest's `forget_read_answers`.
    forget: bool,
    /// The launch's, from which each later journal gets its own.
    trace_id: Value,
    seed: Value,
    journal: Journal,
    /// Over all journals.
    steps: u64,
    /// Failed attempts in earlier journals.
    failed: usize,
}

/// The journal in use.
struct Journal {
    /// The path of the first one. Later ones are named after it.
    first: PathBuf,
    file: PathBuf,
    number: u64,
    steps: u64,
    /// The size of the file when it was new.
    start: u64,
}

fn size(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |m| m.len())
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name].as_str().ok_or(format!("missing {name}"))
}
fn number(value: &Value, name: &str) -> Result<u64> {
    value[name].as_u64().ok_or(format!("missing {name}"))
}

impl<E: Engine> Hosted<E> {
    /// `launch` is `{manifest, files, catalogs, trace_id, seed}`, where `files`
    /// maps absolute paths to hex and `catalogs` holds the ones that Cogora
    /// provides. The page's is added here.
    pub fn open(
        wal: &Path,
        launch: &Value,
        engine: impl FnOnce(Vec<u8>, &Value) -> Result<E>,
    ) -> Result<Self> {
        let manifest = &launch["manifest"];
        let id = text(manifest, "id")?;
        let code = launch["files"]["/code/bin/step.wasm"]
            .as_str()
            .ok_or("missing /code/bin/step.wasm")?;
        let code = unhex(code)?;
        let engine = engine(code, &manifest["budgets"])?;
        let catalogs = launch["catalogs"].as_array().ok_or("missing catalogs")?;
        let catalogs = catalogs.iter().map(|c| c.as_str().ok_or("invalid catalog"));
        let catalogs = catalogs
            .chain([Ok(PAGE_CATALOG)])
            .map(|raw| {
                let raw = raw?.as_bytes();
                TrustedExtensionCatalog::from_pinned_bytes(raw, &digest(raw))
            })
            .collect::<Result<Vec<_>>>()?;
        let catalog = TrustedExtensionCatalog::compose(catalogs)?;
        // The host's own field, which the runtime's manifest does not have.
        let mut plain = manifest.clone();
        let forget = plain
            .as_object_mut()
            .and_then(|m| m.remove("forget_read_answers"));
        let setup = json!({
            "manifest": plain, "initial_files": launch["files"],
            "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
            "initial_inbox_wakes": [], "initial_timers": [], "initial_llm_requests": [],
        });
        let context = json!({
            "trace_id": launch["trace_id"], "coglet": id, "seed": launch["seed"],
            "engine": engine.metadata().ok_or("engine metadata")?,
            "budgets": manifest["budgets"], "grants": manifest["required_capabilities"], "boundary": [],
        });
        let service = RuntimeService::open_with_catalog(wal, &setup, QUEUE, catalog.clone())?;
        Ok(Self {
            service,
            engine,
            catalog,
            forget: forget.is_some_and(|f| f == true),
            trace_id: launch["trace_id"].clone(),
            seed: launch["seed"].clone(),
            journal: Journal {
                first: wal.into(),
                file: wal.into(),
                number: 0,
                steps: 0,
                start: size(wal),
            },
            steps: 0,
            failed: 0,
            context,
            // The runtime accepts hosted events only from this derived identity.
            source: format!(
                "surface:{}",
                digest(format!("coglet-hosted-surface-v1:{id}").as_bytes())
            ),
            seq: 0,
        })
    }

    pub fn status(&self) -> Value {
        json!({"steps": self.steps, "queued": self.service.queued(),
            "failed": self.failed + self.service.failed_attempts()})
    }

    /// Goes on in a new journal if this one has grown long. A coglet that cannot be
    /// checkpointed keeps its journal, and this is tried again later.
    fn renew(&mut self) {
        let full = self.journal.steps >= JOURNAL_STEPS
            || size(&self.journal.file) >= self.journal.start + JOURNAL_BYTES;
        if full && let Err(error) = self.checkpoint() {
            eprintln!("the journal goes on: {error}");
            self.journal.steps = 0;
            self.journal.start = size(&self.journal.file);
        }
    }

    fn checkpoint(&mut self) -> Result<()> {
        let setup = self.service.checkpoint(CheckpointChange {
            forget: self.forget,
            ..CheckpointChange::default()
        })?;
        let number = self.journal.number + 1;
        // A first journal's name ends in `.wal`, so no other coglet has this one.
        let file = PathBuf::from(format!("{}.{number}", self.journal.first.display()));
        let service = RuntimeService::open_with_catalog(&file, &setup, QUEUE, self.catalog.clone())
            .inspect_err(|_| drop(std::fs::remove_file(&file)))?;
        self.failed += self.service.failed_attempts();
        self.service = service;
        // The host frees its memory. A file that stays costs only that.
        let _ = std::fs::remove_file(&self.journal.file);
        self.journal = Journal {
            first: std::mem::take(&mut self.journal.first),
            start: size(&file),
            file,
            number,
            steps: 0,
        };
        // A new journal is a new trace. Its steps count from zero again, so it needs
        // another seed too: guests derive the ids of their effects from both.
        let trace = digest(format!("{}/{number}", self.trace_id).as_bytes());
        self.context["trace_id"] = json!(&trace[..32]);
        let seed = digest(format!("{}/{number}", self.seed).as_bytes());
        // 52 bits, which JavaScript holds exactly.
        let seed = u64::from_str_radix(&seed[..13], 16).map_err(|e| e.to_string())?;
        self.context["seed"] = json!(seed);
        Ok(())
    }

    /// Ends the coglet and deletes its journal.
    pub fn discard(self) {
        drop(self.service);
        let _ = std::fs::remove_file(&self.journal.file);
    }

    /// Queue one catalog event. `now` is runtime logical time in microseconds.
    pub fn deliver(&mut self, event: &Value) -> Result<Value> {
        let now = number(event, "now")?;
        // The runtime wants a sequence that only grows.
        self.seq = now.max(self.seq + 1);
        let ordinal = self.service.deliver_event(&json!({
            "source": self.source, "kind": event["kind"], "seq": self.seq, "logical_time": now,
            "payload": event["payload"], "correlation_id": event["correlation_id"],
        }))?;
        Ok(json!({ "ordinal": ordinal }))
    }

    /// Run at most one step, then hand over newly committed actions.
    pub fn step(&mut self, now: u64) -> Result<Value> {
        // Only before a step, so that the trace of an idle coglet keeps its steps.
        let due = self.next_timer().as_u64().is_some_and(|at| at <= now);
        if due || self.service.queued() > 0 {
            self.renew();
        }
        self.context["logical_time"] = json!(now);
        let record = self.service.step_hosted(&self.context, &mut self.engine)?;
        let actions: Vec<Value> = self
            .service
            .take_dispatches(now)?
            .into_iter()
            .map(|d| d.action)
            .collect();
        if record.is_some() {
            self.journal.steps += 1;
            self.steps += 1;
        }
        let step = record.map(|r| {
            let j = &r["journal"];
            // The journal's own number starts again with each journal.
            json!({"step": self.steps - 1, "status": j["status"], "failure": j["failure"],
                "events": j["events"].as_array().map_or(0, Vec::len),
                "input_hash": j["input_hash"], "output_hash": j["output_hash"],
                "record_hash": j["record_hash"], "usage": j["usage"],
                "calls": j["calls"], "logs": j["logs"]})
        });
        Ok(json!({"step": step, "actions": actions, "queued": self.service.queued()}))
    }

    pub fn outcome(&mut self, outcome: &Value, now: u64) -> Result<Value> {
        Ok(json!({"changed": self.service.deliver_outcome(outcome, now)?}))
    }

    /// Earliest pending timer, so the host can arrange one wake.
    pub fn next_timer(&self) -> Value {
        json!(
            self.service
                .state_snapshot()
                .pending_timers
                .iter()
                .filter_map(|t| t["at"].as_u64())
                .min()
        )
    }

    pub fn read(&self, path: &str) -> Value {
        json!({"hex": self.service.state_snapshot().files.get(path)})
    }

    /// The standard ABI trace of the current journal.
    pub fn trace(&mut self, now: u64) -> Result<Value> {
        let trace_id = self.context["trace_id"].clone();
        self.service.export_trace(&trace_id, now)
    }
}

pub fn unhex(text: &str) -> Result<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return Err("invalid hex".into());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

#[cfg(target_arch = "wasm32")]
mod exports {
    use super::*;
    use crate::engine::Browser;
    use coglet_runtime::PortableEngine;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    type Coglet = Hosted<PortableEngine<Browser>>;

    thread_local! {
        static COGLETS: RefCell<BTreeMap<String, Coglet>> = const { RefCell::new(BTreeMap::new()) };
        static REPLY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    fn dispatch(request: &Value) -> Result<Value> {
        let op = text(request, "op")?;
        if op.starts_with("graph.") {
            return crate::graph::dispatch(op, request);
        }
        if op == "packaged" {
            let wasm = request["wasm"].as_array().ok_or("missing wasm")?;
            let wasm = wasm.iter().map(|hex| hex.as_str().ok_or("invalid hex"));
            packaged::only(wasm.map(|hex| unhex(hex?)).collect::<Result<_>>()?)?;
            return Ok(json!({}));
        }
        let id = text(request, "coglet")?;
        COGLETS.with_borrow_mut(|coglets| {
            if op == "open" {
                if coglets.contains_key(id) {
                    return Err("conflict: coglet is already running here".into());
                }
                if request["launch"]["manifest"]["id"] != id {
                    return Err("invalid_argument: manifest id differs".into());
                }
                let wal = text(request, "wal")?;
                let hosted = Hosted::open(Path::new(wal), &request["launch"], |code, budgets| {
                    packaged::check(&code)?;
                    PortableEngine::new(Browser::default(), code, budgets)
                })
                // A later launch must not find it.
                .inspect_err(|_| drop(std::fs::remove_file(wal)))?;
                let status = hosted.status();
                coglets.insert(id.into(), hosted);
                return Ok(status);
            }
            if op == "close" {
                let coglet = coglets.remove(id);
                return Ok(json!({"closed": coglet.map(Hosted::discard).is_some()}));
            }
            let coglet = coglets
                .get_mut(id)
                .ok_or("not_found: coglet is not running")?;
            let now = || number(request, "now");
            match op {
                "status" => Ok(coglet.status()),
                "deliver" => coglet.deliver(request),
                "step" => {
                    let mut out = coglet.step(now()?)?;
                    out["next_timer"] = coglet.next_timer();
                    Ok(out)
                }
                "outcome" => coglet.outcome(&request["outcome"], now()?),
                "read" => Ok(coglet.read(text(request, "path")?)),
                "trace" => coglet.trace(now()?),
                _ => Err("invalid_argument: unknown op".into()),
            }
        })
    }

    #[unsafe(no_mangle)]
    extern "C" fn coglet_alloc(len: usize) -> *mut u8 {
        Box::into_raw(vec![0u8; len].into_boxed_slice()).cast()
    }

    /// Run one JSON command. Returns the reply length; `coglet_reply` is its
    /// address, valid until the next command.
    ///
    /// # Safety
    /// `ptr`/`len` must be one unused `coglet_alloc` buffer. This consumes it.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn coglet_command(ptr: *mut u8, len: usize) -> usize {
        // SAFETY: the caller passes back exactly the box from `coglet_alloc`.
        let raw = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) };
        let result = serde_json::from_slice(&raw)
            .map_err(|e| e.to_string())
            .and_then(|request| dispatch(&request));
        let reply = match result {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        };
        REPLY.with_borrow_mut(|slot| {
            *slot = reply.to_string().into_bytes();
            slot.len()
        })
    }

    #[unsafe(no_mangle)]
    extern "C" fn coglet_reply() -> *const u8 {
        REPLY.with_borrow(|slot| slot.as_ptr())
    }
}
