//! Authenticated lifecycle request routing and effects.
use super::*;

impl DeviceHandler {
    pub(super) fn apply_install(
        &self,
        coglet: &str,
        request: &Value,
        setup: &Value,
        proof: &Value,
        patch: &InstallPatch,
        gate: Gate<'_>,
    ) -> Result<Value> {
        if request["params"]["delegation"] != *proof {
            return Err("permission_denied".into());
        }
        let pin = self.pin(coglet)?;
        self.check_dynamic_target_policy(coglet)?;
        if proof["statement"]["generation"] != pin.delegation_generation {
            return Err("permission_denied".into());
        }
        self.admit_target_manifest(coglet, setup)?;
        let catalog = pin.extension_catalog()?;
        if setup["manifest"]["id"] != coglet || self.effective_grants(coglet)?["coglet"] != coglet {
            return Err("permission_denied".into());
        }
        let wasm = hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .ok_or("permission_denied")?,
        )
        .map_err(|_| "permission_denied".to_owned())?;
        let operation_id = request["correlation_id"].as_str().unwrap();
        let router = self.inner.config.hub.to_string();
        // Immutable install identity: the exact original signed root patch and
        // its separate admission context; never a Git statement or staged read.
        let mut identity = json!({
            "initial": patch.tree,
            "patch": patch.signed,
            "router": router,
            "target": coglet,
            "delegation": proof,
            "live_commit": patch.tree,
            "config": {
                "catalog": self.inner.config.catalog,
                "grants": self.effective_grants(coglet)?,
                "wasm_sha256": digest(&wasm)
            }
        });
        if pin.trusted_extension_catalogs.is_some() {
            identity["config"]["trusted_extension_catalogs"] = pin.catalog_set_identity();
        }
        let mut code_scope = json!({"actor":patch.actor,"method":"manage.patch"});
        if let Some(ticket) = &patch.ticket {
            code_scope["ticket"] = json!(ticket);
        }
        identity["policy_admission"] = json!({"router":router,
            "code":{"signed_ref":null,"patch":patch.signed,"operation_id":patch.operation_id,
                "intent":patch.intent,"scope":code_scope},
            "install":{"operation_id":operation_id,
                "intent":self.operation_intent(request)?,"scope":receipt_scope(request)}});
        let receipt = {
            let mut services = self.inner.services.lock().map_err(|_| "unavailable")?;
            if let Some(service) = services.get(coglet) {
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                self.check_gateway_policy(coglet, &locked)?;
                gate()?;
                // A cached coordinator must already have its immutable install
                // identity. Never bind new metadata to stale unmanaged bytes.
                if locked.managed_identity().is_none() {
                    return Err("permission_denied".into());
                }
                // Retrying the same install never rewrites the original context.
                if let Some(original) = locked
                    .managed_identity()
                    .and_then(|v| v.get("policy_admission"))
                {
                    identity["policy_admission"] = original.clone();
                } else {
                    identity.as_object_mut().unwrap().remove("policy_admission");
                }
                locked.managed_install_scoped(
                    &identity,
                    operation_id,
                    Some(&receipt_scope(request)),
                )?
            } else {
                let path = self.wal(coglet);
                create_private_dir(path.parent().ok_or("invalid WAL path")?)?;
                let scope = receipt_scope(request);
                let mut opened = if path.is_file() {
                    // Inspect and preserve the original install context without
                    // publishing/repairing a cold service before retry admission.
                    let store = DurableStore::open_pending(&path, false)?;
                    let state = store.state().ok_or("incomplete original WAL")?;
                    self.verify_install_identity(coglet, &state["managed"]["identity"])?;
                    self.check_setup_profile(coglet, state)?;
                    if let Some(original) = state["managed"]["identity"].get("policy_admission") {
                        identity["policy_admission"] = original.clone();
                    } else {
                        identity.as_object_mut().unwrap().remove("policy_admission");
                    }
                    RuntimeService::from_pending_store(
                        &path,
                        store,
                        setup,
                        QUEUE,
                        catalog,
                        self.gateway_policy(coglet)?,
                        Some((&identity, operation_id, &scope)),
                        gate,
                    )?
                } else {
                    RuntimeService::open_for_install_with_catalog(
                        &path,
                        setup,
                        QUEUE,
                        catalog,
                        (&identity, operation_id, &scope),
                        self.gateway_policy(coglet)?,
                        gate,
                    )?
                };
                self.bind_installed_entry(coglet, &mut opened)?;
                let receipt = opened
                    .managed_install_receipt()
                    .ok_or("unavailable")?
                    .clone();
                services.insert(coglet.to_owned(), Arc::new(Mutex::new(opened)));
                receipt
            }
        };
        validate("hub-mutation-receipt", &receipt)?;
        self.start_adapter(coglet);
        Ok(receipt)
    }

    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn test_apply_start(
        &self,
        target: &str,
        request: &Value,
        setup: &Value,
        service: Arc<Mutex<RuntimeService>>,
    ) -> Result<Value> {
        self.inner
            .services
            .lock()
            .unwrap()
            .insert(target.into(), service);
        self.apply_start(target, request, setup, &json!({}), &|| Ok(100))
    }

    pub(super) fn apply_start(
        &self,
        coglet: &str,
        request: &Value,
        setup: &Value,
        proof: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        if setup["manifest"]["version"] == "1.1" {
            return Err("permission_denied".into());
        }
        self.check_dynamic_target_policy(coglet)?;
        self.admit_target_manifest(coglet, setup)?;
        self.require_kill_clear()?;
        let service = self.open_service(coglet, setup)?;
        let mut locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        if locked.managed_identity().is_none() {
            return Err("permission_denied".into());
        }
        // Waiting for the service mutex may outlive the authority windows.
        gate()?;
        let intent = self.operation_intent(request)?;
        let id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?;
        // Resolve retained operation identity before native initialization can
        // refuse a concurrent detached guest with a transient busy error.
        if let Some(receipt) = locked.managed_start_receipt(id, &intent, &receipt_scope(request))? {
            return Ok(receipt);
        }
        locked.managed_verify_code(setup)?;
        self.enable_native(coglet, &mut locked)?;
        // Engine initialization can outlive both windows. Clock retention is a
        // durable administrative write too, not an authority-free observation.
        self.require_kill_clear()?;
        gate()?;
        let browser_epoch = self
            .inner
            .browser_clock_origins
            .lock()
            .map_err(|_| "unavailable")?
            .get(coglet)
            .map(|p| p.epoch.clone());
        if let Some(epoch) = browser_epoch {
            locked.start_in_browser_clock_epoch(&epoch)?;
        } else if self.inner.config.profile.is_some() {
            // Authorized fresh start, before running state/receipt or output
            // eligibility: retain the native epoch even for an idle coglet.
            // Health observation itself must remain lookup-only. Existing
            // mappings are reused; prepared legacy dispatches still refuse.
            locked.supervised_start_now()?;
        }
        // enable_native can be expensive and the kill switch may latch while
        // waiting: re-read both immediately before the effect.
        self.require_kill_clear()?;
        gate()?;
        let pin = self.pin(coglet)?;
        let receipt = locked.managed_start_authorized(&crate::execution::StartRecovery {
            operation_id: id.into(),
            intent,
            scope: receipt_scope(request),
            grant_generation: pin.grant_generation,
            delegation_generation: pin.delegation_generation,
            delegation: proof.clone(),
        })?;
        validate("hub-mutation-receipt", &receipt)?;
        // Fresh authorized recovery may be the first permitted listener launch
        // in this daemon. Never construct it while holding the service mutex.
        drop(locked);
        self.start_adapter(coglet);
        Ok(receipt)
    }
    pub(super) fn apply_stop(
        &self,
        coglet: &str,
        request: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        // Original private setup (never the newest pushed ref), read only after
        // authorization, under the same blocking authority boundary.
        let setup = self
            .original_setup(coglet)?
            .ok_or_else(|| "permission_denied".to_owned())?;
        let service = self.open_service(coglet, &setup)?;
        let mut locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        let now = gate()?;
        let intent = self.operation_intent(request)?;
        let receipt = locked.managed_operation(
            request["correlation_id"]
                .as_str()
                .ok_or("invalid_argument")?,
            &intent,
            false,
            now,
            &receipt_scope(request),
        )?;
        validate("hub-mutation-receipt", &receipt)?;
        Ok(receipt)
    }

    pub(super) fn apply_status(
        &self,
        coglet: &str,
        context: &RequestContext,
        request: &Value,
        gate: Gate<'_>,
    ) -> Result<Value> {
        #[cfg(not(feature = "private-ownership-foundation"))]
        let _ = (context, request);
        // Status reads the original private setup/WAL like stop; it never needs
        // the newest pushed (or retained-bundle) bytes.
        let service = match (self.share_service(coglet), self.original_setup(coglet)?) {
            (Some(service), _) => service,
            (None, Some(setup)) => self.open_service(coglet, &setup)?,
            (None, None) => {
                let status = json!({"state":"stopped","live_tree":Value::Null,"generation":Value::Null,"step":0,"pending":0,"error":Value::Null});
                validate("hub-status", &status)?;
                #[cfg(feature = "private-ownership-foundation")]
                self.capture_private_read(
                    context,
                    request,
                    &Self::scope(request).actor,
                    Self::scope(request).ticket.as_deref(),
                    &status,
                    (private_publication::PrivateSelector::Status, Vec::new()),
                )?;
                return Ok(status);
            }
        };
        let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
        gate()?;
        if locked.managed_identity().is_none() {
            return Err("permission_denied".into());
        }
        let status = locked.managed_status();
        #[cfg(feature = "private-ownership-foundation")]
        {
            let scope = Self::scope(request);
            let stamps = locked.private_status_gate(&scope.actor)?;
            self.capture_private_read(
                context,
                request,
                &scope.actor,
                scope.ticket.as_deref(),
                &status,
                (private_publication::PrivateSelector::Status, stamps),
            )?;
        }
        validate("hub-status", &status)?;
        Ok(status)
    }
    pub(super) async fn handle_lifecycle(&self, context: RequestContext, request: Value) -> Value {
        let shape = if request["method"] == "hub.install" {
            coglet_proto::signing::validate_install_request(&request, (self.inner.clock)())
                .map_err(|e| e.to_string())
        } else if request["method"] == coglet_proto::provision::METHOD {
            coglet_proto::provision::validate_provision_request(&request, (self.inner.clock)())
                .map_err(|e| e.to_string())
        } else {
            validate("hub-request", &request)
        };
        if shape.is_err() {
            return fail(&request, "invalid_argument");
        }
        if let Err(code) = self.pinned_peer(&context) {
            return fail(&request, code);
        }
        let Some(method) = request["method"].as_str() else {
            return fail(&request, "invalid_argument");
        };
        if matches!(
            method,
            "presence.changed" | "presence.check_in" | "presence.request"
        ) {
            let sender_hub = format!("hub:{}", context.peer);
            let outcome = match self.inner.presence.lock() {
                Ok(mut tracker) => match method {
                    "presence.changed" => tracker.apply_changed(&sender_hub, &request),
                    "presence.check_in" => tracker.apply_check_in(&sender_hub, &request),
                    "presence.request" => tracker.apply_forwarded_request(&sender_hub, &request),
                    _ => unreachable!(),
                },
                Err(_) => Err("unavailable".into()),
            };
            return match outcome {
                Ok(result) => reply(&request, result),
                Err(error) => fail(&request, wire(error)),
            };
        }
        if matches!(method, "presence.get" | "presence.set") {
            return fail(&request, "permission_denied");
        }
        let Some(coglet) = request["target"].as_str().map(str::to_owned) else {
            return fail(&request, "invalid_argument");
        };
        match method {
            "hub.install" | "hub.start" | "hub.stop" | "hub.status" | "hub.receipt"
            | "hub.inbox" | "hub.cancel" | "manage.read" | "manage.write" | "manage.pause"
            | "manage.step" | "hub.actions" | "hub.provision" => {}
            "hub.events" | "hub.health" | "hub.enroll" => {
                return fail(&request, "permission_denied");
            }
            _ => return fail(&request, "invalid_argument"),
        }
        if method == coglet_proto::provision::METHOD {
            return match self.provision(context, request.clone(), coglet).await {
                Ok(result) => reply(&request, result),
                Err(error) => {
                    let mut out = fail(&request, wire(&error));
                    // Quota exhaustion (`max_targets`) is a terminal policy refusal,
                    // distinct from transient transport scheduler saturation.
                    if out["error"]["code"] == "resource_exhausted" {
                        out["error"]["retryable"] = json!(false);
                    }
                    out
                }
            };
        }
        let Ok(pin) = self.pin(&coglet) else {
            return fail(&request, "permission_denied");
        };
        let result = match method {
            "hub.install" => self.install(context, request.clone(), coglet, pin).await,
            "hub.start" => self.start(context, request.clone(), coglet, pin).await,
            "hub.stop" => self.stop(context, request.clone(), coglet, pin).await,
            "hub.status" => self.status(context, request.clone(), coglet, pin).await,
            "hub.receipt" => self.receipt(context, request.clone(), coglet, pin).await,
            "hub.actions" => {
                self.receive_action(context, request.clone(), coglet, pin)
                    .await
            }
            "manage.pause" | "manage.step" => {
                let first = self
                    .manage_control(
                        context.clone(),
                        request.clone(),
                        coglet.clone(),
                        pin.clone(),
                    )
                    .await;
                match first {
                    Ok(result) if result["state"] == "queued" => {
                        match self.drain_receiver(&coglet).await {
                            Ok(()) => {
                                let result = self
                                    .manage_control(context, request.clone(), coglet, pin)
                                    .await;
                                if result.as_ref().is_ok_and(|r| r["state"] == "queued") {
                                    Err("unavailable".into())
                                } else {
                                    result
                                }
                            }
                            Err(error) => Err(error),
                        }
                    }
                    other => other,
                }
            }
            "hub.inbox" | "hub.cancel" | "manage.read" | "manage.write" => {
                // The owned retry driver drains durable queued work. Spawning
                // one strong handler/permit waiter per admission would turn a
                // full queue into an unbounded tail behind a single guest.
                self.manage_control(context, request.clone(), coglet.clone(), pin)
                    .await
            }
            _ => Err("permission_denied".into()),
        };
        match result {
            Ok(result) => reply(&request, result),
            Err(error) => fail(&request, wire(&error)),
        }
    }

    pub(super) async fn install(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        // Current wire: `initial` is the staged root code tree hash. Authority is
        // the retained original manage.patch operation, re-derived under the SQL
        // writer; an old signed-ref shape never reaches this point.
        let initial = request["params"]["initial"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.install", &coglet, pin.grant_generation);
            let id = request["correlation_id"]
                .as_str()
                .ok_or("invalid_argument")?
                .to_owned();
            handler.inner.authority.runtime_boundary_install_patch(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                &initial,
                &id,
                handler.clock_fn(),
                |proof, recheck, patch| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    // Local executable/manifest/provenance policy is re-run before
                    // any private WAL exists; preinstall success is not trusted as
                    // current local policy.
                    handler
                        .verify_patch_code(&coglet, &patch.files)
                        .map_err(|e| e.code().to_owned())?;
                    let setup = setup_from_files(&patch.files, &coglet, pin.contract_profile)?;
                    handler.apply_install(&coglet, &request, &setup, proof, patch, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    pub(super) async fn start(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let recovered = self
            .recover_setup(&coglet)
            .await?
            .ok_or_else(|| "permission_denied".to_owned())?;
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            let (_, setup, _) = recovered;
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.start", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary_operation(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None, // live installed archive was revalidated, not the newest staged ref
                request["correlation_id"].as_str(),
                handler.clock_fn(),
                |proof, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_start(&coglet, &request, &setup, proof, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    pub(super) async fn stop(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        // Each retry opens a fresh SQL authority boundary. Neither its proof nor
        // coordinator custody may survive the await between attempts.
        stop_until_terminal(context.deadline, || {
            self.stop_once(
                context.clone(),
                request.clone(),
                coglet.clone(),
                pin.clone(),
            )
        })
        .await
    }

    pub(super) async fn stop_once(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            // Stopping must not require accepting or executing replacement code.
            // Recover the original pinned setup from the private WAL (blocking
            // I/O and a possibly contended service mutex), not the newest ref.
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.stop", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary_operation(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None,
                request["correlation_id"].as_str(),
                handler.clock_fn(),
                |_, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_stop(&coglet, &request, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    pub(super) async fn status(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            // Status reports the installed identity from the original private
            // setup; it never depends on the newest pushed/verified bytes.
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            let scope = Self::scope(&request);
            let grant = Self::grant("hub.status", &coglet, pin.grant_generation);
            handler.inner.authority.runtime_boundary(
                handler.inner.config.hub,
                handler.inner.config.device,
                &coglet,
                &scope,
                &grant,
                pin.delegation_generation,
                None,
                handler.clock_fn(),
                |_, recheck| {
                    let gate = || deadline_gate(&context, recheck);
                    gate()?;
                    handler.apply_status(&coglet, &context, &request, &gate)
                },
            )
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }
}
