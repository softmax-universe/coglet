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
pub(crate) use crate::{
    Error, Result, Store, audit, intent_contract, memory_boundary::Witness, peering::PeerRoutePin,
};
pub(crate) use coglet_proto::{
    authority::{Authority, Grant, Scope},
    wire::encode,
};
pub(crate) use iroh::EndpointId;
pub(crate) use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior, params,
};
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use serde_json::{Value, json};
pub(crate) use sha2::{Digest, Sha256};

pub(crate) mod adapter;
pub use crate::browser as browser_impl;
pub use browser_impl::remote::BrowserRemoteSettings;
pub(crate) use browser_impl::{
    binding as browser, delivery as browser_delivery, local as browser_local,
};
pub(crate) use browser_impl::{poll as browser_poll, remote as browser_remote};
pub mod catalog;
pub use browser::BrowserRequestPin;
pub(crate) use browser::validate_peering_intent;
pub use catalog::WorkCatalogBinding;
mod memory_executor;
mod multi_origin;
mod request_correlation;
pub(crate) mod retirement;
pub(crate) mod work_admission;
pub use adapter::{
    ActOutcome, ActionRecord, AdapterEpoch, AdapterNow, MAX_ACTION_AHEAD_US, MAX_ACTIONS,
    MAX_ENVELOPE_BYTES, MAX_EPOCHS, MAX_SEQ_RESERVE, MAX_SURFACES,
};
pub use memory_executor::{
    CompletedMemoryDelivery, CompletedMemoryInbox, MemoryAttempt, MemoryExecution, MemoryFinish,
    completed_memory_inbox,
};
pub use retirement::WorkRetirementPolicy;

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
    pub(crate) fn as_str(self) -> &'static str {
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
    pub(crate) fn as_str(self) -> &'static str {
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
    pub(crate) fn digest(&self) -> Result<String> {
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
    pub(crate) fn id(&self) -> Result<String> {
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

pub(crate) fn digest(v: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(
        encode(v).map_err(|_| Error::Invalid)?,
    )))
}
pub(crate) fn valid_common(rule: &str, v: &str) -> bool {
    encode(&json!(v)).is_ok_and(|b| {
        coglet_types::decode_profile(&b).is_ok_and(|d| coglet_types::validate(rule, &d).is_ok())
    })
}
pub(crate) fn derived_corr(tag: &str, request: &str) -> String {
    hex::encode(&Sha256::digest(format!("coglet/work-router/{tag}/{request}").as_bytes())[..16])
}
pub(crate) fn u64_of(s: &str) -> Result<u64> {
    let n = s.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != s {
        return Err(Error::Invalid);
    }
    Ok(n)
}
pub(crate) fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k).and_then(Value::as_str).ok_or(Error::Invalid)
}
pub(crate) fn num(v: &Value, k: &str) -> Result<u64> {
    v.get(k).and_then(Value::as_u64).ok_or(Error::Invalid)
}
/// The seven identity/deadline fields shared by request, report and cancel.
pub(crate) fn tuple(v: &Value) -> Result<Value> {
    let mut m = serde_json::Map::new();
    for k in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        m.insert(k.into(), v.get(k).ok_or(Error::Invalid)?.clone());
    }
    Ok(Value::Object(m))
}
pub(crate) fn is_terminal_status(s: &str) -> bool {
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
    request_correlation::initialize(db)?;
    memory_executor::initialize(db)?;
    browser::initialize(db)?;
    catalog::initialize(db)?;
    browser_delivery::initialize(db)?;
    browser_local::initialize(db)?;
    retirement::initialize(db)?;
    work_admission::initialize(db)?;
    Ok(())
}

use browser_impl::recovery as browser_recovery;
#[allow(unused_imports)]
pub(crate) use browser_recovery::retire_browser_local_in;

pub(crate) struct Item {
    pub(crate) link: String,
    pub(crate) digest: String,
    pub(crate) body: Option<Value>,
    pub(crate) state: String,
    pub(crate) cancel: bool,
    pub(crate) attempted: bool,
    pub(crate) witness_digest: String,
    pub(crate) deadline: u64,
    pub(crate) local_deadline: u64,
    pub(crate) terminal: Option<Value>,
    pub(crate) remote_terminal: bool,
}
impl Item {
    pub(crate) fn live(&self) -> bool {
        !matches!(self.state.as_str(), "terminal" | "reported" | "returned")
    }
}
pub(crate) fn load_item(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
) -> Result<Option<Item>> {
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
pub(crate) fn load_link(tx: &Transaction<'_>, id: &str) -> Result<WorkLink> {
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
pub(crate) fn check_witness(
    tx: &Transaction<'_>,
    pin: &WitnessPin,
    supplied: Option<&Witness>,
    now_unix: Option<u64>,
) -> Result<()> {
    check_witness_window(tx, pin, supplied, now_unix).map(|_| ())
}
/// Temporal projection of the SAME verified authority, borrowed from the writer.
pub(crate) fn check_witness_window<'tx, 'db>(
    tx: &'tx Transaction<'db>,
    pin: &WitnessPin,
    supplied: Option<&Witness>,
    now_unix: Option<u64>,
) -> Result<coglet_proto::authority::RuntimeAuthorizationWindow<'tx, 'db>> {
    if supplied.is_some_and(|w| WitnessPin::of(w) != *pin) {
        return Err(Error::Denied);
    }
    // Share the sole Store's persisted uint64 Unix clock high-water with memory;
    // otherwise a rollback could revive an expired runtime grant after restart.
    let now_unix = Some(crate::memory_boundary::clock(tx, now_unix)?);
    let w = pin.witness()?;
    Ok(Authority::authorize_runtime_window_in(
        tx,
        w.hub,
        w.device,
        &w.target,
        &w.scope,
        &w.grant,
        w.delegation_generation,
        now_unix,
    )?)
}
/// Recheck BOTH link-scoped trust models without changing sibling links.
pub(crate) fn check_link_witness(
    tx: &Transaction<'_>,
    link: &WorkLink,
    supplied: Option<&Witness>,
    now_unix: Option<u64>,
) -> Result<()> {
    check_witness(tx, &link.witness, supplied, now_unix)?;
    browser_local::check_link_authority(tx, link, now_unix)?;
    let now_unix = Some(crate::memory_boundary::clock(tx, now_unix)?);
    catalog::check_authority(tx, link, now_unix).map(|_| ())
}
pub(crate) fn guard_item(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
) -> Result<(Item, WorkLink)> {
    if retirement::contains(tx, role, request)? {
        return Err(Error::Denied);
    }
    let item = load_item(tx, role, request)?.ok_or(Error::Denied)?;
    let link = load_link(tx, &item.link)?;
    if link.role() != role || link.witness.digest()? != item.witness_digest {
        return Err(Error::Denied);
    }
    if let Some(body) = &item.body {
        catalog::validate_opt(tx, &item.link, "intent.request", body)?;
    }
    Ok((item, link))
}
pub(crate) fn counts(tx: &Transaction<'_>, role: WorkRole) -> Result<(i64, i64)> {
    Ok(tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(state NOT IN ('terminal','reported','returned') AND NOT EXISTS(SELECT 1 FROM work_router_retirements r WHERE r.role=i.role AND r.request=i.request)),0) FROM work_router_items i WHERE role=?1",
        [role.as_str()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}
pub(crate) fn build_route(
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
pub(crate) fn disclose_request(
    tx: &Transaction<'_>,
    link: &WorkLink,
    private: Option<&Value>,
    current: bool,
) -> Result<()> {
    crate::peering::authorize_disclosure_in(
        tx,
        &inbound_pin(link, false),
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        private,
        current,
    )
}
pub(crate) fn private_claim(link: &WorkLink) -> Option<Value> {
    link.private
        .as_ref()
        .map(|p| json!({"source": p.source, "owner": link.owner, "epoch": p.epoch}))
}
pub(crate) fn inbound_pin(link: &WorkLink, report: bool) -> PeerRoutePin {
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
pub(crate) fn build_report(
    req: &Value,
    status: &str,
    summary: &str,
    error: Option<Value>,
) -> Result<Value> {
    let mut r = tuple(req)?;
    r["status"] = json!(status);
    r["summary"] = json!(summary);
    if let Some(e) = error {
        r["error"] = e;
    }
    intent_contract::validate_payload("intent.report", &r)?;
    Ok(r)
}
pub(crate) fn failed_report(
    req: &Value,
    code: &str,
    message: &str,
    effect_unknown: bool,
) -> Result<Value> {
    let mut error = json!({"code": code, "message": message, "retryable": false});
    if effect_unknown {
        error["details"] = json!({"effect": "unknown"});
    }
    build_report(req, "failed", "", Some(error))
}
pub(crate) fn cancelled_report(req: &Value, message: &str) -> Result<Value> {
    build_report(
        req,
        "cancelled",
        "",
        Some(json!({"code": "cancelled", "message": message, "retryable": false})),
    )
}
/// Identity-only skeleton kept after the text-bearing request body is scrubbed.
pub(crate) fn skeleton(item: &Item) -> Result<Value> {
    item.terminal
        .clone()
        .or(item.body.clone())
        .ok_or(Error::Denied)
}

/// Write-once terminal; scrubs request text. Caller already verified the tuple.
pub(crate) fn set_terminal(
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

// Core implementation modules; shared helpers above remain module-private.
mod dispatch;
pub mod drive;
mod executor;
mod inbox;
mod lifecycle;
mod transactions;

#[cfg(test)]
pub(crate) use dispatch::msg_state;
pub(crate) use transactions::*;
