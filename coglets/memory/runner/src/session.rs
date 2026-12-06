//! Trusted-local completed session owner. Never renews or executes old intents.
//! Not a peer/provider adapter; results remain local-only.
use super::*;
mod child_work;
#[cfg(test)]
mod history_tests;
pub use child_work::ChildWorkEntry;
use coglet_hub::memory_boundary::{SessionHead, SessionRequest};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

/// Stable exclusive owner of a protected runtime namespace. No remote constructor.
/// Same-UID hostile processes/root are outside this trusted embedding boundary.
pub struct ProtectedRoot {
    path: PathBuf,
    directory: File,
    lease: File,
}
impl ProtectedRoot {
    /// # Safety
    /// The local embedding must authenticate its administrator and provision this
    /// process-owned 0700 directory under nonreplaceable trusted parents. Every
    /// writer must honor this permanent lease file (never unlink/recreate it).
    /// Exclude hostile same-UID/root writers and unsafe ACLs. The checks here do
    /// not turn a writable ancestor namespace into a secure one.
    #[cfg(unix)]
    pub unsafe fn open(path: &Path) -> Result<Self> {
        ensure!(
            path.is_absolute() && path.canonicalize()? == path,
            "unprotected root"
        );
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let metadata = directory.metadata()?;
        // SAFETY: getuid has no memory or lifetime preconditions.
        ensure!(
            metadata.is_dir()
                && metadata.permissions().mode() & 0o777 == 0o700
                && metadata.uid() == unsafe { libc::geteuid() },
            "unprotected root"
        );
        let lease_path = path.join(".memory-session.lock");
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&lease_path)?;
        let m = lease.metadata()?;
        ensure!(
            m.is_file()
                && m.nlink() == 1
                && m.uid() == metadata.uid()
                && m.permissions().mode() & 0o777 == 0o600,
            "unprotected lease"
        );
        lease
            .try_lock()
            .map_err(|_| anyhow!("session already owned"))?;
        directory.sync_all()?;
        Ok(Self {
            path: path.into(),
            directory,
            lease,
        })
    }
    #[cfg(unix)]
    fn slot(&self, target: &str, epoch: u64, existing: bool) -> Result<PathBuf> {
        let path_meta = std::fs::symlink_metadata(&self.path)?;
        let held = self.directory.metadata()?;
        ensure!(
            path_meta.is_dir() && path_meta.ino() == held.ino() && path_meta.dev() == held.dev(),
            "root replaced"
        );
        let lock = std::fs::symlink_metadata(self.path.join(".memory-session.lock"))?;
        let held_lock = self.lease.metadata()?;
        ensure!(
            lock.is_file()
                && lock.ino() == held_lock.ino()
                && lock.dev() == held_lock.dev()
                && lock.nlink() == 1,
            "lease replaced"
        );
        let path = self.path.join(super::preparation::slot(target, epoch));
        match std::fs::symlink_metadata(&path) {
            Ok(m) => ensure!(
                existing
                    && m.is_file()
                    && m.nlink() == 1
                    && m.uid() == held.uid()
                    && m.permissions().mode() & 0o077 == 0
                    && m.len() > 0,
                "unprotected runtime slot"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                ensure!(!existing, "runtime missing")
            }
            Err(_) => return Err(anyhow!("runtime inaccessible")),
        }
        Ok(path)
    }
}
impl Drop for ProtectedRoot {
    fn drop(&mut self) {
        let _ = self.lease.unlock();
    }
}
/// Trusted-local authenticated Work entry. Never constructed from a remote frame
/// without independently authenticating its consumer Witness and deployment.
pub struct WorkEntry<'a> {
    pub(crate) request: &'a Value,
    pub(crate) authority_current: bool,
    pub(crate) clock: &'a dyn Fn() -> coglet_hub::work_router::WorkClock,
}
impl<'a> WorkEntry<'a> {
    /// # Safety
    /// Authenticate the local consumer independently; pin current peering authority
    /// and trusted clocks. Request fields are not credentials. No remote export.
    pub unsafe fn authenticated(
        request: &'a Value,
        authority_current: bool,
        clock: &'a dyn Fn() -> coglet_hub::work_router::WorkClock,
    ) -> Self {
        Self {
            request,
            authority_current,
            clock,
        }
    }
    pub(crate) fn check(&self, store: &mut Store, w: &Witness, plan: &QueryPlan) -> Result<()> {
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
        store.work_memory_check(
            w,
            &plan.intent.id,
            self.request,
            &writes,
            &plan.dependencies,
            self.authority_current,
            self.clock,
        )?;
        Ok(())
    }
    fn matches(&self, id: &str, query: &str) -> Result<()> {
        ensure!(
            self.request["request"] == id
                && self.request["kind"] == "ask"
                && self.request["text"] == query,
            "Work command mismatch"
        );
        Ok(())
    }
}

/// Local sole-Store session owner. No raw preparation/state/history accessor.
/// A fresh request always re-enters current full-union authorization.
pub struct Session {
    store: Store,
    root: ProtectedRoot,
    guest: String,
}
impl Session {
    /// Execute the initial actor command using atomic epoch-zero admission.
    pub fn create(
        store: Store,
        root: ProtectedRoot,
        w: &Witness,
        plan: QueryPlan,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        ensure!(
            plan.epoch == 0 && plan.parent.is_none(),
            "initial epoch required"
        );
        let guest = digest(&plan.wasm);
        let wal = root.slot(&w.target, 0, false)?;
        let (mut runner, _) = Runner::create_actor_atomic(store, &wal, w, plan, &clock)?;
        let result = runner.query_actor(w, &clock)?;
        let head = SessionHead {
            epoch: runner.plan.epoch,
            pin: runner.pin.clone(),
        };
        let store = runner.store;
        drop(runner.service);
        Ok((Self { store, root, guest }, result, head))
    }
    /// Execute a newly admitted Work request. Exclusive capability is consumed
    /// before preparation/WAL; a failed attempt cannot be resumed or adopted.
    pub fn create_work(
        mut store: Store,
        root: ProtectedRoot,
        w: &Witness,
        plan: QueryPlan,
        approved_guest: &str,
        work: &WorkEntry<'_>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        ensure!(digest(&plan.wasm) == approved_guest, "unapproved guest");
        ensure!(
            plan.epoch == 0 && plan.parent.is_none(),
            "initial epoch required"
        );
        let req = request_from_plan(&plan)?;
        work.matches(&req.id, &req.query)?;
        work.check(&mut store, w, &plan)
            .map_err(|e| anyhow!("work precheck: {e}"))?;
        let guest = digest(&plan.wasm);
        let wal = root.slot(&w.target, 0, false)?;
        let clock = || (work.clock)().unix_s;
        let (mut runner, _) = Runner::install_atomic(store, &wal, w, plan, &clock, Some(work))?;
        let records = runner.query_work_inner(w, &clock, Some(work))?;
        work.check(&mut runner.store, w, &runner.plan)?;
        runner.store.work_memory_finish(
            w,
            &runner.plan.intent.id,
            work.request,
            coglet_hub::work_router::MemoryFinish::Executed,
            work.authority_current,
            work.clock,
        )?;
        let head = SessionHead {
            epoch: runner.plan.epoch,
            pin: runner.pin.clone(),
        };
        let store = runner.store;
        drop(runner.service);
        Ok((Self { store, root, guest }, records, head))
    }
    /// Reopen only the owner, not any old command. The approved guest pin comes
    /// from trusted deployment configuration, never a serialized caller hash.
    pub fn open(store: Store, root: ProtectedRoot, approved_guest: &str) -> Self {
        Self {
            store,
            root,
            guest: approved_guest.into(),
        }
    }
    /// Reconcile the exact original Work ID from fully completed Store + read-only
    /// WAL custody. Never opens an executable engine or repairs an incomplete Store.
    pub fn recover_work(
        mut self,
        w: &Witness,
        work: &WorkEntry<'_>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        let id = work.request["request"]
            .as_str()
            .ok_or_else(|| anyhow!("missing request"))?;
        let epoch = self.store.work_memory_completed(
            w,
            id,
            work.request,
            work.authority_current,
            work.clock,
        )?;
        let plan = preparation::decode_completed(&epoch)?;
        ensure!(
            digest(&plan.wasm) == self.guest && plan.setup["manifest"]["id"] == w.target,
            "historical identity mismatch"
        );
        let own = request_from_plan(&plan)?;
        work.matches(&own.id, &own.query)?;
        self.store.work_memory_completed(
            w,
            id,
            work.request,
            work.authority_current,
            work.clock,
        )?;
        let wal = self.root.slot(&w.target, plan.epoch, true)?;
        let mut service = RuntimeService::open_completed(&wal, &plan.setup, 16)
            .map_err(|_| anyhow!("completed runtime refused"))?;
        ensure!(
            Runner::observe(&mut service, &plan)? == *epoch.final_pin(),
            "completed runtime custody mismatch"
        );
        ensure!(
            service.records().len() == 1 && service.records()[0]["status"] == "committed",
            "completed step missing"
        );
        self.store.work_memory_completed(
            w,
            id,
            work.request,
            work.authority_current,
            work.clock,
        )?;
        let raw = service.records()[0]["output_files"]["/data/memory-candidates.json"]
            .as_str()
            .ok_or_else(|| anyhow!("missing result"))?;
        let candidates = parse_result(raw, id, plan.inbox_base + plan.writes.len() as u64 + 1)?;
        let mut metadata = Vec::new();
        let mut records = Vec::new();
        for c in candidates {
            let r = plan
                .records
                .iter()
                .find(|r| r.id == c.id && r.revision == c.revision)
                .ok_or_else(|| anyhow!("candidate refused"))?;
            metadata.push(plan.metadata(r));
            records.push(LocalRecord {
                id: r.id.clone(),
                revision: r.revision,
                text: r.text.clone(),
            });
        }
        self.store.work_memory_completed(
            w,
            id,
            work.request,
            work.authority_current,
            work.clock,
        )?;
        let records = self.store.memory_materialize(
            w,
            &plan.intent,
            &metadata,
            || (work.clock)().unix_s,
            || Ok(records),
        )?;
        self.store.work_memory_completed(
            w,
            id,
            work.request,
            work.authority_current,
            work.clock,
        )?;
        self.store.work_memory_finish(
            w,
            id,
            work.request,
            coglet_hub::work_router::MemoryFinish::Reconciled,
            work.authority_current,
            work.clock,
        )?;
        let head = SessionHead {
            epoch: plan.epoch,
            pin: epoch.final_pin().clone(),
        };
        Ok((self, records, head))
    }
    /// Terminalize only a verified single aborted HEAD. The fresh fence ID must
    /// not be a historical operation. Nothing is replayed, renewed or disclosed.
    pub fn recover_aborted(
        mut self,
        w: &Witness,
        fence: &SessionRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, SessionHead)> {
        let history = self.store.memory_session_abort_history(w, fence, &clock)?;
        let mut previous: Option<(QueryPlan, RuntimePin, Value)> = None;
        let mut final_pin = None;
        for (n, epoch) in history.iter().enumerate() {
            self.store.memory_session_abort_history(w, fence, &clock)?;
            let plan = preparation::decode_completed(epoch)?;
            ensure!(
                digest(&plan.wasm) == self.guest && plan.setup["manifest"]["id"] == w.target,
                "historical identity mismatch"
            );
            if let Some((old, pin, last)) = &previous {
                check_lineage(old, pin, last, &w.target, &plan, epoch.command())?;
            }
            self.store.memory_session_abort_history(w, fence, &clock)?;
            let wal = self.root.slot(&w.target, plan.epoch, true)?;
            let mut service = RuntimeService::open_completed(&wal, &plan.setup, 16)
                .map_err(|_| anyhow!("historical runtime refused"))?;
            ensure!(
                service.records().len() == 1,
                "single terminal step required"
            );
            let last = service.records()[0].clone();
            let pin = Runner::observe(&mut service, &plan)?;
            if n + 1 == history.len() {
                validate_abort(&last)?;
                ensure!(
                    pin.configuration == epoch.session().runtime.configuration,
                    "configuration mismatch"
                );
                final_pin = Some(pin.clone());
            } else {
                ensure!(pin == *epoch.final_pin(), "historical custody mismatch");
                if epoch.aborted() {
                    validate_abort(&last)?;
                } else {
                    ensure!(last["status"] == "committed", "historical step incomplete");
                }
            }
            previous = Some((plan, pin, last));
        }
        self.store.memory_session_abort_history(w, fence, &clock)?;
        let head = self.store.memory_session_abort(
            w,
            fence,
            &final_pin.ok_or_else(|| anyhow!("empty session"))?,
            &clock,
        )?;
        Ok((self, head))
    }
    /// Execute B's OWN new command after completed A, including when A expired.
    /// Current Query over the entire retained union is checked before capsules
    /// and before each read-only WAL mount. Historical Write receipts are not
    /// reauthorized; new writes use their own current exact Write grants.
    pub fn advance(
        self,
        w: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        self.advance_inner(w, head, req, &clock, None, false)
    }
    pub fn advance_work(
        self,
        w: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        work: &WorkEntry<'_>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        work.matches(&req.id, &req.query)?;
        self.advance_inner(w, head, req, &|| (work.clock)().unix_s, Some(work), false)
    }
    /// Opt in explicitly to the pinned memory-write-2b-v1 policy for this NEW
    /// epoch. Old WAL/command/configuration bytes remain unchanged.
    pub fn advance_with_write_budget(
        self,
        w: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        self.advance_inner(w, head, req, &clock, None, true)
    }
    fn advance_inner(
        mut self,
        w: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        clock: &impl Fn() -> Option<u64>,
        work: Option<&WorkEntry<'_>>,
        write_budget: bool,
    ) -> Result<(Self, Vec<LocalRecord>, SessionHead)> {
        ensure!(
            req.writes.len() <= MAX_WRITES && req.writes.iter().all(|x| x.grant_generation > 0),
            "write bound"
        );
        let additions = req
            .writes
            .iter()
            .map(|x| SourceBinding {
                source: x.write.record.provenance.source_id.clone(),
                target: w.target.clone(),
                owner: x.write.record.provenance.owner_principal.clone(),
                scope: x.write.record.provenance.scope.clone(),
                generation: x.write.record.provenance.source_generation,
            })
            .collect();
        let fence = SessionRequest {
            id: req.id.clone(),
            deadline_unix_s: req.deadline_unix_s,
            head,
            additions,
        };
        let proposed = req
            .writes
            .iter()
            .map(|x| ActorWrite {
                id: x.write.id.clone(),
                record: Record {
                    id: x.write.record.id.clone(),
                    revision: x.write.record.revision,
                    source: SourceBinding {
                        source: x.write.record.provenance.source_id.clone(),
                        target: w.target.clone(),
                        owner: x.write.record.provenance.owner_principal.clone(),
                        scope: x.write.record.provenance.scope.clone(),
                        generation: x.write.record.provenance.source_generation,
                    },
                    text_digest: digest(x.write.record.text.as_bytes()),
                },
                expected_revision: x.write.expected_revision,
                grant_generation: x.grant_generation,
            })
            .collect::<Vec<_>>();
        let work_check = |store: &mut Store| -> Result<()> {
            if let Some(work) = work {
                store.work_memory_check(
                    w,
                    &req.id,
                    work.request,
                    &proposed,
                    &fence.additions,
                    work.authority_current,
                    work.clock,
                )?;
            }
            Ok(())
        };
        work_check(&mut self.store)?;
        let history = if let Some(work) = work {
            self.store.work_memory_history(
                w,
                work.request,
                &fence,
                &proposed,
                work.authority_current,
                work.clock,
            )?
        } else {
            self.store.memory_session_history(w, &fence, clock)?
        };
        let mut previous: Option<(QueryPlan, RuntimePin, Value)> = None;
        for epoch in &history {
            work_check(&mut self.store)?;
            self.store.memory_session_check(w, &fence, clock())?;
            let plan = preparation::decode_completed(epoch)?;
            ensure!(
                digest(&plan.wasm) == self.guest && plan.setup["manifest"]["id"] == w.target,
                "historical identity mismatch"
            );
            if let Some((old, pin, last)) = &previous {
                check_lineage(old, pin, last, &w.target, &plan, epoch.command())?;
            }
            work_check(&mut self.store)?;
            self.store.memory_session_check(w, &fence, clock())?;
            let wal = self.root.slot(&w.target, plan.epoch, true)?;
            // Existing-only, read-only, no-follow opening refuses torn/empty
            // history; no old guest step, migration or repair is allowed.
            let mut service = RuntimeService::open_completed(&wal, &plan.setup, 16)
                .map_err(|_| anyhow!("historical runtime refused"))?;
            ensure!(
                Runner::observe(&mut service, &plan)? == *epoch.final_pin(),
                "historical runtime custody mismatch"
            );
            ensure!(service.records().len() == 1, "historical step incomplete");
            if epoch.aborted() {
                validate_abort(&service.records()[0])?;
            } else {
                ensure!(
                    service.records()[0]["status"] == "committed",
                    "historical step incomplete"
                );
            }
            let last = service.records()[0].clone();
            drop(service);
            work_check(&mut self.store)?;
            self.store.memory_session_check(w, &fence, clock())?;
            previous = Some((plan, epoch.final_pin().clone(), last));
        }
        let (old, pin, last) = previous.ok_or_else(|| anyhow!("empty session"))?;
        let mut plan = Runner::derive_next(&old, &pin, &last, &w.target, &req)?;
        if write_budget {
            plan = plan.with_representative_write_budget()?;
        }
        self.store.memory_session_check(w, &fence, clock())?;
        let wal = self.root.slot(&w.target, plan.epoch, false)?;
        // The existing atomic admission revalidates current union and new Write
        // grants, exact epoch/head CAS and all effects in ONE writer transaction.
        work_check(&mut self.store)?;
        let (mut runner, _) = Runner::install_atomic(self.store, &wal, w, plan, &clock, work)?;
        let result = runner.query_work_inner(w, &clock, work)?;
        if let Some(work) = work {
            work.check(&mut runner.store, w, &runner.plan)?;
            runner.store.work_memory_finish(
                w,
                &runner.plan.intent.id,
                work.request,
                coglet_hub::work_router::MemoryFinish::Executed,
                work.authority_current,
                work.clock,
            )?;
        }
        let head = SessionHead {
            epoch: runner.plan.epoch,
            pin: runner.pin.clone(),
        };
        self.store = runner.store;
        drop(runner.service);
        Ok((self, result, head))
    }
}
fn validate_abort(last: &Value) -> Result<()> {
    ensure!(
        last["status"] == "aborted"
            && last["output_hash"] == last["input_hash"]
            && last["calls"].as_array().is_some_and(|v| v.is_empty()),
        "not a clean aborted step"
    );
    Ok(())
}
fn check_lineage(
    old: &QueryPlan,
    pin: &RuntimePin,
    last: &Value,
    target: &str,
    plan: &QueryPlan,
    command: &[u8],
) -> Result<()> {
    // Identify the actual finite grammar before deriving; a completed remember
    // has no synthetic query. Exact suffix+wakes and final command bytes remain
    // mandatory for BOTH grammars.
    history_command_count(plan)?;
    let (req, write_only) = match request_from_plan(plan) {
        Ok(req) => (req, false),
        Err(_) => (
            ContinuationRequest {
                id: plan.intent.id.clone(),
                deadline_unix_s: plan.intent.deadline_unix_s,
                query: String::new(),
                limit: 0,
                writes: plan
                    .writes
                    .iter()
                    .zip(
                        plan.actor_generations
                            .as_ref()
                            .ok_or_else(|| anyhow!("actor plan required"))?,
                    )
                    .map(|(write, generation)| ActorWriteInput {
                        write: write.clone(),
                        grant_generation: *generation,
                    })
                    .collect(),
            },
            true,
        ),
    };
    let mut derived = Runner::derive_next_command(old, pin, last, target, &req, write_only)?;
    let key = "/code/memory/budget-policy.json";
    if plan.setup["initial_files"][key] != derived.setup["initial_files"][key] {
        derived = derived.with_representative_write_budget()?;
    }
    ensure!(
        derived.atomic_command()? == command,
        "historical lineage mismatch"
    );
    Ok(())
}
// Decode only the finite batch appended by this epoch. A completed remember
// has one write and NO query; its original intent ID names the epoch, not an
// extra inbox row. Never fabricate a query just to count/continue that history.
pub(super) fn history_command_count(plan: &QueryPlan) -> Result<u64> {
    ensure!(
        plan.actor_generations
            .as_ref()
            .is_some_and(|g| { g.len() == plan.writes.len() && g.iter().all(|n| *n > 0) }),
        "actor history required"
    );
    let target = plan.setup["manifest"]["id"]
        .as_str()
        .ok_or_else(|| anyhow!("missing target"))?;
    let bytes = hex::decode(
        plan.setup["initial_files"]["/data/inbox.jsonl"]
            .as_str()
            .ok_or_else(|| anyhow!("missing inbox"))?,
    )?;
    let start = if plan.inbox_base == 0 {
        0
    } else {
        bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .nth(usize::try_from(plan.inbox_base - 1)?)
            .map(|(n, _)| n + 1)
            .ok_or_else(|| anyhow!("missing inbox prefix"))?
    };
    let commands = if let Ok(req) = request_from_plan(plan) {
        command_batch(&plan.writes, &req.id, &req.query, req.limit)?.0
    } else {
        ensure!(
            plan.actor_generations
                .as_ref()
                .is_some_and(|g| g.len() == 1)
                && plan.writes.len() == 1,
            "invalid remember history"
        );
        let w = &plan.writes[0];
        ensure!(w.id != plan.intent.id, "distinct write ID required");
        vec![(
            w.id.clone(),
            json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}}),
        )]
    };
    let end = plan
        .inbox_base
        .checked_add(commands.len() as u64)
        .ok_or_else(|| anyhow!("inbox index overflow"))?;
    ensure!(
        plan.setup["initial_inbox_wakes"] == json!((plan.inbox_base..end).collect::<Vec<_>>()),
        "historical command wakes mismatch"
    );
    ensure!(
        bytes[start..] == inbox_rows(target, &commands, plan.inbox_base)?,
        "historical command batch mismatch"
    );
    Ok(commands.len() as u64)
}

fn request_from_plan(plan: &QueryPlan) -> Result<ContinuationRequest> {
    let raw = plan.setup["initial_files"]["/data/inbox.jsonl"]
        .as_str()
        .ok_or_else(|| anyhow!("missing inbox"))?;
    let bytes = hex::decode(raw)?;
    let row: Value = serde_json::from_slice(
        bytes
            .split(|b| *b == b'\n')
            .rfind(|b| !b.is_empty())
            .ok_or_else(|| anyhow!("empty inbox"))?,
    )?;
    let command = &row["event"]["payload"]["command"];
    ensure!(
        row["id"] == plan.intent.id && command["op"] == "query",
        "historical query mismatch"
    );
    Ok(ContinuationRequest {
        id: plan.intent.id.clone(),
        deadline_unix_s: plan.intent.deadline_unix_s,
        query: command["text"]
            .as_str()
            .ok_or_else(|| anyhow!("missing query"))?
            .into(),
        limit: usize::try_from(
            command["limit"]
                .as_u64()
                .ok_or_else(|| anyhow!("missing limit"))?,
        )?,
        writes: plan
            .writes
            .iter()
            .zip(
                plan.actor_generations
                    .as_ref()
                    .ok_or_else(|| anyhow!("actor plan required"))?,
            )
            .map(|(write, generation)| ActorWriteInput {
                write: write.clone(),
                grant_generation: *generation,
            })
            .collect(),
    })
}
