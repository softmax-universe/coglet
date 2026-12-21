//! Trusted host-side Builder, Gate Runner, and Provisioner bridging Factory's
//! durable `factory.spawn_proposal` outbox to live `coglet-hub` (`coglet.register`,
//! `coglet.provision`) and live `cogletd` (`manage.patch` -> `hub.install` ->
//! `hub.start`) without restarting either daemon (ADR-0054 slice 2).
#![cfg(unix)]
mod io;
use crate::{Error, Result};
use coglet_engine::admission::{Admission, admit_with};
use coglet_proto::{provision, signing, transport::Session};
use ed25519_dalek::SigningKey;
pub use io::decode_proposal_from_cbor_hex;
use io::{
    build_code_files, build_manifest, call_operator_sock, claim_pending_proposals,
    mark_outbox_state, sign_root_patch,
};
use iroh::SecretKey;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

pub const OUTBOX_KIND: &str = "factory.spawn_proposal";
const MAX_WASM_BYTES: usize = 64 * 1024;
const MAX_WAT_BYTES: usize = 16 * 1024;
const MAX_OUTBOX_HEX: usize = 65_536 * 2;
const MAX_MEMORY_PAGES: u32 = 65_536;
const MAX_REASON_BYTES: usize = 1024;
const MAX_BATCH: usize = 16;
const SMOKE_TIMEOUT: Duration = Duration::from_secs(10);
const OPERATOR_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnBudgets {
    pub compute: u64,
    pub memory_pages: u32,
    pub wall_time_us: u64,
    pub max_events: u32,
    pub host_bytes: u64,
}

/// Decoded inert proposal emitted by Factory into its `outbox` table.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnProposal {
    pub owner: String,
    pub ticket: String,
    pub device: String,
    pub name: String,
    pub goal: String,
    pub source_wat: String,
    pub operations: Vec<String>,
    pub resources: Vec<String>,
    pub methods: Vec<String>,
    pub budgets: SpawnBudgets,
    pub expires_at: u64,
}

/// Closed terminal outcome formatted for Factory's `factory.spawn_result` inbox event.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnOutcome {
    pub owner: String,
    pub ticket: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coglet_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl SpawnOutcome {
    pub fn running(owner: String, ticket: String, coglet_id: String, revision: String) -> Self {
        Self {
            owner,
            ticket,
            status: "running".into(),
            coglet_id: Some(coglet_id),
            revision: Some(revision),
            reason: None,
        }
    }

    pub fn failed(owner: String, ticket: String, reason: impl Into<String>) -> Self {
        Self {
            owner,
            ticket,
            status: "failed".into(),
            coglet_id: None,
            revision: None,
            reason: Some(sanitize_reason(&reason.into())),
        }
    }
}

/// Sanitize and bound failure reasons so every `SpawnOutcome` conforms to
/// Factory's single-line non-control `is_text(reason, 1024)` inbox contract.
fn sanitize_reason(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || ch.is_whitespace() {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space {
                if out.len() + 1 > MAX_REASON_BYTES {
                    break;
                }
                out.push(' ');
                prev_space = true;
            }
        } else {
            if out.len() + mapped.len_utf8() > MAX_REASON_BYTES {
                break;
            }
            out.push(mapped);
            prev_space = false;
        }
    }
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        "failed".into()
    } else {
        trimmed.to_owned()
    }
}

/// Sandbox smoke-test gate invoked on compiled Wasm before any key is minted
/// or any hub/device mutation occurs.
pub trait SmokeTester: Send + Sync {
    fn verify_wasm(&self, wasm: &[u8], manifest: &Value) -> std::result::Result<(), String>;
}

/// Default gate enforcing engine-independent ABI 0.1 validation only.
/// Production deployments should supply a WAMR-backed `SmokeTester` that also
/// instantiates and executes a probe step inside a sandboxed runtime.
pub struct AbiOnlyTester;

impl SmokeTester for AbiOnlyTester {
    fn verify_wasm(&self, wasm: &[u8], manifest: &Value) -> std::result::Result<(), String> {
        let budgets = &manifest["budgets"];
        let limits = coglet_engine::Limits {
            compute_mode: budgets["compute_mode"]
                .as_str()
                .ok_or("missing compute_mode")?
                .into(),
            compute: budgets["compute"].as_u64().ok_or("missing compute")?,
            memory_pages: u32::try_from(
                budgets["memory_pages"]
                    .as_u64()
                    .ok_or("missing memory_pages")?,
            )
            .map_err(|_| "invalid memory_pages")?,
            host_bytes: budgets["host_bytes"].as_u64().ok_or("missing host_bytes")?,
            runtime_bytes: 1_048_576,
            stack_bytes: 65536,
            deadline: Instant::now() + std::time::Duration::from_secs(5),
        };
        admit_with(wasm, &limits, Admission::ABI_0_1).map_err(|e| format!("abi_rejected: {e}"))
    }
}

/// Explicit operator approval hook invoked when a spawn proposal requests
/// capabilities outside the auto-admit ceiling (or `require_approval` is true).
pub trait ApprovalGate: Send + Sync {
    fn approve(&self, proposal: &SpawnProposal) -> bool;
}

/// Operator-pinned policy for the host-side `SpawnProvisioner`.
pub struct ProvisionerPolicy {
    pub hub_state_dir: PathBuf,
    pub hub_key: SecretKey,
    pub actor: String,
    pub compute_mode: String,
    pub allowed_devices: BTreeSet<String>,
    pub allowed_methods: BTreeSet<String>,
    pub allowed_operations: BTreeSet<String>,
    pub allowed_resources: BTreeSet<String>,
    pub approved_operations: BTreeSet<String>,
    pub approved_resources: BTreeSet<String>,
    pub require_approval: bool,
    pub max_budgets: SpawnBudgets,
    pub grant_ttl_secs: u64,
    pub approval_key: Option<SigningKey>,
}

fn private_kind(kind: &str) -> bool {
    [
        "speech.",
        "mail.",
        "health.",
        "location.",
        "person.",
        "media.",
        "people.",
        "messaging.",
    ]
    .iter()
    .any(|prefix| kind.starts_with(prefix))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn is_cap_name(s: &str) -> bool {
    coglet_types::validate("capability-name", &coglet_types::Value::Text(s.to_owned())).is_ok()
}

fn is_hub_method(s: &str) -> bool {
    coglet_types::validate("hub-method", &coglet_types::Value::Text(s.to_owned())).is_ok()
}

fn is_source_id(s: &str) -> bool {
    coglet_types::validate("source-id", &coglet_types::Value::Text(s.to_owned())).is_ok()
}

fn check_unique_caps(list: &[String], max: usize) -> bool {
    if list.len() > max {
        return false;
    }
    let mut seen = BTreeSet::new();
    list.iter()
        .all(|item| is_cap_name(item) && seen.insert(item.as_str()))
}

fn deterministic_op_id(owner: &str, ticket: &str, stage: &str) -> String {
    let encoded = serde_json::to_vec(&("spawn-provisioner/v1", owner, ticket, stage))
        .expect("tuple serialization");
    let bytes = Sha256::digest(&encoded);
    hex::encode(&bytes[..16])
}

impl ProvisionerPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.allowed_devices.is_empty()
            || self.allowed_methods.is_empty()
            || self.allowed_methods.len() > 17
            || self.allowed_operations.len() > 64
            || self.allowed_resources.len() > 32
            || self.approved_operations.len() > 64
            || self.approved_resources.len() > 32
            || !is_source_id(&self.actor)
            || self.grant_ttl_secs == 0
            || self.grant_ttl_secs > 86_400
            || self.compute_mode.is_empty()
            || self.max_budgets.compute == 0
            || self.max_budgets.memory_pages == 0
            || self.max_budgets.memory_pages > MAX_MEMORY_PAGES
            || self.max_budgets.wall_time_us == 0
            || self.max_budgets.max_events == 0
            || self.max_budgets.host_bytes == 0
        {
            return Err(Error::Invalid);
        }
        for d in &self.allowed_devices {
            if d.parse::<iroh::EndpointId>().is_err() {
                return Err(Error::Invalid);
            }
        }
        for m in &self.allowed_methods {
            if !is_hub_method(m) || provision::forbidden_delegation_method(m) {
                return Err(Error::Invalid);
            }
        }
        if self
            .allowed_operations
            .iter()
            .chain(self.approved_operations.iter())
            .chain(self.allowed_resources.iter())
            .chain(self.approved_resources.iter())
            .any(|cap| !is_cap_name(cap))
        {
            return Err(Error::Invalid);
        }
        if self.allowed_operations.iter().any(|op| private_kind(op)) {
            return Err(Error::Invalid);
        }
        if (self.require_approval
            || !self.approved_operations.is_empty()
            || !self.approved_resources.is_empty())
            && self.approval_key.is_none()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn auto_admits(&self, operations: &[String], resources: &[String]) -> bool {
        !self.require_approval
            && operations
                .iter()
                .all(|op| !private_kind(op) && self.allowed_operations.contains(op))
            && resources
                .iter()
                .all(|res| self.allowed_resources.contains(res))
    }

    fn approved_ceiling_covers(&self, operations: &[String], resources: &[String]) -> bool {
        operations
            .iter()
            .all(|op| self.allowed_operations.contains(op) || self.approved_operations.contains(op))
            && resources.iter().all(|res| {
                self.allowed_resources.contains(res) || self.approved_resources.contains(res)
            })
    }

    fn budgets_within_ceiling(&self, b: &SpawnBudgets) -> bool {
        b.compute > 0
            && b.compute <= self.max_budgets.compute
            && b.memory_pages > 0
            && b.memory_pages <= self.max_budgets.memory_pages
            && b.wall_time_us > 0
            && b.wall_time_us <= self.max_budgets.wall_time_us
            && b.max_events > 0
            && b.max_events <= self.max_budgets.max_events
            && b.host_bytes > 0
            && b.host_bytes <= self.max_budgets.host_bytes
    }
}

pub struct SpawnProvisioner {
    policy: ProvisionerPolicy,
    smoke_tester: Arc<dyn SmokeTester>,
    approval_gate: Option<Arc<dyn ApprovalGate>>,
}

impl SpawnProvisioner {
    pub fn new(
        policy: ProvisionerPolicy,
        smoke_tester: Arc<dyn SmokeTester>,
        approval_gate: Option<Arc<dyn ApprovalGate>>,
    ) -> Result<Self> {
        policy.validate()?;
        if policy.approval_key.is_some() && approval_gate.is_none() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            policy,
            smoke_tester,
            approval_gate,
        })
    }

    /// Claim and process up to `MAX_BATCH` pending `factory.spawn_proposal` rows
    /// from Factory's durable SQLite `outbox` table.
    pub async fn process_outbox_once(
        &self,
        factory_db: &mut rusqlite::Connection,
        sessions: &BTreeMap<String, Session>,
        now: u64,
    ) -> Result<Vec<SpawnOutcome>> {
        let claimed = claim_pending_proposals(factory_db)?;
        let mut outcomes = Vec::with_capacity(claimed.len());
        for (intent_id, version, payload_hex) in claimed {
            let proposal = match decode_proposal_from_cbor_hex(&payload_hex) {
                Ok(p) => p,
                Err(_) => {
                    mark_outbox_state(factory_db, &intent_id, version, "failed")?;
                    continue;
                }
            };
            match self.provision_step(&proposal, sessions, now).await {
                ProvisionStep::Terminal(outcome) => {
                    let next_state = if outcome.status == "running" {
                        "succeeded"
                    } else {
                        "failed"
                    };
                    mark_outbox_state(factory_db, &intent_id, version, next_state)?;
                    outcomes.push(outcome);
                }
                ProvisionStep::RetryLater => {
                    // No hub/device mutation occurred; return to pending for later retry.
                    mark_outbox_state(factory_db, &intent_id, version, "pending")?;
                }
                ProvisionStep::Uncertain => {
                    // Preserve uncertainty after mutation so retry never mints a second key.
                    mark_outbox_state(factory_db, &intent_id, version, "uncertain")?;
                }
            }
        }
        Ok(outcomes)
    }

    /// End-to-end compile -> ABI/smoke-test -> mint key -> live `coglet.register`
    /// -> live `coglet.provision` -> `manage.patch` -> `hub.install` -> `hub.start`
    /// -> `hub.status == "running"`.
    pub async fn provision_proposal(
        &self,
        proposal: &SpawnProposal,
        sessions: &BTreeMap<String, Session>,
        now: u64,
    ) -> Result<SpawnOutcome> {
        match self.provision_step(proposal, sessions, now).await {
            ProvisionStep::Terminal(outcome) => Ok(outcome),
            ProvisionStep::RetryLater | ProvisionStep::Uncertain => Err(Error::Unavailable),
        }
    }

    async fn provision_step(
        &self,
        proposal: &SpawnProposal,
        sessions: &BTreeMap<String, Session>,
        now: u64,
    ) -> ProvisionStep {
        let fail = |reason: &str| {
            ProvisionStep::Terminal(SpawnOutcome::failed(
                proposal.owner.clone(),
                proposal.ticket.clone(),
                reason,
            ))
        };

        // 1. Structural, policy, deadline, capability, and budget checks BEFORE compilation or key minting.
        if !is_text(&proposal.owner, 256)
            || !is_hex(&proposal.ticket, 32)
            || !is_slug(&proposal.name)
            || !is_text(&proposal.goal, 1024)
        {
            return fail("invalid_proposal");
        }
        if now >= proposal.expires_at {
            return fail("deadline_exceeded");
        }
        if proposal.source_wat.trim().is_empty() || proposal.source_wat.len() > MAX_WAT_BYTES {
            return fail("invalid_source");
        }
        if !self.policy.allowed_devices.contains(&proposal.device) {
            return fail("device_not_allowed");
        }
        if proposal.budgets.memory_pages > MAX_MEMORY_PAGES
            || !self.policy.budgets_within_ceiling(&proposal.budgets)
        {
            return fail("budget_exceeded");
        }
        if !check_unique_caps(&proposal.operations, 64)
            || !check_unique_caps(&proposal.resources, 32)
        {
            return fail("invalid_capabilities");
        }
        let mut seen_methods = BTreeSet::new();
        if proposal.methods.is_empty()
            || proposal.methods.len() > 17
            || proposal.methods.iter().any(|m| {
                !is_hub_method(m)
                    || provision::forbidden_delegation_method(m)
                    || !self.policy.allowed_methods.contains(m)
                    || !seen_methods.insert(m.as_str())
            })
        {
            return fail("method_not_allowed");
        }
        // Lifecycle methods required to install, start, and verify the new coglet.
        for required in ["manage.patch", "hub.install", "hub.start", "hub.status"] {
            if !seen_methods.contains(required) {
                return fail("missing_lifecycle_methods");
            }
        }

        let needs_approval = !self
            .policy
            .auto_admits(&proposal.operations, &proposal.resources);
        if needs_approval {
            if !self
                .policy
                .approved_ceiling_covers(&proposal.operations, &proposal.resources)
            {
                return fail("capability_not_allowed");
            }
            let Some(gate) = &self.approval_gate else {
                return fail("approval_required");
            };
            if !gate.approve(proposal) {
                return fail("approval_denied");
            }
        }

        // Check device connectivity BEFORE compilation/key-minting so an offline
        // device returns to `pending` rather than wedging in `uncertain`.
        let Some(session) = sessions.get(&proposal.device) else {
            return ProvisionStep::RetryLater;
        };
        if session.selected_version() != Some(provision::VERSION) {
            return fail("unsupported_version");
        }

        // 2. Compile WAT -> Wasm and run ABI + SmokeTester in a bounded blocking worker.
        let wat_src = proposal.source_wat.clone();
        let probe_manifest = build_manifest(
            &format!("coglet:{}", "00".repeat(32)),
            proposal,
            &self.policy.compute_mode,
        );
        let tester = self.smoke_tester.clone();
        let compile_join = tokio::time::timeout(
            SMOKE_TIMEOUT,
            tokio::task::spawn_blocking(move || -> std::result::Result<Vec<u8>, String> {
                let wasm = wat::parse_str(&wat_src).map_err(|e| format!("compile_failed: {e}"))?;
                if wasm.is_empty() || wasm.len() > MAX_WASM_BYTES {
                    return Err("compile_failed: wasm_size_exceeded".into());
                }
                // Always run static ABI admission first, then the caller's SmokeTester.
                AbiOnlyTester.verify_wasm(&wasm, &probe_manifest)?;
                tester.verify_wasm(&wasm, &probe_manifest)?;
                Ok(wasm)
            }),
        )
        .await;
        let wasm = match compile_join {
            Ok(Ok(Ok(w))) => w,
            Ok(Ok(Err(reason))) => return fail(&reason),
            Ok(Err(_)) => return ProvisionStep::RetryLater,
            Err(_) => return fail("smoke_timeout"),
        };

        // 3. Mint fresh Coglet Z identity (private key never leaves this host function).
        let coglet_key = SecretKey::generate();
        let coglet_id = format!("coglet:{}", coglet_key.public());
        let hub_id = self.policy.hub_key.public().to_string();
        let expires = now
            .saturating_add(self.policy.grant_ttl_secs)
            .min(proposal.expires_at);
        if expires <= now {
            return fail("deadline_exceeded");
        }

        let delegation_statement = json!({
            "purpose": "delegation",
            "hub": hub_id,
            "device": proposal.device,
            "coglet": coglet_id,
            "generation": 1,
            "expires": expires,
            "methods": proposal.methods,
        });
        let Ok(del_preimage) = signing::preimage("delegation", &delegation_statement) else {
            return fail("delegation_sign_failed");
        };
        let del_sig = coglet_key.sign(&del_preimage);
        let delegation = json!({
            "statement": delegation_statement,
            "signer": coglet_key.public().to_string(),
            "signature": hex::encode(del_sig.to_bytes()),
        });

        let approval = if needs_approval {
            let Some(key) = self.policy.approval_key.as_ref() else {
                return fail("approval_required");
            };
            let Ok(proof) = provision::sign_approval(
                key,
                &hub_id,
                &proposal.device,
                &coglet_id,
                1,
                1,
                &proposal.operations,
                &proposal.resources,
                expires,
            ) else {
                return fail("approval_sign_failed");
            };
            Some(proof)
        } else {
            None
        };

        // Build manifest, provenance, and hub-signed root manage.patch.
        let manifest = build_manifest(&coglet_id, proposal, &self.policy.compute_mode);
        let Ok(files) = build_code_files(&wasm, &manifest) else {
            return fail("manifest_build_failed");
        };
        let Ok((revision, patch_bytes)) = sign_root_patch(&self.policy.hub_key, &coglet_id, &files)
        else {
            return fail("patch_sign_failed");
        };

        // 4. Live coglet.register and coglet.provision over operator.sock.
        let mut reg_params = json!({
            "device": proposal.device,
            "coglet": coglet_id,
            "grant_generation": 1,
            "delegation": delegation,
            "operations": proposal.operations,
            "resources": proposal.resources,
            "events": [],
            "actions": [],
            "expires_unix_s": expires,
        });
        if let Some(ref proof) = approval {
            reg_params["approval"] = proof.clone();
        }
        if let Some(step) = self
            .operator_apply(
                proposal,
                "register",
                "coglet.register",
                reg_params,
                "register_failed",
            )
            .await
        {
            return step;
        }
        if let Some(step) = self
            .operator_apply(
                proposal,
                "provision",
                "coglet.provision",
                json!({"device": proposal.device, "target": coglet_id}),
                "provision_failed",
            )
            .await
        {
            return step;
        }

        // 5. Live manage.patch -> hub.install -> hub.start -> hub.status on cogletd.
        let patch_id = deterministic_op_id(&proposal.owner, &proposal.ticket, "patch");
        let Ok(patch_reply) = session
            .patch(
                json!({
                    "method": "manage.patch",
                    "target": coglet_id,
                    "correlation_id": patch_id,
                    "timeout_ms": 10000,
                    "context": {"actor": self.policy.actor},
                    "params": {
                        "size": patch_bytes.len(),
                        "sha256": sha256_hex(&patch_bytes),
                    }
                }),
                &mut std::io::Cursor::new(patch_bytes.as_slice()),
            )
            .await
        else {
            return ProvisionStep::Uncertain;
        };
        if let Some(step) = map_rpc(
            session_applied_outcome(&patch_reply, "patch_failed"),
            proposal,
        ) {
            return step;
        }
        if let Some(step) = self
            .session_apply(
                session,
                proposal,
                &coglet_id,
                "install",
                "hub.install",
                json!({"initial": revision, "delegation": delegation}),
                "install_failed",
            )
            .await
        {
            return step;
        }
        if let Some(step) = self
            .session_apply(
                session,
                proposal,
                &coglet_id,
                "start",
                "hub.start",
                json!({}),
                "start_failed",
            )
            .await
        {
            return step;
        }
        let status_id = deterministic_op_id(&proposal.owner, &proposal.ticket, "status");
        let Ok(status_reply) = session
            .request(json!({
                "method": "hub.status",
                "target": coglet_id,
                "correlation_id": status_id,
                "timeout_ms": 5000,
                "context": {"actor": self.policy.actor},
                "params": {}
            }))
            .await
        else {
            return ProvisionStep::Uncertain;
        };
        if status_reply["type"] == "error" && status_reply["error"]["retryable"] == json!(true) {
            return ProvisionStep::Uncertain;
        }
        if status_reply["type"] != "reply"
            || status_reply["result"]["state"] != "running"
            || status_reply["result"]["live_tree"] != revision
        {
            return fail("status_not_running");
        }

        ProvisionStep::Terminal(SpawnOutcome::running(
            proposal.owner.clone(),
            proposal.ticket.clone(),
            coglet_id,
            revision,
        ))
    }

    async fn operator_apply(
        &self,
        proposal: &SpawnProposal,
        stage: &str,
        op: &str,
        params: Value,
        prefix: &str,
    ) -> Option<ProvisionStep> {
        let op_id = deterministic_op_id(&proposal.owner, &proposal.ticket, stage);
        let Ok(reply) = call_operator_sock(
            &self.policy.hub_state_dir,
            &json!({
                "version": "local-1",
                "operation_id": op_id,
                "op": op,
                "timeout_ms": 10000,
                "params": params,
            }),
        )
        .await
        else {
            return Some(ProvisionStep::Uncertain);
        };
        map_rpc(operator_outcome(&reply, prefix), proposal)
    }

    #[allow(clippy::too_many_arguments)]
    async fn session_apply(
        &self,
        session: &Session,
        proposal: &SpawnProposal,
        coglet_id: &str,
        stage: &str,
        method: &str,
        params: Value,
        prefix: &str,
    ) -> Option<ProvisionStep> {
        let cid = deterministic_op_id(&proposal.owner, &proposal.ticket, stage);
        let Ok(reply) = session
            .request(json!({
                "method": method,
                "target": coglet_id,
                "correlation_id": cid,
                "timeout_ms": 10000,
                "context": {"actor": self.policy.actor},
                "params": params,
            }))
            .await
        else {
            return Some(ProvisionStep::Uncertain);
        };
        map_rpc(session_applied_outcome(&reply, prefix), proposal)
    }
}

fn map_rpc(outcome: RpcOutcome, proposal: &SpawnProposal) -> Option<ProvisionStep> {
    match outcome {
        RpcOutcome::Applied => None,
        RpcOutcome::Failed(reason) => Some(ProvisionStep::Terminal(SpawnOutcome::failed(
            proposal.owner.clone(),
            proposal.ticket.clone(),
            reason,
        ))),
        RpcOutcome::Uncertain => Some(ProvisionStep::Uncertain),
    }
}

enum ProvisionStep {
    Terminal(SpawnOutcome),
    RetryLater,
    Uncertain,
}

enum RpcOutcome {
    Applied,
    Failed(String),
    Uncertain,
}

fn operator_outcome(reply: &Value, prefix: &str) -> RpcOutcome {
    match reply["receipt"]["state"].as_str() {
        Some("applied") => RpcOutcome::Applied,
        Some("failed") => {
            let code = reply["receipt"]["error"]["code"].as_str().unwrap_or(prefix);
            RpcOutcome::Failed(format!("{prefix}:{code}"))
        }
        Some("queued") => RpcOutcome::Uncertain,
        None if reply["ok"] == json!(false) => {
            let retryable = reply["error"]["retryable"] == json!(true);
            if retryable {
                RpcOutcome::Uncertain
            } else {
                let code = reply["error"]["code"].as_str().unwrap_or(prefix);
                RpcOutcome::Failed(format!("{prefix}:{code}"))
            }
        }
        _ => RpcOutcome::Uncertain,
    }
}

fn session_applied_outcome(reply: &Value, prefix: &str) -> RpcOutcome {
    if reply["type"] == "reply" {
        return match reply["result"]["state"].as_str() {
            Some("applied") => RpcOutcome::Applied,
            Some("queued") => RpcOutcome::Uncertain,
            Some("failed") => {
                let code = reply["result"]["error"]["code"].as_str().unwrap_or(prefix);
                RpcOutcome::Failed(format!("{prefix}:{code}"))
            }
            _ => RpcOutcome::Uncertain,
        };
    }
    if reply["type"] == "error" {
        if reply["error"]["retryable"] == json!(true) {
            return RpcOutcome::Uncertain;
        }
        let code = reply["error"]["code"].as_str().unwrap_or(prefix);
        return RpcOutcome::Failed(format!("{prefix}:{code}"));
    }
    RpcOutcome::Uncertain
}
