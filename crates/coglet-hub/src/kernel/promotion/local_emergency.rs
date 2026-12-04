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

pub(super) fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:@-".contains(&b))
}
pub(super) fn hex(s: &str, n: usize) -> bool {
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
    pub(super) fn binding(&self) -> &EmergencyBinding {
        &self.binding
    }

    pub fn new(binding: EmergencyBinding) -> Result<Self, EmergencyError> {
        if !absolute_socket(&binding.socket)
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
        self.revoke_with_evidence().await.map(|(ack, _)| ack)
    }

    pub(super) async fn revoke_with_evidence(
        &self,
    ) -> Result<(Revocation, Vec<u8>), EmergencyError> {
        let permit = Arc::new(
            self.revoke_capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| EmergencyError::Capacity)?,
        );
        let nonce = super::admission::id();
        let (reply, line) = self
            .exchange::<RevokeResult>(
                "revoke_output_lease",
                &nonce,
                &reserved(&self.binding.socket),
                permit,
            )
            .await?;
        Ok((accept_revoke(reply)?, line))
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
        accept_reconcile(reply.0, &self.binding.stop_operation_id)
    }

    async fn exchange<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        nonce: &str,
        path: &Path,
        permit: Arc<OwnedSemaphorePermit>,
    ) -> Result<(Success<T>, Vec<u8>), EmergencyError> {
        let binding = &self.binding;
        let frame = json!({"version":1,"method":method,"nonce":nonce,
            "principal":binding.principal,"actor":binding.actor,"target":binding.target,
            "ticket":binding.ticket,"params":{}});
        let line = exchange_frame(path, binding.producer_uid, permit, frame).await?;
        Ok((decode(&line, binding, method, nonce)?, line))
    }
}

pub(super) fn absolute_socket(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}

pub(super) async fn exchange_frame(
    path: &Path,
    uid: u32,
    permit: Arc<OwnedSemaphorePermit>,
    request: serde_json::Value,
) -> Result<Vec<u8>, EmergencyError> {
    let mut frame = serde_json::to_vec(&request).map_err(|_| EmergencyError::InvalidBinding)?;
    frame.push(b'\n');
    if frame.len() > MAX_FRAME {
        return Err(EmergencyError::InvalidBinding);
    }
    tokio::time::timeout(DEADLINE, async {
        // Keep capacity until even an uncancellable filesystem probe finishes.
        // Trusted ancestor provisioning belongs to the operator.
        let check_path = path.to_owned();
        blocking_probe(permit.clone(), move || check_socket(&check_path, uid)).await?;
        let mut stream = UnixStream::connect(path)
            .await
            .map_err(|_| EmergencyError::Transport)?;
        authenticate_peer(&stream, uid)?;
        stream
            .write_all(&frame)
            .await
            .map_err(|_| EmergencyError::Transport)?;
        let mut line = Vec::new();
        BufReader::new(stream.take(MAX_FRAME as u64))
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| EmergencyError::Transport)?;
        if line.last() != Some(&b'\n') || line.len() == 1 {
            return Err(EmergencyError::InvalidReply);
        }
        Ok(line)
    })
    .await
    .map_err(|_| EmergencyError::Timeout)?
}

pub(super) fn authenticate_peer(stream: &UnixStream, uid: u32) -> Result<(), EmergencyError> {
    let peer = stream.peer_cred().map_err(|_| EmergencyError::WrongPeer)?;
    if peer.uid() != uid {
        return Err(EmergencyError::WrongPeer);
    }
    Ok(())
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

// Using a field deserializer makes Option nullable without allowing omission.
pub(super) fn required_nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(d)
}

// Serde's derived struct readers also accept positional arrays. Restrict
// closed wire objects to JSON maps before dispatching to their derived readers.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(super) struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

pub(super) struct Success<T> {
    pub daemon_instance: String,
    pub result: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SuccessEnvelope<T> {
    version: u64,
    ok: bool,
    method: String,
    nonce: String,
    principal: String,
    actor: String,
    target: String,
    #[serde(deserialize_with = "required_nullable")]
    ticket: Option<String>,
    daemon_instance: String,
    result: Object<T>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    version: u64,
    ok: bool,
    #[serde(deserialize_with = "required_nullable")]
    nonce: Option<String>,
    error: Object<FailureDetail>,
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
pub(super) fn string_enum<'de, D, T>(deserializer: D) -> Result<T, D::Error>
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
    decode_reply(
        line,
        method,
        nonce,
        [&binding.principal, &binding.actor, &binding.target],
        binding.ticket.as_deref(),
    )
}

pub(super) fn decode_reply<T: serde::de::DeserializeOwned>(
    line: &[u8],
    method: &str,
    nonce: &str,
    identity: [&str; 3],
    ticket: Option<&str>,
) -> Result<Success<T>, EmergencyError> {
    // Try both exact closed shapes, never deserialize through Value (which
    // would erase duplicate keys before validation). No untagged buffering.
    if let Ok(Object(reply)) = serde_json::from_slice::<Object<SuccessEnvelope<T>>>(line) {
        if reply.version != 1
            || !reply.ok
            || reply.method != method
            || reply.nonce != nonce
            || [
                reply.principal.as_str(),
                reply.actor.as_str(),
                reply.target.as_str(),
            ] != identity
            || reply.ticket.as_deref() != ticket
            || !hex(&reply.daemon_instance, 64)
        {
            return Err(EmergencyError::InvalidReply);
        }
        return Ok(Success {
            daemon_instance: reply.daemon_instance,
            result: reply.result.0,
        });
    }
    let Object(failure): Object<Failure> =
        serde_json::from_slice(line).map_err(|_| EmergencyError::InvalidReply)?;
    let retryable = matches!(
        failure.error.0.code,
        Refusal::Unavailable | Refusal::ResourceExhausted
    );
    if failure.version != 1
        || failure.ok
        || failure.error.0.retryable != retryable
        || failure.nonce.as_deref().is_some_and(|echo| echo != nonce)
    {
        return Err(EmergencyError::InvalidReply);
    }
    Err(EmergencyError::Refused {
        code: failure.error.0.code,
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
