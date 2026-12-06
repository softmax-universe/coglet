//! Independently authenticated child execution; no result bytes or parent success.
use super::*;
use coglet_hub::work_router::{
    MemoryChildAttempt, MemoryChildClock, MemoryChildPlan, MemoryChildRuntime,
};

// Preparation may block/compile. Authorization before it is not a lease to use
// its result: sample again immediately before the actual replay callback.
fn checked_preparation<T, R, E: From<coglet_hub::Error>>(
    check: &dyn Fn() -> coglet_hub::Result<()>,
    prepare: impl FnOnce() -> std::result::Result<T, E>,
    use_prepared: impl FnOnce(T) -> std::result::Result<R, E>,
) -> std::result::Result<R, E> {
    check()?;
    let prepared = prepare()?;
    check()?;
    use_prepared(prepared)
}

/// Trusted-local receiving boundary, not a request-derived credential. Parent and
/// child original Witnesses remain distinct; clocks name independent runtimes.
pub struct ChildWorkEntry<'a> {
    parent: &'a Witness,
    request: &'a Value,
    authority: bool,
    child_deadline_us: u64,
    clock: &'a dyn Fn() -> MemoryChildClock,
}
impl<'a> ChildWorkEntry<'a> {
    /// # Safety
    /// Authenticate the local parent executor independently and supply its exact
    /// retained request, current peering authority and trusted receiving clocks.
    /// The child Witness passed to execution must be independently authenticated.
    /// Never infer credentials or epoch mapping from these request fields.
    pub unsafe fn authenticated(
        parent: &'a Witness,
        request: &'a Value,
        authority: bool,
        child_deadline_us: u64,
        clock: &'a dyn Fn() -> MemoryChildClock,
    ) -> Self {
        Self {
            parent,
            request,
            authority,
            child_deadline_us,
            clock,
        }
    }

    fn matches(&self, plan: &QueryPlan) -> Result<()> {
        ensure!(
            self.request["request"] != plan.intent.id,
            "distinct child ID required"
        );
        let text = self.request["text"]
            .as_str()
            .ok_or_else(|| anyhow!("Work text required"))?;
        match self.request["kind"].as_str() {
            Some("ask" | "recall") => {
                let request = request_from_plan(plan)?;
                ensure!(
                    plan.writes.is_empty() && request.query == text,
                    "child recall command mismatch"
                );
            }
            Some("remember") => {
                ensure!(
                    plan.writes.len() == 1 && plan.writes[0].record.text == text,
                    "child remember command mismatch"
                );
                ensure!(
                    history_command_count(plan)? == 1,
                    "remember must be write-only"
                );
                // Exact appended bytes AND wakes are validated at inbox_base.
                // A query-shaped single write has count 2 and cannot pass.
            }
            _ => return Err(anyhow!("unsupported Work kind")),
        }
        Ok(())
    }

    /// Typed write-only remember planner. No query command is created or
    /// executed, and the original Work kind remains remember throughout custody.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_remember_initial(
        &self,
        store: Store,
        root: ProtectedRoot,
        child: &Witness,
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        write: ActorWriteInput,
        approved_guest: &str,
    ) -> Result<()> {
        self.execute_remember_initial_retained(
            store,
            root,
            child,
            template,
            index,
            id,
            deadline_unix_s,
            write,
            approved_guest,
        )
        .map(drop)
    }

    /// Retain the actual original write-only completed runtime and root lease.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_remember_initial_retained(
        &self,
        store: Store,
        root: ProtectedRoot,
        child: &Witness,
        template: &Value,
        index: &Index,
        id: &str,
        deadline_unix_s: u64,
        write: ActorWriteInput,
        approved_guest: &str,
    ) -> Result<MemoryChildRuntime<ProtectedRoot>> {
        ensure!(
            self.request["kind"] == "remember" && write.grant_generation > 0,
            "remember actor write required"
        );
        let generation = write.grant_generation;
        let plan = QueryPlan::prepare_inner(
            template,
            index,
            id,
            deadline_unix_s,
            "",
            0,
            approved_guest,
            vec![write.write],
            Some(vec![generation]),
            true,
        )?;
        self.execute_initial_retained(store, root, child, plan, approved_guest)
    }

    /// Execute a FRESH epoch-zero child once. No private result, Session handle,
    /// receipt capability or parent completion escapes this local boundary.
    /// Existing installed sessions cannot be reset/adopted by this entry.
    pub fn execute_initial(
        &self,
        store: Store,
        root: ProtectedRoot,
        child: &Witness,
        plan: QueryPlan,
        approved_guest: &str,
    ) -> Result<()> {
        self.execute_initial_retained(store, root, child, plan, approved_guest)
            .map(drop)
    }

    /// Retain the actual original completed runtime and permanent root lease.
    /// No loader/reconstruction, private result or provider authority. Drop of
    /// this move-only owner retires the service before releasing the root.
    pub fn execute_initial_retained(
        &self,
        mut store: Store,
        root: ProtectedRoot,
        child: &Witness,
        mut plan: QueryPlan,
        approved_guest: &str,
    ) -> Result<MemoryChildRuntime<ProtectedRoot>> {
        self.matches(&plan)?;
        ensure!(plan.actor_generations.is_some(), "actor plan required");
        ensure!(plan.epoch == 0 && plan.parent.is_none(), "fresh child only");
        ensure!(
            plan.setup["manifest"]["id"] == child.target,
            "child target mismatch"
        );
        ensure!(digest(&plan.wasm) == approved_guest, "unapproved guest");
        let (binding, command) = self.bind(&mut plan)?;
        // Metadata/current authority precedes any WAL access. Reservation and
        // command admission are atomic; no legacy runner can adopt this child ID.
        let (attempt, receipts) = store
            .work_child_memory_admit(
                self.parent,
                child,
                self.request,
                &binding,
                &command,
                self.authority,
                self.clock,
            )
            .map_err(|e| anyhow!("child admission: {e}"))?;
        self.execute_admitted(store, root, child, plan, binding, attempt, receipts)
    }

    /// Continue a completed original Session locally under a NEW parent and child
    /// command. No results, Session handle, receipts or success authority escape.
    /// Recall/ask may read query-shaped or exactly ONE-write remember history;
    /// every old command remains byte-identical. Remember appends exactly one
    /// NEW write (empty query, zero limit); its own current Write grant and the
    /// full current Query union are required. Aborted histories still refuse.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_continuation(
        &self,
        store: Store,
        root: ProtectedRoot,
        child: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        approved_guest: &str,
    ) -> Result<()> {
        self.execute_continuation_retained(store, root, child, head, req, approved_guest)
            .map(drop)
    }

    /// Retain the NEW original child runtime over verified completed history.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_continuation_retained(
        &self,
        mut store: Store,
        root: ProtectedRoot,
        child: &Witness,
        head: SessionHead,
        req: ContinuationRequest,
        approved_guest: &str,
    ) -> Result<MemoryChildRuntime<ProtectedRoot>> {
        let write_only = self.request["kind"] == "remember";
        if write_only {
            ensure!(
                req.query.is_empty()
                    && req.limit == 0
                    && req.writes.len() == 1
                    && req.writes[0].grant_generation > 0
                    && self.request["text"] == req.writes[0].write.record.text,
                "one write-only remember continuation required"
            );
        } else {
            ensure!(
                matches!(self.request["kind"].as_str(), Some("ask" | "recall"))
                    && self.request["text"] == req.query
                    && req.writes.is_empty(),
                "read-only continuation command required"
            );
        }
        let fence = SessionRequest {
            id: req.id.clone(),
            deadline_unix_s: req.deadline_unix_s,
            head,
            additions: req
                .writes
                .iter()
                .map(|w| SourceBinding {
                    source: w.write.record.provenance.source_id.clone(),
                    target: child.target.clone(),
                    owner: w.write.record.provenance.owner_principal.clone(),
                    scope: w.write.record.provenance.scope.clone(),
                    generation: w.write.record.provenance.source_generation,
                })
                .collect(),
        };
        let writes: Vec<ActorWrite> = req
            .writes
            .iter()
            .map(|w| ActorWrite {
                id: w.write.id.clone(),
                record: Record {
                    id: w.write.record.id.clone(),
                    revision: w.write.record.revision,
                    source: SourceBinding {
                        source: w.write.record.provenance.source_id.clone(),
                        target: child.target.clone(),
                        owner: w.write.record.provenance.owner_principal.clone(),
                        scope: w.write.record.provenance.scope.clone(),
                        generation: w.write.record.provenance.source_generation,
                    },
                    text_digest: digest(w.write.record.text.as_bytes()),
                },
                expected_revision: w.write.expected_revision,
                grant_generation: w.grant_generation,
            })
            .collect();
        let mut derived = None;
        // SAFETY: callback owns the protected root; every old WAL is mounted
        // existing-only and read-only. No Store reentry or export. Captured plan
        // is consumed only after atomic history validation/admission succeeds.
        let (attempt, receipts) = unsafe {
            store.work_child_memory_continue(
                self.parent,
                child,
                self.request,
                &fence,
                &writes,
                self.child_deadline_us,
                self.authority,
                self.clock,
                |history, check| {
                    let derive = || -> Result<(QueryPlan, MemoryChildPlan, Vec<u8>)> {
                        let mut previous: Option<(QueryPlan, RuntimePin, Value)> = None;
                        for epoch in history {
                            check()?;
                            ensure!(!epoch.aborted(), "aborted child history unsupported");
                            let old = preparation::decode_completed(epoch)?;
                            ensure!(
                                digest(&old.wasm) == approved_guest
                                    && old.setup["manifest"]["id"] == child.target,
                                "historical identity mismatch"
                            );
                            history_command_count(&old)?;
                            if let Some((p, pin, last)) = &previous {
                                check_lineage(p, pin, last, &child.target, &old, epoch.command())?;
                            }
                            check()?;
                            let wal = root.slot(&child.target, old.epoch, true)?;
                            let mut service = RuntimeService::open_completed(&wal, &old.setup, 16)
                                .map_err(|_| anyhow!("historical runtime refused"))?;
                            check()?;
                            ensure!(
                                Runner::observe(&mut service, &old)? == *epoch.final_pin(),
                                "historical runtime custody mismatch"
                            );
                            ensure!(
                                service.records().len() == 1
                                    && service.records()[0]["status"] == "committed"
                                    && service.records()[0]["calls"]
                                        .as_array()
                                        .is_some_and(|c| c.is_empty()),
                                "completed local step required"
                            );
                            let last = service.records()[0].clone();
                            check()?;
                            let mut replay = Runtime::from_fixture(&old.setup)
                                .map_err(|_| anyhow!("historical replay refused"))?;
                            let hashes = checked_preparation(
                                check,
                                || {
                                    NativeEngine::new(
                                        old.wasm.clone(),
                                        &old.setup["manifest"]["budgets"],
                                        32000000,
                                        262144,
                                    )
                                    .map_err(|_| anyhow!("historical engine refused"))
                                },
                                |mut engine| {
                                    replay
                                        .replay(service.records(), &mut engine)
                                        .map_err(|_| anyhow!("historical replay mismatch"))
                                },
                            )?;
                            ensure!(
                                hashes
                                    == vec![
                                        last["output_hash"]
                                            .as_str()
                                            .ok_or_else(|| anyhow!("historical hash missing"))?
                                            .to_owned()
                                    ],
                                "historical replay hash mismatch"
                            );
                            check()?;
                            previous = Some((old, epoch.final_pin().clone(), last));
                        }
                        let (old, pin, last) = previous.ok_or_else(|| anyhow!("empty history"))?;
                        check()?;
                        let mut plan = Runner::derive_next_command(
                            &old,
                            &pin,
                            &last,
                            &child.target,
                            &req,
                            write_only,
                        )?;
                        self.matches(&plan)?;
                        let (mut binding, command) = self.bind(&mut plan)?;
                        // Old imports were already validated by complete history;
                        // this new command admits no imported metadata.
                        binding.imported.clear();
                        Ok((plan, binding, command))
                    };
                    let (plan, binding, command) =
                        derive().map_err(|_| coglet_hub::Error::Denied)?;
                    derived = Some((plan, binding.clone()));
                    Ok((binding, command))
                },
            )?
        };
        let (plan, binding) = derived.ok_or_else(|| anyhow!("derived child missing"))?;
        self.execute_admitted(store, root, child, plan, binding, attempt, receipts)
    }

    fn bind(&self, plan: &mut QueryPlan) -> Result<(MemoryChildPlan, Vec<u8>)> {
        let command = plan.atomic_command()?;
        plan.intent.command_digest = digest(&command);
        let initial = Runtime::from_fixture(&plan.setup)
            .map_err(|_| anyhow!("runtime refused"))?
            .export_trace(&json!(plan.intent.id))
            .map_err(|_| anyhow!("trace refused"))?;
        let pin = plan.pin_trace(&initial)?;
        let writes = plan
            .local_writes()
            .into_iter()
            .zip(plan.actor_generations.as_ref().unwrap())
            .map(|(w, g)| ActorWrite {
                id: w.id,
                record: w.record,
                expected_revision: w.expected_revision,
                grant_generation: *g,
            })
            .collect();
        let imported = plan
            .records
            .iter()
            .filter(|r| r.provenance.origin == Origin::Imported)
            .map(|r| plan.metadata(r))
            .collect();
        let binding = MemoryChildPlan {
            child_deadline_us: self.child_deadline_us,
            intent: plan.intent.clone(),
            session: ActorSession {
                epoch: plan.epoch,
                parent: plan.parent.clone(),
                runtime: pin.clone(),
                guest: digest(&plan.wasm),
            },
            writes,
            imported,
            dependencies: plan.dependencies.clone(),
        };
        Ok((binding, command))
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_admitted(
        &self,
        mut store: Store,
        root: ProtectedRoot,
        child: &Witness,
        plan: QueryPlan,
        binding: MemoryChildPlan,
        attempt: MemoryChildAttempt,
        receipts: Vec<WriteReceipt>,
    ) -> Result<MemoryChildRuntime<ProtectedRoot>> {
        let pin = binding.session.runtime;
        let execution = store.work_child_memory_consume(
            attempt,
            self.parent,
            child,
            self.request,
            self.authority,
            self.clock,
        )?;
        let prepared = preparation::Preparation::encode(&plan, &receipts)?;
        let mut installed = None;
        // SAFETY: protected root gives exclusive exact-target slot. Callback has
        // no Store reentry/export; initial pin is independently observed here.
        let installed_custody = unsafe {
            store.work_child_memory_install(
                execution,
                self.parent,
                child,
                self.request,
                prepared.bytes(),
                self.authority,
                self.clock,
                |check| {
                    check()?;
                    let wal = root
                        .slot(&child.target, plan.epoch, false)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    let mut options = OpenOptions::new();
                    options.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        options
                            .mode(0o600)
                            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
                    }
                    drop(options.open(&wal).map_err(|_| coglet_hub::Error::Denied)?);
                    check()?;
                    let mut service = RuntimeService::open(&wal, &plan.setup, 16)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    check()?;
                    if Runner::observe(&mut service, &plan)
                        .map_err(|_| coglet_hub::Error::Denied)?
                        != pin
                    {
                        return Err(coglet_hub::Error::Denied);
                    }
                    root.directory
                        .sync_all()
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    check()?;
                    installed = Some((service, wal));
                    Ok(())
                },
            )?
        };
        let (mut service, wal) = installed.ok_or_else(|| anyhow!("child install missing"))?;
        // SAFETY: exact retained service is exclusively owned. One compiled step
        // and complete compiled WAL replay run under the combined Store writer.
        unsafe {
            store
                .work_child_memory_run(
                    installed_custody,
                    self.parent,
                    child,
                    self.request,
                    self.authority,
                    self.clock,
                    |check| {
                        let engine = || {
                            NativeEngine::new(
                                plan.wasm.clone(),
                                &plan.setup["manifest"]["budgets"],
                                32000000,
                                262144,
                            )
                            .map_err(|_| coglet_hub::Error::Denied)
                        };
                        let result = checked_preparation(check, engine, |mut engine| {
                            service
                                .run_next(&plan.setup["inputs"], &mut engine)
                                .map_err(|_| coglet_hub::Error::Denied)?
                                .ok_or(coglet_hub::Error::Denied)
                        })?;
                        check()?;
                        if result["journal"]["status"] != "committed"
                            || !result["journal"]["calls"]
                                .as_array()
                                .is_some_and(|c| c.is_empty())
                        {
                            return Err(coglet_hub::Error::Denied);
                        }
                        check()?;
                        let after = Runner::observe(&mut service, &plan)
                            .map_err(|_| coglet_hub::Error::Denied)?;
                        // Release the runtime's WAL flock only after retaining its exact
                        // final pin, then reopen completed bytes without truncation.
                        drop(service);
                        check()?;
                        let durable = coglet_runtime::DurableStore::open_completed(&wal)
                            .map_err(|_| coglet_hub::Error::Denied)?;
                        let mut replay = Runtime::from_fixture(&plan.setup)
                            .map_err(|_| coglet_hub::Error::Denied)?;
                        check()?;
                        let hashes = checked_preparation(check, engine, |mut engine| {
                            replay
                                .replay(durable.records(), &mut engine)
                                .map_err(|_| coglet_hub::Error::Denied)
                        })?;
                        check()?;
                        if durable.records().len() != 1
                            || hashes
                                != vec![
                                    durable.records()[0]["output_hash"]
                                        .as_str()
                                        .ok_or(coglet_hub::Error::Denied)?
                                        .to_owned(),
                                ]
                        {
                            return Err(coglet_hub::Error::Denied);
                        }
                        drop(durable);
                        check()?;
                        let mut retained = RuntimeService::open_completed(&wal, &plan.setup, 16)
                            .map_err(|_| coglet_hub::Error::Denied)?;
                        check()?;
                        if Runner::observe(&mut retained, &plan)
                            .map_err(|_| coglet_hub::Error::Denied)?
                            != after
                        {
                            return Err(coglet_hub::Error::Denied);
                        }
                        check()?;
                        Ok((after, retained, root))
                    },
                )
                .map_err(Into::into)
        }
    }
}
#[cfg(test)]
mod preparation_fence_tests {
    use super::*;
    #[test]
    fn actual_native_engine_preparation_expiry_never_enters_replay_callback() {
        let wasm =
            std::fs::read(std::env::var("COGLET_MEMORY_WASM").expect("qualified guest required"))
                .unwrap();
        let expired = std::cell::Cell::new(false);
        let entered = std::cell::Cell::new(false);
        let check = || {
            if expired.get() {
                Err(coglet_hub::Error::DeadlineExceeded)
            } else {
                Ok(())
            }
        };
        let result: Result<()> = checked_preparation(
            &check,
            || {
                let engine = NativeEngine::new(wasm, &legacy_query_budgets(), 32000000, 262144)
                    .map_err(|_| anyhow!("actual engine construction failed"))?;
                expired.set(true);
                Ok(engine)
            },
            |_engine| {
                entered.set(true);
                Ok(())
            },
        );
        assert!(expired.get(), "actual compiled engine preparation reached");
        assert!(result.is_err(), "lost authority must refuse before replay");
        assert!(
            !entered.get(),
            "replay callback must never start after preparation expiry"
        );
    }
}
