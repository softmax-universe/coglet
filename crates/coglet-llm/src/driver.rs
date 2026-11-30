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
    Admission, Call, Gateway, Provider, Result, db, delivery::Delivery, encode_json,
    recovery::RequestState,
};
use coglet_types::encode_typed;
use rusqlite::{TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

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
    /// Refused or failed for this binding alone (no route, rate limit, budget, unknown
    /// account, storage or schema failure). Nothing was sent to a provider for an
    /// unadmitted request; other bindings are unaffected.
    pub rejected: Vec<String>,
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
            WHEN EXISTS(SELECT 1 FROM driver_bindings WHERE ordinal=NEW.ordinal
                OR (coglet=NEW.coglet AND id=NEW.id)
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
        // Refuse at bind time anything the pump could never use: bindings are immutable,
        // so an unusable one would otherwise stay forever.
        encode_typed("coglet-id", &t.coglet)?;
        for request in &requests {
            let model = request["model"].as_str().ok_or("model")?;
            if request["capability"] != "llm.complete" {
                return Err("unsupported capability".into());
            }
            if !self.routes.contains_key(model) {
                return Err("unsupported route".into());
            }
            let probe = json!({"id":"0".repeat(32),"sender":t.router,"index":0,
                "event":{"source":t.router,"seq":1,"logical_time":1,"kind":"llm.reply",
                "payload":{},"correlation_id":request["correlation_id"]}});
            encode_json("inbox-message", &probe)?;
        }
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

    /// The gateway call a binding must be admitted as, or `None` when the committed
    /// request has no supported route.
    fn expected_call(&self, b: &Binding) -> Option<Call> {
        let route = self.routes.get(b.request["model"].as_str()?)?.clone();
        Some(Call {
            coglet: b.coglet.clone(),
            request: b.request.clone(),
            provider: route.provider,
            ceiling: route.ceiling,
        })
    }

    /// Advance every bound request as far as current authority and the receiver
    /// allow. Safe to call repeatedly and after a restart; a provider is called at
    /// most once per request, only from a durable `queued` state. A failure of one
    /// binding is contained in that binding's `rejected`/`conflicts` entry and never
    /// stops the others; only an unreadable binding table fails the whole pump. Report
    /// entries are request IDs, which are unique per coglet only.
    pub fn pump(
        &mut self,
        now_ms: u64,
        receiver: &mut impl Receiver,
        provider: &mut impl Provider,
    ) -> Result<Report> {
        let mut report = Report::default();
        let bindings = self.bindings()?;
        let mut skip: HashSet<(String, String)> = HashSet::new();
        let key = |b: &Binding| (b.coglet.clone(), b.id.clone());
        // Admission (exact request, route and target; idempotent). An existing row is
        // never trusted by presence: it must equal the committed binding and route.
        for b in &bindings {
            let Some(expected) = self.expected_call(b) else {
                report.rejected.push(b.id.clone());
                skip.insert(key(b));
                continue;
            };
            match self.request_state(&b.coglet, &b.id) {
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    skip.insert(key(b));
                }
                Ok(Some(existing)) => {
                    let same = matches!(
                        (
                            encode_json("llm-request", &existing.call.request),
                            encode_json("llm-request", &expected.request)
                        ),
                        (Ok(a), Ok(b)) if a == b
                    ) && existing.call.provider == expected.provider
                        && existing.call.ceiling == expected.ceiling;
                    if !same {
                        report.conflicts.push(b.id.clone());
                        skip.insert(key(b));
                    }
                }
                Ok(None) => {
                    if receiver.authorize(&b.coglet).is_err() {
                        report.denied.push(b.id.clone());
                        continue;
                    }
                    let admitted = self.enqueue_exact_at(
                        Admission {
                            coglet: &b.coglet,
                            llm_complete_granted: true,
                        },
                        &expected,
                        now_ms,
                    );
                    if admitted.is_err() {
                        // Rate limit, budget, unknown account or clock refusal: nothing
                        // was admitted and no provider I/O happened. Others proceed.
                        report.rejected.push(b.id.clone());
                        skip.insert(key(b));
                    }
                }
            }
        }
        // Dispatch exactly the bound, queued requests in committed order. Authorization
        // is checked before the claim (the request stays queued; other coglets proceed)
        // and again inside it. Rows that are not bound are never claimed here.
        for b in &bindings {
            if skip.contains(&key(b)) {
                continue;
            }
            match self.request_state(&b.coglet, &b.id) {
                Ok(Some(r)) if matches!(r.state, RequestState::Queued) => {}
                Ok(_) => continue,
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    skip.insert(key(b));
                    continue;
                }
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
                Err(_) => {
                    // A claim that never committed leaves the row queued (retryable).
                    // Once claimed, the durable state is `uncertain`: no resend, only
                    // reconciliation.
                    match self.request_state(&b.coglet, &b.id) {
                        Ok(Some(r)) if matches!(r.state, RequestState::Queued) => {
                            report.rejected.push(b.id.clone())
                        }
                        _ => {}
                    }
                }
            }
        }
        // Delivery: terminal -> immutable intent -> ordinary inbox -> confirmed line.
        for b in &bindings {
            if skip.contains(&key(b)) {
                continue;
            }
            let record = match self.request_state(&b.coglet, &b.id) {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    continue;
                }
            };
            let delivery: Delivery = match record.state {
                RequestState::Uncertain => {
                    report.uncertain.push(b.id.clone());
                    continue;
                }
                RequestState::Terminal { .. } => {
                    match self.reply_delivery(&b.coglet, &b.id, &b.router, &b.message_id, b.seq, 1)
                    {
                        Ok(d) => d,
                        Err(_) => {
                            report.rejected.push(b.id.clone());
                            continue;
                        }
                    }
                }
                RequestState::DeliveryIntent { delivery, .. } => delivery,
                RequestState::ConfirmedInbox { .. } | RequestState::Queued => continue,
            };
            // An intent recorded by anyone else must still be exactly this binding's.
            let m = &delivery.message;
            if m["id"] != b.message_id.as_str()
                || m["sender"] != b.router.as_str()
                || m["event"]["source"] != b.router.as_str()
                || m["event"]["seq"] != b.seq
            {
                report.conflicts.push(b.id.clone());
                continue;
            }
            if receiver.deliver(&delivery.message).is_err() {
                report.pending_delivery.push(b.id.clone());
                continue;
            }
            match receiver.inbox_line(&b.message_id) {
                Ok(Some(line)) => match self.record_inbox(&b.coglet, &b.id, &line) {
                    Ok(_) => report.confirmed.push(b.id.clone()),
                    Err(_) => report.rejected.push(b.id.clone()),
                },
                _ => report.pending_delivery.push(b.id.clone()),
            }
        }
        Ok(report)
    }
}
