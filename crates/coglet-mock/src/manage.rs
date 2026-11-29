//! Filesystem-only manage peer, independent of the runtime.
//!
//! Uses real encrypted Session framing, Authority and original-operation SQL
//! custody. This mock owns a stopped installed-state store; it refuses guest
//! execution and start/stop methods. Trusted local log appends and explicitly
//! scoped tail observations are supported. It cannot stand in for a runtime or
//! native engine. Its finite executable policy admits only capability-free ABI
//! 1.0 manifests and engine-independent valid Wasm/provenance; no H-build or guest
//! instantiation is implied. Keep this Authority exclusive to this mock: sharing
//! it with another device implementation would invalidate the absence proof.
mod state;
use coglet_proto::{
    authority::{
        Authority, AuthorityError, Grant, Scope,
        patches::{PatchOperation, PatchPins, PatchStore, StoreError},
    },
    manage_patch::PatchError,
    transport::{ManageError, ManageStream, OperationHandler, RequestContext},
};
use iroh::EndpointId;
use serde_json::{Value, json};
use std::{collections::BTreeMap, future::Future, path::PathBuf, pin::Pin, sync::Arc};

#[derive(Clone)]
pub struct MockPatchConfig {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub quarantine: PathBuf,
    /// Exact (peer grant generation, signed delegation generation) per target.
    pub targets: BTreeMap<String, (u64, u64)>,
}

#[derive(Clone)]
pub struct MockPatchReceiver {
    authority: Authority,
    store: PatchStore,
    state: Arc<state::State>,
    config: MockPatchConfig,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    log_read_paths: BTreeMap<String, Vec<String>>,
}
impl MockPatchReceiver {
    /// Trusted local export provisioning. Empty/missing target scope denies all
    /// tails, including an empty stream. This grants no remote method authority.
    pub fn with_log_read_paths(mut self, paths: BTreeMap<String, Vec<String>>) -> Self {
        self.log_read_paths = paths;
        self
    }
    /// Commit a trusted local mock boundary, not guest execution or a wire write.
    /// The mock remains stopped. File bytes and ordered stream commit together.
    pub fn append_logs(&self, target: &str, appends: &[(String, Vec<u8>)]) -> Result<(), String> {
        if !self.config.targets.contains_key(target) {
            return Err("permission_denied".into());
        }
        self.state.append_logs(target, appends)
    }
    async fn tail(
        &self,
        ctx: RequestContext,
        request: Value,
        mut stream: ManageStream<'_>,
    ) -> Result<Value, ManageError> {
        let target = request["target"]
            .as_str()
            .ok_or(ManageError::Rejected("invalid_argument"))?;
        let pins = self
            .pins(target)
            .ok_or(ManageError::Rejected("permission_denied"))?;
        let scope = request_scope(&request).map_err(ManageError::Rejected)?;
        let paths = self
            .log_read_paths
            .get(target)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let grant = Grant {
            method: "manage.tail_log".into(),
            target: Some(target.into()),
            expires: 0,
            generation: pins.grant_generation,
        };
        let sample = |offset, limit| {
            self.authority
                .runtime_boundary(
                    pins.hub,
                    pins.device,
                    target,
                    &scope,
                    &grant,
                    pins.delegation_generation,
                    None,
                    || (self.clock)(),
                    |_, gate| {
                        gate()?;
                        let result = self.state.sample_logs(target, offset, limit, paths)?;
                        gate()?;
                        Ok(result)
                    },
                )
                .map_err(local_code)
        };
        stream.send_tail_log(ctx.deadline, &sample).await
    }
    /// Open original Authority state and reconcile queued preinstall operations.
    /// Synchronous SQL/verification: call from a blocking worker when embedding.
    /// Recovery failure refuses construction; it never invents a terminal receipt.
    pub fn open(
        authority: Authority,
        config: MockPatchConfig,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self, StoreError> {
        std::fs::create_dir_all(&config.quarantine).map_err(|_| StoreError::Storage)?;
        let receiver = Self {
            store: PatchStore::new(authority.clone())?,
            state: Arc::new(state::State::open(&config).map_err(|_| StoreError::Storage)?),
            authority,
            config,
            clock,
            log_read_paths: BTreeMap::new(),
        };
        for target in receiver.config.targets.keys() {
            let pins = receiver
                .pins(target)
                .ok_or(AuthorityError::PermissionDenied)?;
            let mut cursor = 0;
            loop {
                let pending = receiver
                    .store
                    .pending(receiver.config.hub, target, cursor)?;
                if pending.is_empty() {
                    break;
                }
                for (row, request) in pending {
                    let op = PatchOperation::new(receiver.config.hub, &request)?;
                    receiver.complete(&op, &pins, target)?;
                    cursor = row;
                }
            }
        }
        Ok(receiver)
    }
    fn pins(&self, target: &str) -> Option<PatchPins> {
        let &(grant_generation, delegation_generation) = self.config.targets.get(target)?;
        Some(PatchPins {
            hub: self.config.hub,
            device: self.config.device,
            grant_generation,
            delegation_generation,
        })
    }
    fn pinned(&self, ctx: &RequestContext) -> bool {
        ctx.peer == self.config.hub && ctx.local == self.config.device
    }
    fn complete(
        &self,
        op: &PatchOperation,
        pins: &PatchPins,
        target: &str,
    ) -> Result<Value, StoreError> {
        if self
            .state
            .installed(target)
            .map_err(|_| StoreError::Storage)?
        {
            return self.store.reconcile_installed(
                op,
                pins,
                || (self.clock)(),
                |patch, watermark, gate| {
                    self.state
                        .patch(self.config.hub, op.request(), patch, watermark, gate)
                },
            );
        }
        self.store.complete_preinstall(
            op,
            pins,
            || (self.clock)(),
            || self.state.installed(target).map(|installed| !installed),
            |files| validate_code(target, files),
        )
    }
    fn unary(&self, ctx: &RequestContext, request: &Value) -> Result<Value, &'static str> {
        let target = request["target"].as_str().ok_or("invalid_argument")?;
        let pins = self.pins(target).ok_or("permission_denied")?;
        let scope = request_scope(request)?;
        let method = request["method"].as_str().ok_or("invalid_argument")?;
        let grant = Grant {
            method: method.into(),
            target: Some(target.into()),
            expires: 0,
            generation: pins.grant_generation,
        };
        let result = if method == "hub.status" {
            self.authority.runtime_boundary(
                pins.hub,
                pins.device,
                target,
                &scope,
                &grant,
                pins.delegation_generation,
                None,
                || (self.clock)(),
                |_, gate| {
                    if tokio::time::Instant::now() >= ctx.deadline {
                        return Err("deadline_exceeded".into());
                    }
                    gate()?;
                    let result = self.state.status(target)?;
                    gate()?;
                    Ok(result)
                },
            )
        } else {
            self.authority.runtime_boundary_install_patch(
                pins.hub,
                pins.device,
                target,
                &scope,
                &grant,
                pins.delegation_generation,
                request["params"]["initial"]
                    .as_str()
                    .ok_or("invalid_argument")?,
                request["correlation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?,
                || (self.clock)(),
                |proof, recheck, patch| {
                    let gate = || {
                        if tokio::time::Instant::now() >= ctx.deadline {
                            return Err("deadline_exceeded".into());
                        }
                        recheck()
                    };
                    self.state.install(request, proof, patch, &gate)
                },
            )
        };
        result.map_err(local_code)
    }
    fn receipt(&self, ctx: &RequestContext, request: &Value) -> Result<Value, &'static str> {
        let target = request["target"].as_str().ok_or("invalid_argument")?;
        let pins = self.pins(target).ok_or("permission_denied")?;
        let scope = Scope {
            actor: request["context"]["actor"]
                .as_str()
                .ok_or("permission_denied")?
                .into(),
            ticket: request["context"]["ticket"].as_str().map(str::to_owned),
        };
        let authorize = || -> Result<u64, &'static str> {
            let now = (self.clock)().ok_or("permission_denied")?;
            self.authority
                .authorize_scope(
                    ctx.peer,
                    &scope,
                    &Grant {
                        method: "hub.receipt".into(),
                        target: Some(target.into()),
                        expires: 0,
                        generation: pins.grant_generation,
                    },
                    Some(now),
                )
                .map_err(authority_code)?;
            self.authority
                .authorize_delegation(
                    pins.hub,
                    pins.device,
                    target,
                    "hub.receipt",
                    || Some(now),
                    pins.delegation_generation,
                )
                .map_err(authority_code)?;
            Ok(now)
        };
        let now = authorize()?;
        let receipt = self
            .store
            .receipt_for_scope(
                ctx.peer,
                target,
                request["params"]["operation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?,
                &scope,
                || (self.clock)(),
            )
            .map_err(store_code)?;
        if authorize()? < now {
            return Err("permission_denied");
        }
        if let Some(receipt) = receipt {
            return Ok(receipt);
        }
        let saved = self
            .state
            .receipt(
                target,
                request["params"]["operation_id"]
                    .as_str()
                    .ok_or("invalid_argument")?,
                &scope,
            )
            .map_err(local_code)?;
        let Some((original, receipt)) = saved else {
            return Err("not_found");
        };
        // A reader needs BOTH current receipt and original-method authority.
        authorize()?;
        self.authority
            .runtime_boundary(
                pins.hub,
                pins.device,
                target,
                &scope,
                &Grant {
                    method: original["method"].as_str().ok_or("unavailable")?.into(),
                    target: Some(target.into()),
                    expires: 0,
                    generation: pins.grant_generation,
                },
                pins.delegation_generation,
                None,
                || (self.clock)(),
                |_, gate| {
                    gate()?;
                    Ok(receipt)
                },
            )
            .map_err(local_code)
    }
}

impl OperationHandler for MockPatchReceiver {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            if !self.pinned(&ctx) {
                return fail(&request, "permission_denied");
            }
            if !valid_request(&request) {
                return fail(&request, "invalid_argument");
            }
            if !matches!(
                request["method"].as_str(),
                Some("hub.receipt" | "hub.install" | "hub.status")
            ) {
                return fail(&request, "unavailable");
            }
            let receiver = self.clone();
            let original = request.clone();
            let result = tokio::task::spawn_blocking(move || {
                if tokio::time::Instant::now() >= ctx.deadline {
                    return Err("deadline_exceeded");
                }
                match original["method"].as_str() {
                    Some("hub.receipt") => receiver.receipt(&ctx, &original),
                    _ => receiver.unary(&ctx, &original),
                }
            })
            .await;
            match result {
                Ok(Ok(receipt)) => reply(&request, receipt),
                Ok(Err(code)) => fail(&request, code),
                Err(_) => fail(&request, "unavailable"),
            }
        })
    }
    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            if !self.pinned(&ctx) {
                return Ok(fail(&request, "permission_denied"));
            }
            if !valid_request(&request) {
                return Ok(fail(&request, "invalid_argument"));
            }
            if request["method"] == "manage.tail_log" {
                return self.tail(ctx, request, stream).await;
            }
            if request["method"] != "manage.patch" {
                return Ok(fail(&request, "unavailable"));
            }
            let target = request["target"]
                .as_str()
                .ok_or(ManageError::Rejected("invalid_argument"))?
                .to_owned();
            let pins = self
                .pins(&target)
                .ok_or(ManageError::Rejected("permission_denied"))?;
            let op = PatchOperation::new(ctx.peer, &request)
                .map_err(|e| ManageError::Rejected(store_code(e)))?;
            let authorize = || {
                self.store
                    .precheck(&op, &pins, || (self.clock)())
                    .map_err(|e| coglet_proto::transport::TransportError(store_code(e).into()))
            };
            let patch = stream
                .receive_patch(&self.config.quarantine, &authorize)
                .await?;
            let receiver = self.clone();
            let result = tokio::task::spawn_blocking(move || {
                let live = || {
                    if tokio::time::Instant::now() >= ctx.deadline {
                        Err("unavailable".into())
                    } else {
                        Ok(())
                    }
                };
                let fence = || {
                    live()?;
                    receiver.state.vacant(op.request())
                };
                let admitted = receiver.store.admit_guarded(
                    &op,
                    &patch,
                    &pins,
                    || (receiver.clock)(),
                    fence,
                    live,
                )?;
                // Application authority is independent of the expired RPC after
                // durable admission. Retrying/reopening reconciles the same ID.
                if admitted["state"] == "queued" {
                    receiver.complete(&op, &pins, &target)
                } else {
                    Ok(admitted)
                }
            })
            .await;
            Ok(match result {
                Ok(Ok(receipt)) => reply(&request, receipt),
                Ok(Err(error)) => fail(&request, store_code(error)),
                Err(_) => fail(&request, "unavailable"),
            })
        })
    }
}
fn request_scope(request: &Value) -> Result<Scope, &'static str> {
    Ok(Scope {
        actor: request["context"]["actor"]
            .as_str()
            .ok_or("permission_denied")?
            .into(),
        ticket: request["context"]["ticket"].as_str().map(str::to_owned),
    })
}
fn local_code(error: String) -> &'static str {
    match error.as_str() {
        "conflict" => "conflict",
        "permission_denied" => "permission_denied",
        "invalid_argument" => "invalid_argument",
        "deadline_exceeded" => "deadline_exceeded",
        "not_found" => "not_found",
        _ if error.starts_with("resource_exhausted") => "resource_exhausted",
        _ => "unavailable",
    }
}
fn valid_request(request: &Value) -> bool {
    valid_value("hub-request", request)
}
fn valid_value(rule: &str, value: &Value) -> bool {
    // wire::encode preserves serde_json arbitrary-precision integer semantics;
    // serializing Value directly through ciborium would turn numbers into maps.
    coglet_proto::wire::encode(value).is_ok_and(|bytes| coglet_types::decode(rule, &bytes).is_ok())
}
fn validate_code(target: &str, files: &BTreeMap<String, String>) -> Result<(), PatchError> {
    coglet_proto::manage_code::validate_code(files, 64 * 1024 * 1024)?;
    let manifest = hex::decode(
        files
            .get("manifest.json")
            .ok_or(PatchError::Invalid("manifest"))?,
    )
    .map_err(|_| PatchError::Invalid("manifest"))?;
    let manifest: Value =
        serde_json::from_slice(&manifest).map_err(|_| PatchError::Invalid("manifest"))?;
    if !valid_value("manifest", &manifest) {
        return Err(PatchError::Invalid("manifest"));
    }
    if manifest["id"] != target {
        return Err(PatchError::Invalid("manifest_identity"));
    }
    for field in [
        "subscriptions",
        "required_capabilities",
        "exclusive_outputs",
    ] {
        if manifest[field].as_array().is_none_or(|a| !a.is_empty()) {
            return Err(PatchError::Invalid("manifest_policy"));
        }
    }
    let budgets = &manifest["budgets"];
    let limits = coglet_engine::Limits {
        compute_mode: budgets["compute_mode"]
            .as_str()
            .ok_or(PatchError::Invalid("compute_mode"))?
            .into(),
        compute: budgets["compute"]
            .as_u64()
            .ok_or(PatchError::Invalid("compute"))?,
        memory_pages: u32::try_from(
            budgets["memory_pages"]
                .as_u64()
                .ok_or(PatchError::Invalid("memory_pages"))?,
        )
        .map_err(|_| PatchError::Invalid("memory_pages"))?,
        host_bytes: budgets["host_bytes"]
            .as_u64()
            .ok_or(PatchError::Invalid("host_bytes"))?,
        runtime_bytes: 4 * 64 * 1024 * 1024,
        stack_bytes: 65536,
        deadline: std::time::Instant::now(),
    };
    let wasm =
        hex::decode(&files["bin/step.wasm"]).map_err(|_| PatchError::Invalid("executable"))?;
    coglet_engine::admission::admit(&wasm, &limits)
        .map_err(|_| PatchError::Invalid("executable_abi"))?;
    Ok(())
}
fn authority_code(error: AuthorityError) -> &'static str {
    match error {
        AuthorityError::PermissionDenied => "permission_denied",
        AuthorityError::Unauthenticated => "unauthenticated",
        AuthorityError::InvalidArgument => "invalid_argument",
        AuthorityError::ResourceExhausted => "resource_exhausted",
        AuthorityError::Storage => "unavailable",
    }
}
fn store_code(error: StoreError) -> &'static str {
    match error {
        StoreError::Conflict => "conflict",
        StoreError::Storage => "unavailable",
        StoreError::Authority(e) => authority_code(e),
        StoreError::Patch(e) => e.code(),
    }
}
fn reply(request: &Value, result: Value) -> Value {
    json!({"type":"reply","correlation_id":request["correlation_id"],"result":result})
}
fn fail(request: &Value, code: &str) -> Value {
    json!({"type":"error","correlation_id":request["correlation_id"],"error":{"code":code,"message":code,"retryable":matches!(code,"unavailable"|"resource_exhausted")}})
}
