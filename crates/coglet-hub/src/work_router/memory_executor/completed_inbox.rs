//! Trusted-local sole-Store completed-memory receiver fence. No service wiring.
#[cfg(test)]
#[path = "completed_inbox_qualification.rs"]
mod qualification;
use super::*;
use crate::session_inbox::{InboxError, InboxFence, SessionInbox};
use coglet_proto::transport::Session;
use std::{
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};

type InboxResult<T> = std::result::Result<T, InboxError>;
struct Bounds {
    unix: u64,
    logical: u64,
    adapter: u64,
}
impl Bounds {
    fn check(&self, now: adapter::AdapterNow) -> Result<()> {
        if now.work.unix_s.is_none_or(|n| n >= self.unix)
            || now.work.logical_us.is_none_or(|n| n >= self.logical)
            || now.adapter_us.is_none_or(|n| n >= self.adapter)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

/// Trusted embedding inputs, not wire authentication or a disclosure lease.
/// Receiver witnesses independently pin each actual method on the Session peer.
pub struct CompletedMemoryDelivery {
    pub execution: Witness,
    pub receiver: [Witness; 3],
    pub adapter: adapter::AdapterEpoch,
    pub request: String,
    pub expected: Value,
    pub message: Value,
    pub mode: MemoryFinish,
    pub max_inbox_bytes: usize,
}
struct Owner {
    store: Store,
    high: Option<adapter::AdapterNow>,
}
struct CompletedWorkInboxFence {
    owner: Mutex<Owner>,
    failed: std::sync::atomic::AtomicBool,
    pin: CompletedMemoryDelivery,
    clock: Box<dyn Fn() -> adapter::AdapterNow + Send + Sync>,
    binding: String,
}

/// Opaque receiver channel: private decoded bytes never cross the async public
/// return boundary. Results are retained with current authority and audit in the
/// sole Store. This is not an export/read lease or a private-service opt-in.
/// ```compile_fail
/// use coglet_hub::work_router::CompletedMemoryInbox;
/// async fn raw(c: CompletedMemoryInbox) { c.inbox_line("id").await; }
/// ```
pub struct CompletedMemoryInbox {
    channel: SessionInbox,
    fence: Arc<CompletedWorkInboxFence>,
    timeout: Duration,
}
// Fields drop in order: private bytes are destroyed before capacity is released,
// including when a blocking worker outlives its abandoned async waiter.
struct RetainedLine {
    line: Option<Vec<u8>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
impl RetainedLine {
    fn retain(
        self,
        fence: &CompletedWorkInboxFence,
        deadline: tokio::time::Instant,
    ) -> InboxResult<()> {
        fence.retain_line(self.line.as_deref(), deadline)
    }
}
impl CompletedMemoryInbox {
    /// Send only the immutable original intent; no caller substitution or new ID.
    pub async fn deliver(&self) -> InboxResult<()> {
        self.channel.deliver(&self.fence.pin.message).await
    }
    /// Read and atomically retain the exact receiver-allocated line locally.
    /// Returns no bytes/presence bit. Absence is a checked no-op, not a durable
    /// negative receipt. Once the retention worker starts, waiter timeout/drop
    /// does not cancel its authorized local transaction; retry uses the same ID.
    pub async fn retain_inbox_line(&self) -> InboxResult<()> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        let id = self.fence.pin.message["id"]
            .as_str()
            .ok_or(InboxError::Invalid)?;
        let line = self.channel.inbox_line(id).await?;
        self.retain_decoded(line, deadline).await
    }
    // Internal only: no raw result escapes the opaque channel. Kept as a seam
    // for deterministic decoded-read/revocation and abandoned-waiter controls.
    async fn retain_decoded(
        &self,
        line: Option<Vec<u8>>,
        deadline: tokio::time::Instant,
    ) -> InboxResult<()> {
        let retained = RetainedLine {
            line,
            _permit: self.channel.reserve_worker()?,
        };
        let fence = self.fence.clone();
        tokio::time::timeout_at(
            deadline,
            tokio::task::spawn_blocking(move || {
                if tokio::time::Instant::now() >= deadline {
                    return Err(InboxError::Deadline);
                }
                retained.retain(&fence, deadline)
            }),
        )
        .await
        .map_err(|_| InboxError::Deadline)?
        .map_err(|_| InboxError::Unavailable)?
    }
}

/// Constructs the pinned channel AND fence together. The supplied Session must
/// be the enrolled connection owned by the trusted local embedding. No new ID is
/// allocated here, including after uncertainty. This does not enable private ingress.
pub fn completed_memory_inbox(
    store: Store,
    session: Session,
    pin: CompletedMemoryDelivery,
    timeout: Duration,
    clock: impl Fn() -> adapter::AdapterNow + Send + Sync + 'static,
) -> Result<CompletedMemoryInbox> {
    let receiver = &pin.receiver[0];
    for (w, method) in pin
        .receiver
        .iter()
        .zip(["hub.inbox", "hub.receipt", "manage.read"])
    {
        if w.device != session.peer()
            || w.hub != session.local()
            || session.role() != coglet_proto::transport::Role::Hub
            || w.hub != pin.execution.hub
            || w.device != pin.execution.device
            || w.target != pin.execution.target
            || w.scope.actor != pin.execution.scope.actor
            || w.scope.ticket != pin.execution.scope.ticket
            || w.hub != receiver.hub
            || w.target != receiver.target
            || w.scope.actor != receiver.scope.actor
            || w.scope.ticket != receiver.scope.ticket
            || w.grant.method != method
        {
            return Err(Error::Denied);
        }
    }
    if pin.message["sender"] != receiver.scope.actor
        || pin.message["event"]["source"] != receiver.scope.actor
        || pin.message.get("index").is_some()
    {
        return Err(Error::Denied);
    }
    let id = pin.message["id"].as_str().ok_or(Error::Invalid)?.to_owned();
    let mut probe = pin.message.clone();
    probe["index"] = json!(0);
    if !adapter_message_valid(&probe) {
        return Err(Error::Invalid);
    }
    let channel = SessionInbox::new(
        session,
        receiver.device,
        receiver.target.clone(),
        receiver.scope.clone(),
        timeout,
        pin.max_inbox_bytes,
    )
    .map_err(|_| Error::Invalid)?;
    let binding = serde_json::to_string(
        &json!({"execution":WitnessPin::of(&pin.execution),"receiver":pin.receiver.iter().map(WitnessPin::of).collect::<Vec<_>>(),"adapter":pin.adapter,"expected":pin.expected,"message":pin.message,"max":pin.max_inbox_bytes}),
    )?;
    if binding.len() > 65536 {
        return Err(Error::Full);
    }
    let fence = Arc::new(CompletedWorkInboxFence {
        owner: Mutex::new(Owner { store, high: None }),
        failed: std::sync::atomic::AtomicBool::new(false),
        pin,
        clock: Box::new(clock),
        binding,
    });
    let _ = fence.observe(None, None, true).map_err(|_| Error::Denied)?;
    // The retained ID is not assumed equal to the Work request ID.
    if fence.pin.message["id"] != id {
        return Err(Error::Denied);
    }
    let channel = channel
        .with_fence(fence.clone())
        .map_err(|_| Error::Denied)?;
    Ok(CompletedMemoryInbox {
        channel,
        fence,
        timeout,
    })
}
fn adapter_message_valid(v: &Value) -> bool {
    encode(v).is_ok_and(|b| {
        coglet_types_current::decode_profile(&b)
            .is_ok_and(|v| coglet_types_current::validate("inbox-message", &v).is_ok())
    })
}
impl CompletedWorkInboxFence {
    fn retain_line(&self, line: Option<&[u8]>, deadline: tokio::time::Instant) -> InboxResult<()> {
        let mut owner = self.owner.lock().map_err(|_| InboxError::Unavailable)?;
        if self.failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(InboxError::Refused);
        }
        let result = (|| -> Result<()> {
            let Owner { store, high } = &mut *owner;
            let tx = store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let bounds = self.gate(&tx, high)?;
            bounds.check(self.sample(high)?)?;
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Denied);
            }
            let binding: String = tx.query_row(
                "SELECT body FROM work_memory_deliveries_v1 WHERE request=?1",
                [&self.pin.request],
                |r| r.get(0),
            )?;
            if binding != self.binding {
                return Err(Error::Denied);
            }
            self.check_line(line).map_err(|_| Error::Denied)?;
            let old: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT line FROM work_memory_delivery_results_v1 WHERE request=?1",
                    [&self.pin.request],
                    |r| r.get(0),
                )
                .optional()?;
            match (old, line) {
                (Some(old), Some(line)) if old == line => {}
                (None, Some(line)) => {
                    // Canonical indexed JSONL only, never a reconstructed index.
                    if line.len() > 65536 {
                        return Err(Error::Full);
                    }
                    let v: Value = serde_json::from_slice(line)?;
                    let mut canonical = serde_json::to_vec(&v)?;
                    canonical.push(b'\n');
                    if canonical != line {
                        return Err(Error::Denied);
                    }
                    one(tx.execute(
                        "INSERT INTO work_memory_delivery_results_v1(request,line) VALUES(?1,?2)",
                        params![self.pin.request, line],
                    )?)?;
                    audit(
                        &tx,
                        json!({"method":"work.memory.delivery.result","request":self.pin.request,"target":self.pin.receiver[0].target,"delivery":self.pin.message["id"],"outcome":"retained"}),
                    )?;
                }
                (None, None) => {} // Absence is not a retained terminal claim.
                _ => return Err(Error::Denied),
            }
            // Retention is the only private-byte handoff. Authorization, bytes,
            // metadata audit and final fresh time all share this exact writer.
            let bounds = self.gate(&tx, high)?;
            bounds.check(self.sample(high)?)?;
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Denied);
            }
            tx.commit()?;
            Ok(())
        })();
        result.map_err(|_| {
            self.failed
                .store(true, std::sync::atomic::Ordering::Release);
            InboxError::Refused
        })
    }
    fn sample(&self, high: &mut Option<adapter::AdapterNow>) -> Result<adapter::AdapterNow> {
        let n = (self.clock)();
        if n.adapter_us.is_none()
            || n.work.unix_s.is_none()
            || n.work.logical_us.is_none()
            || high.is_some_and(|o| {
                n.adapter_us < o.adapter_us
                    || n.work.unix_s < o.work.unix_s
                    || n.work.logical_us < o.work.logical_us
            })
        {
            return Err(Error::Denied);
        }
        *high = Some(n);
        Ok(n)
    }
    fn gate(&self, tx: &Transaction<'_>, high: &mut Option<adapter::AdapterNow>) -> Result<Bounds> {
        let now = self.sample(high)?;
        adapter::check_executor_epoch_tx(tx, &self.pin.adapter, &self.pin.execution, &now)?;
        for w in &self.pin.receiver {
            check_witness(tx, &WitnessPin::of(w), Some(w), now.work.unix_s)?;
        }
        let (item, _) = gate(
            tx,
            &self.pin.execution,
            &self.pin.request,
            &self.pin.expected,
            true,
            now.work,
            true,
        )?;
        if item.state != "terminal"
            || item
                .terminal
                .as_ref()
                .is_none_or(|t| t["status"] != "succeeded")
        {
            return Err(Error::Denied);
        }
        let (_, binding) = completed_tx(
            tx,
            &self.pin.execution,
            &self.pin.request,
            &self.pin.expected,
            true,
            now.work,
        )?;
        original(tx, &self.pin.execution, &binding, now.work, self.pin.mode)?;
        // All rows below have just been authenticated in this SAME writer.
        // Extract deadlines once; final clock comparison performs no SQL, chain
        // hashing or signature work before the actual transport poll.
        let intent: Intent = serde_json::from_value(binding["intent"].clone())?;
        let mut unix = intent.deadline_unix_s;
        for w in std::iter::once(&self.pin.execution).chain(self.pin.receiver.iter()) {
            let (grant, scope): (String,String) = tx.query_row(
                "SELECT g.expires,s.expires FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?4 AND s.target=?5",
                params![w.hub.to_string(),w.scope.actor,w.scope.ticket.as_deref().unwrap_or_default(),w.grant.method,w.target],
                |r|Ok((r.get(0)?,r.get(1)?)))?;
            for raw in [grant, scope] {
                unix = unix.min(raw.parse().map_err(|_| Error::Denied)?);
            }
            let signed:String=tx.query_row("SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",params![w.hub.to_string(),w.target,w.device.to_string()],|r|r.get(0))?;
            let signed: Value = serde_json::from_str(&signed)?;
            unix = unix.min(
                signed["statement"]["expires"]
                    .as_u64()
                    .ok_or(Error::Denied)?,
            );
        }
        let body: String = tx.query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![self.pin.execution.target, intent.id],
            |r| r.get(0),
        )?;
        let retained: Value = serde_json::from_str(&body)?;
        let grants: Vec<memory::AccessGrant> =
            serde_json::from_value(retained["observation"]["grants"].clone())?;
        for g in &grants {
            unix = unix.min(g.expires_unix_s);
        }
        if matches!(self.pin.mode, MemoryFinish::Executed) {
            let writes: Vec<ActorWrite> = serde_json::from_value(binding["writes"].clone())?;
            for grant in grants.iter().filter(|_| !writes.is_empty()) {
                let key = serde_json::to_string(&json!([
                    grant.source,
                    self.pin.execution.scope.actor,
                    memory::Purpose::Write
                ]))?;
                let body: String = tx.query_row(
                    "SELECT body FROM scoped_memory_grants WHERE key=?1",
                    [key],
                    |r| r.get(0),
                )?;
                let g: memory::AccessGrant = serde_json::from_str(&body)?;
                unix = unix.min(g.expires_unix_s);
            }
        }
        Ok(Bounds {
            unix,
            logical: item.local_deadline,
            adapter: self.pin.adapter.expires_us,
        })
    }
    fn request(&self, r: &Value) -> Result<()> {
        let w = &self.pin.receiver[0];
        let mut context = json!({"actor":w.scope.actor});
        if let Some(t) = &w.scope.ticket {
            context["ticket"] = json!(t);
        }
        if r["target"] != w.target
            || r["timeout_ms"].as_u64().is_none_or(|n| n == 0 || n > 60000)
            || r.as_object().is_none_or(|o| {
                o.keys().any(|k| {
                    ![
                        "method",
                        "target",
                        "params",
                        "context",
                        "correlation_id",
                        "timeout_ms",
                    ]
                    .contains(&k.as_str())
                })
            })
        {
            return Err(Error::Denied);
        }
        let id = self.pin.message["id"].as_str().ok_or(Error::Denied)?;
        match r["method"].as_str() {
            Some("hub.inbox") => {
                if matches!(self.pin.mode, MemoryFinish::Reconciled) {
                    return Err(Error::Denied);
                }
                let mut p = context;
                p["message"] = self.pin.message.clone();
                if r["params"] != p || r["correlation_id"] != id || r.get("context").is_some() {
                    return Err(Error::Denied);
                }
            }
            Some("hub.receipt")
                if r["context"] == context && r["params"] == json!({"operation_id":id}) => {}
            Some("manage.read") if r["context"] == context => {
                let p = &r["params"];
                if p.as_object().is_none_or(|o| o.len() != 3)
                    || p["path"] != "/data/inbox.jsonl"
                    || p["offset"]
                        .as_u64()
                        .is_none_or(|n| n > self.pin.max_inbox_bytes as u64)
                    || p["limit"].as_u64() != Some(65536)
                {
                    return Err(Error::Denied);
                }
            }
            _ => return Err(Error::Denied),
        }
        Ok(())
    }
    fn observe(
        &self,
        request: Option<&Value>,
        mut poll: Option<&mut dyn FnMut() -> Poll<InboxResult<Value>>>,
        install: bool,
    ) -> InboxResult<Poll<InboxResult<Value>>> {
        let mut owner = self.owner.lock().map_err(|_| InboxError::Unavailable)?;
        if self.failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(InboxError::Refused);
        }
        let result = (|| -> Result<_> {
            if let Some(r) = request {
                self.request(r)?;
            }
            let Owner { store, high, .. } = &mut *owner;
            let tx = store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            self.gate(&tx, high)?;
            let id = self.pin.message["id"].as_str().ok_or(Error::Denied)?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT body FROM work_memory_deliveries_v1 WHERE request=?1",
                    [&self.pin.request],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                if old != self.binding {
                    return Err(Error::Denied);
                }
            } else if install && matches!(self.pin.mode, MemoryFinish::Executed) {
                let n: i64 =
                    tx.query_row("SELECT COUNT(*) FROM work_memory_deliveries_v1", [], |r| {
                        r.get(0)
                    })?;
                if n >= 4096 {
                    return Err(Error::Full);
                }
                one(tx.execute(
                    "INSERT INTO work_memory_deliveries_v1 VALUES(?1,?2,?3,?4)",
                    params![
                        self.pin.request,
                        self.pin.receiver[0].target,
                        id,
                        self.binding
                    ],
                )?)?;
                audit(
                    &tx,
                    json!({"method":"work.memory.delivery","request":self.pin.request,"target":self.pin.receiver[0].target,"delivery":id,"outcome":"retained"}),
                )?;
            } else {
                return Err(Error::Denied);
            }
            let bounds = self.gate(&tx, high)?;
            bounds.check(self.sample(high)?)?; // Pure fresh check AFTER all SQL/hash/signature work.
            let result = match poll.as_mut() {
                Some(p) => p(),
                None => Poll::Pending,
            };
            let bounds = self.gate(&tx, high)?;
            bounds.check(self.sample(high)?)?; // Final pure time check after expensive validation.
            if matches!(result, Poll::Ready(Err(_))) {
                return Err(Error::Denied);
            }
            tx.commit()?; // Including authorized Pending clock high-water.
            Ok(result)
        })();
        result.map_err(|_| {
            self.failed
                .store(true, std::sync::atomic::Ordering::Release);
            InboxError::Refused
        })
    }
}
impl InboxFence for CompletedWorkInboxFence {
    fn poll(
        &self,
        r: &Value,
        p: &mut dyn FnMut() -> Poll<InboxResult<Value>>,
    ) -> InboxResult<Poll<InboxResult<Value>>> {
        self.observe(Some(r), Some(p), false)
    }
    fn check_return(
        &self,
        target: &str,
        scope: &coglet_proto::authority::Scope,
        id: &str,
    ) -> InboxResult<()> {
        if target != self.pin.receiver[0].target
            || scope.actor != self.pin.receiver[0].scope.actor
            || scope.ticket != self.pin.receiver[0].scope.ticket
            || self.pin.message["id"] != id
        {
            self.failed
                .store(true, std::sync::atomic::Ordering::Release);
            return Err(InboxError::Refused);
        }
        self.observe(None, None, false).map(|_| ())
    }
    fn check_line(&self, line: Option<&[u8]>) -> InboxResult<()> {
        if let Some(line) = line {
            let valid = serde_json::from_slice::<Value>(line).is_ok_and(|mut v| {
                let index = v.as_object_mut().and_then(|o| o.remove("index"));
                index.is_some_and(|n| n.as_u64().is_some()) && v == self.pin.message
            });
            if !valid {
                self.failed
                    .store(true, std::sync::atomic::Ordering::Release);
                return Err(InboxError::Conflict);
            }
        }
        Ok(())
    }
    fn recheck(&self) -> Duration {
        Duration::from_millis(10)
    }
}
