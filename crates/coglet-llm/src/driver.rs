//! Committed-outbox driver: the production composition of admission, dispatch and
//! delivery for one gateway database. It adds no wire method and owns no policy.
//!
//! Custody order (every step is durable before the next one and resumable after a
//! crash, with no automatic provider resend):
//!
//! 1. `bind_step`: committed requests of one step are bound, immutably, to the
//!    receiving target, trace, step, router sender, stable message ID and the
//!    receiver's sequence floor. Nothing is admitted or sent here.
//! 2. `pump`: bound requests are admitted through `enqueue_exact_at`, claimed and
//!    dispatched with the CURRENT ABI-LLM authorization rechecked at both ends,
//!    then the terminal reply gets a per-router source sequence number (only after
//!    current authorization is rechecked), becomes an immutable delivery intent,
//!    is appended through the receiver's ordinary `hub.inbox` (authorization
//!    rechecked once more) and finally confirmed from the exact line the receiver
//!    allocated.
//!
//! Per router, delivery is strictly in sequence order and fail-closed: any
//! allocated message that is not confirmed (receiver failure, hidden line,
//! conflicting intent, authorization denied after allocation) holds back every
//! later message for that router until it is confirmed.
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
    /// durable claim, again inside the claim, before a delivery sequence number is
    /// allocated and before every `deliver`, so a revoke is never missed by a value
    /// cached across a blocking wait.
    fn authorize(&mut self, coglet: &str) -> Result<()>;
    /// Per-capability authorization check (ADR-0055). Defaults fail-closed to
    /// `llm.complete` only so legacy receivers never implicitly authorize `llm.chat`.
    fn authorize_capability(&mut self, coglet: &str, capability: &str) -> Result<()> {
        if capability == "llm.complete" {
            self.authorize(coglet)
        } else {
            Err("permission_denied".into())
        }
    }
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
    /// Stopped by current authorization in this pump: before admission or claim
    /// (left unadmitted or queued), before sequence allocation (terminal reply left
    /// unallocated) or before delivery (allocated message held). These vectors
    /// report progress, not exclusive outcomes: a request dispatched in this pump
    /// can also be denied at delivery.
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
    seq_floor: u64,
    request: Value,
}

/// Result of trying to deliver one allocated binding.
enum Step {
    /// Confirmed now or earlier; later sequence numbers may follow.
    Done,
    /// Not confirmed: every later message for this router must wait behind it.
    Held,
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
            request BLOB NOT NULL, message_id TEXT NOT NULL, seq_floor INTEGER NOT NULL,
            UNIQUE(coglet,id), UNIQUE(router,message_id));
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_update BEFORE UPDATE ON driver_bindings
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_delete BEFORE DELETE ON driver_bindings
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_bindings_no_replace BEFORE INSERT ON driver_bindings
            WHEN EXISTS(SELECT 1 FROM driver_bindings WHERE ordinal=NEW.ordinal
                OR (coglet=NEW.coglet AND id=NEW.id)
                OR (router=NEW.router AND message_id=NEW.message_id))
            BEGIN SELECT RAISE(ABORT,'driver binding is immutable'); END;
        -- Source sequence numbers are allocated only when a terminal reply becomes a
        -- delivery intent, so an uncertain or pending earlier request can never be
        -- overtaken by a later one that already holds a higher number.
        CREATE TABLE IF NOT EXISTS driver_sequences (
            router TEXT NOT NULL, seq INTEGER NOT NULL, coglet TEXT NOT NULL, id TEXT NOT NULL,
            PRIMARY KEY(router,seq), UNIQUE(coglet,id));
        CREATE TRIGGER IF NOT EXISTS driver_sequences_no_update BEFORE UPDATE ON driver_sequences
            BEGIN SELECT RAISE(ABORT,'driver sequence is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_sequences_no_delete BEFORE DELETE ON driver_sequences
            BEGIN SELECT RAISE(ABORT,'driver sequence is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS driver_sequences_no_replace BEFORE INSERT ON driver_sequences
            WHEN EXISTS(SELECT 1 FROM driver_sequences WHERE (router=NEW.router AND seq=NEW.seq)
                OR (coglet=NEW.coglet AND id=NEW.id)
                OR NEW.seq <= (SELECT MAX(seq) FROM driver_sequences WHERE router=NEW.router))
            BEGIN SELECT RAISE(ABORT,'driver sequence is immutable'); END;",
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
        // Refuse at bind time anything the pump could never use: bindings are immutable,
        // so an unusable one would otherwise stay forever.
        encode_typed("coglet-id", &t.coglet)?;
        for request in &requests {
            let model = request["model"].as_str().ok_or("model")?;
            let cap = request["capability"]
                .as_str()
                .filter(|c| crate::is_llm_capability(c))
                .ok_or("unsupported capability")?;
            receiver
                .authorize_capability(t.coglet, cap)
                .map_err(|_| "permission_denied".to_owned())?;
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
            tx.execute(
                "INSERT INTO driver_bindings(coglet,id,router,target,trace,step,request,message_id,seq_floor)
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
                    i64::try_from(t.seq_floor).map_err(|_| "sequence")?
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
                "SELECT coglet,id,router,message_id,seq_floor,request FROM driver_bindings ORDER BY ordinal",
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
            let (coglet, id, router, message_id, seq_floor, raw) = row.map_err(db)?;
            out.push(Binding {
                coglet,
                id,
                router,
                message_id,
                seq_floor: u64::try_from(seq_floor).map_err(|_| "sequence")?,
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
        // Snapshot trusted attachments for this pump. A failed attached scope is
        // a terminal refusal for this claimed request, never an unscoped retry.
        let task_scopes = self.task_scopes.clone();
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
                    if self.think_suppressed(&b.coglet, &b.id) {
                        continue;
                    }
                    let cap = b.request["capability"].as_str().unwrap_or("");
                    if receiver.authorize_capability(&b.coglet, cap).is_err() {
                        report.denied.push(b.id.clone());
                        continue;
                    }
                    let admitted = self.enqueue_exact_at(
                        Admission {
                            coglet: &b.coglet,
                            llm_complete_granted: cap == "llm.complete",
                            llm_chat_granted: cap == "llm.chat",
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
        let mut waiting: Vec<_> = bindings
            .iter()
            .filter(|b| !skip.contains(&key(b)) && !self.think_suppressed(&b.coglet, &b.id))
            .filter(|b| matches!(self.request_state(&b.coglet, &b.id), Ok(Some(r)) if matches!(r.state, RequestState::Queued)))
            .collect();
        while !waiting.is_empty() {
            self.refresh_task_service()?;
            // Descendants share the root's counter: ten children do not earn
            // ten scheduling shares. Re-evaluate after every real dispatch.
            let service = |b: &&Binding| {
                task_scopes
                    .get(&b.coglet)
                    .and_then(|(s, _)| s.virtual_service().ok())
                    .unwrap_or((0, 1))
            };
            let mut index = (0..waiting.len())
                .min_by(|&a, &b| {
                    let (ac, aw) = service(&waiting[a]);
                    let (bc, bw) = service(&waiting[b]);
                    (u128::from(ac) * u128::from(bw))
                        .cmp(&(u128::from(bc) * u128::from(aw)))
                        .then(a.cmp(&b))
                })
                .unwrap();
            // Root fairness is selected first. Think priority can only break
            // equal virtual-service ties, never cross that boundary.
            let (calls, weight) = service(&waiting[index]);
            let eligible: HashSet<String> = waiting.iter().filter(|b| {
                self.think_dispatch.as_ref().is_some_and(|d| d.entries.get(&key(b)) == Some(&true))
            }).filter(|b| {
                let (c, w) = service(b);
                u128::from(c) * u128::from(weight) == u128::from(calls) * u128::from(w)
            }).filter(|b| matches!(self.request_state(&b.coglet, &b.id), Ok(Some(r)) if matches!(r.state, RequestState::Queued)))
                .map(|b| b.coglet.clone()).collect();
            let start = if let Some(d) = &mut self.think_dispatch {
                d.queue
                    .poll_one(now_ms, |c| eligible.contains(c))
                    .map_err(|e| e.to_string())?
            } else {
                None
            };
            if let Some(s) = &start {
                index = waiting
                    .iter()
                    .position(|b| {
                        b.coglet == s.coglet
                            && self.think_dispatch.as_ref().unwrap().entries.get(&key(b))
                                == Some(&true)
                    })
                    .expect("attached binding");
            }
            let ticket = start.map(|s| s.ticket);
            let b = waiting.remove(index);
            if skip.contains(&key(b)) {
                continue;
            }
            match self.request_state(&b.coglet, &b.id) {
                Ok(Some(r)) if matches!(r.state, RequestState::Queued) => {}
                Ok(_) => {
                    self.finish_think(now_ms, &b.coglet, &b.id, ticket, false)?;
                    continue;
                }
                Err(_) => {
                    self.finish_think(now_ms, &b.coglet, &b.id, ticket, false)?;
                    report.rejected.push(b.id.clone());
                    skip.insert(key(b));
                    continue;
                }
            }
            let cap = b.request["capability"].as_str().unwrap_or("");
            if receiver.authorize_capability(&b.coglet, cap).is_err() {
                self.finish_think(now_ms, &b.coglet, &b.id, ticket, false)?;
                report.denied.push(b.id.clone());
                continue;
            }
            let outcome = self.dispatch_exact_checked(
                &b.coglet,
                &b.id,
                |call| {
                    let c = call.request["capability"].as_str().unwrap_or("");
                    receiver.authorize_capability(&call.coglet, c)
                },
                |call| {
                    provider.complete_scoped(call, &mut || {
                        if let Some((scope, _)) = task_scopes.get(&call.coglet) {
                            scope
                                .check_active()
                                .map_err(|e| format!("task scope: {e:?}"))?;
                        }
                        Ok(())
                    })
                },
            );
            self.finish_think(
                now_ms,
                &b.coglet,
                &b.id,
                ticket,
                matches!(outcome, Ok(true)),
            )?;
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
        // Delivery: terminal -> sequence allocation -> immutable intent -> ordinary
        // inbox -> confirmed line. Per router, messages go out strictly in allocated
        // sequence order; the first unconfirmed one holds back every later one, so the
        // receiver's strictly increasing source sequence is never overtaken.
        let mut held: HashSet<String> = HashSet::new();
        let allocated = self.allocations()?;
        let mut allocated_keys: HashSet<(String, String)> = HashSet::new();
        for (coglet, id, seq) in allocated {
            let Some(b) = bindings.iter().find(|b| b.coglet == coglet && b.id == id) else {
                continue;
            };
            allocated_keys.insert(key(b));
            if skip.contains(&key(b)) {
                // Already reported as rejected/conflict; later numbers must wait.
                held.insert(b.router.clone());
                continue;
            }
            if held.contains(&b.router) {
                report.pending_delivery.push(b.id.clone());
                continue;
            }
            if let Step::Held = self.deliver_allocated(b, seq, receiver, &mut report) {
                held.insert(b.router.clone());
            }
        }
        for b in &bindings {
            if skip.contains(&key(b)) || allocated_keys.contains(&key(b)) {
                continue;
            }
            let state = match self.request_state(&b.coglet, &b.id) {
                Ok(Some(r)) => r.state,
                Ok(None) => continue,
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    continue;
                }
            };
            match state {
                RequestState::Uncertain => {
                    report.uncertain.push(b.id.clone());
                    continue;
                }
                RequestState::Terminal { .. } => {}
                // An intent or confirmation without this driver's sequence allocation
                // was not produced by this binding: never deliver it.
                RequestState::DeliveryIntent { .. } | RequestState::ConfirmedInbox { .. } => {
                    report.conflicts.push(b.id.clone());
                    continue;
                }
                RequestState::Queued => continue,
            }
            if held.contains(&b.router) {
                report.pending_delivery.push(b.id.clone());
                continue;
            }
            // Current authorization before a sequence number is consumed: a revoked
            // coglet's reply stays unallocated (re-grant later allocates a fresh,
            // higher number) and does not hold other coglets on the same router.
            let cap = b.request["capability"].as_str().unwrap_or("");
            if receiver.authorize_capability(&b.coglet, cap).is_err() {
                report.denied.push(b.id.clone());
                continue;
            }
            let seq = match self.allocate(b) {
                Ok(seq) => seq,
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    held.insert(b.router.clone());
                    continue;
                }
            };
            if let Step::Held = self.deliver_allocated(b, seq, receiver, &mut report) {
                held.insert(b.router.clone());
            }
        }
        Ok(report)
    }

    /// Allocated (coglet, id, seq) in per-router sequence order.
    fn allocations(&self) -> Result<Vec<(String, String, u64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT coglet,id,seq FROM driver_sequences ORDER BY router,seq")
            .map_err(db)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(db)?;
        let mut out = Vec::new();
        for row in rows {
            let (coglet, id, seq) = row.map_err(db)?;
            out.push((coglet, id, u64::try_from(seq).map_err(|_| "sequence")?));
        }
        Ok(out)
    }

    /// Durably assign the next source sequence for `b`'s router (above its floor and
    /// every earlier allocation). Idempotent per request.
    fn allocate(&mut self, b: &Binding) -> Result<u64> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT seq FROM driver_sequences WHERE coglet=? AND id=?",
                params![b.coglet, b.id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })
            .map_err(db)?;
        if let Some(seq) = existing {
            return u64::try_from(seq).map_err(|_| "sequence".into());
        }
        let top: Option<i64> = tx
            .query_row(
                "SELECT MAX(seq) FROM driver_sequences WHERE router=?",
                [&b.router],
                |r| r.get(0),
            )
            .map_err(db)?;
        // Every floor bound for this router counts, not only this binding's: a later
        // bind may carry a higher receiver floor than the one captured here.
        let floor: Option<i64> = tx
            .query_row(
                "SELECT MAX(seq_floor) FROM driver_bindings WHERE router=?",
                [&b.router],
                |r| r.get(0),
            )
            .map_err(db)?;
        let floor = u64::try_from(floor.unwrap_or(0))
            .map_err(|_| "sequence")?
            .max(b.seq_floor);
        let seq = u64::try_from(top.unwrap_or(0))
            .map_err(|_| "sequence")?
            .max(floor)
            .checked_add(1)
            .ok_or("sequence overflow")?;
        tx.execute(
            "INSERT INTO driver_sequences(router,seq,coglet,id) VALUES(?,?,?,?)",
            params![
                b.router,
                i64::try_from(seq).map_err(|_| "sequence")?,
                b.coglet,
                b.id
            ],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        Ok(seq)
    }

    fn deliver_allocated(
        &mut self,
        b: &Binding,
        seq: u64,
        receiver: &mut impl Receiver,
        report: &mut Report,
    ) -> Step {
        let state = match self.request_state(&b.coglet, &b.id) {
            Ok(Some(r)) => r.state,
            _ => {
                report.rejected.push(b.id.clone());
                return Step::Held;
            }
        };
        let delivery: Delivery = match state {
            RequestState::ConfirmedInbox { .. } => return Step::Done,
            RequestState::Terminal { .. } => {
                match self.reply_delivery(&b.coglet, &b.id, &b.router, &b.message_id, seq, 1) {
                    Ok(d) => d,
                    Err(_) => {
                        report.rejected.push(b.id.clone());
                        return Step::Held;
                    }
                }
            }
            RequestState::DeliveryIntent { delivery, .. } => delivery,
            RequestState::Queued | RequestState::Uncertain => {
                report.conflicts.push(b.id.clone());
                return Step::Held;
            }
        };
        // An intent recorded by anyone else must still be exactly this binding's.
        let m = &delivery.message;
        if m["id"] != b.message_id.as_str()
            || m["sender"] != b.router.as_str()
            || m["event"]["source"] != b.router.as_str()
            || m["event"]["seq"] != seq
        {
            report.conflicts.push(b.id.clone());
            return Step::Held;
        }
        // Current authorization again at the delivery boundary. The sequence number
        // is already consumed, so a denial holds the router rather than letting a
        // later number overtake it.
        let cap = b.request["capability"].as_str().unwrap_or("");
        if receiver.authorize_capability(&b.coglet, cap).is_err() {
            report.denied.push(b.id.clone());
            return Step::Held;
        }
        if receiver.deliver(&delivery.message).is_err() {
            report.pending_delivery.push(b.id.clone());
            return Step::Held;
        }
        match receiver.inbox_line(&b.message_id) {
            Ok(Some(line)) => match self.record_inbox(&b.coglet, &b.id, &line) {
                Ok(_) => {
                    report.confirmed.push(b.id.clone());
                    Step::Done
                }
                Err(_) => {
                    report.rejected.push(b.id.clone());
                    Step::Held
                }
            },
            _ => {
                report.pending_delivery.push(b.id.clone());
                Step::Held
            }
        }
    }
}
