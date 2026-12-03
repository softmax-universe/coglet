//! Bounded trusted-local compiled-memory query runner (ADR-0048).
//! One immutable query/corpus per fresh target. No remote receiver or export API.
use anyhow::{Result, anyhow, ensure};
use coglet_hub::{
    Store,
    memory_boundary::{
        ActorWrite, Intent, LocalWrite, Purpose, Record, RuntimePin, SourceBinding, Witness,
    },
};
use coglet_memory::index::{Index, IndexedRecord, MAX_TEXT_BYTES, Origin};
use coglet_runtime::{NativeEngine, Runtime, RuntimeService, digest};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs::OpenOptions, path::Path};
pub mod brain_sync;

/// Non-serializable capability for an already authenticated local administrator.
/// Actor/target/audience strings cannot construct this capability in safe Rust.
/// ```compile_fail
/// use coglet_memory_runner::TrustedLocal;
/// let admin = TrustedLocal { _private: () };
/// ```
/// ```compile_fail
/// use coglet_memory_runner::TrustedLocal;
/// let actor = "hub:asserted-by-request";
/// let admin = TrustedLocal::from_authenticated_embedding(); // requires unsafe contract
/// ```
pub struct TrustedLocal {
    _private: (),
}
impl TrustedLocal {
    /// Enter from an embedding's independently authenticated LOCAL admin boundary.
    ///
    /// # Safety
    /// The caller must authenticate the administrator outside this library, bind
    /// the Witness actor to the authenticated audience, own the WAL exclusively,
    /// and keep all returned local bytes inside that trusted embedding. Never
    /// call this from deserialized actor/target strings or expose it over RPC.
    pub unsafe fn from_authenticated_embedding() -> Self {
        Self { _private: () }
    }
}

/// One trusted-local administrator write, executed by the compiled guest before
/// the plan's query. Provenance must name the exact provisioned local source;
/// Store compares it with the bound source and never adopts the strings.
#[derive(Clone)]
pub struct LocalWriteInput {
    pub id: String,
    pub record: IndexedRecord,
    pub expected_revision: Option<u64>,
}
/// An actor write requires its independent exact Write grant generation. Neither
/// preparing a plan nor a Query grant authorizes executing it.
#[derive(Clone)]
pub struct ActorWriteInput {
    pub write: LocalWriteInput,
    pub grant_generation: u64,
}
/// Bound on local writes per plan (inbox batch must stay below guest MAX_BATCH).
pub const MAX_WRITES: usize = 8;

/// Immutable prepared input. Holds synthetic/private bytes only in trusted host
/// memory; no guest sees them until Store dependency and pending custody commit.
pub struct QueryPlan {
    setup: Value,
    intent: Intent,
    records: Vec<IndexedRecord>,
    writes: Vec<LocalWriteInput>,
    // Some (even empty) is the actor-only path. None requires TrustedLocal at
    // every public runner entry; actor methods cannot adopt an admin plan.
    actor_generations: Option<Vec<u64>>,
    dependencies: Vec<SourceBinding>,
    wasm: Vec<u8>,
}
impl QueryPlan {
    /// Only code/provenance, manifest identity and engine descriptor are taken
    /// from the trusted build template. All initial data/effects/events are rebuilt.
    /// `guest_sha256` MUST be the embedding's independently approved guest pin.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        _admin: &TrustedLocal,
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        query: &str,
        limit: usize,
        guest_sha256: &str,
    ) -> Result<Self> {
        Self::prepare_with_writes(
            _admin,
            template,
            index,
            id,
            deadline_unix_s,
            query,
            limit,
            guest_sha256,
            Vec::new(),
        )
    }
    /// As `prepare`, plus trusted-local writes applied (in order, before the
    /// query) by the compiled guest itself. Each write is admitted by Store with
    /// exact provisioned provenance and revision CAS before any runtime bytes exist.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_with_writes(
        _admin: &TrustedLocal,
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        query: &str,
        limit: usize,
        guest_sha256: &str,
        writes: Vec<LocalWriteInput>,
    ) -> Result<Self> {
        Self::prepare_inner(
            template,
            index,
            id,
            deadline_unix_s,
            query,
            limit,
            guest_sha256,
            writes,
            None,
        )
    }
    /// Prepare untrusted actor input, WITHOUT manufacturing TrustedLocal. This
    /// does not admit work. create_actor/reopen_actor freshly authenticate the
    /// supplied Witness and independently check Query and Write grants in Store.
    /// Results stay local; provider export still needs its separate boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_actor(
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        query: &str,
        limit: usize,
        guest_sha256: &str,
        writes: Vec<ActorWriteInput>,
    ) -> Result<Self> {
        ensure!(
            writes.iter().all(|w| w.grant_generation > 0),
            "invalid write grant generation"
        );
        let generations = writes.iter().map(|w| w.grant_generation).collect();
        Self::prepare_inner(
            template,
            index,
            id,
            deadline_unix_s,
            query,
            limit,
            guest_sha256,
            writes.into_iter().map(|w| w.write).collect(),
            Some(generations),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare_inner(
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        query: &str,
        limit: usize,
        guest_sha256: &str,
        writes: Vec<LocalWriteInput>,
        actor_generations: Option<Vec<u64>>,
    ) -> Result<Self> {
        ensure!(writes.len() <= MAX_WRITES, "write bound");
        let wasm = hex::decode(
            template["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .ok_or_else(|| anyhow!("invalid code"))?,
        )?;
        ensure!(digest(&wasm) == guest_sha256, "guest pin mismatch");
        let seed = index.encode().map_err(|_| anyhow!("invalid corpus"))?;
        // Validate writes and the query against the same finite index profile.
        let mut after = index.clone();
        for (n, w) in writes.iter().enumerate() {
            ensure!(
                w.record.provenance.origin == Origin::Local,
                "local write requires local origin"
            );
            ensure!(w.record.text.len() <= MAX_TEXT_BYTES, "record text bound");
            ensure!(
                w.id != id && !writes[..n].iter().any(|o| o.id == w.id),
                "duplicate operation id"
            );
            after
                .write_local(w.record.clone(), w.expected_revision)
                .map_err(|_| anyhow!("write refused"))?;
        }
        after
            .query(query, limit)
            .map_err(|_| anyhow!("invalid query"))?;
        let target = template["manifest"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("invalid target"))?;
        ensure!(template["manifest"]["version"] == "1.0", "unsupported ABI");
        let records: Vec<IndexedRecord> = serde_json::from_slice::<Value>(&seed)?["records"]
            .as_array()
            .ok_or_else(|| anyhow!("invalid corpus"))?
            .iter()
            .map(|r| serde_json::from_value(r.clone()))
            .collect::<std::result::Result<_, _>>()?;
        let mut dependencies = Vec::new();
        for r in &records {
            ensure!(r.text.len() <= MAX_TEXT_BYTES, "record text bound");
            ensure!(
                r.provenance.origin == Origin::Imported,
                "local seed forbidden"
            );
        }
        let mut records = records;
        records.extend(writes.iter().map(|w| w.record.clone()));
        for r in &records {
            let s = SourceBinding {
                source: r.provenance.source_id.clone(),
                target: target.into(),
                owner: r.provenance.owner_principal.clone(),
                scope: r.provenance.scope.clone(),
                generation: r.provenance.source_generation,
            };
            if !dependencies.contains(&s) {
                dependencies.push(s);
            }
        }
        ensure!(!dependencies.is_empty(), "empty dependency set");
        let command = json!({"version":1,"command":{"op":"query","text":query,"limit":limit}});
        let mut commands: Vec<(String, Value)> = writes
            .iter()
            .map(|w| {
                (
                    w.id.clone(),
                    json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}}),
                )
            })
            .collect();
        // The admitted intent binds every command in order (query-only plans keep
        // the original single-command digest).
        let command_digest = if commands.is_empty() {
            digest(&serde_json::to_vec(&command)?)
        } else {
            let mut all: Vec<&Value> = commands.iter().map(|(_, c)| c).collect();
            all.push(&command);
            digest(&serde_json::to_vec(&all)?)
        };
        commands.push((id.into(), command));
        let intent = Intent {
            id: id.into(),
            command_digest,
            corpus_revision: digest(&seed),
            deadline_unix_s,
            purpose: Purpose::Query,
        };
        let mut inbox = Vec::new();
        for (n, (cid, command)) in commands.iter().enumerate() {
            let event = json!({"source":target,"seq":n,"logical_time":0,"kind":"memory.command","payload":command,"correlation_id":cid});
            inbox.extend(serde_json::to_vec(
                &json!({"index":n,"id":cid,"sender":target,"event":event}),
            )?);
            inbox.push(b'\n');
        }
        let wakes: Vec<usize> = (0..commands.len()).collect();
        let budgets = json!({"compute":100000000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":256,"wall_time_us":5000000,"max_events":16,"host_bytes":16000000});
        let manifest = json!({"version":"1.0","id":target,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":budgets});
        let mut setup = json!({"operation":"abi.step","manifest":manifest,"initial_files":{
            "/code/bin/step.wasm":hex::encode(&wasm),"/code/build/provenance.cbor":template["initial_files"]["/code/build/provenance.cbor"],
            "/code/memory/seed.json":hex::encode(seed),"/data/inbox.jsonl":hex::encode(inbox)},
            "inputs":{"trace_id":id,"coglet":target,"step":0,"logical_time":10,"seed":7,"previous":null,"engine":template["inputs"]["engine"],"budgets":budgets,"grants":[],"events":[],"boundary":[]},
            "initial_effect_ids":{"actions":[],"timers":[],"llm_requests":[]},"initial_inbox_wakes":wakes,"initial_timers":[],"initial_llm_requests":[]});
        // Include the access mode and exact write-grant generations in durable
        // runtime configuration custody. An actor plan cannot adopt an admin WAL
        // or rotate write authority by re-preparing otherwise identical bytes.
        if let Some(generations) = &actor_generations {
            setup["initial_files"]["/code/memory/actor-grants.json"] = json!(hex::encode(
                serde_json::to_vec(&json!({"version":1,"write_generations":generations}))?
            ));
        }
        Runtime::from_fixture(&setup).map_err(|_| anyhow!("invalid runtime configuration"))?;
        Ok(Self {
            setup,
            intent,
            records,
            writes,
            actor_generations,
            dependencies,
            wasm,
        })
    }
    fn check_actor_writes(
        &self,
        store: &mut Store,
        w: &Witness,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        if let Some(generations) = &self.actor_generations {
            ensure!(
                generations.len() == self.writes.len(),
                "write grant mismatch"
            );
            for (write, generation) in self.local_writes().into_iter().zip(generations) {
                store.memory_actor_write_admit(
                    w,
                    &ActorWrite {
                        id: write.id,
                        record: write.record,
                        expected_revision: write.expected_revision,
                        grant_generation: *generation,
                    },
                    clock(),
                )?;
            }
        }
        Ok(())
    }
    fn local_writes(&self) -> Vec<LocalWrite> {
        self.writes
            .iter()
            .map(|w| LocalWrite {
                id: w.id.clone(),
                record: self.metadata(&w.record),
                expected_revision: w.expected_revision,
            })
            .collect()
    }
    fn configuration(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&self.setup)?))
    }
    fn pin_trace(&self, trace: &Value) -> Result<RuntimePin> {
        Ok(RuntimePin {
            configuration: self.configuration()?,
            snapshot: trace["final_hash"]
                .as_str()
                .ok_or_else(|| anyhow!("invalid snapshot"))?
                .into(),
            trace: digest(&serde_json::to_vec(trace)?),
        })
    }
    fn metadata(&self, r: &IndexedRecord) -> Record {
        Record {
            id: r.id.clone(),
            revision: r.revision,
            source: SourceBinding {
                source: r.provenance.source_id.clone(),
                target: self.setup["manifest"]["id"].as_str().unwrap().into(),
                owner: r.provenance.owner_principal.clone(),
                scope: r.provenance.scope.clone(),
                generation: r.provenance.source_generation,
            },
            text_digest: digest(r.text.as_bytes()),
        }
    }
}

/// Owns the real RuntimeService/WAL and sole Store. No raw state/trace/read/log,
/// manage, provider, network, local-write or lease API is exposed.
pub struct Runner {
    store: Store,
    service: RuntimeService,
    plan: QueryPlan,
    pin: RuntimePin,
    completed: bool,
}
impl Runner {
    pub fn create(
        _admin: &TrustedLocal,
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        Self::create_inner(store, wal, w, plan, clock)
    }
    /// Actor-only input under current Store grants. The outer adapter must
    /// independently authenticate the Witness; plan strings are not credentials.
    pub fn create_actor(
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        ensure!(
            plan.actor_generations.is_some(),
            "administrator plan refused"
        );
        Self::create_inner(store, wal, w, plan, clock)
    }
    fn create_inner(
        mut store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        ensure!(plan.setup["manifest"]["id"] == w.target, "target mismatch");
        // Side-effect-free precheck: a stray file must not burn the target after
        // the sequence-0 reserve below. `create_new` stays the race guard.
        ensure!(!wal.exists(), "runtime path occupied");
        // Only Store authority can admit any source. Full union commits BEFORE WAL.
        store.memory_append_dependencies(w, &Purpose::Query, &plan.dependencies, clock())?;
        store.memory_admit(w, &plan.intent, clock())?;
        let imported: Vec<Record> = plan
            .records
            .iter()
            .filter(|r| r.provenance.origin == Origin::Imported)
            .map(|r| plan.metadata(r))
            .collect();
        if plan.actor_generations.is_some() {
            // Actor Query authority is NOT import/write authority. Every seed
            // byte must match metadata independently installed by the trusted
            // importer. Do not let a caller launder a write as an imported seed.
            for chunk in imported.chunks(256) {
                store.memory_materialize(w, &plan.intent, chunk, &clock, || Ok(()))?;
            }
        } else {
            for r in &imported {
                store.memory_retain_record(w, &Purpose::Query, r, clock())?;
            }
        }
        // Every local write is admitted (exact provenance, revision CAS, original
        // ID) before the runtime custody reserve and before any WAL byte exists.
        if plan.actor_generations.is_some() {
            plan.check_actor_writes(&mut store, w, &clock)?;
        } else {
            for write in plan.local_writes() {
                store.memory_write_admit(w, &write, clock())?;
            }
        }
        let initial = Runtime::from_fixture(&plan.setup)
            .map_err(|_| anyhow!("runtime refused"))?
            .export_trace(&json!(plan.intent.id))
            .map_err(|_| anyhow!("trace refused"))?;
        let pin = plan.pin_trace(&initial)?;
        store.memory_runtime_reserve(w, &plan.intent, &pin, clock())?;
        // Never adopt an existing runtime under newly manufactured custody.
        drop(OpenOptions::new().write(true).create_new(true).open(wal)?);
        let mut service =
            RuntimeService::open(wal, &plan.setup, 16).map_err(|_| anyhow!("runtime refused"))?;
        let actual = Self::observe(&mut service, &plan)?;
        ensure!(actual == pin, "initial runtime mismatch");
        store.memory_runtime_installed(w, &plan.intent, &pin, clock())?;
        Ok(Self {
            store,
            service,
            plan,
            pin,
            completed: false,
        })
    }
    pub fn reopen(
        _admin: &TrustedLocal,
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        Self::reopen_inner(store, wal, w, plan, clock)
    }
    pub fn reopen_actor(
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        ensure!(
            plan.actor_generations.is_some(),
            "administrator plan refused"
        );
        Self::reopen_inner(store, wal, w, plan, clock)
    }
    fn reopen_inner(
        mut store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        ensure!(plan.setup["manifest"]["id"] == w.target, "target mismatch");
        // Missing/pending/stale authority refuses BEFORE opening any runtime bytes.
        plan.check_actor_writes(&mut store, w, &clock)?;
        let (pin, completed) = store.memory_runtime_expected(w, &plan.intent, clock())?;
        ensure!(
            pin.configuration == plan.configuration()?,
            "configuration mismatch"
        );
        ensure!(wal.is_file(), "runtime missing");
        let mut service =
            RuntimeService::open(wal, &plan.setup, 16).map_err(|_| anyhow!("runtime refused"))?;
        ensure!(
            Self::observe(&mut service, &plan)? == pin,
            "runtime custody mismatch"
        );
        store.memory_runtime_check(w, &plan.intent, &pin, clock())?;
        Ok(Self {
            store,
            service,
            plan,
            pin,
            completed,
        })
    }
    fn observe(service: &mut RuntimeService, plan: &QueryPlan) -> Result<RuntimePin> {
        let trace = service
            .export_trace(&json!(plan.intent.id), 10)
            .map_err(|_| anyhow!("runtime observation refused"))?;
        // Checks exact trace transitions/snapshot, not merely a hash of guest claims.
        Runtime::import_trace(&trace).map_err(|_| anyhow!("runtime trace invalid"))?;
        plan.pin_trace(&trace)
    }
    /// Executes at most once. Retries/reopen freshly authorize without another step.
    /// Returned bytes are LOCAL ONLY, never permission for later transport/provider.
    pub fn query(
        &mut self,
        _admin: &TrustedLocal,
        w: &Witness,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<LocalRecord>> {
        self.query_inner(w, clock)
    }
    /// LOCAL results only. Actor grants never imply peer/provider disclosure.
    pub fn query_actor(
        &mut self,
        w: &Witness,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<LocalRecord>> {
        ensure!(
            self.plan.actor_generations.is_some(),
            "administrator plan refused"
        );
        self.query_inner(w, clock)
    }
    fn query_inner(
        &mut self,
        w: &Witness,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<LocalRecord>> {
        self.plan.check_actor_writes(&mut self.store, w, &clock)?;
        self.store
            .memory_runtime_check(w, &self.plan.intent, &self.pin, clock())?;
        ensure!(
            Self::observe(&mut self.service, &self.plan)? == self.pin,
            "runtime custody mismatch"
        );
        if !self.completed {
            self.store
                .memory_runtime_begin(w, &self.plan.intent, &self.pin, clock())?;
            let budgets = &self.plan.setup["manifest"]["budgets"];
            let mut engine = NativeEngine::new(self.plan.wasm.clone(), budgets, 32000000, 262144)
                .map_err(|_| anyhow!("engine refused"))?;
            let result = self
                .service
                .run_next(&self.plan.setup["inputs"], &mut engine)
                .map_err(|_| anyhow!("execution refused"))?
                .ok_or_else(|| anyhow!("no step"))?;
            ensure!(
                result["journal"]["status"] == "committed",
                "execution refused"
            );
            ensure!(
                result["journal"]["calls"]
                    .as_array()
                    .is_some_and(|v| v.is_empty()),
                "unsupported guest effect"
            );
            let after = Self::observe(&mut self.service, &self.plan)?;
            // Revocation during the guest cannot undo its local mutation. Keep
            // unresolved custody and disclose nothing; never replay that attempt.
            self.plan.check_actor_writes(&mut self.store, w, &clock)?;
            self.store
                .memory_runtime_complete(w, &self.plan.intent, &self.pin, &after, clock())?;
            self.pin = after;
            self.completed = true;
        }
        // Revalidate custody immediately before parsing even the private candidates.
        self.store
            .memory_runtime_check(w, &self.plan.intent, &self.pin, clock())?;
        ensure!(
            Self::observe(&mut self.service, &self.plan)? == self.pin,
            "runtime custody mismatch"
        );
        let raw=self.service.records().last().ok_or_else(||anyhow!("missing result"))?["output_files"]["/data/memory-candidates.json"].as_str().ok_or_else(||anyhow!("missing result"))?;
        let candidates =
            parse_result(raw, &self.plan.intent.id, self.plan.writes.len() as u64 + 1)?;
        let mut metadata = Vec::new();
        let mut resolved = Vec::new();
        for c in &candidates {
            let r = self
                .plan
                .records
                .iter()
                .find(|r| r.id == c.id && r.revision == c.revision)
                .ok_or_else(|| anyhow!("candidate refused"))?;
            metadata.push(self.plan.metadata(r));
            resolved.push(r);
        }
        self.store
            .memory_materialize(w, &self.plan.intent, &metadata, clock, || {
                Ok(resolved
                    .into_iter()
                    .map(|r| LocalRecord {
                        id: r.id.clone(),
                        revision: r.revision,
                        text: r.text.clone(),
                    })
                    .collect())
            })
            .map_err(|_| anyhow!("publication refused"))
    }
}
/// Result bounds enforced by this runner (count and text size are ALSO enforced
/// upstream by `coglet_memory::index`; both layers refuse independently).
const MAX_RESULTS: usize = 8;
const MAX_RESULT_HEX: usize = 131072;

fn parse_result(raw: &str, id: &str, next_index: u64) -> Result<Vec<Candidate>> {
    ensure!(raw.len() <= MAX_RESULT_HEX, "result bound");
    let output: Candidates = serde_json::from_slice(&hex::decode(raw)?)?;
    ensure!(
        output.version == 1 && output.next_index == next_index && output.replies.len() == 1,
        "invalid result"
    );
    let reply = output.replies.into_iter().next().unwrap();
    ensure!(
        reply.inbox_id == id && reply.candidates.len() <= MAX_RESULTS,
        "invalid result"
    );
    Ok(reply.candidates)
}
/// Bounded synchronous trusted-local result, not serializable/network-ready lease.
#[derive(PartialEq, Eq)]
pub struct LocalRecord {
    pub id: String,
    pub revision: u64,
    pub text: String,
}
/// Debug output never includes the private text (only its length).
impl std::fmt::Debug for LocalRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalRecord")
            .field("id", &self.id)
            .field("revision", &self.revision)
            .field("text_len", &self.text.len())
            .finish()
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidates {
    version: u64,
    next_index: u64,
    replies: Vec<Reply>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    inbox_id: String,
    candidates: Vec<Candidate>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    id: String,
    revision: u64,
}
#[cfg(test)]
mod tests {
    use super::*;
    fn raw(v: Value) -> String {
        hex::encode(serde_json::to_vec(&v).unwrap())
    }
    fn cands(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| json!({"id":format!("r{i}"),"revision":1}))
            .collect()
    }
    fn ok(c: Vec<Value>) -> Value {
        json!({"version":1,"next_index":1,"replies":[{"inbox_id":"q","candidates":c}]})
    }
    #[test]
    fn result_parser_accepts_bound_and_refuses_everything_else() {
        assert_eq!(parse_result(&raw(ok(cands(8))), "q", 1).unwrap().len(), 8);
        assert!(parse_result(&raw(ok(cands(9))), "q", 1).is_err());
        assert!(parse_result(&raw(ok(cands(1))), "other", 1).is_err());
        // A write-bearing plan must consume exactly every admitted inbox command.
        assert!(parse_result(&raw(ok(cands(1))), "q", 2).is_err());
        let mut unknown = ok(cands(1));
        unknown["replies"][0]["candidates"][0]["text"] = json!("smuggled");
        assert!(parse_result(&raw(unknown), "q", 1).is_err());
        let mut extra = ok(cands(1));
        extra["replies"][0]["extra"] = json!(1);
        assert!(parse_result(&raw(extra), "q", 1).is_err());
        let mut two = ok(cands(1));
        let first = two["replies"][0].clone();
        two["replies"].as_array_mut().unwrap().push(first);
        assert!(parse_result(&raw(two), "q", 1).is_err());
        assert!(parse_result(&"a".repeat(MAX_RESULT_HEX + 2), "q", 1).is_err());
        assert!(parse_result("zz", "q", 1).is_err());
    }
    #[test]
    fn local_record_debug_never_prints_text() {
        let r = LocalRecord {
            id: "x".into(),
            revision: 1,
            text: "PRIVATE-CANARY".into(),
        };
        let s = format!("{r:?}");
        assert!(!s.contains("PRIVATE-CANARY") && s.contains("text_len"));
    }
}
