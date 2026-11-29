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
    fn permits(&self, method: &str, request: &Value) -> bool {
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
                    admit_manifest(
                        &setup["manifest"],
                        &self.inner.config.catalog,
                        &self.inner.config.grants,
                    )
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
                    &self.inner.config.grants["operations"],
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
                admit_manifest(
                    &setup["manifest"],
                    &self.inner.config.catalog,
                    &self.inner.config.grants,
                )
            },
        );
        service
            .lock()
            .map_err(|_| "unavailable")?
            .receiver_restore_native(id, config, engine)?;
        outcome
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
                    let mut locked = service.lock().map_err(|_| "unavailable")?;
                    gate()?;
                    if locked.managed_identity().is_none() {
                        return Err("permission_denied".into());
                    }
                    let mut result = match method {
                        "manage.read" => locked.receiver_read(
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
                    if method == "manage.step" && result["state"] != "queued" {
                        return locked.receiver_step_result(
                            request["correlation_id"]
                                .as_str()
                                .ok_or("invalid_argument")?,
                        );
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
                for coglet in handler.inner.config.targets.keys() {
                    // Unopened WALs are deliberately retried too: initial startup
                    // recovery may fail transiently before it caches a service.
                    // Do filesystem/SQL/WAL work on the blocking pool below.
                    if let Ok(permit) = handler.inner.receiver_drains[coglet]
                        .clone()
                        .try_lock_owned()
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
        let permit = self.inner.receiver_drains[coglet]
            .clone()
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
                    && locked
                        .receiver_pending()
                        .is_some_and(|r| r["method"] == "manage.step"))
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
                            let preflight = handler.require_kill_clear().and_then(|()| {
                                admit_manifest(
                                    &setup["manifest"],
                                    &handler.inner.config.catalog,
                                    &handler.inner.config.grants,
                                )
                            });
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
                        service
                            .lock()
                            .map_err(|_| "unavailable")?
                            .receiver_apply(&id, &|| Err("permission_denied".into()))?;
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
