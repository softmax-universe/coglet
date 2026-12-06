//! Bounded trusted-local compiled-memory query runner (ADR-0048).
//! One immutable query/corpus per fresh target. No remote receiver or export API.
use anyhow::{Result, anyhow, ensure};
use coglet_hub::{
    Store,
    memory_boundary::{
        ActorSession, ActorWrite, Intent, LocalWrite, MAX_EPOCHS, Purpose, Record, RuntimePin,
        SourceBinding, Witness, WriteReceipt,
    },
};
use coglet_memory::index::{Index, IndexedRecord, MAX_TEXT_BYTES, Origin};
use coglet_runtime::{NativeEngine, Runtime, RuntimeService, digest};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs::OpenOptions, path::Path};
pub mod brain_sync;
pub mod preparation;
#[cfg(unix)]
pub mod session;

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
    // Host mirror of the index after this plan's commands; used only to validate
    // later requests and resolve candidates, never to reconstruct guest effects.
    index: Index,
    // 0 for the original plan; >= 1 for a persistent continuation epoch.
    epoch: u64,
    // Exact final pin of the previous epoch (continuations only).
    parent: Option<RuntimePin>,
    // Inbox rows retained before this epoch's first command.
    inbox_base: u64,
}
/// One later actor command batch (writes then one query) on the SAME exact
/// target custody. It needs its own fresh operation ID and current separate Write
/// grant generations, and runs as the next runtime epoch from the verified final
/// files of the previous one. Never reachable from a `TrustedLocal` plan.
pub struct ContinuationRequest {
    pub id: String,
    pub deadline_unix_s: u64,
    pub query: String,
    pub limit: usize,
    pub writes: Vec<ActorWriteInput>,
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
            false,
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
            false,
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
        write_only: bool,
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
        if write_only {
            ensure!(
                actor_generations.is_some() && writes.len() == 1,
                "one actor write required"
            );
        } else {
            after
                .query(query, limit)
                .map_err(|_| anyhow!("invalid query"))?;
        }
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
        // The admitted intent binds every command in order.
        let (commands, command_digest) = if write_only {
            let w = &writes[0];
            let command = json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}});
            let hash = digest(&serde_json::to_vec(&vec![&command])?);
            (vec![(w.id.clone(), command)], hash)
        } else {
            command_batch(&writes, id, query, limit)?
        };
        let intent = Intent {
            id: id.into(),
            command_digest,
            corpus_revision: digest(&seed),
            deadline_unix_s,
            purpose: Purpose::Query,
        };
        let inbox = inbox_rows(target, &commands, 0)?;
        let wakes: Vec<usize> = (0..commands.len()).collect();
        // Legacy configuration bytes are retained for finite-plan reopen. New
        // admissions can explicitly select the versioned write policy below.
        let budgets = legacy_query_budgets();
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
            index: after,
            epoch: 0,
            parent: None,
            inbox_base: 0,
        })
    }
    /// Explicit NEW-epoch budget policy. Retained configurations are never edited.
    /// The parent configuration and named policy are part of the command capsule.
    pub fn with_representative_write_budget(mut self) -> Result<Self> {
        let parent_configuration = self.parent.as_ref().map(|p| p.configuration.as_str());
        self.setup["manifest"]["budgets"]["compute"] = json!(2_000_000_000u64);
        self.setup["inputs"]["budgets"] = self.setup["manifest"]["budgets"].clone();
        self.setup["initial_files"]["/code/memory/budget-policy.json"] = json!(hex::encode(
            serde_json::to_vec(
                &json!({"version":1,"policy":"memory-write-2b-v1","parent_configuration":parent_configuration})
            )?
        ));
        Runtime::from_fixture(&self.setup).map_err(|_| anyhow!("invalid budget policy"))?;
        Ok(self)
    }
    /// Re-authorize (or first admit) every actor write under its own exact Write
    /// grant generation. Returns the immutable original-ID receipts. Epoch >= 1
    /// uses the continuation admission, which requires completed custody.
    fn check_actor_writes(
        &self,
        store: &mut Store,
        w: &Witness,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        let mut receipts = Vec::new();
        if let Some(generations) = &self.actor_generations {
            ensure!(
                generations.len() == self.writes.len(),
                "write grant mismatch"
            );
            for (write, generation) in self.local_writes().into_iter().zip(generations) {
                let write = ActorWrite {
                    id: write.id,
                    record: write.record,
                    expected_revision: write.expected_revision,
                    grant_generation: *generation,
                };
                receipts.push(if self.epoch == 0 {
                    store.memory_actor_write_admit(w, &write, clock())?
                } else {
                    store.memory_actor_continuation_write_admit(w, &write, clock())?
                });
            }
        }
        Ok(receipts)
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
    fn atomic_command(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&json!({
            "version": 1, "kind": "memory.actor.epoch-zero",
            "setup": self.setup, "original_finite_intent": self.intent,
            "records": self.records,
            "writes": self.writes.iter().map(|w| json!({
                "id":w.id,"record":w.record,"expected_revision":w.expected_revision
            })).collect::<Vec<_>>(),
            "write_generations": self.actor_generations,
            "dependencies": self.dependencies, "wasm": hex::encode(&self.wasm),
            "index": hex::encode(self.index.encode().map_err(|_| anyhow!("invalid index"))?),
            "epoch": self.epoch, "parent": self.parent, "inbox_base": self.inbox_base
        }))?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= preparation::MAX_PREPARATION_BYTES,
            "command bound"
        );
        Ok(bytes)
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

/// The ordered commands (writes, then the query) and the digest the admitted
/// intent binds. Query-only plans keep the original single-command digest.
fn command_batch(
    writes: &[LocalWriteInput],
    id: &str,
    query: &str,
    limit: usize,
) -> Result<(Vec<(String, Value)>, String)> {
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
    let command_digest = if commands.is_empty() {
        digest(&serde_json::to_vec(&command)?)
    } else {
        let mut all: Vec<&Value> = commands.iter().map(|(_, c)| c).collect();
        all.push(&command);
        digest(&serde_json::to_vec(&all)?)
    };
    commands.push((id.into(), command));
    Ok((commands, command_digest))
}
/// Canonical inbox JSONL rows for `commands`, numbered from `base`.
fn inbox_rows(target: &str, commands: &[(String, Value)], base: u64) -> Result<Vec<u8>> {
    let mut inbox = Vec::new();
    for (n, (cid, command)) in commands.iter().enumerate() {
        let n = base + n as u64;
        let event = json!({"source":target,"seq":n,"logical_time":0,"kind":"memory.command","payload":command,"correlation_id":cid});
        inbox.extend(serde_json::to_vec(
            &json!({"index":n,"id":cid,"sender":target,"event":event}),
        )?);
        inbox.push(b'\n');
    }
    Ok(inbox)
}

/// Owns the real RuntimeService/WAL and sole Store. No raw state/trace/read/log,
/// manage, provider, network, local-write or lease API is exposed.
pub struct Runner {
    store: Store,
    service: RuntimeService,
    plan: QueryPlan,
    pin: RuntimePin,
    completed: bool,
    receipts: Vec<WriteReceipt>,
    work_execution: Option<coglet_hub::work_router::MemoryExecution>,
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
    /// Epoch-zero atomic actor admission followed by real compiled installation.
    /// NOT a historical session owner: original finite Query/Write gates remain.
    /// The embedding must exclusively own/protect `wal` and its parent, exactly
    /// as for existing entries; this is not protected-directory qualification.
    /// Returns the exact initial preparation/pin alongside the runner so the
    /// embedding can retain it for ORIGINAL-live reopen. No runner accessor can
    /// export a later continuation's raw state or renew this initial authority.
    pub fn create_actor_atomic(
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, preparation::Preparation)> {
        ensure!(
            plan.epoch == 0 && plan.parent.is_none(),
            "epoch-zero required"
        );
        Self::install_actor_atomic(store, wal, w, plan, clock)
    }
    fn install_actor_atomic(
        store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, preparation::Preparation)> {
        Self::install_atomic(store, wal, w, plan, &clock, None)
    }
    fn install_atomic(
        mut store: Store,
        wal: &Path,
        w: &Witness,
        mut plan: QueryPlan,
        clock: &impl Fn() -> Option<u64>,
        work: Option<&session::WorkEntry<'_>>,
    ) -> Result<(Self, preparation::Preparation)> {
        ensure!(
            plan.actor_generations.is_some(),
            "administrator plan refused"
        );
        ensure!(plan.setup["manifest"]["id"] == w.target, "target mismatch");
        ensure!(
            std::fs::symlink_metadata(wal).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "runtime path occupied or inaccessible"
        );
        // The retained envelope contains the OLD finite intent, avoiding a digest
        // cycle. Only the new session intent hashes these complete canonical bytes.
        let command = plan.atomic_command()?;
        plan.intent.command_digest = digest(&command);
        let initial = Runtime::from_fixture(&plan.setup)
            .map_err(|_| anyhow!("runtime refused"))?
            .export_trace(&json!(plan.intent.id))
            .map_err(|_| anyhow!("trace refused"))?;
        let pin = plan.pin_trace(&initial)?;
        let writes: Vec<ActorWrite> = plan
            .local_writes()
            .into_iter()
            .zip(plan.actor_generations.as_ref().unwrap())
            .map(|(write, generation)| ActorWrite {
                id: write.id,
                record: write.record,
                expected_revision: write.expected_revision,
                grant_generation: *generation,
            })
            .collect();
        let imported: Vec<Record> = plan
            .records
            .iter()
            .filter(|r| r.provenance.origin == Origin::Imported)
            .map(|r| plan.metadata(r))
            .collect();
        let session = ActorSession {
            epoch: plan.epoch,
            parent: plan.parent.clone(),
            runtime: pin.clone(),
            guest: digest(&plan.wasm),
        };
        let mut work_execution = None;
        let receipts = if let Some(work) = work {
            let (attempt, receipts) = store.work_memory_admit(
                w,
                &plan.intent.id,
                work.request,
                &plan.intent,
                &session,
                &command,
                &writes,
                &imported,
                &plan.dependencies,
                work.authority_current,
                work.clock,
            )?;
            work_execution = Some(store.work_memory_consume(
                attempt,
                w,
                work.request,
                work.authority_current,
                work.clock,
            )?);
            receipts
        } else {
            store.memory_actor_session_admit_records(
                w,
                &plan.intent,
                &session,
                &command,
                &writes,
                &imported,
                &plan.dependencies,
                clock(),
            )?
        };
        let check_work = |store: &mut Store| -> Result<()> {
            if let Some(work) = work {
                store.work_memory_check(
                    w,
                    &plan.intent.id,
                    work.request,
                    &writes,
                    &plan.dependencies,
                    work.authority_current,
                    work.clock,
                )?;
            }
            Ok(())
        };
        check_work(&mut store)?;
        let preparation = preparation::Preparation::encode(&plan, &receipts)?;
        store.memory_capsule_prepare(
            w,
            &plan.intent,
            &plan.configuration()?,
            preparation.bytes(),
            clock(),
        )?;
        check_work(&mut store)?;
        // Preparation failure leaves pending custody and NO WAL. Never adopt it.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        drop(options.open(wal)?);
        let mut service =
            RuntimeService::open(wal, &plan.setup, 16).map_err(|_| anyhow!("runtime refused"))?;
        ensure!(
            Self::observe(&mut service, &plan)? == pin,
            "initial runtime mismatch"
        );
        check_work(&mut store)?;
        if let Some(parent) = &plan.parent {
            store.memory_epoch_installed(w, &plan.intent, plan.epoch, parent, &pin, clock())?;
        } else {
            store.memory_runtime_installed(w, &plan.intent, &pin, clock())?;
        }
        Ok((
            Self {
                store,
                service,
                plan,
                pin,
                completed: false,
                receipts,
                work_execution,
            },
            preparation,
        ))
    }
    fn create_inner(
        mut store: Store,
        wal: &Path,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        ensure!(plan.setup["manifest"]["id"] == w.target, "target mismatch");
        store.work_memory_refuse_legacy(&w.target, &plan.intent.id)?;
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
        let mut receipts = Vec::new();
        if plan.actor_generations.is_some() {
            receipts = plan.check_actor_writes(&mut store, w, &clock)?;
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
            receipts,
            work_execution: None,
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
        store.work_memory_refuse_legacy(&w.target, &plan.intent.id)?;
        // Missing/pending/stale authority refuses BEFORE opening any runtime bytes.
        let receipts = plan.check_actor_writes(&mut store, w, &clock)?;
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
            receipts,
            work_execution: None,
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
        self.query_work_inner(w, &clock, None)
    }
    fn query_work_inner(
        &mut self,
        w: &Witness,
        clock: &impl Fn() -> Option<u64>,
        work: Option<&session::WorkEntry<'_>>,
    ) -> Result<Vec<LocalRecord>> {
        if let Some(work) = work {
            work.check(&mut self.store, w, &self.plan)?;
        }
        self.plan.check_actor_writes(&mut self.store, w, clock)?;
        self.custody_check(w, clock())?;
        ensure!(
            Self::observe(&mut self.service, &self.plan)? == self.pin,
            "runtime custody mismatch"
        );
        if !self.completed
            && let Some(work) = work
        {
            let plan = &self.plan;
            let service = &mut self.service;
            let writes = plan
                .writes
                .iter()
                .zip(
                    plan.actor_generations
                        .as_ref()
                        .ok_or_else(|| anyhow!("actor plan required"))?,
                )
                .map(|(write, g)| ActorWrite {
                    id: write.id.clone(),
                    record: plan.metadata(&write.record),
                    expected_revision: write.expected_revision,
                    grant_generation: *g,
                })
                .collect::<Vec<_>>();
            let session = ActorSession {
                epoch: plan.epoch,
                parent: plan.parent.clone(),
                runtime: self.pin.clone(),
                guest: digest(&plan.wasm),
            };
            let execution = self
                .work_execution
                .take()
                .ok_or_else(|| anyhow!("live execution custody missing"))?;
            let (after, ()) = self.store.work_memory_run(
                execution,
                w,
                &plan.intent.id,
                work.request,
                &plan.intent,
                &session,
                &writes,
                &plan.dependencies,
                work.authority_current,
                work.clock,
                || {
                    let mut engine = NativeEngine::new(
                        plan.wasm.clone(),
                        &plan.setup["manifest"]["budgets"],
                        32000000,
                        262144,
                    )
                    .map_err(|_| coglet_hub::Error::Denied)?;
                    let result = service
                        .run_next(&plan.setup["inputs"], &mut engine)
                        .map_err(|_| coglet_hub::Error::Denied)?
                        .ok_or(coglet_hub::Error::Denied)?;
                    if result["journal"]["status"] != "committed"
                        || !result["journal"]["calls"]
                            .as_array()
                            .is_some_and(|v| v.is_empty())
                    {
                        return Err(coglet_hub::Error::Denied);
                    }
                    let after =
                        Self::observe(service, plan).map_err(|_| coglet_hub::Error::Denied)?;
                    Ok((after, ()))
                },
            )?;
            self.pin = after;
            self.completed = true;
        }
        if !self.completed {
            if let Some(work) = work {
                work.check(&mut self.store, w, &self.plan)?;
            }
            self.custody_begin(w, clock())?;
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
            self.plan.check_actor_writes(&mut self.store, w, clock)?;
            if let Some(work) = work {
                work.check(&mut self.store, w, &self.plan)?;
            }
            self.custody_complete(w, &after, clock())?;
            self.pin = after;
            self.completed = true;
        }
        if let Some(work) = work {
            work.check(&mut self.store, w, &self.plan)?;
        }
        // Revalidate custody immediately before parsing even the private candidates.
        self.custody_check(w, clock())?;
        ensure!(
            Self::observe(&mut self.service, &self.plan)? == self.pin,
            "runtime custody mismatch"
        );
        let raw=self.service.records().last().ok_or_else(||anyhow!("missing result"))?["output_files"]["/data/memory-candidates.json"].as_str().ok_or_else(||anyhow!("missing result"))?;
        let candidates = parse_result(
            raw,
            &self.plan.intent.id,
            self.plan.inbox_base + self.plan.writes.len() as u64 + 1,
        )?;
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
    // Epoch 0 uses the original custody chain unchanged; epoch >= 1 its own.
    fn custody_check(&mut self, w: &Witness, now: Option<u64>) -> Result<bool> {
        Ok(match &self.plan.parent {
            None => self
                .store
                .memory_runtime_check(w, &self.plan.intent, &self.pin, now)?,
            Some(parent) => self.store.memory_epoch_check(
                w,
                &self.plan.intent,
                self.plan.epoch,
                parent,
                &self.pin,
                now,
            )?,
        })
    }
    fn custody_begin(&mut self, w: &Witness, now: Option<u64>) -> Result<()> {
        match &self.plan.parent {
            None => self
                .store
                .memory_runtime_begin(w, &self.plan.intent, &self.pin, now),
            Some(parent) => self.store.memory_epoch_begin(
                w,
                &self.plan.intent,
                self.plan.epoch,
                parent,
                &self.pin,
                now,
            ),
        }
        .map_err(Into::into)
    }
    fn custody_complete(
        &mut self,
        w: &Witness,
        after: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        match &self.plan.parent {
            None => self
                .store
                .memory_runtime_complete(w, &self.plan.intent, &self.pin, after, now),
            Some(parent) => self.store.memory_epoch_complete(
                w,
                &self.plan.intent,
                self.plan.epoch,
                parent,
                &self.pin,
                after,
                now,
            ),
        }
        .map_err(Into::into)
    }
    /// Immutable original-ID write receipts admitted for THIS epoch's plan.
    pub fn write_receipts(&self) -> &[WriteReceipt] {
        &self.receipts
    }
    /// 0 for the original plan, then one per accepted continuation.
    pub fn epoch(&self) -> u64 {
        self.plan.epoch
    }
    /// Build the next epoch's plan from this COMPLETED epoch's verified final
    /// files. The previous runtime is first freshly custody-checked and observed
    /// against its exact pin; its files are carried as initial files of the next
    /// runtime together with the full prior inbox, so the compiled guest's own
    /// cursor, index and original IDs continue. The host never re-derives guest
    /// effects: candidates are still produced by the guest and only resolved here.
    fn next_plan(
        &mut self,
        w: &Witness,
        req: &ContinuationRequest,
        clock: &impl Fn() -> Option<u64>,
    ) -> Result<QueryPlan> {
        ensure!(self.completed, "epoch incomplete");
        ensure!(
            self.plan.actor_generations.is_some(),
            "administrator plan refused"
        );
        ensure!(
            self.plan.setup["manifest"]["id"] == w.target,
            "target mismatch"
        );
        ensure!(req.writes.len() <= MAX_WRITES, "write bound");
        ensure!(
            req.writes.iter().all(|x| x.grant_generation > 0),
            "invalid write grant generation"
        );
        ensure!(self.plan.epoch < MAX_EPOCHS, "epoch bound");
        self.custody_check(w, clock())?;
        ensure!(
            Self::observe(&mut self.service, &self.plan)? == self.pin,
            "runtime custody mismatch"
        );
        Self::derive_next(
            &self.plan,
            &self.pin,
            self.service
                .records()
                .last()
                .ok_or_else(|| anyhow!("missing result"))?,
            w.target.as_str(),
            req,
        )
    }
    fn derive_next(
        previous: &QueryPlan,
        pin: &RuntimePin,
        last: &Value,
        target: &str,
        req: &ContinuationRequest,
    ) -> Result<QueryPlan> {
        Self::derive_next_command(previous, pin, last, target, req, false)
    }
    fn derive_next_command(
        previous: &QueryPlan,
        pin: &RuntimePin,
        last: &Value,
        target: &str,
        req: &ContinuationRequest,
        write_only: bool,
    ) -> Result<QueryPlan> {
        ensure!(
            req.writes.len() <= MAX_WRITES && req.writes.iter().all(|w| w.grant_generation > 0),
            "write bound"
        );
        let writes: Vec<LocalWriteInput> = req.writes.iter().map(|x| x.write.clone()).collect();
        let aborted = last["status"] == "aborted";
        let mut index = if aborted {
            let files = &last["output_files"];
            if let Some(raw) = files["/data/memory-state.json"].as_str() {
                let state: Value = serde_json::from_slice(&hex::decode(raw)?)?;
                Index::decode(
                    state["index"]
                        .as_str()
                        .ok_or_else(|| anyhow!("missing index"))?
                        .as_bytes(),
                )
                .map_err(|_| anyhow!("invalid rollback index"))?
            } else {
                Index::decode(&hex::decode(
                    files["/code/memory/seed.json"]
                        .as_str()
                        .ok_or_else(|| anyhow!("missing seed"))?,
                )?)
                .map_err(|_| anyhow!("invalid rollback seed"))?
            }
        } else {
            previous.index.clone()
        };
        for (n, x) in writes.iter().enumerate() {
            ensure!(
                x.record.provenance.origin == Origin::Local,
                "local write requires local origin"
            );
            ensure!(x.record.text.len() <= MAX_TEXT_BYTES, "record text bound");
            ensure!(
                x.id != req.id && !writes[..n].iter().any(|o| o.id == x.id),
                "duplicate operation id"
            );
            index
                .write_local(x.record.clone(), x.expected_revision)
                .map_err(|_| anyhow!("write refused"))?;
        }
        if write_only {
            ensure!(
                writes.len() == 1 && req.query.is_empty() && req.limit == 0,
                "one write-only command required"
            );
        } else {
            index
                .query(&req.query, req.limit)
                .map_err(|_| anyhow!("invalid query"))?;
        }

        ensure!(
            last["output_hash"].as_str() == Some(pin.snapshot.as_str()),
            "runtime custody mismatch"
        );
        let mut files = last["output_files"]
            .as_object()
            .ok_or_else(|| anyhow!("missing result"))?
            .clone();
        let mut inbox = hex::decode(
            files
                .get("/data/inbox.jsonl")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing inbox"))?,
        )?;
        if aborted {
            let end = inbox
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .nth(previous.inbox_base.saturating_sub(1) as usize)
                .map(|(n, _)| n + 1)
                .unwrap_or(0);
            if previous.inbox_base == 0 {
                inbox.clear();
            } else {
                inbox.truncate(end);
            }
        }
        let base = inbox.iter().filter(|b| **b == b'\n').count() as u64;
        ensure!(
            base == previous.inbox_base
                + if aborted {
                    0
                } else {
                    session::history_command_count(previous)?
                },
            "inbox mismatch"
        );
        let (commands, command_digest) = if write_only {
            let w = &writes[0];
            let command = json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}});
            let hash = digest(&serde_json::to_vec(&vec![&command])?);
            (vec![(w.id.clone(), command)], hash)
        } else {
            command_batch(&writes, &req.id, &req.query, req.limit)?
        };
        inbox.extend(inbox_rows(target, &commands, base)?);
        files.insert("/data/inbox.jsonl".into(), json!(hex::encode(inbox)));
        let generations: Vec<u64> = req.writes.iter().map(|x| x.grant_generation).collect();
        let epoch = previous.epoch + 1;
        files.insert(
            "/code/memory/actor-grants.json".into(),
            json!(hex::encode(serde_json::to_vec(
                &json!({"version":1,"write_generations":generations,"epoch":epoch,"parent":pin})
            )?)),
        );
        let mut setup = previous.setup.clone();
        setup["initial_files"] = Value::Object(files);
        setup["inputs"]["trace_id"] = json!(req.id);
        let wakes: Vec<u64> = (base..base + commands.len() as u64).collect();
        setup["initial_inbox_wakes"] = json!(wakes);
        Runtime::from_fixture(&setup).map_err(|_| anyhow!("invalid runtime configuration"))?;
        let mut records = previous.records.clone();
        if aborted {
            records.retain(|r| !previous.writes.iter().any(|w| w.record == *r));
        }
        records.extend(writes.iter().map(|x| x.record.clone()));
        let mut dependencies = previous.dependencies.clone();
        for x in &writes {
            let s = SourceBinding {
                source: x.record.provenance.source_id.clone(),
                target: target.into(),
                owner: x.record.provenance.owner_principal.clone(),
                scope: x.record.provenance.scope.clone(),
                generation: x.record.provenance.source_generation,
            };
            if !dependencies.contains(&s) {
                dependencies.push(s);
            }
        }
        Ok(QueryPlan {
            setup,
            intent: Intent {
                id: req.id.clone(),
                command_digest,
                corpus_revision: pin.snapshot.clone(),
                deadline_unix_s: req.deadline_unix_s,
                purpose: Purpose::Query,
            },
            records,
            writes,
            actor_generations: Some(generations),
            dependencies,
            wasm: previous.wasm.clone(),
            index,
            epoch,
            parent: Some(pin.clone()),
            inbox_base: base,
        })
    }
    /// Start the NEXT command batch on the same target custody. Consumes this
    /// completed epoch (its WAL is left untouched). The new writes are admitted
    /// under their own exact Write grants with durable original-ID receipts, the
    /// new epoch is reserved against this epoch's exact final pin, and only then
    /// does a new WAL exist. `next_wal` must not exist.
    pub fn continue_actor(
        mut self,
        next_wal: &Path,
        w: &Witness,
        req: ContinuationRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        let plan = self.next_plan(w, &req, &clock)?;
        let mut store = self.store;
        drop(self.service);
        ensure!(!next_wal.exists(), "runtime path occupied");
        let parent = plan
            .parent
            .clone()
            .ok_or_else(|| anyhow!("missing parent"))?;
        store.memory_append_dependencies(w, &Purpose::Query, &plan.dependencies, clock())?;
        store.memory_admit(w, &plan.intent, clock())?;
        let writes: Vec<ActorWrite> = plan
            .writes
            .iter()
            .zip(
                plan.actor_generations
                    .as_ref()
                    .ok_or_else(|| anyhow!("actor plan required"))?,
            )
            .map(|(write, generation)| ActorWrite {
                id: write.id.clone(),
                record: plan.metadata(&write.record),
                expected_revision: write.expected_revision,
                grant_generation: *generation,
            })
            .collect();
        let initial = Runtime::from_fixture(&plan.setup)
            .map_err(|_| anyhow!("runtime refused"))?
            .export_trace(&json!(plan.intent.id))
            .map_err(|_| anyhow!("trace refused"))?;
        let pin = plan.pin_trace(&initial)?;
        let receipts = store.memory_actor_epoch_admit(
            w,
            &plan.intent,
            plan.epoch,
            &parent,
            &pin,
            &writes,
            clock(),
        )?;
        drop(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(next_wal)?,
        );
        let mut service = RuntimeService::open(next_wal, &plan.setup, 16)
            .map_err(|_| anyhow!("runtime refused"))?;
        ensure!(
            Self::observe(&mut service, &plan)? == pin,
            "initial runtime mismatch"
        );
        store.memory_epoch_installed(w, &plan.intent, plan.epoch, &parent, &pin, clock())?;
        Ok(Self {
            store,
            service,
            plan,
            pin,
            completed: false,
            receipts,
            work_execution: None,
        })
    }
    /// Restart recovery for `continue_actor`: the caller reopens the previous
    /// epoch (from its own WAL) and supplies the SAME request. Every authority and
    /// custody check precedes opening the next WAL; changed requests, rotated
    /// grant generations, stale parents or a rolled-back WAL refuse.
    pub fn reopen_continuation(
        mut self,
        next_wal: &Path,
        w: &Witness,
        req: ContinuationRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Self> {
        let plan = self.next_plan(w, &req, &clock)?;
        let mut store = self.store;
        drop(self.service);
        let parent = plan
            .parent
            .clone()
            .ok_or_else(|| anyhow!("missing parent"))?;
        let receipts = plan.check_actor_writes(&mut store, w, &clock)?;
        let (pin, completed) =
            store.memory_epoch_expected(w, &plan.intent, plan.epoch, &parent, clock())?;
        ensure!(
            pin.configuration == plan.configuration()?,
            "configuration mismatch"
        );
        ensure!(next_wal.is_file(), "runtime missing");
        let mut service = RuntimeService::open(next_wal, &plan.setup, 16)
            .map_err(|_| anyhow!("runtime refused"))?;
        ensure!(
            Self::observe(&mut service, &plan)? == pin,
            "runtime custody mismatch"
        );
        store.memory_epoch_check(w, &plan.intent, plan.epoch, &parent, &pin, clock())?;
        Ok(Self {
            store,
            service,
            plan,
            pin,
            completed,
            receipts,
            work_execution: None,
        })
    }
}
fn legacy_query_budgets() -> Value {
    json!({"compute":100_000_000u64,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":256,"wall_time_us":5_000_000,"max_events":16,"host_bytes":16_000_000})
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
