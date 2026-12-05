//! Bounded ordinary-inbox transport for a future configured gateway host.
//!
//! This is NOT an authority source, committed-step discovery, a worker, or a
//! configured shipping consumer. Callers must recheck current receiver Authority
//! and own the sender sequence before invoking it. The peer authenticates through
//! the existing Session and the receiving runtime remains the final authority.
use coglet_proto::{authority::Scope, transport::Session};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};
mod fenced;
pub use fenced::InboxFence;

#[derive(Clone)]
pub struct SessionInbox {
    session: Session,
    target: String,
    scope: Scope,
    timeout: Duration,
    max_inbox_bytes: usize,
    fence: Option<Arc<dyn InboxFence>>,
    capacity: Arc<Semaphore>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InboxError {
    #[error("invalid gateway transport configuration")]
    Invalid,
    #[error("gateway transport unavailable")]
    Unavailable,
    #[error("gateway transport deadline exceeded")]
    Deadline,
    #[error("gateway receiver refused operation")]
    Refused,
    #[error("gateway receiver evidence conflicts")]
    Conflict,
    #[error("gateway receiver byte limit exceeded")]
    Full,
}
type Result<T> = std::result::Result<T, InboxError>;

impl SessionInbox {
    /// `session` must come from the existing enrolled router connection owner.
    /// A clone stays pinned to that connection, never silently follows a new peer.
    /// This authenticates the peer only: scope/current grants are not implied.
    pub fn new(
        session: Session,
        device: EndpointId,
        target: String,
        scope: Scope,
        timeout: Duration,
        max_inbox_bytes: usize,
    ) -> Result<Self> {
        if session.peer() != device
            || session.selected_version().is_none()
            || timeout.is_zero()
            || timeout > Duration::from_secs(60)
            || !(1..=16_777_216).contains(&max_inbox_bytes)
        {
            return Err(InboxError::Invalid);
        }
        coglet_types_current::encode_typed("coglet-id", &target)
            .map_err(|_| InboxError::Invalid)?;
        coglet_types_current::encode_typed("source-id", &scope.actor)
            .map_err(|_| InboxError::Invalid)?;
        if let Some(ticket) = &scope.ticket {
            coglet_types_current::encode_typed("correlation-id", ticket)
                .map_err(|_| InboxError::Invalid)?;
        }
        Ok(Self {
            session,
            target,
            scope,
            timeout,
            max_inbox_bytes,
            fence: None,
            capacity: Arc::new(Semaphore::new(4)),
        })
    }

    /// Opt in to actual off-reactor per-poll fencing. The trusted fence must
    /// independently validate full current authority; this adds no private grant.
    /// Clones share four slots, retained by uncancellable blocking workers too.
    pub fn with_fence(mut self, fence: Arc<dyn InboxFence>) -> Result<Self> {
        if self.fence.is_some()
            || fence.recheck().is_zero()
            || fence.recheck() > Duration::from_secs(1)
        {
            return Err(InboxError::Invalid);
        }
        self.fence = Some(fence);
        Ok(self)
    }

    pub(crate) fn reserve_worker(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| InboxError::Unavailable)
    }

    async fn check_return(&self, id: &str, deadline: Instant) -> Result<()> {
        let Some(fence) = self.fence.clone() else {
            return Ok(());
        };
        let permit = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| InboxError::Unavailable)?;
        let (target, scope, id) = (self.target.clone(), self.scope.clone(), id.to_owned());
        timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if Instant::now() >= deadline {
                    return Err(InboxError::Deadline);
                }
                fence.check_return(&target, &scope, &id)?;
                if Instant::now() >= deadline {
                    return Err(InboxError::Deadline);
                }
                Ok(())
            }),
        )
        .await
        .map_err(|_| InboxError::Deadline)?
        .map_err(|_| InboxError::Unavailable)?
    }

    async fn call(
        &self,
        method: &str,
        id: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(InboxError::Deadline);
        }
        let mut request = json!({"method":method,"target":self.target,
            "correlation_id":id,"timeout_ms":request_timeout_ms(remaining),
            "params":params});
        if method != "hub.inbox" {
            let mut context = json!({"actor":self.scope.actor});
            if let Some(ticket) = &self.scope.ticket {
                context["ticket"] = json!(ticket);
            }
            request["context"] = context;
        }
        let reply = if let Some(fence) = self.fence.clone() {
            let permit = self
                .capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| InboxError::Unavailable)?;
            let session = self.session.clone();
            let exact = request.clone();
            let io = Box::pin(async move {
                session
                    .request(exact)
                    .await
                    .map_err(|_| InboxError::Unavailable)
            });
            // Deadline is checked inside the fence after writer acquisition.
            // Outer timeout cancels the waiter, not an already running worker.
            bounded_reply(
                fenced::drive(request, io, fence, deadline, Arc::new(permit)),
                deadline,
            )
            .await?
        } else {
            bounded_reply(
                async {
                    self.session
                        .request(request)
                        .await
                        .map_err(|_| InboxError::Unavailable)
                },
                deadline,
            )
            .await?
        };
        if reply["type"] != "reply" {
            return Err(InboxError::Refused);
        }
        Ok(reply["result"].clone())
    }

    /// Send exactly this retained intent once, then reconcile its ORIGINAL ID and
    /// actor/ticket/target. Queued acceptance never counts as terminal delivery.
    /// Timeout/refusal is not provider rejection and must not trigger a paid retry.
    pub async fn deliver(&self, message: &Value) -> Result<()> {
        let id = message["id"].as_str().ok_or(InboxError::Invalid)?;
        if message["sender"] != self.scope.actor || message["event"]["source"] != self.scope.actor {
            return Err(InboxError::Invalid);
        }
        // Inbox input intentionally lacks an index; only the receiver allocates it.
        if message.get("index").is_some() {
            return Err(InboxError::Invalid);
        }
        let mut probe = message.clone();
        probe["index"] = json!(0);
        encode_json("inbox-message", &probe).map_err(|_| InboxError::Invalid)?;
        let mut params = json!({"actor":self.scope.actor,"message":message});
        if let Some(ticket) = &self.scope.ticket {
            params["ticket"] = json!(ticket);
        }
        let deadline = Instant::now() + self.timeout;
        let accepted = self.call("hub.inbox", id, params, deadline).await?;
        check_receipt(&accepted, id)?;
        // Even an applied admission is reconciled via the ordinary durable receipt.
        loop {
            let query_id = random_id();
            let receipt = self
                .call(
                    "hub.receipt",
                    &query_id,
                    json!({"operation_id":id}),
                    deadline,
                )
                .await?;
            match check_receipt(&receipt, id)? {
                true => {
                    self.check_return(id, deadline).await?;
                    return Ok(());
                }
                false => {
                    tokio::time::sleep_until(
                        (Instant::now() + Duration::from_millis(10)).min(deadline),
                    )
                    .await
                }
            }
        }
    }

    /// Read the receiver-allocated canonical indexed line. Never predict an index
    /// or reconstruct a line from the sent intent. A torn/over-limit file refuses.
    pub async fn inbox_line(&self, id: &str) -> Result<Option<Vec<u8>>> {
        coglet_types_current::encode_typed("correlation-id", &id)
            .map_err(|_| InboxError::Invalid)?;
        let deadline = Instant::now() + self.timeout;
        let mut bytes = Vec::new();
        let mut offset = 0u64;
        loop {
            let result = self
                .call(
                    "manage.read",
                    &random_id(),
                    json!({"path":"/data/inbox.jsonl","offset":offset,"limit":65536}),
                    deadline,
                )
                .await?;
            let text = result["text"].as_str().ok_or(InboxError::Conflict)?;
            let next = result["next_offset"].as_u64().ok_or(InboxError::Conflict)?;
            let eof = result["eof"].as_bool().ok_or(InboxError::Conflict)?;
            if next
                != offset
                    .checked_add(text.len() as u64)
                    .ok_or(InboxError::Full)?
                || (!eof && text.is_empty())
            {
                return Err(InboxError::Conflict);
            }
            if bytes
                .len()
                .checked_add(text.len())
                .ok_or(InboxError::Full)?
                > self.max_inbox_bytes
            {
                return Err(InboxError::Full);
            }
            bytes.extend_from_slice(text.as_bytes());
            if eof {
                let line = find_line(&bytes, id)?;
                if let Some(fence) = &self.fence {
                    fence.check_line(line.as_deref())?;
                }
                self.check_return(id, deadline).await?;
                return Ok(line);
            }
            offset = next;
        }
    }
}
fn request_timeout_ms(remaining: Duration) -> u64 {
    // Session owns a relative millisecond timeout. Flooring can expire it before
    // our absolute deadline and turn deadline exhaustion into Unavailable.
    remaining.as_nanos().div_ceil(1_000_000).clamp(1, 60000) as u64
}

async fn bounded_reply(
    io: impl std::future::Future<Output = Result<Value>>,
    deadline: Instant,
) -> Result<Value> {
    let result = timeout_at(deadline, io).await;
    // Tokio polls the inner future before its timer. A ready Session error or
    // fenced worker result can therefore win even when observed after expiry.
    // Keep deadline precedence for both errors and late successful replies.
    if Instant::now() >= deadline {
        return Err(InboxError::Deadline);
    }
    result.map_err(|_| InboxError::Deadline)?
}

// Convert numbers explicitly: workspace feature unification may enable JSON's
// arbitrary_precision private Serialize representation, which is not profile CBOR.
fn profile(
    value: &Value,
    depth: usize,
) -> std::result::Result<coglet_types_current::Value, String> {
    use coglet_types_current::Value as Cbor;
    if depth > coglet_types_current::MAX_DEPTH {
        return Err("nesting too deep".into());
    }
    Ok(match value {
        Value::Null => Cbor::Null,
        Value::Bool(b) => Cbor::Bool(*b),
        Value::String(s) => Cbor::Text(s.clone()),
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(n), _) => Cbor::Integer(n.into()),
            (None, Some(n)) => Cbor::Integer(n.into()),
            _ => return Err("number outside integer profile".into()),
        },
        Value::Array(a) => Cbor::Array(
            a.iter()
                .map(|v| profile(v, depth + 1))
                .collect::<std::result::Result<_, _>>()?,
        ),
        Value::Object(m) => Cbor::Map(
            m.iter()
                .map(|(k, v)| Ok((Cbor::Text(k.clone()), profile(v, depth + 1)?)))
                .collect::<std::result::Result<_, String>>()?,
        ),
    })
}
fn encode_json(rule: &str, value: &Value) -> std::result::Result<Vec<u8>, String> {
    coglet_types_current::encode(rule, &profile(value, 0)?)
}
fn request_timeout_ms(remaining: Duration) -> u64 {
    // The wire timer starts later inside Session::request. Round UP so its
    // millisecond encoding cannot expire before our absolute local deadline and
    // surface a generic transport error instead. The absolute outer timeout and
    // per-poll check remain unchanged; this grants no additional I/O lifetime.
    remaining.as_nanos().div_ceil(1_000_000).clamp(1, 60000) as u64
}

fn random_id() -> String {
    hex::encode(&SecretKey::generate().to_bytes()[..16])
}
fn check_receipt(receipt: &Value, id: &str) -> Result<bool> {
    if receipt["operation_id"] != id {
        return Err(InboxError::Conflict);
    }
    match receipt["state"].as_str() {
        Some("applied") => Ok(true),
        Some("queued") => Ok(false),
        _ => Err(InboxError::Refused),
    }
}
fn find_line(bytes: &[u8], id: &str) -> Result<Option<Vec<u8>>> {
    let mut found = None;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if line.last() != Some(&b'\n') {
            return Err(InboxError::Conflict);
        }
        let message: Value = serde_json::from_slice(line).map_err(|_| InboxError::Conflict)?;
        encode_json("inbox-message", &message).map_err(|_| InboxError::Conflict)?;
        let mut canonical = serde_json::to_vec(&message).map_err(|_| InboxError::Conflict)?;
        canonical.push(b'\n');
        if canonical != line {
            return Err(InboxError::Conflict);
        }
        if message["id"] == id {
            if found.is_some() {
                return Err(InboxError::Conflict);
            }
            found = Some(line.to_vec());
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "session_inbox_tests.rs"]
mod tests;
