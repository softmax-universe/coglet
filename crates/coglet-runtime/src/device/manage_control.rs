//! Authenticated manage control serving on the production router connection.
use super::*;
use crate::execution::receiver::receiver_scope;

/// Local operator path limits. Empty lists export/write nothing. A trailing `/`
/// admits canonical descendants; other entries name one exact file/step record.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManageLimits {
    #[serde(default)]
    pub read_paths: Vec<String>,
    #[serde(default)]
    pub write_paths: Vec<String>,
}

impl ManageLimits {
    pub(super) fn permits(&self, method: &str, request: &Value) -> bool {
        let entries = match method {
            "manage.read" => &self.read_paths,
            "manage.write" => &self.write_paths,
            _ => return true,
        };
        let Some(path) = request["params"]["path"].as_str() else {
            return false;
        };
        entries
            .iter()
            .any(|entry| entry == path || (entry.ends_with('/') && path.starts_with(entry)))
    }
}

impl DeviceHandler {
    #[cfg(feature = "native-engine")]
    fn receiver_step_unlocked(
        &self,
        coglet: &str,
        pin: &TargetPin,
        request: &Value,
        service: &std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
        setup: &Value,
    ) -> Result<()> {
        if self.inner.databases.contains_key(coglet) {
            return self.receiver_database_step(coglet, pin, request, service, setup);
        }
        let original = receiver_scope(request);
        let scope = Scope {
            actor: original.actor,
            ticket: original.ticket,
        };
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        let grant = Self::grant("manage.step", coglet, pin.grant_generation);
        let prepared = self.inner.authority.runtime_boundary_operation(
            self.inner.config.hub,
            self.inner.config.device,
            coglet,
            &scope,
            &grant,
            pin.delegation_generation,
            None,
            Some(id),
            self.clock_fn(),
            |_, recheck| {
                recheck()?;
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                // Keep admitted work queued while SQL owns a pending code cut.
                if locked.code_pending() {
                    return Ok(None);
                }
                let preflight = self.require_kill_clear().and_then(|()| {
                    locked.managed_verify_code(setup)?;
                    self.admit_target_manifest(coglet, setup)
                });
                if let Err(error) = preflight {
                    locked.receiver_apply(id, &|| Err(error.clone()))?;
                    return Ok(None);
                }
                if self.enable_native(coglet, &mut locked).is_err() {
                    locked.receiver_apply(id, &|| Err("unavailable".into()))?;
                    return Ok(None);
                }
                locked.receiver_prepare_native_step(
                    id,
                    &self.effective_grants(coglet)?["operations"],
                    &|| {
                        recheck()?;
                        self.require_kill_clear()
                    },
                )
            },
        );
        let prepared = match prepared {
            Err(error) if error == "permission_denied" => {
                service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .receiver_apply(id, &|| Err("permission_denied".into()))?;
                return Ok(());
            }
            other => other?,
        };
        let Some((run, config, mut engine)) = prepared else {
            return Ok(());
        };
        let outcome = crate::RuntimeService::execute_detached(
            service,
            run,
            &mut engine,
            &|fence| {
                self.inner.authority.runtime_boundary_operation(
                    self.inner.config.hub,
                    self.inner.config.device,
                    coglet,
                    &scope,
                    &grant,
                    pin.delegation_generation,
                    None,
                    Some(id),
                    self.clock_fn(),
                    |_, recheck| {
                        recheck()?;
                        self.require_kill_clear()?;
                        fence()?;
                        recheck().map(|_| ())
                    },
                )
            },
            &|locked, _| {
                locked.managed_verify_code(setup)?;
                self.admit_target_manifest(coglet, setup)
            },
        );
        service
            .lock()
            .map_err(|_| "unavailable")?
            .receiver_restore_native(id, config, engine)?;
        if let Some(dir) = &pin.trace_archive
            && outcome.is_ok()
            && let Err(error) = self.publish_trace_receipt(coglet, dir, service)
        {
            // The step is already durable; a failed receipt must be visible but
            // cannot turn a committed step into a different terminal result. The
            // same committed boundary is republished from durable state at the
            // next admission/original-ID retry or on restart; no guest step.
            eprintln!("cogletd trace receipt for {coglet}: {error}");
        }
        outcome
    }

    /// Content-addressed, atomic, private archive of a settled manage-step turn.
    /// Idempotent: this publishes the committed boundary from durable state, so
    /// it is also the repair path when a crash or write failure followed the
    /// commit. It never runs a guest step or provider call, and it exports only
    /// when `receipt_trace` finds the boundary quiescent (no staged boundary,
    /// unresolved attempt, unanswered LLM request or unhealthy WAL). An existing
    /// file is never rewritten.
    #[cfg(feature = "native-engine")]
    pub(super) fn publish_trace_receipt(
        &self,
        coglet: &str,
        dir: &Path,
        service: &std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        // One publisher per process (also serializes the shared temp name).
        // Lock order is always publisher -> service; nothing holds the service
        // lock while calling this.
        let mut published = self
            .inner
            .trace_published
            .lock()
            .map_err(|_| "unavailable")?;
        let (step, trace) = {
            let locked = service.lock().map_err(|_| "unavailable")?;
            let Some(step) = locked.receipt_step() else {
                return Ok(());
            };
            if published.get(coglet) == Some(&step) {
                return Ok(());
            }
            (step, locked.receipt_trace()?)
        };
        let Some(trace) = trace else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(&trace).map_err(|e| e.to_string())?;
        let id = hex::encode(Sha256::digest(&bytes));
        create_private_dir(dir)?;
        let path = dir.join(format!("{id}.trace.json"));
        let sync_dir = || {
            std::fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| e.to_string())
        };
        if path.exists() {
            sync_dir()?;
            published.insert(coglet.to_owned(), step);
            return Ok(());
        }
        let tmp = dir.join(format!(".{id}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        sync_dir()?;
        published.insert(coglet.to_owned(), step);
        Ok(())
    }

    /// Startup/periodic repair under the target's drain permit, so no step can
    /// be executing. Reads only durable committed state.
    #[cfg(feature = "native-engine")]
    async fn repair_trace_receipt(
        &self,
        coglet: &str,
        permit: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<()> {
        let handler = self.clone();
        let coglet = coglet.to_owned();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let Some(dir) = handler.pin(&coglet)?.trace_archive.clone() else {
                return Ok(());
            };
            let Some(setup) = handler.original_setup(&coglet)? else {
                return Ok(());
            };
            let service = handler.open_service(&coglet, &setup)?;
            handler.publish_trace_receipt(&coglet, &dir, &service)
        })
        .await
        .map_err(|_| "unavailable")?
    }

    pub(super) async fn manage_control(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let method = request["method"].as_str().ok_or("invalid_argument")?;
            handler.check_dynamic_target_policy(&coglet)?;
            if method == "hub.cancel" {
                let pins = coglet_proto::authority::patches::PatchPins {
                    hub: handler.inner.config.hub,
                    device: handler.inner.config.device,
                    grant_generation: pin.grant_generation,
                    delegation_generation: pin.delegation_generation,
                };
                let result = handler
                    .inner
                    .patches
                    .cancel_preinstall(
                        context.peer,
                        &request,
                        &pins,
                        handler.clock_fn(),
                        || handler.original_setup(&coglet).map(|root| root.is_none()),
                        || {
                            let id = request["correlation_id"]
                                .as_str()
                                .ok_or("invalid_argument")?;
                            if let Some(service) = handler.share_service(&coglet) {
                                let locked = service.lock().map_err(|_| "unavailable")?;
                                if locked.receiver_contains(id)
                                    || locked.managed_contains_lifecycle_operation(id)
                                {
                                    return Err("conflict".into());
                                }
                            }
                            Ok(())
                        },
                        || {
                            if tokio::time::Instant::now() >= context.deadline {
                                Err("unavailable".into())
                            } else {
                                Ok(())
                            }
                        },
                    )
                    .map_err(manage_patch_receiver::store_text)?;
                if let Some(receipt) = result {
                    return Ok(receipt);
                }
                if handler.original_setup(&coglet)?.is_none() {
                    return Err("not_found".into());
                }
            }
            let scope = receiver_scope(&request);
            // ADR-0038: private-capable reads hold the per-target export fence
            // (blocks a transfer ack) and never wait: uniform bare refusal.
            #[cfg(feature = "private-ownership-foundation")]
            let _export_fence = if matches!(method, "manage.step" | "manage.read") {
                Some(
                    handler
                        .private_fence(&coglet)
                        .ok_or("permission_denied")?
                        .try_read_owned()
                        .map_err(|_| "permission_denied")?,
                )
            } else {
                None
            };
            let grant = Self::grant(method, &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary_operation(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &Scope {
                    actor: scope.actor.clone(),
                    ticket: scope.ticket.clone(),
                },
                &grant,
                pin.delegation_generation,
                None,
                matches!(
                    method,
                    "manage.write" | "hub.inbox" | "manage.pause" | "manage.step" | "hub.cancel"
                )
                .then(|| request["correlation_id"].as_str())
                .flatten(),
                handler.clock_fn(),
                |_, recheck| {
                    let gate = || deadline_gate(&context, recheck).map(|_| ());
                    gate()?;
                    if !pin.manage.permits(method, &request) {
                        return Err("permission_denied".into());
                    }
                    let setup = handler
                        .original_setup(&coglet)?
                        .ok_or("permission_denied")?;
                    let service = handler.open_service(&coglet, &setup)?;
                    // Original-ID retries and any later mutation first repair a
                    // committed-but-unpublished receipt from durable state. This
                    // runs before the service lock and never admits or executes.
                    #[cfg(feature = "native-engine")]
                    if method != "manage.read"
                        && let Some(dir) = &pin.trace_archive
                        && let Err(error) = handler.publish_trace_receipt(&coglet, dir, &service)
                    {
                        eprintln!("cogletd trace receipt repair for {coglet}: {error}");
                    }
                    let mut locked = service.lock().map_err(|_| "unavailable")?;
                    gate()?;
                    if locked.managed_identity().is_none() {
                        return Err("permission_denied".into());
                    }
                    #[cfg(feature = "private-ownership-foundation")]
                    if method == "manage.step"
                        && locked
                            .receiver_step_result(
                                request["correlation_id"]
                                    .as_str()
                                    .ok_or("invalid_argument")?,
                            )
                            .is_ok()
                    {
                        // Scope/classification refusal precedes dedup conflict:
                        // an existing private operation is not an existence oracle.
                        locked.private_step_export_gate(
                            &scope.actor,
                            scope.ticket.as_deref(),
                            request["correlation_id"]
                                .as_str()
                                .ok_or("invalid_argument")?,
                        )?;
                    }
                    let mut result = match method {
                        "manage.read" => locked.receiver_read_for(
                            &scope.actor,
                            request["params"]["path"]
                                .as_str()
                                .ok_or("invalid_argument")?,
                            request["params"]["offset"]
                                .as_u64()
                                .ok_or("invalid_argument")?,
                            request["params"]["limit"]
                                .as_u64()
                                .ok_or("invalid_argument")?,
                        ),
                        "manage.write" | "hub.inbox" | "manage.pause" | "manage.step" => {
                            locked.receiver_admit(&request)
                        }
                        "hub.cancel" => locked.receiver_cancel_request(&request),
                        _ => Err("invalid_argument".into()),
                    }?;
                    if matches!(method, "hub.inbox" | "manage.write")
                        && result["state"] == "queued"
                        && locked
                            .receiver_pending()
                            .is_some_and(|head| head["correlation_id"] == request["correlation_id"])
                    {
                        // An idle boundary can commit immediately. Do not wait
                        // for an in-progress guest or leapfrog earlier work.
                        let id = request["correlation_id"]
                            .as_str()
                            .ok_or("invalid_argument")?;
                        // Admission is already durable. The RPC reply deadline
                        // cannot cancel that work; only original authority/path
                        // checks govern materialization (as in the retry driver).
                        locked.receiver_apply(id, &|| {
                            recheck()?;
                            if !pin.manage.permits(method, &request) {
                                return Err("permission_denied".into());
                            }
                            Ok(())
                        })?;
                        result = locked.receiver_admit(&request)?;
                    }
                    gate()?;
                    // Recheck before returning the sampled value. Session writes
                    // later, so the captured binding is rechecked per write poll
                    // by the transport publication hook (private_publication.rs).
                    #[cfg(feature = "private-ownership-foundation")]
                    if method == "manage.read" {
                        let stamps = locked.private_read_gate(
                            &scope.actor,
                            request["params"]["path"]
                                .as_str()
                                .ok_or("invalid_argument")?,
                        )?;
                        // Capture the exact binding for the transport's per-poll
                        // fence. Taken by `OperationHandler::publication`.
                        handler.capture_private_read(
                            &context,
                            &request,
                            &scope.actor,
                            scope.ticket.as_deref(),
                            &result,
                            (
                                private_publication::PrivateSelector::ReadPath(
                                    request["params"]["path"]
                                        .as_str()
                                        .ok_or("invalid_argument")?
                                        .to_owned(),
                                ),
                                stamps,
                            ),
                        )?;
                    }
                    if method == "manage.step" && result["state"] != "queued" {
                        let id = request["correlation_id"]
                            .as_str()
                            .ok_or("invalid_argument")?;
                        let result = locked.receiver_step_result(id)?;
                        #[cfg(feature = "private-ownership-foundation")]
                        {
                            let selector =
                                private_publication::PrivateSelector::StepOperation(id.to_owned());
                            let stamps =
                                selector.gate(&locked, &scope.actor, scope.ticket.as_deref())?;
                            handler.capture_private_read(
                                &context,
                                &request,
                                &scope.actor,
                                scope.ticket.as_deref(),
                                &result,
                                (selector, stamps),
                            )?;
                        }
                        return Ok(result);
                    }
                    Ok(result)
                },
            )
        })
        .await
        .map_err(|_| "unavailable")?
    }

    /// Bounded, runtime-owned retries also cover work admitted while an ordinary
    /// adapter guest holds the execution reservation. No new network request is
    /// needed to reach the next boundary. Unknown guest attempts remain fenced:
    /// `receiver_pending` never selects them for automatic re-execution.
    pub(super) fn resume_receiver(&self) -> Result<()> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "device recovery requires an active Tokio runtime".to_owned())?;
        let weak = std::sync::Arc::downgrade(&self.inner);
        runtime.spawn(async move {
            let mut delay = std::time::Duration::from_millis(250);
            loop {
                tokio::time::sleep(delay).await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let handler = Self { inner };
                let mut failed = false;
                for coglet in handler.all_target_ids().unwrap_or_default() {
                    let coglet = coglet.as_str();
                    if handler.check_dynamic_target_policy(coglet).is_err() {
                        continue;
                    }
                    #[cfg(feature = "native-engine")]
                    if handler
                        .pin(coglet)
                        .is_ok_and(|pin| pin.trace_archive.is_some())
                        && let Some(drain) = handler.receiver_drain(coglet)
                        && let Ok(permit) = drain.try_lock_owned()
                        && handler.repair_trace_receipt(coglet, permit).await.is_err()
                    {
                        failed = true;
                    }
                    // Unopened WALs are deliberately retried too: initial startup
                    // recovery may fail transiently before it caches a service.
                    // Do filesystem/SQL/WAL work on the blocking pool below.
                    if let Some(drain) = handler.receiver_drain(coglet)
                        && let Ok(permit) = drain.try_lock_owned()
                        && handler.drain_receiver_owned(coglet, permit).await.is_err()
                    {
                        failed = true;
                    }
                }
                delay = if failed {
                    (delay * 2).min(std::time::Duration::from_secs(5))
                } else {
                    std::time::Duration::from_millis(250)
                };
                // Only the caller owns handler lifetime between retry batches.
                drop(handler);
            }
        });
        Ok(())
    }

    /// Process a single target in receipt order. Original actor/ticket/method
    /// authority is rechecked under the same SQL guard as each WAL publication.
    /// This is also the restart driver; no caller-chosen replacement operation.
    pub async fn drain_receiver(&self, coglet: &str) -> Result<()> {
        self.pin(coglet)?;
        let permit = self
            .receiver_drain(coglet)
            .ok_or("unavailable")?
            .lock_owned()
            .await;
        self.drain_receiver_owned(coglet, permit).await
    }

    async fn drain_receiver_owned(
        &self,
        coglet: &str,
        permit: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<()> {
        let coglet = coglet.to_owned();
        self.check_dynamic_target_policy(&coglet)?;
        let pin = self.pin(&coglet)?.clone();
        // Validate the retained active artifact, not the original install's
        // manifest, before a receiver guest. Do not repeat artifact verification
        // for idle retry ticks or ordinary inbox/write drains.
        #[cfg(feature = "native-engine")]
        let live_setup = {
            let handler = self.clone();
            let target = coglet.clone();
            let needs_guest = tokio::task::spawn_blocking(move || {
                let Some(root) = handler.original_setup(&target)? else {
                    return Ok::<_, String>(false);
                };
                let service = handler.open_service(&target, &root)?;
                let locked = service.lock().map_err(|_| "unavailable")?;
                Ok(!locked.code_pending()
                    && (locked
                        .receiver_pending()
                        .is_some_and(|r| r["method"] == "manage.step")
                        || (handler.inner.databases.contains_key(&target)
                            && locked.receiver_database_pending().is_some())))
            })
            .await
            .map_err(|_| "unavailable")??;
            if needs_guest {
                self.recover_setup(&coglet)
                    .await?
                    .map(|(_, setup, _)| setup)
            } else {
                None
            }
        };
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            // Keep custody in the blocking worker even if its awaiting future is
            // cancelled. A second driver must never prepare the same step.
            let _permit = permit;
            let Some(setup) = handler.original_setup(&coglet)? else {
                return Ok(());
            };
            let service = handler.open_service(&coglet, &setup)?;
            #[cfg(feature = "native-engine")]
            if handler.inner.databases.contains_key(&coglet) {
                let recovery = service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .receiver_database_pending();
                if let Some(request) = recovery {
                    let live = live_setup.as_ref().unwrap_or(&setup);
                    handler.receiver_database_step(&coglet, &pin, &request, &service, live)?;
                }
            }
            // Small batches bound shutdown custody and time before other
            // targets are serviced. The owned driver resumes the next batch.
            for _ in 0..16 {
                let Some(request) = service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .receiver_pending()
                else {
                    return Ok(());
                };
                let scope = receiver_scope(&request);
                let method = scope.method.clone();
                let id = request["correlation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?
                    .to_owned();
                #[cfg(feature = "native-engine")]
                if method == "manage.step" {
                    let Some(live_setup) = live_setup.as_ref() else {
                        return Ok(());
                    };
                    handler
                        .receiver_step_unlocked(&coglet, &pin, &request, &service, live_setup)?;
                    // A terminal step reply must not wait for unrelated inbox
                    // materializations. They retain durable pending custody.
                    return Ok(());
                }
                let outcome = handler.inner.authority.runtime_boundary_operation(
                    handler.inner.config.hub,
                    handler.inner.config.device,
                    &coglet,
                    &Scope {
                        actor: scope.actor,
                        ticket: scope.ticket,
                    },
                    &Self::grant(&method, &coglet, pin.grant_generation),
                    pin.delegation_generation,
                    None,
                    Some(&id),
                    handler.clock_fn(),
                    |_, recheck| {
                        let mut locked = service.lock().map_err(|_| "unavailable")?;
                        let gate = || {
                            recheck()?;
                            if !pin.manage.permits(&method, &request) {
                                return Err("permission_denied".into());
                            }
                            Ok(())
                        };
                        if method == "manage.step" {
                            gate()?;
                            let preflight = handler
                                .require_kill_clear()
                                .and_then(|()| handler.admit_target_manifest(&coglet, &setup));
                            if let Err(error) = preflight {
                                return locked.receiver_apply(&id, &|| Err(error.clone()));
                            }
                            if handler.enable_native(&coglet, &mut locked).is_err() {
                                return locked.receiver_apply(&id, &|| Err("unavailable".into()));
                            }
                            return locked.receiver_apply(&id, &|| Err("unavailable".into()));
                        }
                        locked.receiver_apply(&id, &gate)
                    },
                );
                match outcome {
                    Ok(()) => (),
                    Err(error) if error == "permission_denied" => {
                        // A tombstoned exact ticket cancels queued writes rather
                        // than failing them; every other denial still fails.
                        let denied = receiver_scope(&request);
                        handler.inner.authority.ticket_terminal_cleanup(
                            &Scope {
                                actor: denied.actor,
                                ticket: denied.ticket,
                            },
                            || {
                                service
                                    .lock()
                                    .map_err(|_| "unavailable".to_string())?
                                    .receiver_cancel_ended_ticket(&id)
                            },
                            || {
                                service
                                    .lock()
                                    .map_err(|_| "unavailable".to_string())?
                                    .receiver_apply(&id, &|| Err("permission_denied".into()))
                            },
                        )?;
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| "unavailable")?
    }
}
