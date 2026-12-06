//! Independently authenticated child execution; no result bytes or parent success.
use super::*;
use coglet_hub::work_router::{MemoryChildClock, MemoryChildPlan};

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
                let w = &plan.writes[0];
                let commands = vec![(
                    w.id.clone(),
                    json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}}),
                )];
                let actual = hex::decode(
                    plan.setup["initial_files"]["/data/inbox.jsonl"]
                        .as_str()
                        .ok_or_else(|| anyhow!("inbox required"))?,
                )?;
                ensure!(
                    actual
                        == inbox_rows(
                            plan.setup["manifest"]["id"]
                                .as_str()
                                .ok_or_else(|| anyhow!("target required"))?,
                            &commands,
                            0
                        )?,
                    "remember must be write-only"
                );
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
        self.execute_initial(store, root, child, plan, approved_guest)
    }

    /// Execute a FRESH epoch-zero child once. No private result, Session handle,
    /// receipt capability or parent completion escapes this local boundary.
    /// Existing installed sessions cannot be reset/adopted by this entry.
    pub fn execute_initial(
        &self,
        mut store: Store,
        root: ProtectedRoot,
        child: &Witness,
        mut plan: QueryPlan,
        approved_guest: &str,
    ) -> Result<()> {
        self.matches(&plan)?;
        ensure!(plan.actor_generations.is_some(), "actor plan required");
        ensure!(plan.epoch == 0 && plan.parent.is_none(), "fresh child only");
        ensure!(
            plan.setup["manifest"]["id"] == child.target,
            "child target mismatch"
        );
        ensure!(digest(&plan.wasm) == approved_guest, "unapproved guest");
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
                epoch: 0,
                parent: None,
                runtime: pin.clone(),
                guest: digest(&plan.wasm),
            },
            writes,
            imported,
            dependencies: plan.dependencies.clone(),
        };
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
                || {
                    let wal = root
                        .slot(&child.target, 0, false)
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
                    let mut service = RuntimeService::open(&wal, &plan.setup, 16)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    if Runner::observe(&mut service, &plan)
                        .map_err(|_| coglet_hub::Error::Denied)?
                        != pin
                    {
                        return Err(coglet_hub::Error::Denied);
                    }
                    root.directory
                        .sync_all()
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    installed = Some((service, wal));
                    Ok(())
                },
            )?
        };
        let (mut service, wal) = installed.ok_or_else(|| anyhow!("child install missing"))?;
        // SAFETY: exact retained service is exclusively owned. One compiled step
        // and complete compiled WAL replay run under the combined Store writer.
        unsafe {
            store.work_child_memory_run(
                installed_custody,
                self.parent,
                child,
                self.request,
                self.authority,
                self.clock,
                || {
                    let engine = || {
                        NativeEngine::new(
                            plan.wasm.clone(),
                            &plan.setup["manifest"]["budgets"],
                            32000000,
                            262144,
                        )
                        .map_err(|_| coglet_hub::Error::Denied)
                    };
                    let result = service
                        .run_next(&plan.setup["inputs"], &mut engine()?)
                        .map_err(|_| coglet_hub::Error::Denied)?
                        .ok_or(coglet_hub::Error::Denied)?;
                    if result["journal"]["status"] != "committed"
                        || !result["journal"]["calls"]
                            .as_array()
                            .is_some_and(|c| c.is_empty())
                    {
                        return Err(coglet_hub::Error::Denied);
                    }
                    let after = Runner::observe(&mut service, &plan)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    // Release the runtime's WAL flock only after retaining its exact
                    // final pin, then reopen completed bytes without truncation.
                    drop(service);
                    let durable = coglet_runtime::DurableStore::open_completed(&wal)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    let mut replay = Runtime::from_fixture(&plan.setup)
                        .map_err(|_| coglet_hub::Error::Denied)?;
                    let hashes = replay
                        .replay(durable.records(), &mut engine()?)
                        .map_err(|_| coglet_hub::Error::Denied)?;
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
                    Ok(after)
                },
            )?;
        }
        Ok(())
    }
}
