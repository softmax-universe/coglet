//! Committed-outbox driver: the production composition of admission, dispatch and
//! delivery for one gateway database. It adds no wire method and owns no policy.
//!
//! Custody order (every step is durable before the next one and resumable after a
//! crash, with no automatic provider resend):
//!
//! 1. `bind_step`: committed requests of one step are bound, immutably, to the
//!    receiving target, trace, step, router sender, stable message ID and sequence.
//!    Nothing is admitted or sent here.
//! 2. `pump`: bound requests are admitted through `enqueue_exact_at`, claimed and
//!    dispatched with the CURRENT ABI-LLM authorization rechecked at both ends,
//!    then the terminal reply becomes an immutable delivery intent, is appended
//!    through the receiver's ordinary `hub.inbox` and finally confirmed from the
//!    exact line the receiver allocated.
//!
//! A request whose claim is `uncertain` is only ever reconciled, never resent.
use crate::{
    Admission, Call, Gateway, Provider, Result, db,
    delivery::Delivery,
    encode_json,
    recovery::{AdmissionError, RequestState},
};
use rusqlite::{TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The runtime/hub side of the outbox. Implementations talk to the actual
/// receiver (an authenticated `hub.inbox`/grant surface); they never see a secret.
pub trait Receiver {
    /// Current `llm.complete` grant and generation for `coglet`, read at call time.
    /// `Err` (missing, revoked, stale) denies. Called before admission, before the
    /// durable claim and again inside the claim, so a revoke is never missed by a
    /// value cached across a blocking wait.
    fn authorize(&mut self, coglet: &str) -> Result<()>;
    /// Ordinary `hub.inbox` append of exactly this message. Idempotent by `id`.
    fn deliver(&mut self, message: &Value) -> Result<()>;
    /// Exact canonical JSONL line the receiver allocated for message `id`, once
    /// durable. `None` means not yet visible; it is never predicted.
    fn inbox_line(&mut self, id: &str) -> Result<Option<Vec<u8>>>;
}

/// Where one committed step is delivered. Pins come from the trusted host, never
/// from guest output.
#[derive(Clone, Copy, Debug)]
pub struct StepTarget<'a> {
    pub coglet: &'a str,
    /// Sender identity the receiving runtime pins for `llm.reply`.
    pub router: &'a str,
    /// Opaque receiving runtime/device pin.
    pub target: &'a str,
    pub trace: &'a str,
    pub step: u64,
    /// The receiver's source sequence must exceed this and every earlier binding.
    pub seq_floor: u64,
}

/// Progress of one `pump`. Request IDs only: no reply text, no error text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Requests whose provider call completed in this pump.
    pub dispatched: Vec<String>,
    /// Requests whose reply line is now confirmed from the receiver.
    pub confirmed: Vec<String>,
    /// Stopped by current authorization; left unadmitted or queued, not claimed.
    pub denied: Vec<String>,
    /// Claim exists without a definitive receipt. Reconciliation only.
    pub uncertain: Vec<String>,
    /// Terminal or intent recorded but delivery/confirmation not complete yet.
    pub pending_delivery: Vec<String>,
    /// An existing gateway row differs from the committed binding (request, provider
    /// or ceiling). It is neither dispatched nor delivered.
    pub conflicts: Vec<String>,
}

struct Binding {
    coglet: String,
    id: String,
    router: String,
    message_id: String,
    seq: u64,
    request: Value,
}

fn framed(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// Stable 32-hex message ID: identical for every retry of the same original request.
fn message_id(t: &StepTarget<'_>, id: &str) -> String {
    let step = t.step.to_be_bytes();
    let digest = Sha256::digest(framed(&[
        b"coglet-llm/driver/message/v1",
        t.target.as_bytes(),
        t.trace.as_bytes(),
        &step,
        t.coglet.as_bytes(),
        id.as_bytes(),
    ]));
    hex_prefix(&digest)
}
fn hex_prefix(digest: &[u8]) -> String {
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn init(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS driver_bindings (
            ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
            coglet TEXT NOT NULL, id TEXT NOT NULL, router TEXT NOT NULL,
            target TEXT NOT NULL, trace TEXT NOT NULL, step INTEGER NOT NULL,
            request BLOB NOT NULL, message_id TEXT NOT NULL, seq INTEGER NOT NULL,
            UNIQUE(coglet,id), UNIQUE(router,message_id), UNIQUE(router,seq));
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_update BEFORE UPDATE ON driver_bindings
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_delete BEFORE DELETE ON driver_bindings
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_replace BEFORE INSERT ON driver_bindings
            WHEN EXISTS(SELECT 1 FROM driver_bindings WHERE (coglet=NEW.coglet AND id=NEW.id)
                OR (router=NEW.router AND message_id=NEW.message_id)
                OR (router=NEW.router AND seq=NEW.seq))
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;",
    )
    .map_err(db)
}

impl Gateway {
    /// Bind every committed request of `record` to `t`. Requires current
    /// authorization; a denied coglet writes nothing. An original-ID retry with the
    /// same target/trace/step/request is a no-op; any difference is refused.
    pub fn bind_step(
        &mut self,
        t: &StepTarget<'_>,
        record: &Value,
        receiver: &mut impl Receiver,
    ) -> Result<Vec<String>> {
        let requests = crate::delivery::committed_requests(record);
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        receiver
            .authorize(t.coglet)
            .map_err(|_| "permission_denied".to_owned())?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let mut ids = Vec::new();
        for request in requests {
            let raw = encode_json("llm-request", &request)?;
            let id = request["id"].as_str().ok_or("id")?.to_owned();
            let old: Option<(String, String, String, i64, Vec<u8>)> = tx
                .query_row(
                    "SELECT router,target,trace,step,request FROM driver_bindings WHERE coglet=? AND id=?",
                    params![t.coglet, id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })
                .map_err(db)?;
            if let Some((router, target, trace, step, request)) = old {
                if router != t.router
                    || target != t.target
                    || trace != t.trace
                    || u64::try_from(step).ok() != Some(t.step)
                    || request != raw
                {
                    return Err("binding conflict".into());
                }
                ids.push(id);
                continue;
            }
            let top: Option<i64> = tx
                .query_row(
                    "SELECT MAX(seq) FROM driver_bindings WHERE router=?",
                    [t.router],
                    |r| r.get(0),
                )
                .map_err(db)?;
            let seq = u64::try_from(top.unwrap_or(0))
                .map_err(|_| "sequence")?
                .max(t.seq_floor)
                .checked_add(1)
                .ok_or("sequence overflow")?;
            tx.execute(
                "INSERT INTO driver_bindings(coglet,id,router,target,trace,step,request,message_id,seq)
                 VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    t.coglet,
                    id,
                    t.router,
                    t.target,
                    t.trace,
                    i64::try_from(t.step).map_err(|_| "step")?,
                    raw,
                    message_id(t, &id),
                    i64::try_from(seq).map_err(|_| "sequence")?
                ],
            )
            .map_err(db)?;
            ids.push(id);
        }
        tx.commit().map_err(db)?;
        Ok(ids)
    }

    fn bindings(&self) -> Result<Vec<Binding>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT coglet,id,router,message_id,seq,request FROM driver_bindings ORDER BY ordinal",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                ))
            })
            .map_err(db)?;
        let mut out = Vec::new();
        for row in rows {
            let (coglet, id, router, message_id, seq, raw) = row.map_err(db)?;
            out.push(Binding {
                coglet,
                id,
                router,
                message_id,
                seq: u64::try_from(seq).map_err(|_| "sequence")?,
                request: crate::decode_json("llm-request", &raw)?,
            });
        }
        Ok(out)
    }

    /// Advance every bound request as far as current authority and the receiver
    /// allow. Safe to call repeatedly and after a restart; a provider is called at
    /// most once per request, only from a durable `queued` state.
    pub fn pump(
        &mut self,
        now_ms: u64,
        receiver: &mut impl Receiver,
        provider: &mut impl Provider,
    ) -> Result<Report> {
        let mut report = Report::default();
        let bindings = self.bindings()?;
        // Admission (exact request, route and target; idempotent). An existing row is
        // never trusted by presence: it must equal the committed binding and route.
        let mut skip: Vec<&str> = Vec::new();
        for b in &bindings {
            let model = b.request["model"].as_str().ok_or("model")?;
            let route = self.routes.get(model).ok_or("unsupported route")?.clone();
            let expected = Call {
                coglet: b.coglet.clone(),
                request: b.request.clone(),
                provider: route.provider,
                ceiling: route.ceiling,
            };
            if let Some(existing) = self.request_state(&b.coglet, &b.id)? {
                let same = encode_json("llm-request", &existing.call.request)?
                    == encode_json("llm-request", &expected.request)?
                    && existing.call.provider == expected.provider
                    && existing.call.ceiling == expected.ceiling;
                if !same {
                    report.conflicts.push(b.id.clone());
                    skip.push(&b.id);
                }
                continue;
            }
            if receiver.authorize(&b.coglet).is_err() {
                report.denied.push(b.id.clone());
                continue;
            }
            match self.enqueue_exact_at(
                Admission {
                    coglet: &b.coglet,
                    llm_complete_granted: true,
                },
                &expected,
                now_ms,
            ) {
                Ok(_) => {}
                Err(AdmissionError::Rejected(e)) => return Err(e),
                Err(other) => return Err(other.to_string()),
            }
        }
        // Dispatch exactly the bound, queued requests in committed order. Authorization
        // is checked before the claim (the request stays queued; other coglets proceed)
        // and again inside it. Rows that are not bound are never claimed here.
        for b in &bindings {
            if skip.contains(&b.id.as_str()) {
                continue;
            }
            if !matches!(
                self.request_state(&b.coglet, &b.id)?.map(|r| r.state),
                Some(RequestState::Queued)
            ) {
                continue;
            }
            if receiver.authorize(&b.coglet).is_err() {
                report.denied.push(b.id.clone());
                continue;
            }
            let outcome = self.dispatch_exact_checked(
                &b.coglet,
                &b.id,
                |call| receiver.authorize(&call.coglet),
                |call| provider.complete(call),
            );
            match outcome {
                Ok(true) => report.dispatched.push(b.id.clone()),
                Ok(false) => {}
                // The durable claim stays `uncertain`: no resend, only reconciliation.
                Err(_) => report.uncertain.push(b.id.clone()),
            }
        }
        // Delivery: terminal -> immutable intent -> ordinary inbox -> confirmed line.
        for b in &bindings {
            if skip.contains(&b.id.as_str()) {
                continue;
            }
            let Some(record) = self.request_state(&b.coglet, &b.id)? else {
                continue;
            };
            let delivery: Delivery = match record.state {
                RequestState::Uncertain => {
                    if !report.uncertain.contains(&b.id) {
                        report.uncertain.push(b.id.clone());
                    }
                    continue;
                }
                RequestState::Terminal { .. } => {
                    self.reply_delivery(&b.coglet, &b.id, &b.router, &b.message_id, b.seq, 1)?
                }
                RequestState::DeliveryIntent { delivery, .. } => delivery,
                RequestState::ConfirmedInbox { .. } => {
                    continue;
                }
                RequestState::Queued => continue,
            };
            if receiver.deliver(&delivery.message).is_err() {
                report.pending_delivery.push(b.id.clone());
                continue;
            }
            match receiver.inbox_line(&b.message_id) {
                Ok(Some(line)) => {
                    self.record_inbox(&b.coglet, &b.id, &line)?;
                    report.confirmed.push(b.id.clone());
                }
                _ => report.pending_delivery.push(b.id.clone()),
            }
        }
        Ok(report)
    }
}
