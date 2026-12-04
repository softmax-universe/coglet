//! ADR-0043 trusted-local emergency consumer. No frozen hub method is added.
//!
//! This client consumes the real producer socket, never caller-supplied reply
//! JSON. A revoke acknowledgement proves only a closed output gate, not a stopped
//! coglet or a successful rollback. Callers must retain recovery obligations and
//! reconcile the original stop separately. This is not a promotion supervisor.
use serde::Deserialize;
use serde_json::json;
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::{OwnedSemaphorePermit, Semaphore},
};

const MAX_FRAME: usize = 65536;
const DEADLINE: Duration = Duration::from_secs(6);

/// Operator-pinned producer identity and original emergency stop. This is not
/// deserializable from a promotion request. The producer independently binds the
/// caller's kernel UID to principal/actor/target/ticket and its retained StopPlan.
#[derive(Clone, Debug)]
pub struct EmergencyBinding {
    pub socket: PathBuf,
    pub producer_uid: u32,
    pub principal: String,
    pub actor: String,
    pub target: String,
    pub ticket: Option<String>,
    pub stop_operation_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum EmergencyError {
    #[error("invalid local producer binding")]
    InvalidBinding,
    #[error("unsafe local producer socket")]
    UnsafeSocket,
    #[error("local producer peer UID differs")]
    WrongPeer,
    #[error("local producer transport unavailable")]
    Transport,
    #[error("local producer deadline exceeded; effect uncertain")]
    Timeout,
    #[error("local producer client capacity exhausted")]
    Capacity,
    #[error("invalid local producer reply")]
    InvalidReply,
    #[error("local producer refused: {code:?}")]
    Refused { code: Refusal, retryable: bool },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    InvalidArgument,
    PermissionDenied,
    Conflict,
    ResourceExhausted,
    Unavailable,
    Unauthenticated,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RevokedLease {
    Revoked,
    Uncertain,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RevokeDurability {
    Recorded,
    NotRequired,
    NotOpened,
    Pending,
    Uncertain,
}

/// Authenticated acknowledgement, constructible only by this socket consumer.
/// All successful variants attest `gate:closed`. Pending/uncertain durability is
/// deliberately retained; even `Recorded` is NOT an applied stop receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revocation {
    daemon_instance: String,
    lease: RevokedLease,
    in_flight_drained: bool,
    durable: RevokeDurability,
}
impl Revocation {
    pub fn daemon_instance(&self) -> &str {
        &self.daemon_instance
    }
    pub fn lease(&self) -> RevokedLease {
        self.lease
    }
    pub fn in_flight_drained(&self) -> bool {
        self.in_flight_drained
    }
    pub fn durability(&self) -> RevokeDurability {
        self.durable
    }
}
/// `None` means no retained obligation, NEVER proof that the target is stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReconciliation {
    None,
    Stopped { operation_id: String },
}

/// Clone shares bounded independent pools. Revocation never waits behind normal
/// reconciliation, never uses the ordinary endpoint and never retries effects
/// implicitly after a timeout. Every call opens a fresh UID-authenticated stream.
#[derive(Clone)]
pub struct EmergencyClient {
    binding: EmergencyBinding,
    revoke_capacity: Arc<Semaphore>,
    reconcile_capacity: Arc<Semaphore>,
}

fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:@-".contains(&b))
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn reserved(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_os_string();
    path.push(".revoke");
    PathBuf::from(path)
}
impl EmergencyClient {
    pub fn new(binding: EmergencyBinding) -> Result<Self, EmergencyError> {
        if !binding.socket.is_absolute()
            || binding.socket.file_name().is_none()
            || binding
                .socket
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
            || !name(&binding.principal)
            || !name(&binding.actor)
            || !name(&binding.target)
            || binding.ticket.as_deref().is_some_and(|s| !name(s))
            || !hex(&binding.stop_operation_id, 32)
        {
            return Err(EmergencyError::InvalidBinding);
        }
        Ok(Self {
            binding,
            revoke_capacity: Arc::new(Semaphore::new(4)),
            reconcile_capacity: Arc::new(Semaphore::new(4)),
        })
    }

    /// Send ONLY to the reserved sibling. Absence/saturation/timeout is uncertain
    /// failure, never ordinary-socket fallback or a synthesized acknowledgement.
    pub async fn revoke(&self) -> Result<Revocation, EmergencyError> {
        let permit = Arc::new(
            self.revoke_capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| EmergencyError::Capacity)?,
        );
        let nonce = super::admission::id();
        let reply = self
            .exchange::<RevokeResult>(
                "revoke_output_lease",
                &nonce,
                &reserved(&self.binding.socket),
                permit,
            )
            .await?;
        accept_revoke(reply)
    }

    /// Ordinary endpoint, with separate client capacity. A positive stopped
    /// reply MUST name the operator-pinned ORIGINAL emergency stop operation.
    /// This method never borrows a different stop or interprets `none` as stopped.
    pub async fn reconcile_stop(&self) -> Result<StopReconciliation, EmergencyError> {
        let permit = Arc::new(
            self.reconcile_capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| EmergencyError::Capacity)?,
        );
        let nonce = super::admission::id();
        let reply = self
            .exchange::<ReconcileResult>(
                "reconcile_emergency_stop",
                &nonce,
                &self.binding.socket,
                permit,
            )
            .await?;
        accept_reconcile(reply, &self.binding.stop_operation_id)
    }

    async fn exchange<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        nonce: &str,
        path: &Path,
        permit: Arc<OwnedSemaphorePermit>,
    ) -> Result<Success<T>, EmergencyError> {
        // Filesystem probes run off the async reactor and are included in the
        // total deadline. Held peer credentials, not a prior stat, authenticate
        // the connected server. Trusted ancestor provisioning is an operator duty.
        let binding = self.binding.clone();
        let path = path.to_owned();
        tokio::time::timeout(DEADLINE, async {
            let _permit = permit;
            let check_path = path.clone();
            let uid = binding.producer_uid;
            // Cancellation cannot release capacity while an uncancellable
            // filesystem probe is still blocked on the OS/storage device.
            let probe_permit = _permit.clone();
            blocking_probe(probe_permit, move || check_socket(&check_path, uid)).await?;
            let mut stream = UnixStream::connect(&path)
                .await
                .map_err(|_| EmergencyError::Transport)?;
            let peer = stream.peer_cred().map_err(|_| EmergencyError::WrongPeer)?;
            if peer.uid() != binding.producer_uid {
                return Err(EmergencyError::WrongPeer);
            }
            let mut frame = serde_json::to_vec(&json!({"version":1,"method":method,"nonce":nonce,
                "principal":binding.principal,"actor":binding.actor,"target":binding.target,
                "ticket":binding.ticket,"params":{}}))
            .map_err(|_| EmergencyError::InvalidBinding)?;
            if frame.len() > MAX_FRAME {
                return Err(EmergencyError::InvalidBinding);
            }
            frame.push(b'\n');
            stream
                .write_all(&frame)
                .await
                .map_err(|_| EmergencyError::Transport)?;
            let mut line = Vec::new();
            let n = BufReader::new(stream.take((MAX_FRAME + 2) as u64))
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| EmergencyError::Transport)?;
            if n == 0 || line.pop() != Some(b'\n') || line.is_empty() || line.len() > MAX_FRAME {
                return Err(EmergencyError::InvalidReply);
            }
            decode(&line, &binding, method, nonce)
        })
        .await
        .map_err(|_| EmergencyError::Timeout)?
    }
}

async fn blocking_probe(
    permit: Arc<OwnedSemaphorePermit>,
    probe: impl FnOnce() -> Result<(), EmergencyError> + Send + 'static,
) -> Result<(), EmergencyError> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        probe()
    })
    .await
    .map_err(|_| EmergencyError::Transport)?
}

fn check_socket(path: &Path, uid: u32) -> Result<(), EmergencyError> {
    let parent = std::fs::symlink_metadata(path.parent().ok_or(EmergencyError::UnsafeSocket)?)
        .map_err(|_| EmergencyError::UnsafeSocket)?;
    let socket = std::fs::symlink_metadata(path).map_err(|_| EmergencyError::UnsafeSocket)?;
    if !parent.is_dir()
        || parent.uid() != uid
        || parent.mode() & 0o7777 != 0o700
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || socket.mode() & 0o7777 != 0o600
    {
        return Err(EmergencyError::UnsafeSocket);
    }
    Ok(())
}

// Typed closed objects reject duplicates at EVERY nesting level as well as
// floats, negative integers, trailing text, unknown fields and missing fields.
// Required nullable fields use Value? No: Option would accept absence. Instead
// NullableString requires presence and accepts only string or explicit null.
#[derive(Deserialize)]
#[serde(transparent)]
struct NullableString(serde_json::Value);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Success<T> {
    version: u64,
    ok: bool,
    method: String,
    nonce: String,
    principal: String,
    actor: String,
    target: String,
    ticket: NullableString,
    daemon_instance: String,
    result: T,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    version: u64,
    ok: bool,
    nonce: NullableString,
    error: FailureDetail,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FailureDetail {
    #[serde(deserialize_with = "string_enum")]
    code: Refusal,
    retryable: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeResult {
    #[serde(deserialize_with = "string_enum")]
    lease: RevokedLease,
    #[serde(rename = "gate", deserialize_with = "string_enum")]
    _gate: ClosedGate,
    in_flight_drained: bool,
    #[serde(deserialize_with = "string_enum")]
    durable: RevokeDurability,
    daemon_instance: String,
}
#[derive(Deserialize)]
enum ClosedGate {
    #[serde(rename = "closed")]
    Closed,
}
// Serde's externally tagged unit enums otherwise also accept {"closed":null}.
// The normative JSON contract requires a STRING, not that equivalent Rust enum.
fn string_enum<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let text = String::deserialize(deserializer)?;
    T::deserialize(serde::de::value::StringDeserializer::<D::Error>::new(text))
}
#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum ReconcileResult {
    None {},
    Stopped { operation_id: String },
}

fn decode<T: serde::de::DeserializeOwned>(
    line: &[u8],
    binding: &EmergencyBinding,
    method: &str,
    nonce: &str,
) -> Result<Success<T>, EmergencyError> {
    // Try both exact closed shapes, never deserialize through Value (which
    // would erase duplicate keys before validation). No untagged buffering.
    if let Ok(reply) = serde_json::from_slice::<Success<T>>(line) {
        if reply.version != 1
            || !reply.ok
            || reply.method != method
            || reply.nonce != nonce
            || reply.principal != binding.principal
            || reply.actor != binding.actor
            || reply.target != binding.target
            || reply.ticket.0 != json!(binding.ticket)
            || !hex(&reply.daemon_instance, 64)
        {
            return Err(EmergencyError::InvalidReply);
        }
        return Ok(reply);
    }
    let failure: Failure =
        serde_json::from_slice(line).map_err(|_| EmergencyError::InvalidReply)?;
    let retryable = matches!(
        failure.error.code,
        Refusal::Unavailable | Refusal::ResourceExhausted
    );
    if failure.version != 1
        || failure.ok
        || failure.error.retryable != retryable
        || (!failure.nonce.0.is_null() && failure.nonce.0 != nonce)
    {
        return Err(EmergencyError::InvalidReply);
    }
    Err(EmergencyError::Refused {
        code: failure.error.code,
        retryable,
    })
}

fn accept_revoke(reply: Success<RevokeResult>) -> Result<Revocation, EmergencyError> {
    let r = reply.result;
    if r.daemon_instance != reply.daemon_instance
        || !hex(&r.daemon_instance, 64)
        || ((!r.in_flight_drained || r.durable == RevokeDurability::Uncertain)
            && r.lease != RevokedLease::Uncertain)
    {
        return Err(EmergencyError::InvalidReply);
    }
    Ok(Revocation {
        daemon_instance: r.daemon_instance,
        lease: r.lease,
        in_flight_drained: r.in_flight_drained,
        durable: r.durable,
    })
}
fn accept_reconcile(
    reply: Success<ReconcileResult>,
    original_id: &str,
) -> Result<StopReconciliation, EmergencyError> {
    match reply.result {
        ReconcileResult::None {} => Ok(StopReconciliation::None),
        ReconcileResult::Stopped { operation_id }
            if hex(&operation_id, 32) && operation_id == original_id =>
        {
            Ok(StopReconciliation::Stopped { operation_id })
        }
        _ => Err(EmergencyError::InvalidReply),
    }
}

#[cfg(test)]
#[path = "local_emergency_tests.rs"]
mod tests;
