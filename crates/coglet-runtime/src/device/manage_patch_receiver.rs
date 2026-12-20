//! Production filesystem patch receiver. The preinstall path validates actual
//! module, manifest and current-version provenance bytes and commits staging only.
//! Installed activation uses the original-operation SQL -> coordinator -> WAL cut.
//! No preinstall fallback may mutate an installed target.
use super::*;
use coglet_proto::{
    authority::{
        AuthorityError,
        patches::{PatchOperation, PatchPins, StoreError as PatchStoreError},
    },
    manage_patch::PatchError,
    transport::{ManageError, ManageStream},
};

pub(super) fn store_text(error: PatchStoreError) -> String {
    match error {
        PatchStoreError::Conflict => "conflict",
        PatchStoreError::Storage | PatchStoreError::Authority(AuthorityError::Storage) => {
            "unavailable"
        }
        PatchStoreError::Patch(ref e) => e.code(),
        PatchStoreError::Authority(AuthorityError::PermissionDenied) => "permission_denied",
        PatchStoreError::Authority(AuthorityError::Unauthenticated) => "unauthenticated",
        PatchStoreError::Authority(AuthorityError::ResourceExhausted) => "resource_exhausted",
        PatchStoreError::Authority(AuthorityError::InvalidArgument) => "invalid_argument",
    }
    .into()
}

impl DeviceHandler {
    pub(super) fn sync_code_fence(&self, target: &str) -> Result<()> {
        self.inner
            .patches
            .sync_installed_fence(self.inner.config.hub, target, |pending| {
                if let Some(root) = self.original_setup(target)? {
                    self.open_service(target, &root)?
                        .lock()
                        .map_err(|_| "unavailable")?
                        .fence_code(pending)?;
                }
                Ok(())
            })
            .map_err(manage_patch_receiver::store_text)
    }

    fn patch_pins(&self, target: &str) -> Result<PatchPins> {
        let pin = self.pin(target)?;
        Ok(PatchPins {
            hub: self.inner.config.hub,
            device: self.inner.config.device,
            grant_generation: pin.grant_generation,
            delegation_generation: pin.delegation_generation,
        })
    }

    pub(super) fn verify_patch_code(
        &self,
        target: &str,
        files: &BTreeMap<String, String>,
    ) -> std::result::Result<(), PatchError> {
        coglet_proto::manage_code::validate_code(files, MAX_CODE_BYTES)?;
        let manifest = hex::decode(
            files
                .get("manifest.json")
                .ok_or(PatchError::Invalid("manifest"))?,
        )
        .map_err(|_| PatchError::Invalid("manifest"))?;
        let manifest: Value =
            serde_json::from_slice(&manifest).map_err(|_| PatchError::Invalid("manifest"))?;
        if manifest["id"] != target {
            return Err(PatchError::Invalid("manifest_identity"));
        }
        self.admit_configured_manifest(target, &manifest)
            .map_err(|error| match error {
                crate::admission::ManifestAdmissionError::PermissionDenied(reason) => {
                    PatchError::PermissionDenied(reason)
                }
                crate::admission::ManifestAdmissionError::Invalid(_) => {
                    PatchError::Invalid("manifest_policy")
                }
            })?;
        // Shared engine-independent ABI gate: no instantiation/guest execution
        // and no copies of the required import/export and NaN rules here.
        let budgets = &manifest["budgets"];
        let wasm =
            hex::decode(&files["bin/step.wasm"]).map_err(|_| PatchError::Invalid("executable"))?;
        let limits = coglet_engine::Limits {
            compute_mode: budgets["compute_mode"].as_str().unwrap().into(),
            compute: budgets["compute"].as_u64().unwrap(),
            memory_pages: u32::try_from(budgets["memory_pages"].as_u64().unwrap())
                .map_err(|_| PatchError::Invalid("memory_pages"))?,
            host_bytes: budgets["host_bytes"].as_u64().unwrap(),
            runtime_bytes: 4 * MAX_CODE_BYTES as u32,
            stack_bytes: 65536,
            deadline: std::time::Instant::now(),
        };
        use coglet_engine::admission::{Admission, admit_with};
        #[cfg(feature = "native-engine")]
        if let Some(database) = self.inner.databases.get(target) {
            database
                .verify_code(&wasm)
                .map_err(|_| PatchError::Invalid("database_code_pin"))?;
        }
        let admission = if manifest["version"] == "1.1" {
            Admission::ABI_0_2_DB
        } else if crate::guest_read::selected(&manifest) {
            Admission::ABI_1_2_READ
        } else {
            Admission::ABI_0_1
        };
        admit_with(&wasm, &limits, admission).map_err(|_| PatchError::Invalid("executable_abi"))?;
        Ok(())
    }

    fn complete_manage_preinstall(&self, request: &Value) -> Result<Value> {
        let target = request["target"].as_str().ok_or("invalid_argument")?;
        let op = PatchOperation::new(self.inner.config.hub, request).map_err(store_text)?;
        let pins = self.patch_pins(target)?;
        self.inner
            .patches
            .complete_preinstall(
                &op,
                &pins,
                self.clock_fn(),
                || self.original_setup(target).map(|s| s.is_none()),
                |files| self.verify_patch_code(target, files),
            )
            .map_err(store_text)
    }

    fn complete_manage_patch(&self, request: &Value) -> Result<Value> {
        use crate::execution::CodeRevision;
        let target = request["target"].as_str().ok_or("invalid_argument")?;
        self.check_dynamic_target_policy(target)?;
        if self.original_setup(target)?.is_none() {
            return self.complete_manage_preinstall(request);
        }
        let op = PatchOperation::new(self.inner.config.hub, request).map_err(store_text)?;
        let pins = self.patch_pins(target)?;
        self.inner
            .patches
            .reconcile_installed(&op, &pins, self.clock_fn(), |patch, watermark, gate| {
                let root = self
                    .original_setup(target)?
                    .ok_or("unavailable: installed runtime disappeared")?;
                let service = self.open_service(target, &root)?;
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                let id = request["correlation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?
                    .to_owned();
                let scope = receipt_scope(request);
                if locked.managed_push_conflicts(&id, op.intent(), &scope) {
                    return Err("conflict: patch operation custody differs".into());
                }
                // A confirmed WAL outcome is recovered before fresh grants, code
                // preparation, module validation or output-lease changes.
                if let Some(receipt) = locked.managed_operation_receipt(&id, op.intent())? {
                    return Ok(receipt);
                }
                let generation_ok = locked
                    .managed_identity()
                    .and_then(|i| i.pointer("/delegation/statement/generation"))
                    .and_then(Value::as_u64)
                    == Some(pins.delegation_generation);
                let fresh = || {
                    let now = gate()?;
                    if !generation_ok {
                        return Err("permission_denied".into());
                    }
                    Ok(now)
                };
                let prepared = (|| -> Result<Value> {
                    fresh()?;
                    let (files, tree, generation) = locked.managed_patch_basis()?;
                    let candidate = patch
                        .prepare(
                            &pins.hub.to_string(),
                            target,
                            &files,
                            Some(&tree),
                            watermark.max(generation),
                            |files| self.verify_patch_code(target, files),
                        )
                        .map_err(|e| format!("{}: {}", e.code(), e.reason()))?;
                    let manifest: Value = serde_json::from_slice(
                        &hex::decode(&candidate.files()["manifest.json"])
                            .map_err(|_| "invalid_argument")?,
                    )
                    .map_err(|_| "invalid_argument")?;
                    let code: BTreeMap<_, _> = candidate
                        .files()
                        .iter()
                        .map(|(p, b)| (format!("/code/{p}"), b.clone()))
                        .collect();
                    Ok(stamp_setup_profile(
                        json!({"manifest":manifest,"initial_files":code}),
                        self.pin(target)?.contract_profile,
                    ))
                })();
                let (setup, error) = match prepared {
                    Ok(setup) => (setup, None),
                    Err(error)
                        if matches!(
                            error.split(": ").next(),
                            Some("permission_denied" | "conflict" | "invalid_argument")
                        ) =>
                    {
                        (Value::Null, Some(error))
                    }
                    Err(error) => return Err(error),
                };
                let revision = CodeRevision::from_patch(
                    setup,
                    patch.value().clone(),
                    pins.hub.to_string(),
                    id,
                    op.intent().into(),
                    scope,
                );
                if let Some(error) = error {
                    return locked.complete_code_revision(&revision, &|| Err(error.clone()));
                }
                if let Some(output) = self.output_gate(target) {
                    output.revoke()?;
                }
                locked.complete_code_revision(&revision, &fresh)
            })
            .map_err(store_text)
    }

    pub(super) fn drain_manage_patches(&self, target: &str) -> Result<()> {
        if self.check_dynamic_target_policy(target).is_err() {
            return Ok(());
        }
        self.sync_code_fence(target)?;
        let mut cursor = 0;
        loop {
            let pending = self
                .inner
                .patches
                .pending(self.inner.config.hub, target, cursor)
                .map_err(store_text)?;
            if pending.is_empty() {
                break;
            }
            for (row, request) in pending {
                cursor = row;
                if let Err(error) = self.complete_manage_patch(&request) {
                    eprintln!("cogletd manage patch reconciliation: {error}");
                }
            }
        }
        self.sync_code_fence(target)
    }

    pub(super) fn spawn_patch_recovery_task(
        &self,
        target: String,
        notify: Arc<tokio::sync::Notify>,
    ) -> Result<()> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "device recovery requires an active Tokio runtime".to_owned())?;
        let weak = Arc::downgrade(&self.inner);
        runtime.spawn(async move {
            let mut delay = std::time::Duration::from_millis(100);
            loop {
                let notified = notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = target.clone();
                let result = tokio::task::spawn_blocking(move || -> Result<bool> {
                    let handler = DeviceHandler { inner };
                    handler.drain_manage_patches(&target)?;
                    Ok(!handler
                        .inner
                        .patches
                        .pending(handler.inner.config.hub, &target, 0)
                        .map_err(store_text)?
                        .is_empty())
                })
                .await;
                let pending = match result {
                    Ok(Ok(pending)) => pending,
                    Ok(Err(error)) => {
                        eprintln!("cogletd manage patch recovery: {error}");
                        true
                    }
                    Err(error) => {
                        eprintln!("cogletd manage patch recovery task: {error}");
                        true
                    }
                };
                if pending {
                    tokio::select! { _ = &mut notified => {}, _ = tokio::time::sleep(delay) => {} }
                    delay = (delay * 2).min(std::time::Duration::from_secs(5));
                } else {
                    delay = std::time::Duration::from_millis(100);
                    notified.await;
                }
            }
        });
        Ok(())
    }

    pub(super) fn resume_manage_patches(&self) -> Result<()> {
        let entries: Vec<(String, Arc<tokio::sync::Notify>)> = self
            .inner
            .patch_recovery
            .lock()
            .map_err(|_| "unavailable")?
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (target, notify) in entries {
            self.spawn_patch_recovery_task(target, notify)?;
        }
        Ok(())
    }

    pub(super) async fn receive_manage_patch(
        &self,
        context: RequestContext,
        request: Value,
        mut stream: ManageStream<'_>,
    ) -> std::result::Result<Value, ManageError> {
        if request["method"] != "manage.patch" {
            return Ok(fail(&request, "permission_denied"));
        }
        if let Err(code) = self.pinned_peer(&context) {
            return Ok(fail(&request, code));
        }
        let Some(target) = request["target"].as_str().map(str::to_owned) else {
            return Ok(fail(&request, "invalid_argument"));
        };
        if self.check_dynamic_target_policy(&target).is_err() {
            return Ok(fail(&request, "permission_denied"));
        }
        let pins = match self.patch_pins(&target) {
            Ok(pins) => pins,
            Err(_) => return Ok(fail(&request, "permission_denied")),
        };
        let op = match PatchOperation::new(context.peer, &request) {
            Ok(op) => op,
            Err(e) => return Ok(fail(&request, &store_text(e))),
        };
        let authorize = || {
            self.inner
                .patches
                .precheck(&op, &pins, self.clock_fn())
                .map_err(|e| transport(store_text(e)))
        };
        let patch = stream
            .receive_patch(&self.inner.config.quarantine, &authorize)
            .await?;
        let handler = self.clone();
        let admitted_request = request.clone();
        let recovery_notify = self.patch_notify(&target);
        let panic_notify = recovery_notify.clone();
        let receipt = tokio::task::spawn_blocking(move || -> Result<Value> {
            // A dropped RPC waiter cannot observe JoinError; retain a panic
            // wake inside the actual blocking admission/application task.
            struct PanicWake(Option<Arc<tokio::sync::Notify>>);
            impl Drop for PanicWake {
                fn drop(&mut self) {
                    if std::thread::panicking()
                        && let Some(notify) = &self.0
                    {
                        notify.notify_one();
                    }
                }
            }
            let _panic_wake = PanicWake(panic_notify);
            let admission = handler
                .inner
                .patches
                .admit_guarded(
                    &op,
                    &patch,
                    &pins,
                    handler.clock_fn(),
                    || {
                        if tokio::time::Instant::now() >= context.deadline {
                            return Err("unavailable".into());
                        }
                        if let Some(root) = handler.original_setup(&target)? {
                            let service = handler.open_service(&target, &root)?;
                            let mut locked = service.lock().map_err(|_| "unavailable")?;
                            if locked.managed_push_conflicts(
                                admitted_request["correlation_id"]
                                    .as_str()
                                    .ok_or("invalid_argument")?,
                                op.intent(),
                                &receipt_scope(&admitted_request),
                            ) {
                                return Err("conflict".into());
                            }
                            // Durable before queued SQL COMMIT: no next guest can
                            // pin old code during verification or lost-reply recovery.
                            locked.fence_new_code(
                                admitted_request["correlation_id"].as_str().unwrap(),
                            )?;
                        }
                        if tokio::time::Instant::now() >= context.deadline {
                            return Err("unavailable".into());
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
                .map_err(store_text);
            // A rolled-back admission can have left a conservative WAL fence.
            // Synchronize only under SQL custody, never blindly clear it.
            let admitted = match admission {
                Ok(admitted) => admitted,
                Err(error) => {
                    handler.sync_code_fence(&target)?;
                    return Err(error);
                }
            };
            let result = if admitted["state"] == "queued" {
                handler.complete_manage_patch(&admitted_request)
            } else {
                Ok(admitted)
            };
            let synchronized = handler.sync_code_fence(&target);
            if (result.is_err() || synchronized.is_err())
                && let Some(notify) = handler.patch_notify(&target)
            {
                notify.notify_one();
            }
            synchronized?;
            result
        })
        .await
        .map_err(|error| {
            if let Some(notify) = recovery_notify {
                notify.notify_one();
            }
            transport(error)
        })?;
        Ok(match receipt {
            Ok(receipt) => reply(&request, receipt),
            Err(error) => fail(&request, wire(error)),
        })
    }
}
