//! ADR-0051 durable authorized WorkRouter custody over ADR-0046 peering.
//!
//! Trusted-local Store library, not a hub RPC and not a new transport. Every hop
//! reuses the existing peering APIs (`peering_prepare_outbound_route`,
//! `peering_admit_route` on the receiver, `peering_dequeue_authorized`,
//! `peering_authorize_disclosure`). Nothing here mints trust: callers present an
//! authenticated shared-Authority [`Witness`], and custody mutations re-intersect
//! it with current Authority state. Peering authorization and transport polling
//! remain separate boundaries: the bounded-lease driver is nonprivate-only, not
//! an atomic cross-layer revoke-and-drain implementation. Local administrators pin [`WorkLink`]s (exact owner,
//! executor, origin coglet, routers, peering actors and the Witness pin); a link
//! installs no grant and has no wildcard form.
//!
//! Custody model (one Store per router; the same module serves both roles):
//! * origin role: `admit_request` -> `begin_dispatch` (retains exact peering bytes
//!   BEFORE the first send, records `attempted` BEFORE the send) ->
//!   `record_dispatch` (accepted / refused / unknown) -> `ingest_inbox` of the
//!   executor's `intent.report` -> `take_report` (terminal-before-report, current
//!   disclosure re-check, cancellation fence).
//! * executor role: `ingest_inbox` of `intent.request`/`intent.cancel` ->
//!   `assign` (authority checked before executor entry) -> `complete` (only the
//!   authenticated pinned consumer Witness) -> `begin_dispatch(Report)`.
//! * `expire` fences deadlines; `recover` re-drives attempted/unknown/prepared
//!   messages byte-identically after a crash or lost reply.
//! * adapter ledger (`adapter` submodule): durable original-`act` custody for an
//!   origin/executor surface adapter — retained envelope + epoch + correlation,
//!   receipts and the WorkRouter mutation in ONE transaction. Not a serving loop.
//!
//! Not here: the async glue to `PeeringSession` lives in [`drive`]; delivery of
//! `intent.assign` as a hub event and receipt of `intent.complete` actions by the
//! installed runtime, and Face/Swift provisioning, remain driver work.
use crate::{
    Error, Result, Store, audit, intent_contract, memory_boundary::Witness, peering::PeerRoutePin,
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    wire::encode,
};
use iroh::EndpointId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod adapter;
pub(crate) use adapter::{authorize_assignment_owner_in, authorize_delivery_in};
mod browser;
pub use browser::BrowserRequestPin;
pub(crate) use browser::validate_peering_intent;
mod memory_executor;
pub use adapter::{
    ActOutcome, ActionRecord, AdapterEpoch, AdapterNow, MAX_ACTION_AHEAD_US, MAX_ACTIONS,
    MAX_ENVELOPE_BYTES, MAX_EPOCHS, MAX_SEQ_RESERVE, MAX_SURFACES,
};
pub use memory_executor::{
    CompletedMemoryDelivery, CompletedMemoryInbox, MemoryAttempt, MemoryExecution, MemoryFinish,
    completed_memory_inbox,
};

pub const CAP_REQUEST: &str = "intent.request";
pub const CAP_CANCEL: &str = "intent.cancel";
pub const CAP_REPORT: &str = "intent.report";
/// Live (non-terminal) items per role; terminal tombstones are bounded separately
/// and never evicted (finite capacity fails closed).
pub const MAX_LIVE_ITEMS: i64 = 64;
pub const MAX_ITEMS: i64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkRole {
    Origin,
    Executor,
}
impl WorkRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Origin => "origin",
            Self::Executor => "executor",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Request,
    Cancel,
    Report,
}
impl MsgKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Cancel => "cancel",
            Self::Report => "report",
        }
    }
    fn capability(self) -> &'static str {
        match self {
            Self::Request => CAP_REQUEST,
            Self::Cancel => CAP_CANCEL,
            Self::Report => CAP_REPORT,
        }
    }
}

/// Trusted clocks sampled by the caller at the boundary. Missing means deny.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkClock {
    pub unix_s: Option<u64>,
    pub logical_us: Option<u64>,
}

/// Serializable exact pin of an authenticated [`Witness`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessPin {
    pub hub: String,
    pub device: String,
    pub target: String,
    pub actor: String,
    pub ticket: Option<String>,
    pub method: String,
    pub generation: u64,
    pub expires: u64,
    pub delegation_generation: u64,
}
impl WitnessPin {
    pub fn of(w: &Witness) -> Self {
        Self {
            hub: w.hub.to_string(),
            device: w.device.to_string(),
            target: w.target.clone(),
            actor: w.scope.actor.clone(),
            ticket: w.scope.ticket.clone(),
            method: w.grant.method.clone(),
            generation: w.grant.generation,
            expires: w.grant.expires,
            delegation_generation: w.delegation_generation,
        }
    }
    pub(crate) fn witness(&self) -> Result<Witness> {
        Ok(Witness {
            hub: self.hub.parse::<EndpointId>().map_err(|_| Error::Invalid)?,
            device: self
                .device
                .parse::<EndpointId>()
                .map_err(|_| Error::Invalid)?,
            target: self.target.clone(),
            scope: Scope {
                actor: self.actor.clone(),
                ticket: self.ticket.clone(),
            },
            grant: Grant {
                method: self.method.clone(),
                target: Some(self.target.clone()),
                expires: self.expires,
                generation: self.generation,
            },
            delegation_generation: self.delegation_generation,
        })
    }
    fn digest(&self) -> Result<String> {
        digest(&serde_json::to_value(self)?)
    }
}

/// Exact private provenance claim carried on peering for owner-private work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateBinding {
    pub source: String,
    pub epoch: u64,
}

/// Local administrator pin for ONE exact (origin, owner, executor) work path on
/// this router. `witness` is the authenticated runtime on THIS router: the Face
/// runtime for the origin role, the executor consumer for the executor role.
/// `send_*` is the peering actor/ticket this router stamps as sender; `recv_*`
/// the actor/ticket the remote router must have been pinned to for inbound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkLink {
    pub role: WorkRole,
    pub household: String,
    pub local_router: String,
    pub remote_router: String,
    pub origin: String,
    pub owner: String,
    pub executor: String,
    pub send_actor: String,
    pub send_ticket: Option<String>,
    pub recv_actor: String,
    pub recv_ticket: Option<String>,
    pub private: Option<PrivateBinding>,
    /// Executor role only: signed micro offset mapping the origin's logical
    /// deadline into this router's logical clock (pinned, never wire-supplied).
    pub clock_offset: i64,
    pub witness: WitnessPin,
}
impl WorkLink {
    fn role(&self) -> WorkRole {
        self.role
    }
    fn id(&self) -> Result<String> {
        digest(&json!([
            self.role().as_str(),
            self.household,
            self.local_router,
            self.remote_router,
            self.origin,
            self.owner,
            self.executor
        ]))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkReceipt {
    pub request: String,
    pub state: String,
    pub digest: String,
    pub witness_digest: String,
}

/// One peering message the driver must send exactly as retained.
#[derive(Clone, Debug, PartialEq)]
pub struct DispatchPlan {
    pub corr: String,
    pub kind: MsgKind,
    pub attempt: u32,
    pub route: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub request: String,
    pub corr: String,
    pub kind: String,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ingested {
    /// Peering inbox empty or its head is not an `intent.*` capability (the
    /// WorkRouter does not skip other consumers' items; see module docs).
    Nothing,
    Request(String),
    Cancel(String),
    Report {
        request: String,
        terminal: bool,
    },
    /// Dequeued after peering authorization but refused by WorkRouter pins.
    Rejected,
}

fn digest(v: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(
        encode(v).map_err(|_| Error::Invalid)?,
    )))
}
fn valid_common(rule: &str, v: &str) -> bool {
    encode(&json!(v)).is_ok_and(|b| {
        coglet_types_current::decode_profile(&b)
            .is_ok_and(|d| coglet_types_current::validate(rule, &d).is_ok())
    })
}
fn derived_corr(tag: &str, request: &str) -> String {
    hex::encode(&Sha256::digest(format!("coglet/work-router/{tag}/{request}").as_bytes())[..16])
}
fn u64_of(s: &str) -> Result<u64> {
    let n = s.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != s {
        return Err(Error::Invalid);
    }
    Ok(n)
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k).and_then(Value::as_str).ok_or(Error::Invalid)
}
fn num(v: &Value, k: &str) -> Result<u64> {
    v.get(k).and_then(Value::as_u64).ok_or(Error::Invalid)
}
/// The seven identity/deadline fields shared by request, report and cancel.
fn tuple(v: &Value) -> Result<Value> {
    let mut m = serde_json::Map::new();
    for k in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        m.insert(k.into(), v.get(k).ok_or(Error::Invalid)?.clone());
    }
    Ok(Value::Object(m))
}
fn is_terminal_status(s: &str) -> bool {
    matches!(s, "succeeded" | "failed" | "cancelled" | "needs_help")
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_router_links(
            link TEXT PRIMARY KEY NOT NULL, role TEXT NOT NULL, household TEXT NOT NULL,
            local_router TEXT NOT NULL, remote_router TEXT NOT NULL, origin TEXT NOT NULL,
            owner TEXT NOT NULL, executor TEXT NOT NULL, body TEXT NOT NULL,
            witness_digest TEXT NOT NULL, active INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS work_router_items(
            role TEXT NOT NULL, request TEXT NOT NULL, link TEXT NOT NULL, digest TEXT NOT NULL,
            body TEXT, state TEXT NOT NULL, cancel INTEGER NOT NULL DEFAULT 0,
            attempted INTEGER NOT NULL DEFAULT 0, witness_digest TEXT NOT NULL,
            deadline TEXT NOT NULL, local_deadline TEXT NOT NULL,
            terminal TEXT, terminal_digest TEXT, remote_terminal INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(role, request));
         CREATE TABLE IF NOT EXISTS work_router_msgs(
            corr TEXT PRIMARY KEY NOT NULL, role TEXT NOT NULL, request TEXT NOT NULL,
            kind TEXT NOT NULL, state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
            UNIQUE(role, request, kind));
         CREATE TABLE IF NOT EXISTS work_router_staged(
            inbox_id INTEGER PRIMARY KEY NOT NULL, item TEXT NOT NULL);
         CREATE TRIGGER IF NOT EXISTS work_router_items_nodelete BEFORE DELETE ON work_router_items
            BEGIN SELECT RAISE(ABORT,'work router tombstones are permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_router_items_immutable BEFORE UPDATE ON work_router_items
            WHEN NEW.role!=OLD.role OR NEW.request!=OLD.request OR NEW.link!=OLD.link
              OR NEW.digest!=OLD.digest OR NEW.witness_digest!=OLD.witness_digest
              OR NEW.deadline!=OLD.deadline
              OR (OLD.terminal IS NOT NULL AND OLD.terminal_digest IS NOT NEW.terminal_digest)
              OR (OLD.terminal IS NULL AND OLD.state IN ('terminal','reported','returned'))
            BEGIN SELECT RAISE(ABORT,'work router custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_router_msgs_nodelete BEFORE DELETE ON work_router_msgs
            BEGIN SELECT RAISE(ABORT,'work router messages are permanent'); END;",
    )?;
    adapter::initialize(db)?;
    memory_executor::initialize(db)?;
    browser::initialize(db)?;
    Ok(())
}

struct Item {
    link: String,
    digest: String,
    body: Option<Value>,
    state: String,
    cancel: bool,
    attempted: bool,
    witness_digest: String,
    deadline: u64,
    local_deadline: u64,
    terminal: Option<Value>,
    remote_terminal: bool,
}
impl Item {
    fn live(&self) -> bool {
        !matches!(self.state.as_str(), "terminal" | "reported" | "returned")
    }
}
fn load_item(tx: &Transaction<'_>, role: WorkRole, request: &str) -> Result<Option<Item>> {
    tx.query_row(
        "SELECT link,digest,body,state,cancel,attempted,witness_digest,deadline,local_deadline,terminal,remote_terminal
         FROM work_router_items WHERE role=?1 AND request=?2",
        params![role.as_str(), request],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, i64>(10)?,
            ))
        },
    )
    .optional()?
    .map(|(link, digest, body, state, cancel, attempted, wd, dl, ldl, term, remote)| {
        Ok(Item {
            link,
            digest,
            body: body.map(|b| serde_json::from_str(&b)).transpose()?,
            state,
            cancel: cancel != 0,
            attempted: attempted != 0,
            witness_digest: wd,
            deadline: u64_of(&dl)?,
            local_deadline: u64_of(&ldl)?,
            terminal: term.map(|b| serde_json::from_str(&b)).transpose()?,
            remote_terminal: remote != 0,
        })
    })
    .transpose()
}
/// Current ACTIVE link or deny. Revocation and pin rotation fail in-flight work.
fn load_link(tx: &Transaction<'_>, id: &str) -> Result<WorkLink> {
    let (body, active): (String, i64) = tx
        .query_row(
            "SELECT body,active FROM work_router_links WHERE link=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    if active == 0 {
        return Err(Error::Denied);
    }
    Ok(serde_json::from_str(&body)?)
}
/// Re-intersect a pinned Witness with CURRENT Authority (enrollment, exact
/// actor/ticket scope, grant+scope generation/expiry, signed delegation).
fn check_witness(
    tx: &Transaction<'_>,
    pin: &WitnessPin,
    supplied: Option<&Witness>,
    now_unix: Option<u64>,
) -> Result<()> {
    if supplied.is_some_and(|w| WitnessPin::of(w) != *pin) {
        return Err(Error::Denied);
    }
    // Share the sole Store's persisted uint64 Unix clock high-water with memory;
    // otherwise a rollback could revive an expired runtime grant after restart.
    let now_unix = Some(crate::memory_boundary::clock(tx, now_unix)?);
    let w = pin.witness()?;
    Authority::authorize_runtime_in(
        tx,
        w.hub,
        w.device,
        &w.target,
        &w.scope,
        &w.grant,
        w.delegation_generation,
        now_unix,
    )?;
    Ok(())
}
fn guard_item(tx: &Transaction<'_>, role: WorkRole, request: &str) -> Result<(Item, WorkLink)> {
    let item = load_item(tx, role, request)?.ok_or(Error::Denied)?;
    let link = load_link(tx, &item.link)?;
    if link.role() != role || link.witness.digest()? != item.witness_digest {
        return Err(Error::Denied);
    }
    Ok((item, link))
}
fn counts(tx: &Transaction<'_>, role: WorkRole) -> Result<(i64, i64)> {
    Ok(tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(state NOT IN ('terminal','reported','returned')),0) FROM work_router_items WHERE role=?1",
        [role.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}
fn build_route(
    link: &WorkLink,
    kind: MsgKind,
    corr: &str,
    deadline: u64,
    payload: &Value,
) -> Value {
    let (origin, target) = if kind == MsgKind::Report {
        (&link.executor, &link.origin)
    } else {
        (&link.origin, &link.executor)
    };
    let mut route = json!({
        "method": "peer.route", "correlation_id": corr, "household": link.household,
        "sender": link.local_router, "receiver": link.remote_router,
        "origin": origin, "target": target, "actor": link.send_actor,
        "capability": kind.capability(), "deadline": deadline, "payload": payload,
    });
    if let Some(t) = &link.send_ticket {
        route["ticket"] = json!(t);
    }
    if let Some(p) = private_claim(link) {
        route["private"] = p;
    }
    route
}
fn private_claim(link: &WorkLink) -> Option<Value> {
    link.private
        .as_ref()
        .map(|p| json!({"source": p.source, "owner": link.owner, "epoch": p.epoch}))
}
fn inbound_pin(link: &WorkLink, report: bool) -> PeerRoutePin {
    // Pin as the RECEIVER's peering route: sender = remote router, receiver = us.
    PeerRoutePin {
        household: link.household.clone(),
        sender: link.remote_router.clone(),
        receiver: link.local_router.clone(),
        origin: if report {
            link.executor.clone()
        } else {
            link.origin.clone()
        },
        target: if report {
            link.origin.clone()
        } else {
            link.executor.clone()
        },
        capability: if report { CAP_REPORT } else { CAP_REQUEST }.into(),
    }
}
fn build_report(req: &Value, status: &str, summary: &str, error: Option<Value>) -> Result<Value> {
    let mut r = tuple(req)?;
    r["status"] = json!(status);
    r["summary"] = json!(summary);
    if let Some(e) = error {
        r["error"] = e;
    }
    intent_contract::validate_payload("intent.report", &r)?;
    Ok(r)
}
fn failed_report(req: &Value, code: &str, message: &str, effect_unknown: bool) -> Result<Value> {
    let mut error = json!({"code": code, "message": message, "retryable": false});
    if effect_unknown {
        error["details"] = json!({"effect": "unknown"});
    }
    build_report(req, "failed", "", Some(error))
}
fn cancelled_report(req: &Value, message: &str) -> Result<Value> {
    build_report(
        req,
        "cancelled",
        "",
        Some(json!({"code": "cancelled", "message": message, "retryable": false})),
    )
}
/// Identity-only skeleton kept after the text-bearing request body is scrubbed.
fn skeleton(item: &Item) -> Result<Value> {
    item.terminal
        .clone()
        .or(item.body.clone())
        .ok_or(Error::Denied)
}

/// Write-once terminal; scrubs request text. Caller already verified the tuple.
fn set_terminal(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    report: &Value,
    remote: bool,
) -> Result<()> {
    let d = digest(report)?;
    let n = tx.execute(
        "UPDATE work_router_items SET state='terminal', terminal=?3, terminal_digest=?4,
           remote_terminal=?5, body=NULL
         WHERE role=?1 AND request=?2 AND terminal IS NULL",
        params![
            role.as_str(),
            request,
            serde_json::to_string(report)?,
            d,
            i64::from(remote)
        ],
    )?;
    // The caller checked a live, nonterminal item under this same writer.
    // Zero changed rows is a failed receipt write, not an idempotent success.
    // Classify it as storage failure so inbox ingestion retains its staged
    // authenticated report for recovery instead of consuming it as poison.
    if n != 1 {
        return Err(Error::Storage(rusqlite::Error::StatementChangedRows(n)));
    }
    audit(
        tx,
        json!({"method":"work_router.terminal","role":role.as_str(),"request":request,
               "status":report["status"],"remote":remote,"outcome":"retained"}),
    )?;
    Ok(())
}

impl Store {
    // ---------------------------------------------------------------- admin
    /// Pin (or re-activate an identical) exact work link. Never installs a grant.
    pub fn work_router_pin_link(&mut self, link: &WorkLink) -> Result<()> {
        // All identifiers are validated by the peering/Authority APIs again at use;
        // reject empty/malformed here so a bad pin can never match.
        for (rule, v) in [
            ("hub-id", &link.local_router),
            ("hub-id", &link.remote_router),
            ("coglet-id", &link.origin),
            ("coglet-id", &link.owner),
            ("coglet-id", &link.executor),
            ("node-id", &link.send_actor),
            ("node-id", &link.recv_actor),
            ("correlation-id", &link.household),
        ] {
            if !valid_common(rule, v) {
                return Err(Error::Invalid);
            }
        }
        if link.local_router == link.remote_router
            || link.witness.target
                != match link.role() {
                    WorkRole::Origin => &link.origin,
                    WorkRole::Executor => &link.executor,
                }
                .as_str()
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::peering::require_publication_retirement_in(&tx)?;
        let body = serde_json::to_string(link)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM work_router_links WHERE link=?1",
                [link.id()?],
                |r| r.get(0),
            )
            .optional()?;
        // A request retains a complete route/privacy/clock binding, not just a
        // runtime Witness. Never rebind existing custody by changing any other
        // link field under the same identity, even after local revocation.
        if old.as_ref().is_some_and(|old| old != &body) {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO work_router_links VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1)
             ON CONFLICT(link) DO UPDATE SET active=1",
            params![
                link.id()?,
                link.role().as_str(),
                link.household,
                link.local_router,
                link.remote_router,
                link.origin,
                link.owner,
                link.executor,
                serde_json::to_string(link)?,
                link.witness.digest()?
            ],
        )?;
        audit(
            &tx,
            json!({"method":"work_router.link.pin","role":link.role().as_str(),"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn work_router_revoke_link(&mut self, link: &WorkLink) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::peering::require_publication_retirement_in(&tx)?;
        tx.execute(
            "UPDATE work_router_links SET active=0 WHERE link=?1",
            [link.id()?],
        )?;
        tx.commit()?;
        Ok(())
    }

    // --------------------------------------------------------------- origin
    /// Admit one Face `intent.request` from the authenticated source `w`.
    /// Requires: closed payload; an ACTIVE link whose pinned Witness equals `w`
    /// and whose owner/executor equal the request's EXACTLY; current Authority;
    /// unexpired logical deadline. Retains the Witness pin digest. Identical
    /// retries (original request ID) return the retained receipt only after the
    /// same current-authority re-check; any difference conflicts.
    pub fn work_router_admit_request(
        &mut self,
        w: &Witness,
        request: &Value,
        now: &WorkClock,
    ) -> Result<WorkReceipt> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (receipt, persist) = admit_request_tx(&tx, w, request, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(receipt)
    }

    /// Face cancellation (`intent.cancel` tuple) from the SAME pinned source.
    /// Before any send attempt: local terminal `cancelled`, effect none. After:
    /// retains the fence and schedules a cancel message; an external effect cannot
    /// be undone and the executor's truthful terminal is still retained.
    pub fn work_router_cancel(
        &mut self,
        w: &Witness,
        cancel: &Value,
        now: &WorkClock,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, persist) = cancel_tx(&tx, w, cancel, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(state)
    }

    /// Fence deadlines: every live item whose (receiver-mapped) deadline has
    /// passed becomes terminal `failed/deadline_exceeded`; `details.effect =
    /// unknown` exactly when a send attempt or executor assignment may have
    /// happened. Returns the affected request IDs.
    pub fn work_router_expire(&mut self, now_logical_us: Option<u64>) -> Result<Vec<String>> {
        let now = now_logical_us.ok_or(Error::DeadlineExceeded)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut out = vec![];
        for role in [WorkRole::Origin, WorkRole::Executor] {
            let ids: Vec<String> = {
                let mut q = tx.prepare(
                    "SELECT request FROM work_router_items WHERE role=?1 AND terminal IS NULL ORDER BY request",
                )?;
                q.query_map([role.as_str()], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for id in ids {
                let item = load_item(&tx, role, &id)?.ok_or(Error::Denied)?;
                if now < item.local_deadline {
                    continue;
                }
                let unknown = item.attempted || item.state == "assigned";
                let rep = failed_report(
                    &skeleton(&item)?,
                    "deadline_exceeded",
                    "deadline exceeded",
                    unknown,
                )?;
                set_terminal(&tx, role, &id, &rep, false)?;
                out.push(id);
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Disclose the terminal report to the authenticated Face source. Requires a
    /// durable terminal (never a pending/progress state), the same pinned Witness
    /// under current Authority, and — for an executor-originated terminal —
    /// current peering disclosure authority for the retained return route.
    /// After a cancel fence only a `cancelled` report is disclosed; any other
    /// outcome is replaced, never leaked stale.
    pub fn work_router_take_report(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_take_report_guarded(w, request, authority_current, now, |_| Ok(()))
            .map(|(report, ())| report)
    }

    /// Recheck a trusted adapter's current pin in the SAME writer transaction
    /// that materializes the report. The guard must not perform external I/O.
    pub(super) fn work_router_take_report_guarded<T>(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
        guard: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<(Value, T)> {
        self.work_router_take_report_browser_guarded(
            w,
            request,
            authority_current,
            now,
            guard,
            None,
        )
    }
    /// Sample the trusted clocks inside the final report writer, including
    /// after current Authority/peering work. Materialization is not a write lease.
    pub fn work_router_take_report_sampled(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        mut clock: impl FnMut() -> WorkClock,
    ) -> Result<Value> {
        self.work_router_take_report_observed(
            w,
            request,
            authority_current,
            |_| Ok(clock()),
            |_| Ok(()),
            None,
        )
        .map(|(report, ())| report)
    }

    fn work_router_take_report_browser_guarded<T>(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
        guard: impl FnOnce(&Transaction<'_>) -> Result<T>,
        browser_current: Option<
            &mut dyn FnMut() -> Result<(
                WorkClock,
                coglet_runtime::browser_work::BrowserExecutionReadiness,
            )>,
        >,
    ) -> Result<(Value, T)> {
        self.work_router_take_report_observed(
            w,
            request,
            authority_current,
            |_| Ok(*now),
            guard,
            browser_current,
        )
    }

    fn work_router_take_report_observed<T>(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        mut observe: impl FnMut(&Transaction<'_>) -> Result<WorkClock>,
        guard: impl FnOnce(&Transaction<'_>) -> Result<T>,
        mut browser_current: Option<
            &mut dyn FnMut() -> Result<(
                WorkClock,
                coglet_runtime::browser_work::BrowserExecutionReadiness,
            )>,
        >,
    ) -> Result<(Value, T)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = observe(&tx)?;
        now.logical_us.ok_or(Error::DeadlineExceeded)?;
        let guarded = guard(&tx)?;
        // Materialization, current runtime Authority and peering policy share
        // ONE writer. An earlier independent peering snapshot cannot authorize
        // bytes loaded after a concurrent policy/revocation commit.
        let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
        check_witness(&tx, &link.witness, Some(w), now.unix_s)?;
        let report = item.terminal.clone().ok_or(Error::Unavailable)?;
        if item.remote_terminal {
            crate::peering::authorize_disclosure_in(
                &tx,
                &inbound_pin(&link, true),
                &link.recv_actor,
                link.recv_ticket.as_deref(),
                private_claim(&link).as_ref(),
                authority_current,
            )?;
        }
        let fresh = observe(&tx)?;
        if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        fresh.logical_us.ok_or(Error::DeadlineExceeded)?;
        check_witness(&tx, &link.witness, Some(w), fresh.unix_s)?;
        // Public reconciliation may deliver a late terminal; it never grants a
        // private disclosure beyond the original receiving-runtime deadline.
        if link.private.is_some()
            && fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::DeadlineExceeded);
        }
        if !item.cancel
            && report["status"] == "succeeded"
            && browser::guard(&tx, WorkRole::Origin, request)?
        {
            let (fresh, ready) = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            if fresh.unix_s < now.unix_s
                || fresh.logical_us < now.logical_us
                || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
            {
                return Err(Error::DeadlineExceeded);
            }
            check_witness(&tx, &link.witness, Some(w), fresh.unix_s)?;
            browser::check_work_readiness(&tx, WorkRole::Origin, request, &ready, &fresh)?;
            browser::check_joined(&tx, WorkRole::Origin, request, &report)?;
            if item.remote_terminal {
                crate::peering::authorize_disclosure_in(
                    &tx,
                    &inbound_pin(&link, true),
                    &link.recv_actor,
                    link.recv_ticket.as_deref(),
                    private_claim(&link).as_ref(),
                    authority_current,
                )?;
            }
        }
        if tx.execute(
            "UPDATE work_router_items SET state='reported' WHERE role='origin' AND request=?1 AND terminal IS NOT NULL",
            [request],
        )? != 1 {
            return Err(Error::Denied);
        }
        audit(
            &tx,
            json!({"method":"work_router.report.disclose","request":request,"status":report["status"],"outcome":"disclosed"}),
        )?;
        tx.commit()?;
        if item.cancel && report["status"] != "cancelled" {
            return Ok((
                cancelled_report(&report, "cancelled; outcome not disclosed")?,
                guarded,
            ));
        }
        Ok((report, guarded))
    }
    /// Face confirms durable consumption; scrubs retained summary/error text.
    /// Dedup/terminal digests remain permanently.
    pub fn work_router_ack_report(&mut self, request: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // The immutability trigger pins terminal_digest, so text is scrubbed to an
        // identity-only report (status kept) via a dedicated column rewrite.
        let item = load_item(&tx, WorkRole::Origin, request)?.ok_or(Error::Denied)?;
        if item.state != "reported" {
            return Err(Error::Denied);
        }
        let mut t = item.terminal.ok_or(Error::Denied)?;
        t["summary"] = json!("");
        if let Some(e) = t.get_mut("error") {
            e["message"] = json!("scrubbed");
        }
        tx.execute(
            "UPDATE work_router_items SET terminal=?2 WHERE role='origin' AND request=?1",
            params![request, serde_json::to_string(&t)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------- dispatch
    /// Prepare + fence ONE peering message. Order (all failures consume no send):
    /// 1 current pins/authority/deadline/cancel/terminal checks (own tx);
    /// 2 executor-return only: current peering disclosure authority;
    /// 3 `peering_prepare_outbound_route` (exact bytes retained, deadline mapped once);
    /// 4 own tx: re-check, record `attempted` BEFORE the driver sends;
    /// 5 executor-return only: disclosure re-check, reverting to `prepared` on loss.
    /// Returns `None` when the message is already remotely accepted.
    #[allow(clippy::too_many_arguments)]
    pub fn work_router_begin_dispatch(
        &mut self,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
        peer_ready: bool,
        clock_offset: Option<i64>,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Option<DispatchPlan>> {
        Ok(self
            .begin_dispatch_impl(
                role,
                request,
                kind,
                peer_ready,
                clock_offset,
                authority_current,
                now,
            )?
            .map(|(plan, _)| plan))
    }

    /// Shared by the boundary-sampled seam and the live driver. Also returns the
    /// item's LOCAL logical deadline (unmapped) for per-poll deadline fencing.
    #[allow(clippy::too_many_arguments)]
    fn begin_dispatch_impl(
        &mut self,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
        peer_ready: bool,
        clock_offset: Option<i64>,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Option<(DispatchPlan, u64)>> {
        if !authority_current
            || matches!((role, kind), (WorkRole::Origin, MsgKind::Report))
            || matches!(
                (role, kind),
                (WorkRole::Executor, MsgKind::Request | MsgKind::Cancel)
            )
        {
            return Err(Error::Denied);
        }
        let corr = match kind {
            MsgKind::Request => request.to_owned(),
            k => derived_corr(k.as_str(), request),
        };
        let (payload, link, deadline) = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (item, link) = guard_item(&tx, role, request)?;
            check_witness(&tx, &link.witness, None, now.unix_s)?;
            if kind == MsgKind::Report && browser::contains(&tx, role, request)? {
                // No public generic materialization seam may return browser
                // report bytes without current joined runtime publication custody.
                return Err(Error::Denied);
            }
            if let Some(state) = msg_state(&tx, &corr)? {
                if state == "accepted" {
                    return Ok(None);
                }
                if state == "attempted" || state == "refused" {
                    return Err(Error::Conflict(0));
                }
            }
            let payload = match kind {
                MsgKind::Request => {
                    if item.state != "admitted" || item.cancel {
                        return Err(Error::Denied);
                    }
                    item.body.clone().ok_or(Error::Denied)?
                }
                MsgKind::Cancel => {
                    if !item.cancel
                        || !item.attempted
                        || (item.terminal.is_some() && !browser::contains(&tx, role, request)?)
                    {
                        return Err(Error::Denied);
                    }
                    tuple(&skeleton(&item)?)?
                }
                MsgKind::Report => {
                    if item.state != "terminal" {
                        return Err(Error::Denied); // terminal BEFORE report
                    }
                    item.terminal.clone().ok_or(Error::Denied)?
                }
            };
            if kind != MsgKind::Report
                && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline
            {
                return Err(Error::DeadlineExceeded);
            }
            (payload, link, item.deadline)
        };
        let report = kind == MsgKind::Report;
        let fence = |s: &Self| -> Result<()> {
            if report {
                s.peering_authorize_disclosure(
                    &inbound_pin(&link, false),
                    &link.recv_actor,
                    link.recv_ticket.as_deref(),
                    private_claim(&link).as_ref(),
                    authority_current,
                )?;
            }
            Ok(())
        };
        fence(self)?;
        let route = build_route(&link, kind, &corr, deadline, &payload);
        let prepared = self.peering_prepare_outbound_route(peer_ready, route, clock_offset)?;
        let attempt = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (item, link2) = guard_item(&tx, role, request)?;
            check_witness(&tx, &link2.witness, None, now.unix_s)?;
            let fenced = match kind {
                MsgKind::Request => item.state == "admitted" && !item.cancel,
                MsgKind::Cancel => {
                    item.cancel
                        && (item.terminal.is_none() || browser::contains(&tx, role, request)?)
                }
                MsgKind::Report => item.state == "terminal",
            };
            if !fenced
                || (kind != MsgKind::Report
                    && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline)
            {
                return Err(Error::Denied);
            }
            tx.execute(
                "INSERT INTO work_router_msgs(corr,role,request,kind,state,attempts) VALUES(?1,?2,?3,?4,'attempted',1)
                 ON CONFLICT(corr) DO UPDATE SET state='attempted', attempts=attempts+1",
                params![corr, role.as_str(), request, kind.as_str()],
            )?;
            if kind == MsgKind::Request {
                tx.execute(
                    "UPDATE work_router_items SET attempted=1 WHERE role=?1 AND request=?2",
                    params![role.as_str(), request],
                )?;
            }
            let n: u32 = tx.query_row(
                "SELECT attempts FROM work_router_msgs WHERE corr=?1",
                [&corr],
                |r| r.get(0),
            )?;
            audit(
                &tx,
                json!({"method":"work_router.dispatch","role":role.as_str(),"request":request,
                       "kind":kind.as_str(),"attempt":n,"outcome":"attempted"}),
            )?;
            tx.commit()?;
            n
        };
        if let Err(e) = fence(self) {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE work_router_msgs SET state='prepared' WHERE corr=?1 AND state='attempted'",
                [&corr],
            )?;
            tx.commit()?;
            return Err(e);
        }
        Ok(Some((
            DispatchPlan {
                corr,
                kind,
                attempt,
                route: prepared.request,
            },
            deadline,
        )))
    }

    /// Check one retained attempt without polling transport. This provides no
    /// lease: use `work_router_poll_dispatch` to enclose the actual effect.
    pub fn work_router_check_dispatch(
        &mut self,
        role: WorkRole,
        request: &str,
        plan: &DispatchPlan,
        clock_offset: Option<i64>,
        now: &WorkClock,
    ) -> Result<()> {
        self.work_router_poll_dispatch(role, request, plan, clock_offset, || *now, || ())
    }

    /// Re-derive the exact attempt, shared Authority, link, kill latch, route,
    /// sending/disclosure policy under ONE IMMEDIATE writer and call `poll` ONCE
    /// before releasing it. Call only on bounded blocking execution. The callback
    /// must be one nonblocking poll, never a wait, SQL write or Store re-entry.
    /// Pending releases the writer; every later poll must enter here anew.
    /// This serializes local writers, not remote revocation or queued QUIC bytes.
    pub fn work_router_poll_dispatch<T>(
        &mut self,
        role: WorkRole,
        request: &str,
        plan: &DispatchPlan,
        clock_offset: Option<i64>,
        clock: impl Fn() -> WorkClock,
        poll: impl FnOnce() -> T,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        authorize_dispatch_in(&tx, role, request, plan, clock_offset, clock)?;
        let result = poll();
        // Retain the current Unix high-water observed by check_witness, even
        // when I/O returned Pending. A later poll/reopen cannot accept rollback
        // behind a successful prior poll. COMMIT failure after a poll is an
        // ambiguous transport effect; callers reset and retain original custody.
        tx.commit()?;
        Ok(result)
    }

    /// The first transport poll never happened (fence refused or the caller was
    /// cancelled before I/O): no byte left this host, so the attempt returns to
    /// `prepared` instead of the unknown-effect state. Never use after any poll.
    pub fn work_router_abort_unsent(&mut self, role: WorkRole, plan: &DispatchPlan) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE work_router_msgs SET state='prepared' WHERE corr=?1 AND role=?2 AND state='attempted' AND attempts=?3",
            params![plan.corr, role.as_str(), plan.attempt],
        )?;
        if n == 1 {
            audit(
                &tx,
                json!({"method":"work_router.dispatch.record","role":role.as_str(),"kind":plan.kind.as_str(),
                       "attempt":plan.attempt,"outcome":"unsent"}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record the transport outcome for the attempt returned by `begin_dispatch`.
    /// `None` (transport error / timeout / crash) is UNKNOWN receipt: the message
    /// stays resendable byte-identically; nothing is assumed delivered or lost.
    pub fn work_router_record_dispatch(
        &mut self,
        role: WorkRole,
        plan: &DispatchPlan,
        reply: Option<&Value>,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, attempts, request): (String, u32, String) = tx
            .query_row(
                "SELECT state,attempts,request FROM work_router_msgs WHERE corr=?1 AND role=?2",
                params![plan.corr, role.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if state != "attempted" || attempts != plan.attempt {
            return Err(Error::Conflict(0));
        }
        let new_state = match reply {
            None => "unknown".to_owned(),
            Some(r) if r["correlation_id"] != plan.corr => "unknown".to_owned(),
            Some(r) if r["method"] == "peer.accepted" => "accepted".to_owned(),
            Some(r) if r["method"] == "peer.failure" => {
                let code = r["error"]["code"].as_str().unwrap_or("internal");
                if r["error"]["retryable"] == true {
                    "prepared".to_owned()
                } else {
                    // Definitive receiver refusal: nothing was admitted remotely.
                    if plan.kind == MsgKind::Request
                        && let Some(item) = load_item(&tx, role, &request)?
                        // Expiry or a retained terminal report may have won
                        // while the transport attempt was outstanding. Record
                        // the refusal metadata without replacing that terminal.
                        && item.terminal.is_none()
                    {
                        {
                            let code = if matches!(
                                code,
                                "unauthenticated"
                                    | "invalid_argument"
                                    | "unsupported_version"
                                    | "not_found"
                                    | "conflict"
                                    | "resource_exhausted"
                                    | "deadline_exceeded"
                                    | "permission_denied"
                            ) {
                                code
                            } else {
                                "unavailable"
                            };
                            let rep = failed_report(&skeleton(&item)?, code, code, false)?;
                            set_terminal(&tx, role, &request, &rep, false)?;
                        }
                    }
                    "refused".to_owned()
                }
            }
            Some(_) => "unknown".to_owned(),
        };
        tx.execute(
            "UPDATE work_router_msgs SET state=?2 WHERE corr=?1",
            params![plan.corr, new_state],
        )?;
        if new_state == "accepted" {
            let next = match plan.kind {
                MsgKind::Request => Some(("accepted", "admitted")),
                MsgKind::Report => Some(("returned", "terminal")),
                MsgKind::Cancel => None,
            };
            if let Some((to, from)) = next {
                tx.execute(
                    "UPDATE work_router_items SET state=?3 WHERE role=?1 AND request=?2 AND state=?4",
                    params![role.as_str(), request, to, from],
                )?;
            }
        }
        audit(
            &tx,
            json!({"method":"work_router.dispatch.record","role":role.as_str(),"request":request,
                   "kind":plan.kind.as_str(),"attempt":plan.attempt,"outcome":new_state}),
        )?;
        tx.commit()?;
        Ok(new_state)
    }

    /// Recover outbound uncertainty without claiming current inbound authority.
    /// Legacy dequeued/staged input remains inert. Use the explicitly authorized
    /// variant to re-intersect and apply legacy input under its sole writer.
    pub fn work_router_recover(&mut self) -> Result<Vec<Pending>> {
        self.work_router_recover_inner(None, None)
    }

    /// Recover matching legacy staged input with explicit current peering
    /// authority AND the complete original nonprivate peer.route envelope. Its
    /// digest/actor/ticket/target must match the permanent receiver receipt;
    /// staged route/payload must match exactly. Other staged inputs stay inert.
    /// Rechecks route, origin, four layers and current classification in the
    /// SAME writer as Work application. Private envelopes always refuse, even
    /// if today's classification is public. No provider or runtime-execution
    /// qualification is supplied by this local custody API.
    pub fn work_router_recover_authorized(
        &mut self,
        authority_current: bool,
        original_route: &Value,
    ) -> Result<Vec<Pending>> {
        coglet_proto::peering::validate_peering("peer-route", original_route)
            .map_err(|_| Error::Invalid)?;
        // Lost private provenance cannot be reconstructed from today's route.
        if original_route.get("private").is_some() {
            return Err(Error::Denied);
        }
        self.work_router_recover_inner(Some(authority_current), Some(original_route))
    }

    fn work_router_recover_inner(
        &mut self,
        authority_current: Option<bool>,
        original_route: Option<&Value>,
    ) -> Result<Vec<Pending>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE work_router_msgs SET state='unknown' WHERE state='attempted'",
            [],
        )?;
        let gone: Vec<(i64, String)> = {
            let mut q = tx.prepare(
                "SELECT inbox_id,item FROM work_router_staged s WHERE NOT EXISTS(SELECT 1 FROM peering_inbox i WHERE i.id=s.inbox_id) ORDER BY inbox_id",
            )?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        if let Some(authority_current) = authority_current {
            for (id, body) in gone {
                let item: StagedItem = serde_json::from_str(&body)?;
                let route = original_route.ok_or(Error::Denied)?;
                if !staged_matches_route(&item, route) {
                    continue;
                }
                authorize_staged_in(&tx, &item, authority_current, route)?;
                apply_staged(&tx, id, &item)?;
            }
        }
        let out = {
            let mut q = tx.prepare(
                "SELECT m.request,m.corr,m.kind,m.state FROM work_router_msgs m JOIN work_router_items i ON i.role=m.role AND i.request=m.request
                 WHERE m.state IN ('prepared','unknown') ORDER BY m.rowid",
            )?;
            q.query_map([], |r| {
                Ok(Pending {
                    request: r.get(0)?,
                    corr: r.get(1)?,
                    kind: r.get(2)?,
                    state: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        tx.commit()?;
        Ok(out)
    }

    // ------------------------------------------------- inbox (both roles)
    /// Consume ONE head intent item with peering dequeue and Work application
    /// in ONE IMMEDIATE writer. Capacity is checked before dequeue. Storage or
    /// audit refusal rolls back the exact inbox row and all Work custody; no
    /// committed authorization snapshot crosses a writer gap. Work pin semantic
    /// refusals are consumed/audited so a poison item cannot block the head.
    pub fn work_router_ingest_inbox(&mut self, authority_current: bool) -> Result<Ingested> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((id, staged)) = peek_head_in(&tx)? else {
            return Ok(Ingested::Nothing);
        };
        if !staged.capability.starts_with("intent.") {
            return Ok(Ingested::Nothing);
        }
        if staged.capability == CAP_REQUEST {
            let (total, live) = counts(&tx, WorkRole::Executor)?;
            let known =
                load_item(&tx, WorkRole::Executor, field(&staged.payload, "request")?)?.is_some();
            if !known && (total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS) {
                return Err(Error::Full);
            }
        }
        let taken =
            crate::peering::dequeue_authorized_in(&tx, authority_current)?.ok_or(Error::Denied)?;
        if taken.id != id {
            return Err(Error::Conflict(0));
        }
        let out = apply_staged(&tx, id, &staged)?;
        tx.commit()?;
        Ok(out)
    }

    // ------------------------------------------------------------- executor
    /// Authority checked BEFORE executor entry: ACTIVE link, retained pinned
    /// consumer Witness under current Authority, and current peering disclosure
    /// authority for the inbound route. Returns the exact `intent.assign` payload
    /// (the retained request) for ordinary granted event delivery to the exact
    /// consumer. Idempotent while assigned (at-least-once delivery).
    pub fn work_router_assign(
        &mut self,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_inner(None, request, authority_current, |_| Ok(*now))
    }

    /// Adapter-bound assignment: authenticate the receiving consumer BEFORE
    /// releasing payload bytes or mutating the item. This narrow adapter path
    /// intentionally refuses private work pending transport/epoch qualification.
    pub fn work_router_assign_for(
        &mut self,
        consumer: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_for_sampled(consumer, request, authority_current, || *now)
    }

    /// Assignment with trusted host time sampled AFTER acquiring the writer and
    /// again after authorization. The callback must be bounded and nonblocking;
    /// it must not access this Store. Returned bytes are local assignment only,
    /// not an execution claim, provider permission or transport disclosure lease.
    pub fn work_router_assign_for_sampled(
        &mut self,
        consumer: &Witness,
        request: &str,
        authority_current: bool,
        mut clock: impl FnMut() -> WorkClock,
    ) -> Result<Value> {
        self.work_router_assign_inner(Some(consumer), request, authority_current, |_| Ok(clock()))
    }

    fn work_router_assign_inner(
        &mut self,
        consumer: Option<&Witness>,
        request: &str,
        authority_current: bool,
        observe: impl FnMut(&Transaction<'_>) -> Result<WorkClock>,
    ) -> Result<Value> {
        self.work_router_assign_inner_browser(consumer, request, authority_current, observe, None)
    }
    fn work_router_assign_inner_browser(
        &mut self,
        consumer: Option<&Witness>,
        request: &str,
        authority_current: bool,
        mut observe: impl FnMut(&Transaction<'_>) -> Result<WorkClock>,
        mut browser_current: Option<
            &mut dyn FnMut() -> Result<coglet_runtime::browser_work::BrowserExecutionReadiness>,
        >,
    ) -> Result<Value> {
        // ONE writer owns the exact link/item, current Authority, peering and
        // assignment mutation. Separate disclosure/read transactions allow an
        // independent writer to revoke the route in the admission gap.
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        let browser_work = browser::guard(&tx, WorkRole::Executor, request)?;
        if consumer.is_some() && link.private.is_some() {
            return Err(Error::Denied);
        }
        let now = observe(&tx)?;
        now.logical_us.ok_or(Error::DeadlineExceeded)?;
        if browser_work {
            let readiness = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            browser::check_readiness(&tx, WorkRole::Executor, request, &readiness, &now)?;
        }
        check_witness(&tx, &link.witness, consumer, now.unix_s)?;
        crate::peering::authorize_disclosure_in(
            &tx,
            &inbound_pin(&link, false),
            &link.recv_actor,
            link.recv_ticket.as_deref(),
            private_claim(&link).as_ref(),
            authority_current,
        )?;
        let fresh = observe(&tx)?;
        if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        check_witness(&tx, &link.witness, consumer, fresh.unix_s)?;
        if browser_work {
            let readiness = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            browser::check_readiness(&tx, WorkRole::Executor, request, &readiness, &fresh)?;
        }
        if item.cancel
            || !matches!(item.state.as_str(), "claimed" | "assigned")
            || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::Denied);
        }
        // Resolve the required body before committing; no successful mutation
        // may leave its caller without a usable assignment.
        let body = item.body.ok_or(Error::Denied)?;
        let changed = tx.execute(
            "UPDATE work_router_items SET state='assigned', attempted=1 WHERE role='executor' AND request=?1",
            [request],
        )?;
        if changed != 1 {
            return Err(Error::Denied);
        }
        audit(
            &tx,
            json!({"method":"work_router.assign","request":request,"executor":link.executor,"outcome":"assigned"}),
        )?;
        tx.commit()?;
        Ok(body)
    }

    /// `intent.complete` from the authenticated retained executor consumer: the
    /// supplied Witness must equal the pinned consumer exactly (payload claims
    /// prove nothing) and pass current Authority. Terminal statuses are
    /// write-once and durable BEFORE any report; `working` only audits progress.
    pub fn work_router_complete(
        &mut self,
        w: &Witness,
        report: &Value,
        now: &WorkClock,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, persist) = complete_tx(&tx, w, report, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(state)
    }

    /// Requests/messages awaiting driver action (assign, report dispatch).
    pub fn work_router_state(&self, role: WorkRole, request: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT state FROM work_router_items WHERE role=?1 AND request=?2",
                params![role.as_str(), request],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub fn work_router_cancel_flag(&self, role: WorkRole, request: &str) -> Result<bool> {
        Ok(self
            .db
            .query_row(
                "SELECT cancel FROM work_router_items WHERE role=?1 AND request=?2",
                params![role.as_str(), request],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|c| c != 0))
    }
}

// Transaction-aware cores. Each runs inside a caller-owned Immediate
// transaction and NEVER commits; the returned flag says whether the legacy
// public wrapper committed (false: the historical read-only/no-op return
// dropped the transaction). The durable adapter ledger composes them with its
// own rows in ONE transaction.
fn admit_request_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    request: &Value,
    now: &WorkClock,
) -> Result<(WorkReceipt, bool)> {
    // Shape check only: selected per-link catalog below decides interpretation.
    intent_contract::validate_payload_at_pin(
        coglet_types_current::browser_work::INTENT_PIN,
        "intent.request",
        request,
    )?;
    let id = field(request, "request")?.to_owned();
    let (owner, executor) = (field(request, "owner")?, field(request, "executor")?);
    let deadline = num(request, "deadline")?;
    let pin = WitnessPin::of(w);
    let link_id: String = tx
        .query_row(
            "SELECT link FROM work_router_links WHERE role='origin' AND origin=?1 AND owner=?2 AND executor=?3 AND witness_digest=?4 AND active=1",
            params![w.target, owner, executor, pin.digest()?],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let link = load_link(tx, &link_id)?;
    browser::validate(tx, &link_id, "intent.request", request)?;
    check_witness(tx, &link.witness, Some(w), now.unix_s)?;
    let d = digest(request)?;
    if let Some(old) = load_item(tx, WorkRole::Origin, &id)? {
        if old.digest != d || old.link != link_id {
            return Err(Error::Conflict(0));
        }
        return Ok((
            WorkReceipt {
                request: id,
                state: old.state,
                digest: d,
                witness_digest: old.witness_digest,
            },
            false,
        ));
    }
    if now.logical_us.ok_or(Error::DeadlineExceeded)? >= deadline {
        return Err(Error::DeadlineExceeded);
    }
    let (total, live) = counts(tx, WorkRole::Origin)?;
    if total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS {
        return Err(Error::Full);
    }
    let wd = link.witness.digest()?;
    browser::retain(tx, WorkRole::Origin, &link_id, request)?;
    tx.execute(
        "INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
         VALUES('origin',?1,?2,?3,?4,'admitted',?5,?6,?6)",
        params![id, link_id, d, serde_json::to_string(request)?, wd, deadline.to_string()],
    )?;
    audit(
        tx,
        json!({"method":"work_router.admit","role":"origin","request":id,"owner":owner,
               "executor":executor,"witness":wd,"outcome":"retained"}),
    )?;
    Ok((
        WorkReceipt {
            request: id,
            state: "admitted".into(),
            digest: d,
            witness_digest: wd,
        },
        true,
    ))
}

fn cancel_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    cancel: &Value,
    now: &WorkClock,
) -> Result<(String, bool)> {
    intent_contract::validate_payload("intent.cancel", cancel)?;
    let id = field(cancel, "request")?.to_owned();
    let (item, link) = guard_item(tx, WorkRole::Origin, &id)?;
    check_witness(tx, &link.witness, Some(w), now.unix_s)?;
    let req = skeleton(&item)?;
    if tuple(&req)? != *cancel {
        return Err(Error::Denied);
    }
    if !item.live() {
        if !item.cancel {
            // Terminal work can still own a report/assignment connection. Keep
            // original evidence, but deny its next poll; this is NOT drain ACK.
            fence_cancel_in(tx, WorkRole::Origin, &id)?;
            audit(
                tx,
                json!({"method":"work_router.cancel","request":id,"outcome":"terminal_publication_fenced"}),
            )?;
            return Ok((item.state, true));
        }
        return Ok((item.state, false));
    }
    fence_cancel_in(tx, WorkRole::Origin, &id)?;
    let state = if item.attempted {
        audit(
            tx,
            json!({"method":"work_router.cancel","request":id,"outcome":"fence_retained_effect_unknown"}),
        )?;
        "cancelling"
    } else {
        let rep = cancelled_report(&req, "cancelled before dispatch")?;
        set_terminal(tx, WorkRole::Origin, &id, &rep, false)?;
        "terminal"
    };
    Ok((state.into(), true))
}

// Caller holds the sole Store writer through cancellation custody/audit. A
// suppressed UPDATE must not consume the original inbox or acknowledge a fence.
fn fence_cancel_in(tx: &Transaction<'_>, role: WorkRole, request: &str) -> Result<()> {
    if tx.execute(
        "UPDATE work_router_items SET cancel=1 WHERE role=?1 AND request=?2",
        params![role.as_str(), request],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn complete_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    report: &Value,
    now: &WorkClock,
) -> Result<(String, bool)> {
    complete_browser_tx(tx, w, report, now, None)
}
fn complete_browser_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    report: &Value,
    now: &WorkClock,
    readiness: Option<&coglet_runtime::browser_work::BrowserExecutionReadiness>,
) -> Result<(String, bool)> {
    intent_contract::validate_payload("intent.complete", report)?;
    let id = field(report, "request")?.to_owned();
    let status = field(report, "status")?.to_owned();
    let (item, link) = guard_item(tx, WorkRole::Executor, &id)?;
    check_witness(tx, &link.witness, Some(w), now.unix_s)?;
    // A crash can happen after durable completion but before the ordinary
    // adapter outcome reaches its runtime. Reconcile only the identical
    // original terminal under the SAME current authenticated Witness; this
    // lookup neither executes again nor renews a publication deadline.
    if let Some(terminal) = &item.terminal {
        if terminal == report {
            // retain the successful current-clock observation
            return Ok(("terminal".into(), true));
        }
        return Err(Error::Conflict(0));
    }
    if browser::guard(tx, WorkRole::Executor, &id)? {
        browser::check_work_readiness(
            tx,
            WorkRole::Executor,
            &id,
            readiness.ok_or(Error::Unavailable)?,
            now,
        )?;
        if status == "succeeded" {
            browser::check_joined(tx, WorkRole::Executor, &id, report)?;
        }
    }
    if item.state != "assigned" || tuple(&skeleton(&item)?)? != tuple(report)? {
        return Err(Error::Denied);
    }
    if now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
        return Err(Error::DeadlineExceeded);
    }
    if !is_terminal_status(&status) {
        audit(
            tx,
            json!({"method":"work_router.progress","request":id,"outcome":"observed"}),
        )?;
        return Ok(("working".into(), true));
    }
    set_terminal(tx, WorkRole::Executor, &id, report, false)?;
    Ok(("terminal".into(), true))
}

fn msg_state(tx: &Transaction<'_>, corr: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT state FROM work_router_msgs WHERE corr=?1",
            [corr],
            |r| r.get(0),
        )
        .optional()?)
}

// Read the head under the same writer that will dequeue and apply it.
fn peek_head_in(tx: &Transaction<'_>) -> Result<Option<(i64, StagedItem)>> {
    tx
            .query_row(
                "SELECT id,sender,origin,target,actor,ticket,capability,household,receiver,payload_json,private_json
                 FROM peering_inbox ORDER BY id ASC LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, Option<String>>(10)?,
                    ))
                },
            )
            .optional()?
            .map(|(id, sender, origin, target, actor, ticket, capability, household, receiver, payload, private)| {
                Ok((
                    id,
                    StagedItem {
                        sender,
                        origin,
                        target,
                        actor,
                        ticket: (!ticket.is_empty()).then_some(ticket),
                        capability,
                        household,
                        receiver,
                        payload: serde_json::from_str(&payload)?,
                        private_meta: private.as_deref().map(serde_json::from_str).transpose()?,
                    },
                ))
            })
            .transpose()
}

/// Legacy inert copy of a peering inbox item; recovery reauthorizes it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StagedItem {
    sender: String,
    origin: String,
    target: String,
    actor: String,
    ticket: Option<String>,
    capability: String,
    household: String,
    receiver: String,
    payload: Value,
    #[serde(default)]
    private_meta: Option<Value>,
}

fn staged_matches_route(s: &StagedItem, route: &Value) -> bool {
    route["sender"] == s.sender
        && route["origin"] == s.origin
        && route["target"] == s.target
        && route["actor"] == s.actor
        && route.get("ticket").and_then(Value::as_str) == s.ticket.as_deref()
        && route["capability"] == s.capability
        && route["household"] == s.household
        && route["receiver"] == s.receiver
        && route["payload"] == s.payload
        && route.get("private") == s.private_meta.as_ref()
}

fn authorize_staged_in(
    tx: &Transaction<'_>,
    s: &StagedItem,
    authority_current: bool,
    original_route: &Value,
) -> Result<()> {
    // Historical stage lacks deadline/correlation/private provenance. Authenticate
    // the COMPLETE original envelope against its immutable receiver receipt;
    // today's public classification cannot declassify a once-private request.
    let expected = hex::encode(Sha256::digest(
        encode(original_route).map_err(|_| Error::Invalid)?,
    ));
    let receipt: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT request_digest,actor,ticket,target FROM peering_receipts
         WHERE sender=?1 AND origin=?2 AND correlation_id=?3",
            params![
                s.sender,
                s.origin,
                original_route["correlation_id"]
                    .as_str()
                    .ok_or(Error::Invalid)?
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if receipt
        != Some((
            expected,
            s.actor.clone(),
            s.ticket.clone().unwrap_or_default(),
            s.target.clone(),
        ))
    {
        return Err(Error::Denied);
    }
    crate::peering::authorize_disclosure_in(
        tx,
        &PeerRoutePin {
            household: s.household.clone(),
            sender: s.sender.clone(),
            receiver: s.receiver.clone(),
            origin: s.origin.clone(),
            target: s.target.clone(),
            capability: s.capability.clone(),
        },
        &s.actor,
        s.ticket.as_deref(),
        s.private_meta.as_ref(),
        authority_current,
    )
}

/// Apply a dequeued (peering-authorized) item. Idempotent; consumes poison.
fn apply_staged(tx: &Transaction<'_>, inbox_id: i64, s: &StagedItem) -> Result<Ingested> {
    let out = match apply_inner(tx, s) {
        Ok(o) => o,
        Err(Error::Storage(e)) => return Err(Error::Storage(e)),
        // Audit persistence can refuse without a SQLite exception (for
        // example a suppressed insert). Do not reinterpret a local durability
        // failure as malformed remote input and commit partial custody.
        Err(Error::Unavailable) => return Err(Error::Unavailable),
        Err(_) => {
            audit(
                tx,
                json!({"method":"work_router.ingest","capability":s.capability,"outcome":"rejected"}),
            )?;
            Ingested::Rejected
        }
    };
    tx.execute(
        "DELETE FROM work_router_staged WHERE inbox_id=?1",
        [inbox_id],
    )?;
    Ok(out)
}
fn apply_inner(tx: &Transaction<'_>, s: &StagedItem) -> Result<Ingested> {
    let role = match s.capability.as_str() {
        CAP_REQUEST | CAP_CANCEL => WorkRole::Executor,
        CAP_REPORT => WorkRole::Origin,
        _ => return Err(Error::Denied),
    };
    // Structural union validation is not catalog negotiation. Exact link pin is checked below.
    intent_contract::validate_payload_at_pin(
        coglet_types_current::browser_work::INTENT_PIN,
        &s.capability,
        &s.payload,
    )?;
    let request = field(&s.payload, "request")?.to_owned();
    let (owner, executor) = (field(&s.payload, "owner")?, field(&s.payload, "executor")?);
    // Exact link by every identity the wire asserted (peering already verified
    // transport identity, route, actor binding and authority at admission/dequeue).
    let mut q = tx.prepare(
        "SELECT link FROM work_router_links WHERE role=?1 AND household=?5 AND local_router=?6 AND remote_router=?2 AND owner=?3 AND executor=?4 AND active=1",
    )?;
    let ids: Vec<String> = q
        .query_map(
            params![
                role.as_str(),
                s.sender,
                owner,
                executor,
                s.household,
                s.receiver
            ],
            |r| r.get(0),
        )?
        .collect::<std::result::Result<_, _>>()?;
    let mut matched = None;
    for id in ids {
        let l = load_link(tx, &id)?;
        let (o, t) = if s.capability == CAP_REPORT {
            (&l.executor, &l.origin)
        } else {
            (&l.origin, &l.executor)
        };
        if *o == s.origin && *t == s.target && l.recv_actor == s.actor && l.recv_ticket == s.ticket
        {
            matched = Some((id, l));
        }
    }
    let (link_id, link) = matched.ok_or(Error::Denied)?;
    browser::validate(tx, &link_id, &s.capability, &s.payload).map_err(|e| {
        // Remote missing installation is a bounded semantic refusal, not a local
        // receipt-write failure which would retain a poison inbox head forever.
        if matches!(e, Error::Unavailable) {
            Error::Denied
        } else {
            e
        }
    })?;
    let wd = link.witness.digest()?;
    match s.capability.as_str() {
        CAP_REQUEST => {
            let d = digest(&s.payload)?;
            if let Some(old) = load_item(tx, role, &request)? {
                return if old.digest == d && old.link == link_id {
                    Ok(Ingested::Request(request))
                } else {
                    Err(Error::Conflict(0))
                };
            }
            let (total, live) = counts(tx, role)?;
            if total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS {
                return Err(Error::Full);
            }
            let deadline = num(&s.payload, "deadline")?;
            let local = deadline
                .checked_add_signed(link.clock_offset)
                .filter(|d| *d > 0)
                .ok_or(Error::DeadlineExceeded)?;
            browser::retain(tx, role, &link_id, &s.payload)?;
            tx.execute(
                "INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
                 VALUES('executor',?1,?2,?3,?4,'claimed',?5,?6,?7)",
                params![request, link_id, d, serde_json::to_string(&s.payload)?, wd, deadline.to_string(), local.to_string()],
            )?;
            audit(
                tx,
                json!({"method":"work_router.admit","role":"executor","request":request,"owner":owner,"executor":executor,"outcome":"retained"}),
            )?;
            Ok(Ingested::Request(request))
        }
        CAP_CANCEL => {
            let item = load_item(tx, role, &request)?.ok_or(Error::Denied)?;
            if item.link != link_id || tuple(&skeleton(&item)?)? != s.payload {
                return Err(Error::Denied);
            }
            if !item.cancel {
                // Completion/return does not retire the actual connection.
                // Preserve its terminal, and fence retained transport ownership.
                fence_cancel_in(tx, role, &request)?;
                if item.state == "claimed" {
                    let rep = cancelled_report(&skeleton(&item)?, "cancelled before execution")?;
                    set_terminal(tx, role, &request, &rep, false)?;
                }
                audit(
                    tx,
                    json!({"method":"work_router.cancel","role":"executor",
                    "request":request,"outcome":"publication_fenced"}),
                )?;
            }
            Ok(Ingested::Cancel(request))
        }
        _ => {
            let item = load_item(tx, role, &request)?.ok_or(Error::Denied)?;
            if item.link != link_id || tuple(&skeleton(&item)?)? != tuple(&s.payload)? {
                return Err(Error::Denied);
            }
            let status = field(&s.payload, "status")?;
            if browser::guard(tx, role, &request)? && status == "succeeded" {
                // A peer summary alone is never evidence. Only an opaque local
                // runtime receipt import can establish this immutable join.
                browser::check_joined(tx, role, &request, &s.payload)?;
            }
            let terminal = is_terminal_status(status);
            if terminal && item.terminal.is_none() {
                set_terminal(tx, role, &request, &s.payload, true)?;
            } else {
                // Progress, duplicate or late receipt: audit only, never completes.
                audit(
                    tx,
                    json!({"method":"work_router.report.ingest","request":request,"status":status,"outcome":"audit_only"}),
                )?;
            }
            Ok(Ingested::Report { request, terminal })
        }
    }
}

// Transaction-local predicate shared by component polling and installed publication.
// This function never acquires another Store/Authority writer.
#[allow(clippy::too_many_arguments)]
fn authorize_dispatch_in(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    plan: &DispatchPlan,
    clock_offset: Option<i64>,
    clock: impl Fn() -> WorkClock,
) -> Result<()> {
    let now = clock();
    let kind = plan.kind;
    let (payload, link, deadline) = {
        let (item, link) = guard_item(tx, role, request)?;
        // The generic peering driver has no current runtime/browser custody.
        // A retained completion is not a lease for later report transmission.
        if kind == MsgKind::Report && browser::guard(tx, role, request)? {
            return Err(Error::Unavailable);
        }
        check_witness(tx, &link.witness, None, now.unix_s)?;
        let corr = match kind {
            MsgKind::Request => request.to_owned(),
            k => derived_corr(k.as_str(), request),
        };
        if corr != plan.corr {
            return Err(Error::Denied);
        }
        let (state, attempts): (String, u32) = tx
            .query_row(
                "SELECT state,attempts FROM work_router_msgs WHERE corr=?1 AND role=?2",
                params![corr, role.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if state != "attempted" || attempts != plan.attempt {
            return Err(Error::Denied);
        }
        let payload = match kind {
            MsgKind::Request if item.state == "admitted" && !item.cancel => {
                item.body.clone().ok_or(Error::Denied)?
            }
            MsgKind::Cancel
                if item.cancel
                    && (item.terminal.is_none() || browser::contains(tx, role, request)?) =>
            {
                tuple(&skeleton(&item)?)?
            }
            MsgKind::Report if item.state == "terminal" => {
                item.terminal.clone().ok_or(Error::Denied)?
            }
            _ => return Err(Error::Denied),
        };
        if kind != MsgKind::Report
            && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline
        {
            return Err(Error::DeadlineExceeded);
        }
        (payload, link, item.deadline)
    };
    // No independently committing Store or Authority method runs here.
    if kind == MsgKind::Report {
        crate::peering::authorize_disclosure_in(
            tx,
            &inbound_pin(&link, false),
            &link.recv_actor,
            link.recv_ticket.as_deref(),
            private_claim(&link).as_ref(),
            true,
        )?;
    }
    let route = build_route(&link, kind, &plan.corr, deadline, &payload);
    // The retained row makes this re-prepare a pure re-check: kill latch,
    // bilateral link, exact route and sending policy are re-evaluated and
    // the identical retained bytes (deadline mapped once) are returned.
    let prepared = crate::peering::prepare_outbound_in(tx, true, route, clock_offset, true)?;
    if prepared.request != plan.route {
        return Err(Error::Conflict(0));
    }
    // The checks can be expensive. Sample again after all SQL work and
    // refuse elapsed authority/deadline before the actual transport poll.
    let fresh = clock();
    check_witness(tx, &link.witness, None, fresh.unix_s)?;
    if kind != MsgKind::Report && fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= deadline {
        return Err(Error::DeadlineExceeded);
    }
    Ok(())
}

pub mod drive {
    //! Async glue: ONE message over an already mutually-enrolled
    //! `PeeringSession`. The Store mutex is never held across network I/O.
    //!
    //! This is a component dispatch seam, NOT a qualified installed driver.
    //! [`dispatch`] samples its boundary once per send and takes an authority
    //! bool from the caller: it does NOT fence revocation/deadlines throughout
    //! blocked I/O and stays unqualified for private work. Use
    //! [`LiveDriver::dispatch`], which derives authority only from the Store's
    //! durable Authority/peering state and fences every transport poll.
    use super::*;
    use coglet_proto::{
        authority::{AuthorityError, publication::DurablePublication},
        peering::{AtomicRouteFence, PeeringSession},
        transport::{ReplyPublication, TransportError},
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    };
    use std::time::{Duration, Instant};
    use tokio::sync::Semaphore;

    /// Boundary samples taken fresh by the driver for every send.
    #[derive(Clone)]
    pub struct DriveContext {
        pub authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
        pub clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
        pub receiver_clock_offset: Option<i64>,
    }

    pub async fn dispatch(
        store: &Arc<Mutex<Store>>,
        session: &PeeringSession,
        ctx: &DriveContext,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
    ) -> Result<Option<String>> {
        let plan = {
            let (s, r, c) = (store.clone(), request.to_owned(), ctx.clone());
            let ready = session.is_mutually_enrolled();
            tokio::task::spawn_blocking(move || {
                s.lock()
                    .map_err(|_| Error::Unavailable)?
                    .work_router_begin_dispatch(
                        role,
                        &r,
                        kind,
                        ready,
                        c.receiver_clock_offset,
                        (c.authority_current)(),
                        &(c.clock)(),
                    )
            })
            .await
            .map_err(|_| Error::Unavailable)??
        };
        let Some(plan) = plan else { return Ok(None) };
        // Blocked I/O happens here; any answer (or none) is recorded afterwards.
        let reply = session.route(plan.route.clone()).await.ok();
        let s = store.clone();
        tokio::task::spawn_blocking(move || {
            s.lock()
                .map_err(|_| Error::Unavailable)?
                .work_router_record_dispatch(role, &plan, reply.as_ref())
        })
        .await
        .map_err(|_| Error::Unavailable)?
        .map(Some)
    }

    /// Bounds for the live driver. `freshness` bounds worker-side Store/writer
    /// acquisition and checking before one poll (not a renewable authority lease).
    /// `check_interval` bounds a Pending wait before entering a new writer check.
    /// An in-progress blocking worker is always joined, even after this bound.
    #[derive(Clone, Copy, Debug)]
    pub struct LiveLimits {
        pub max_in_flight: usize,
        pub freshness: Duration,
        pub check_interval: Duration,
    }
    impl Default for LiveLimits {
        fn default() -> Self {
            Self {
                max_in_flight: 4,
                freshness: Duration::from_millis(1000),
                check_interval: Duration::from_millis(100),
            }
        }
    }

    const REASON_NONE: u8 = 0;
    const REASON_DENIED: u8 = 1;
    const REASON_DEADLINE: u8 = 2;
    const REASON_CANCELLED: u8 = 3;

    /// Caller-drop/explicit cancellation, shared by caller, child and fence.
    struct Cancel {
        flag: AtomicBool,
    }
    impl Cancel {
        fn fire(&self) {
            self.flag.store(true, Ordering::Release);
        }
    }
    /// Dropped caller => cancel the child driver (which resets the stream and
    /// records the unknown effect). The child still owns the capacity permit.
    struct CancelOnDrop(Arc<Cancel>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.fire();
        }
    }

    /// Owns driver capacity even while an uncancellable blocking worker waits
    /// for the Store. Cancellation is checked after the writer/checks, before
    /// I/O. Every worker encloses the actual poll, not a renewable lease.
    struct LiveFence {
        refused: Arc<AtomicU8>,
        publication: Option<Arc<DurablePublication>>,
        polled: AtomicBool,
        store: Arc<Mutex<Store>>,
        role: WorkRole,
        request: String,
        plan: DispatchPlan,
        offset: Option<i64>,
        clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
        cancel: Arc<Cancel>,
        freshness: Duration,
        interval: Duration,
        _permit: Arc<tokio::sync::OwnedSemaphorePermit>,
    }
    impl LiveFence {
        fn refuse(&self, reason: u8) {
            let _ = self.refused.compare_exchange(
                REASON_NONE,
                reason,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        fn reason(&self) -> u8 {
            self.refused.load(Ordering::Acquire)
        }
    }
    impl AtomicRouteFence for LiveFence {
        fn poll(
            &self,
            poll: &mut dyn FnMut() -> std::task::Poll<std::result::Result<Value, TransportError>>,
        ) -> std::result::Result<
            std::task::Poll<std::result::Result<Value, TransportError>>,
            TransportError,
        > {
            self.poll_queued(Instant::now(), poll)
        }
        fn poll_queued(
            &self,
            started: Instant,
            poll: &mut dyn FnMut() -> std::task::Poll<std::result::Result<Value, TransportError>>,
        ) -> std::result::Result<
            std::task::Poll<std::result::Result<Value, TransportError>>,
            TransportError,
        > {
            let result = (|| {
                if started.elapsed() >= self.freshness {
                    return Err(Error::Denied);
                }
                if self.reason() != REASON_NONE || self.cancel.flag.load(Ordering::Acquire) {
                    self.refuse(REASON_CANCELLED);
                    return Err(Error::Denied);
                }
                if let Some(publication) = &self.publication {
                    let mut outcome = None;
                    publication
                        .with_poll(&mut || {
                            if self.cancel.flag.load(Ordering::Acquire)
                                || started.elapsed() >= self.freshness
                            {
                                self.refuse(REASON_CANCELLED);
                                return Err(coglet_proto::transport::PublicationRefused);
                            }
                            self.polled.store(true, Ordering::Release);
                            outcome = Some(poll());
                            Ok(())
                        })
                        .map_err(|_| Error::Denied)?;
                    return Ok(outcome.expect("successful publication executes one poll"));
                }
                let mut store = self.store.lock().map_err(|_| Error::Unavailable)?;
                store.work_router_poll_dispatch(
                    self.role,
                    &self.request,
                    &self.plan,
                    self.offset,
                    || (self.clock)(),
                    || {
                        if self.cancel.flag.load(Ordering::Acquire) {
                            self.refuse(REASON_CANCELLED);
                            return Err(Error::Denied);
                        }
                        if started.elapsed() >= self.freshness {
                            return Err(Error::Denied);
                        }
                        self.polled.store(true, Ordering::Release);
                        Ok(poll())
                    },
                )?
            })();
            result.map_err(|e| {
                self.refuse(if matches!(e, Error::DeadlineExceeded) {
                    REASON_DEADLINE
                } else {
                    REASON_DENIED
                });
                TransportError("work router dispatch fenced".into())
            })
        }
        fn recheck(&self) -> Duration {
            self.interval
        }
        fn transport_attached(&self) {
            if let Some(publication) = &self.publication {
                publication.transport_attached();
            }
        }
    }

    /// Writer-bound WorkRouter dispatcher. Each nonblocking transport poll runs
    /// off reactor inside the same Store transaction as all local authorization
    /// reads. Driver capacity survives caller drop and blocking-worker cleanup.
    /// Private links remain refused: receiver, provider and return boundaries
    /// still require their own qualification; this is not revoke-and-drain for
    /// bytes already queued or transmitted to the remote peer.
    #[derive(Clone)]
    pub struct LiveDriver {
        clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
        receiver_clock_offset: Option<i64>,
        limits: LiveLimits,
        capacity: Arc<Semaphore>,
        publication_owner: Option<(Authority, String)>,
    }

    impl LiveDriver {
        /// `clock` must be a cheap, non-blocking trusted sample. It is sampled
        /// after writer acquisition and again after SQL before transport polling.
        pub fn new(
            clock: Arc<dyn Fn() -> WorkClock + Send + Sync>,
            receiver_clock_offset: Option<i64>,
            limits: LiveLimits,
        ) -> Result<Self> {
            if limits.max_in_flight == 0
                || limits.max_in_flight > 256
                || limits.check_interval.is_zero()
                || limits.freshness <= limits.check_interval
                || limits.freshness > Duration::from_secs(5)
            {
                return Err(Error::Invalid);
            }
            Ok(Self {
                clock,
                receiver_clock_offset,
                capacity: Arc::new(Semaphore::new(limits.max_in_flight)),
                limits,
                publication_owner: None,
            })
        }

        /// Installed NONPRIVATE path: join the same-file Authority and actual
        /// transport last-owner custody. This does not qualify private execution.
        pub fn with_publication_owner(
            mut self,
            authority: Authority,
            incarnation: String,
        ) -> Result<Self> {
            if incarnation.len() != 64
                || !incarnation
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Error::Invalid);
            }
            self.publication_owner = Some((authority, incarnation));
            Ok(self)
        }

        /// Free driver slots (test/ops visibility).
        pub fn available(&self) -> usize {
            self.capacity.available_permits()
        }

        /// Dispatch ONE retained message. Order:
        /// 1 reserve driver capacity (full => `Error::Full`, NOTHING marked);
        /// 2 child driver (owns the permit until all I/O is finished/reset):
        ///   blocking `begin_dispatch` (durable `attempted` mark), then
        ///   `route_atomic` enclosing every transport poll in the Store writer;
        /// 3 outcome recorded by the child, so a dropped caller can neither
        ///   orphan active I/O nor lose the unknown effect.
        /// `Ok(Some(state))` is a recorded transport outcome; `Err(Denied|
        /// DeadlineExceeded)` means the live fence stopped it: before any poll the
        /// message is back to `prepared`, after a poll it is `unknown` and is
        /// only ever re-driven by `work_router_recover` with identical bytes.
        pub async fn dispatch(
            &self,
            store: &Arc<Mutex<Store>>,
            session: &PeeringSession,
            role: WorkRole,
            request: &str,
            kind: MsgKind,
        ) -> Result<Option<String>> {
            let permit = self
                .capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Full)?;
            let cancel = Arc::new(Cancel {
                flag: AtomicBool::new(false),
            });
            let guard = CancelOnDrop(cancel.clone());
            let child = tokio::spawn(self.clone().run(
                permit,
                cancel,
                store.clone(),
                session.clone(),
                role,
                request.to_owned(),
                kind,
            ));
            let out = child.await.map_err(|_| Error::Unavailable)?;
            drop(guard);
            out
        }

        #[allow(clippy::too_many_arguments)]
        async fn run(
            self,
            _permit: tokio::sync::OwnedSemaphorePermit,
            cancel: Arc<Cancel>,
            store: Arc<Mutex<Store>>,
            session: PeeringSession,
            role: WorkRole,
            request: String,
            kind: MsgKind,
        ) -> Result<Option<String>> {
            // Every uncancellable setup worker retains capacity too.
            let _permit = Arc::new(_permit);
            // 2a durable begin, off the reactor. Capacity remains in this child.
            let begin = {
                let (s, r, c) = (store.clone(), request.clone(), self.clock.clone());
                let (ready, offset) = (session.is_mutually_enrolled(), self.receiver_clock_offset);
                let capacity = _permit.clone();
                tokio::task::spawn_blocking(move || {
                    let _capacity = capacity;
                    let mut g = s.lock().map_err(|_| Error::Unavailable)?;
                    let now = c();
                    // Local atomic polling alone does not qualify the private
                    // receiver/provider/return chain. Refuse before attempted.
                    {
                        let tx =
                            g.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                        let (_, link) = guard_item(&tx, role, &r)?;
                        if link.private.is_some() {
                            return Err(Error::Denied);
                        }
                    }
                    // The Authority check is performed inside begin_dispatch's own
                    // Immediate transactions; `true` carries no outside claim.
                    g.begin_dispatch_impl(role, &r, kind, ready, offset, true, &now)
                })
                .await
                .map_err(|_| Error::Unavailable)??
            };
            let Some((plan, _local_deadline)) = begin else {
                return Ok(None);
            };
            let refused = Arc::new(AtomicU8::new(REASON_NONE));
            let publication = if let Some((authority, incarnation)) = &self.publication_owner {
                let (authority, incarnation) = (authority.clone(), incarnation.clone());
                let (r, p, clock, offset, reason) = (
                    request.clone(),
                    plan.clone(),
                    self.clock.clone(),
                    self.receiver_clock_offset,
                    refused.clone(),
                );
                let custody = hex::encode(Sha256::digest(
                    encode(&json!({
                        "purpose":"installed-work-dispatch-publication-v1", "role":role,
                        "request":request,"correlation":plan.corr,"kind":plan.kind.as_str(),
                        "attempt":plan.attempt,"route":plan.route,"offset":offset
                    }))
                    .map_err(|_| Error::Invalid)?,
                ));
                let capacity = _permit.clone();
                let registration = tokio::task::spawn_blocking(move || {
                    let _capacity = capacity;
                    authority.register_publication_pending_transport(
                        &incarnation,
                        &custody,
                        move |tx| {
                            let result = (|| {
                                let (_, link) = guard_item(tx, role, &r)?;
                                if link.private.is_some() {
                                    return Err(Error::Denied);
                                }
                                authorize_dispatch_in(tx, role, &r, &p, offset, || clock())
                            })();
                            result.map_err(|e| {
                                let value = if matches!(e, Error::DeadlineExceeded) {
                                    REASON_DEADLINE
                                } else {
                                    REASON_DENIED
                                };
                                let _ = reason.compare_exchange(
                                    REASON_NONE,
                                    value,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                );
                                AuthorityError::PermissionDenied
                            })
                        },
                    )
                })
                .await
                .map_err(|_| Error::Unavailable)?;
                match registration {
                    Ok(publication) => Some(publication),
                    Err(_) => {
                        let (s, p) = (store.clone(), plan.clone());
                        tokio::task::spawn_blocking(move || {
                            s.lock()
                                .map_err(|_| Error::Unavailable)?
                                .work_router_abort_unsent(role, &p)
                        })
                        .await
                        .map_err(|_| Error::Unavailable)??;
                        return Err(if refused.load(Ordering::Acquire) == REASON_DEADLINE {
                            Error::DeadlineExceeded
                        } else {
                            Error::Unavailable
                        });
                    }
                }
            } else {
                None
            };
            let fence = Arc::new(LiveFence {
                refused,
                publication,
                polled: AtomicBool::new(false),
                store: store.clone(),
                role,
                request: request.clone(),
                plan: plan.clone(),
                offset: self.receiver_clock_offset,
                clock: self.clock.clone(),
                cancel: cancel.clone(),
                freshness: self.limits.freshness,
                interval: self.limits.check_interval,
                _permit,
            });
            // Never drop an uncancellable worker on a select/timeout. The fence
            // observes caller cancellation; each reset/drop worker is joined.
            let reply = session
                .route_atomic(plan.route.clone(), fence.clone())
                .await
                .ok();
            let got_reply = reply.is_some();
            let polled = fence.polled.load(Ordering::Acquire);
            let reason = fence.reason();
            // 3 record. Cancellation/refusal after any poll is UNKNOWN, never lost.
            let recorded = {
                let (s, p) = (store.clone(), plan.clone());
                tokio::task::spawn_blocking(move || {
                    let mut g = s.lock().map_err(|_| Error::Unavailable)?;
                    if reply.is_none() && !polled {
                        g.work_router_abort_unsent(role, &p)?;
                        Ok("prepared".to_owned())
                    } else {
                        g.work_router_record_dispatch(role, &p, reply.as_ref())
                    }
                })
                .await
                .map_err(|_| Error::Unavailable)??
            };
            // A reply that actually arrived is a recorded transport outcome even
            // if a refusal raced in right after it; only I/O the fence stopped
            // (no reply) reports the refusal.
            match (got_reply, reason) {
                (false, REASON_DEADLINE) => Err(Error::DeadlineExceeded),
                (false, REASON_DENIED | REASON_CANCELLED) => Err(Error::Denied),
                _ => Ok(Some(recorded)),
            }
        }
    }
}
