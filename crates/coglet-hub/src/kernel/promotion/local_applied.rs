//! Trusted-local consumption of retained applied generations from cogletd.
//! Historical signed ref admissions are recognized but unsupported.
use super::local_emergency::{
    EmergencyError, Object, absolute_socket, decode_reply, exchange_frame, hex, name,
    required_nullable, string_enum,
};
use coglet_proto::manage_patch::Patch;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

const METHOD: &str = "attest_applied";

/// Pinned by the operator independently of any reply or promotion request.
#[derive(Clone, Debug)]
pub struct AppliedBinding {
    pub socket: PathBuf,
    pub producer_uid: u32,
    pub principal: String,
    pub actor: String,
    pub target: String,
    pub ticket: Option<String>,
    pub generation: u64,
    pub commit: String,
    pub executable_sha256: String,
    pub router: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AppliedError {
    #[error(transparent)]
    Local(#[from] EmergencyError),
    #[error("historical ref attestation is unsupported")]
    UnsupportedHistoricalRef,
    #[error("applied patch signature failed verification for the pinned router and target")]
    Signature,
}

/// Verified retained evidence. Only `AppliedClient::attest` can construct it.
/// This observation carries no health, lease, or lifecycle authority.
#[derive(Clone, Debug)]
pub struct AppliedAttestation {
    daemon_instance: String,
    result: Value,
    raw_reply: Vec<u8>,
    binding: AppliedBinding,
    activation: Activation,
    code_operation: String,
}

impl AppliedAttestation {
    pub(super) fn health_pins(&self) -> (&AppliedBinding, &Activation, &str) {
        (&self.binding, &self.activation, &self.code_operation)
    }

    pub fn daemon_instance(&self) -> &str {
        &self.daemon_instance
    }

    /// Exact reported fields, including the original code and install scopes,
    /// receipt and activation boundary. Absent tickets remain absent.
    pub fn result(&self) -> &Value {
        &self.result
    }

    /// Original authenticated line, including its terminating newline.
    pub fn raw_reply(&self) -> &[u8] {
        &self.raw_reply
    }
}

/// Ordinary endpoint only. Clones share one bounded pool, independent of
/// emergency revocation, with no automatic retries.
#[derive(Clone)]
pub struct AppliedClient {
    binding: AppliedBinding,
    capacity: Arc<Semaphore>,
}

impl AppliedClient {
    pub(super) fn binding(&self) -> &AppliedBinding {
        &self.binding
    }

    pub fn new(binding: AppliedBinding) -> Result<Self, AppliedError> {
        if !absolute_socket(&binding.socket)
            || !name(&binding.principal)
            || !name(&binding.actor)
            || !binding
                .target
                .strip_prefix("coglet:")
                .is_some_and(|id| hex(id, 64))
            || binding
                .ticket
                .as_deref()
                .is_some_and(|ticket| !name(ticket))
            || !(hex(&binding.commit, 40) || hex(&binding.commit, 64))
            || !hex(&binding.executable_sha256, 64)
            || !hex(&binding.router, 64)
        {
            return Err(EmergencyError::InvalidBinding.into());
        }
        Ok(Self {
            binding,
            capacity: Arc::new(Semaphore::new(4)),
        })
    }

    pub async fn attest(&self) -> Result<AppliedAttestation, AppliedError> {
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| EmergencyError::Capacity)?;
        let binding = &self.binding;
        let nonce = super::admission::id();
        let request = json!({
            "version":1, "method":METHOD, "nonce":nonce, "principal":binding.principal,
            "actor":binding.actor, "target":binding.target, "ticket":binding.ticket,
            "params":{"generation":binding.generation, "commit":binding.commit,
                      "executable_sha256":binding.executable_sha256}
        });
        let line = exchange_frame(
            &binding.socket,
            binding.producer_uid,
            Arc::new(permit),
            request,
        )
        .await?;
        let verified = verify_reply(&line, binding, &nonce)?;
        Ok(AppliedAttestation {
            daemon_instance: verified.daemon_instance,
            result: verified.result,
            raw_reply: line,
            binding: binding.clone(),
            activation: verified.activation,
            code_operation: verified.code_operation,
        })
    }
}

// Deserialize nullable fields with an explicitly required key, and optional
// fields with an optional key but a non-null value when present.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    version: u64,
    target: String,
    router: String,
    generation: u64,
    commit: String,
    executable_sha256: String,
    code: Object<Admission>,
    initial: Object<Initial>,
    receipt: Object<Receipt>,
    boundary: Object<Activation>,
    record_offset: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Initial {
    router: String,
    code: Object<Admission>,
    install: Object<Install>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    operation_id: String,
    intent: String,
    scope: Object<Scope>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Scope {
    actor: String,
    method: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    ticket: Option<String>,
}

impl Scope {
    fn valid(&self, method: &str) -> bool {
        fn text(s: &str) -> bool {
            (1..=256).contains(&s.chars().count())
        }
        self.method == method && text(&self.actor) && self.ticket.as_deref().is_none_or(text)
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Admission {
    #[serde(deserialize_with = "required_nullable")]
    signed_ref: Option<Object<SignedRef>>,
    #[serde(default, deserialize_with = "present")]
    patch: Option<Object<SignedPatch>>,
    operation_id: String,
    intent: String,
    scope: Object<Scope>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SignedPatch {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    base: Option<String>,
    revision: String,
    generation: u64,
    files: Vec<Object<FileEdit>>,
    signature: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct FileEdit {
    path: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    bytes: Option<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SignedRef {
    statement: Object<Statement>,
    signer: String,
    signature: String,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Statement {
    purpose: String,
    hub: String,
    coglet: String,
    #[serde(rename = "ref")]
    reference: String,
    #[serde(deserialize_with = "required_nullable")]
    old: Option<String>,
    new: String,
    archive_sha256: String,
    generation: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    operation_id: String,
    state: String,
    step: u64,
    #[serde(rename = "error")]
    _error: (),
}

/// The retained install or code activation boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    #[serde(deserialize_with = "string_enum")]
    pub kind: ActivationKind,
    pub operation_id: String,
    #[serde(default, deserialize_with = "present")]
    pub step: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    pub trace_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivationKind {
    Install,
    Code,
}

struct AdmittedCode<'a> {
    revision: &'a str,
    generation: u64,
    patch: Option<Patch>,
}

fn canonical_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.clone().count() <= 32
        && parts.all(|part| {
            (1..=128).contains(&part.len())
                && !matches!(part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

impl Admission {
    fn validate(&self, binding: &AppliedBinding) -> Result<AdmittedCode<'_>, EmergencyError> {
        let invalid = EmergencyError::InvalidReply;
        if !hex(&self.operation_id, 32) || !hex(&self.intent, 64) {
            return Err(invalid);
        }
        match (&self.patch, &self.signed_ref) {
            (Some(Object(patch)), None) if self.scope.0.valid("manage.patch") => {
                let mut previous: Option<&str> = None;
                for Object(edit) in &patch.files {
                    if !canonical_path(&edit.path)
                        || previous.is_some_and(|p| p >= edit.path.as_str())
                    {
                        return Err(invalid);
                    }
                    previous = Some(&edit.path);
                }
                let value =
                    serde_json::to_value(patch).map_err(|_| EmergencyError::InvalidReply)?;
                Ok(AdmittedCode {
                    revision: &patch.revision,
                    generation: patch.generation,
                    patch: Some(
                        Patch::from_value(value).map_err(|_| EmergencyError::InvalidReply)?,
                    ),
                })
            }
            (None, Some(Object(signed)))
                if self.scope.0.valid("hub.git.push") || self.scope.0.valid("hub.install") =>
            {
                let statement = &signed.statement.0;
                if statement.purpose != "hub-ref"
                    || statement.reference != "refs/heads/hub"
                    || statement.coglet != binding.target
                    || statement.hub != binding.router
                    || signed.signer != binding.router
                    || !hex(&signed.signature, 128)
                    || !hex(&statement.new, 40)
                    || statement.old.as_deref().is_some_and(|old| !hex(old, 40))
                    || !hex(&statement.archive_sha256, 64)
                {
                    return Err(invalid);
                }
                Ok(AdmittedCode {
                    revision: &statement.new,
                    generation: statement.generation,
                    patch: None,
                })
            }
            _ => Err(invalid),
        }
    }
}

impl Applied {
    fn validate(&self, binding: &AppliedBinding) -> Result<(), AppliedError> {
        let invalid = || AppliedError::Local(EmergencyError::InvalidReply);
        let initial = &self.initial.0;
        let install = &initial.install.0;
        let receipt = &self.receipt.0;
        let boundary = &self.boundary.0;
        let code = self.code.0.validate(binding)?;
        let original = initial.code.0.validate(binding)?;
        if self.version != 1
            || self.target != binding.target
            || self.router != binding.router
            || initial.router != self.router
            || self.generation != binding.generation
            || self.commit != binding.commit
            || self.executable_sha256 != binding.executable_sha256
            || code.revision != self.commit
            || code.generation != self.generation
            || !hex(&install.operation_id, 32)
            || !hex(&install.intent, 64)
            || !install.scope.0.valid("hub.install")
            || initial.code.0.operation_id == install.operation_id
            || receipt.state != "applied"
            || boundary.operation_id != receipt.operation_id
        {
            return Err(invalid());
        }

        match (boundary.kind, boundary.step, boundary.trace_id.as_deref()) {
            (ActivationKind::Install, Some(0), None)
                if self.code == initial.code
                    && receipt.operation_id == install.operation_id
                    && receipt.step == 0
                    && self.record_offset == 0 => {}
            (ActivationKind::Code, None, Some(trace))
                if hex(trace, 32)
                    && receipt.operation_id == self.code.0.operation_id
                    && self.code.0.operation_id != initial.code.0.operation_id
                    && self.generation > original.generation => {}
            _ => return Err(invalid()),
        }

        let (Some(patch), Some(original)) = (code.patch, original.patch) else {
            return Err(AppliedError::UnsupportedHistoricalRef);
        };
        for signed in [patch, original] {
            signed
                .verify(&binding.router, &binding.target)
                .map_err(|_| AppliedError::Signature)?;
        }
        Ok(())
    }
}

struct VerifiedReply {
    daemon_instance: String,
    result: Value,
    activation: Activation,
    code_operation: String,
}

fn verify_reply(
    line: &[u8],
    binding: &AppliedBinding,
    nonce: &str,
) -> Result<VerifiedReply, AppliedError> {
    let reply = decode_reply::<Applied>(
        line,
        METHOD,
        nonce,
        [&binding.principal, &binding.actor, &binding.target],
        binding.ticket.as_deref(),
    )?;
    reply.result.validate(binding)?;
    // Every field has now passed a closed typed reader. Preserve the original
    // evidence as received, with no defaults or reconstructed receipt.
    let mut frame: Value =
        serde_json::from_slice(line).map_err(|_| EmergencyError::InvalidReply)?;
    Ok(VerifiedReply {
        daemon_instance: reply.daemon_instance,
        result: frame["result"].take(),
        activation: reply.result.boundary.0,
        code_operation: reply.result.code.0.operation_id,
    })
}

#[cfg(test)]
#[path = "local_applied_tests.rs"]
pub(super) mod tests;
