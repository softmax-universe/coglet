//! Installed code authentication and restart recovery.
use super::*;

impl DeviceHandler {
    /// Complete restart admission before binding any device endpoint. Integrity
    /// or persistence errors abort startup; ordinary admission refusals durably
    /// fault only their installed coglet. No receipt or guest step is created.
    pub async fn recover_running(&self) -> Result<()> {
        self.recover_running_retaining(None).await
    }

    /// [`Self::recover_running`] for a host that still maps `keep`'s
    /// `(target, source, holder)`. Every other retained ingress grant and its queue are
    /// discarded before that target can run or expose an adapter.
    pub async fn recover_running_retaining(
        &self,
        keep: Option<(String, String, String)>,
    ) -> Result<()> {
        for coglet in self.all_target_ids()? {
            let kept = keep.as_ref().filter(|(target, ..)| *target == coglet);
            let kept = kept.map(|(_, source, holder)| (source.clone(), holder.clone()));
            let handler = self.clone();
            let target = coglet.clone();
            let opened = tokio::task::spawn_blocking(move || -> Result<_> {
                if handler.is_dynamic_target(&target)
                    && handler.check_dynamic_target_policy(&target).is_err()
                {
                    // Policy was removed or tightened: durably fault any installed WAL
                    // instead of aborting daemon startup on catalog mismatch or allowing resume.
                    let path = handler.wal(&target);
                    if path.is_file() {
                        let store = DurableStore::open_pending(&path, false)?;
                        if let Some(state) = store.state()
                            && let Some(setup) = state
                                .pointer("/completed_segments/0/initial_setup")
                                .or_else(|| state.pointer("/runtime/initial_setup"))
                                .cloned()
                        {
                            let mut service = RuntimeService::from_pending_store(
                                &path,
                                store,
                                &setup,
                                QUEUE,
                                crate::TrustedExtensionCatalog::without_artifact(
                                    handler.pin(&target)?.contract_profile,
                                ),
                                None,
                                None,
                                &|| Ok(0),
                            )?;
                            #[cfg(feature = "private-ownership-foundation")]
                            service.revoke_retained_grants(None)?;
                            if service.managed_status()["state"] != "faulted" {
                                service.managed_recovery_fault()?;
                            }
                            handler
                                .inner
                                .services
                                .lock()
                                .map_err(|_| "unavailable")?
                                .insert(target.clone(), Arc::new(Mutex::new(service)));
                        }
                    }
                    return Ok(None);
                }
                let Some(setup) = handler.original_setup(&target)? else {
                    return Ok(None);
                };
                let service = handler.open_service(&target, &setup)?;
                #[cfg(feature = "private-ownership-foundation")]
                service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .revoke_retained_grants(kept.as_ref().map(|(s, h)| (s.as_str(), h.as_str())))?;
                let _ = &kept;
                let locked = service.lock().map_err(|_| "unavailable")?;
                let identity = locked
                    .managed_identity()
                    .ok_or("missing installed identity")?;
                handler.verify_install_identity(&target, identity)?;
                let status = locked.managed_status();
                let running = status["state"] == "running";
                let faulted = status["state"] == "faulted";
                drop(locked);
                Ok(Some((service, running, faulted)))
            })
            .await
            .map_err(|_| "recovery task failed")??;
            let Some((service, running, faulted)) = opened else {
                continue;
            };
            // A previous refusal remains fenced on every subsequent restart.
            // Adapter construction samples/retains time; it is not recovery
            // authority and must not replace a lost epoch for a faulted WAL.
            if faulted {
                continue;
            }
            if running {
                let verified = self.recover_setup(&coglet).await;
                let handler = self.clone();
                let target = coglet.clone();
                let admitted = tokio::task::spawn_blocking(move || -> Result<bool> {
                    let admission = (|| -> Result<()> {
                        let (_, setup, _) = verified?.ok_or("missing installed artifact")?;
                        let recovery = service
                            .lock()
                            .map_err(|_| "unavailable")?
                            .managed_recovery()?;
                        let pin = handler.pin(&target)?;
                        handler.check_dynamic_target_policy(&target)?;
                        if recovery.grant_generation != pin.grant_generation
                            || recovery.delegation_generation != pin.delegation_generation
                        {
                            return Err("changed start authority generations".into());
                        }
                        handler.admit_target_manifest(&target, &setup)?;
                        let scope = Scope {
                            actor: recovery.scope.actor.clone(),
                            ticket: recovery.scope.ticket.clone(),
                        };
                        let grant = Self::grant("hub.start", &target, recovery.grant_generation);
                        handler.inner.authority.runtime_boundary_operation(
                            handler.inner.config.hub,
                            handler.inner.config.device,
                            &target,
                            &scope,
                            &grant,
                            recovery.delegation_generation,
                            None,
                            Some(&recovery.operation_id),
                            handler.clock_fn(),
                            |proof, recheck| {
                                if recovery.delegation != *proof {
                                    return Err("permission_denied".into());
                                }
                                let mut locked = service.lock().map_err(|_| "unavailable")?;
                                locked.managed_verify_code(&setup)?;
                                locked.managed_recovery()?;
                                handler.require_kill_clear()?;
                                recheck()?;
                                // Restart may only reuse a retained epoch. Never
                                // infer time for an already-running legacy WAL,
                                // even if no adapter dispatch was prepared.
                                if handler.inner.config.profile.is_some() {
                                    locked.policy_clock_mapping()?;
                                }
                                handler.enable_native(&target, &mut locked)?;
                                handler.require_kill_clear()?;
                                recheck()?;
                                Ok(())
                            },
                        )
                    })();
                    if let Err(error) = &admission {
                        // The reason stays local: status reports only the fence.
                        eprintln!("cogletd restart admission refused: {error}");
                        service
                            .lock()
                            .map_err(|_| "unavailable")?
                            .managed_recovery_fault()?;
                        return Ok(false);
                    }
                    Ok(true)
                })
                .await
                .map_err(|_| "recovery task failed")??;
                if !admitted {
                    // In particular, an adapter listener must not manufacture
                    // a new epoch after running recovery refused continuity.
                    continue;
                }
            }
            self.start_adapter(&coglet);
        }
        Ok(())
    }
    pub(super) async fn setup_from_bundle(
        &self,
        bytes: &[u8],
        metadata: &VerifiedRef,
        coglet: &str,
    ) -> Result<Value> {
        if bytes.is_empty() || bytes.len() > 64 * 1024 * 1024 {
            return Err("resource_exhausted".into());
        }
        let mut sink = BundleSink::create(&self.inner.config.quarantine, bytes.len() as u64)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in bytes.chunks(32768) {
            DurableSink::append(&mut sink, chunk)
                .await
                .map_err(|e| e.to_string())?;
        }
        let hash = hex::encode(Sha256::digest(bytes));
        let envelope = sink
            .check_envelope(metadata, &hash, Limits::default().objects)
            .await
            .map_err(|e| e.to_string())?;
        let bundle = envelope
            .validate(&Validator::new(&self.inner.validator), Limits::default())
            .await
            .map_err(validation_text)?;
        setup_from_contents(
            bundle.contents(),
            coglet,
            self.pin(coglet)?.contract_profile,
        )
    }

    #[cfg(test)]
    pub(super) fn peek_identity(&self, coglet: &str) -> Result<Value> {
        // Recovery installs the sole service while retaining the original WAL
        // lock. Identity inspection must not do a separate repair/open cycle.
        if self.original_setup(coglet)?.is_none() {
            return Err("not_installed".into());
        }
        self.share_service(coglet)
            .ok_or("unavailable")?
            .lock()
            .map_err(|_| "unavailable".to_owned())?
            .managed_identity()
            .cloned()
            .ok_or_else(|| "permission_denied".into())
    }

    pub(super) fn verify_install_identity(&self, target: &str, identity: &Value) -> Result<()> {
        if identity["config"]["trusted_extension_catalogs"]
            != self.pin(target)?.catalog_set_identity()
        {
            return Err("installed target catalog set mismatch".into());
        }
        if !self.inner.adapters.is_empty()
            && identity["config"]["grants"] != self.effective_grants(target)?
        {
            return Err("installed target grants mismatch".into());
        }
        if identity.get("initial").is_some_and(Value::is_string) {
            let router = self.inner.config.hub.to_string();
            let patch = coglet_proto::manage_patch::Patch::from_value(identity["patch"].clone())
                .map_err(|_| "invalid installed identity".to_owned())?;
            patch
                .verify(&router, target)
                .map_err(|_| "invalid installed identity".to_owned())?;
            if identity["router"] != router
                || identity["target"] != target
                || patch.value().get("base").is_some()
                || patch.value()["revision"] != identity["initial"]
                || identity["live_commit"] != identity["initial"]
            {
                return Err("invalid installed identity".into());
            }
            return Ok(());
        }
        VerifiedRef::verify(
            &identity["initial"],
            RefKind::Hub,
            &self.inner.config.hub.to_string(),
            target,
        )
        .map(|_| ())
        .map_err(|_| "invalid installed identity".into())
    }

    pub(super) async fn recover_setup(
        &self,
        coglet: &str,
    ) -> Result<Option<(Value, Value, Value)>> {
        let handler = self.clone();
        let target = coglet.to_owned();
        let recovered = tokio::task::spawn_blocking(move || -> Result<_> {
            let Some(root) = handler.original_setup(&target)? else {
                return Ok(None);
            };
            let service = handler.open_service(&target, &root)?;
            let locked = service.lock().map_err(|_| "unavailable")?;
            Ok(Some((
                locked.managed_code_history()?,
                locked
                    .managed_code_ref()
                    .cloned()
                    .ok_or("missing code reference")?,
            )))
        })
        .await
        .map_err(|_| "unavailable")??;
        let Some((history, active)) = recovered else {
            return Ok(None);
        };
        let setup = self.authenticate_code_history(coglet, &history).await?;
        let identity = history["identity"].clone();
        let service = self.share_service(coglet).ok_or("unavailable")?;
        let checked = setup.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let locked = service.lock().map_err(|_| "unavailable")?;
            if locked.managed_code_history()? != history {
                return Err("installed code changed during recovery validation".into());
            }
            locked.managed_verify_code(&checked)
        })
        .await
        .map_err(|_| "unavailable")??;
        Ok(Some((identity, setup, active)))
    }
    /// Original private setup (never the newest pushed ref). Blocking I/O.
    pub(super) fn original_setup(&self, coglet: &str) -> Result<Option<Value>> {
        let mut services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(service) = services.get(coglet).cloned() {
            drop(services);
            let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
            self.check_gateway_policy(coglet, &locked)?;
            let setup = locked.managed_setup().clone();
            self.check_setup_profile(coglet, &setup)?;
            return Ok(Some(setup));
        }
        let path = self.wal(coglet);
        if !path.is_file() {
            return Ok(None);
        }
        let store = DurableStore::open_pending(&path, false)?;
        let state = store.state().ok_or("incomplete original WAL")?;
        if !state["managed"].is_object() {
            return Err("permission_denied: WAL is unmanaged".into());
        }
        // Router/target authentication is part of pending admission, not a
        // later recover_running check after repair and cache publication.
        self.verify_install_identity(coglet, &state["managed"]["identity"])?;
        self.check_setup_profile(coglet, state)?;
        let setup = state
            .pointer("/completed_segments/0/initial_setup")
            .or_else(|| state.pointer("/runtime/initial_setup"))
            .cloned()
            .ok_or("unavailable")?;
        self.check_setup_profile(coglet, &setup)?;
        let mut opened = RuntimeService::from_pending_store(
            &path,
            store,
            &setup,
            QUEUE,
            self.pin(coglet)?.extension_catalog()?,
            self.gateway_policy(coglet)?,
            None,
            &|| Ok(0),
        )?;
        self.bind_installed_entry(coglet, &mut opened)?;
        services.insert(coglet.to_owned(), Arc::new(Mutex::new(opened)));
        Ok(Some(setup))
    }
}
