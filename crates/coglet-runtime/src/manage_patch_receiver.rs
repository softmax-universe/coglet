//! Production filesystem patch receiver. The preinstall path validates actual
//! module, manifest and current-version provenance bytes and commits staging only.
//! Installed activation is deliberately refused until its WAL conversion exists;
//! no legacy Git dispatch or preinstall fallback may mutate an installed target.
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
    fn patch_pins(&self, target: &str) -> Result<PatchPins> {
        let pin = self.pin(target)?;
        Ok(PatchPins {
            hub: self.inner.config.hub,
            device: self.inner.config.device,
            grant_generation: pin.grant_generation,
            delegation_generation: pin.delegation_generation,
        })
    }

    fn verify_patch_code(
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
        admit_manifest(
            &manifest,
            &self.inner.config.catalog,
            &self.inner.config.grants,
        )
        .map_err(|_| PatchError::Invalid("manifest_policy"))?;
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
        coglet_engine::admission::admit(&wasm, &limits)
            .map_err(|_| PatchError::Invalid("executable_abi"))?;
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

    pub(super) fn resume_manage_patches(&self) -> Result<()> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "device recovery requires an active Tokio runtime".to_owned())?;
        let handler = self.clone();
        runtime.spawn_blocking(move || {
            for target in handler.inner.config.targets.keys() {
                let mut cursor = 0;
                loop {
                    let pending = match handler.inner.patches.pending(
                        handler.inner.config.hub,
                        target,
                        cursor,
                    ) {
                        Ok(pending) => pending,
                        Err(error) => {
                            eprintln!("cogletd manage patch inventory: {}", store_text(error));
                            break;
                        }
                    };
                    if pending.is_empty() {
                        break;
                    }
                    for (row, request) in pending {
                        cursor = row;
                        if let Err(error) = handler.complete_manage_preinstall(&request) {
                            eprintln!("cogletd manage patch reconciliation: {error}");
                        }
                    }
                }
            }
        });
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
        let receipt = tokio::task::spawn_blocking(move || -> Result<Value> {
            let admitted = handler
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
                        // Install uses this same Authority writer domain. An installed
                        // target must not be admitted through this staging-only path.
                        if handler.original_setup(&target)?.is_some() {
                            return Err("installed patch boundary not yet converted".into());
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
                .map_err(store_text)?;
            if admitted["state"] == "queued" {
                handler.complete_manage_preinstall(&admitted_request)
            } else {
                Ok(admitted)
            }
        })
        .await
        .map_err(transport)?;
        Ok(match receipt {
            Ok(receipt) => reply(&request, receipt),
            Err(error) => fail(&request, wire(error)),
        })
    }
}
