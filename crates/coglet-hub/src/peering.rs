//! ADR-0046 durable router peering, authority intersection, ADR-0038 private
//! provenance gate, outage degradation, and local latched kill isolation.
//!
//! Single-Store durable custody (`kernel.db`): bilateral pins, 1-hop routes,
//! origin attestation bindings, 4-layer authority intersection, retained private
//! provenance, outbound byte retention, permanent text-free dedup tombstones,
//! metadata-only audit, and local kill latches all share `Store`.
//!
//! Trusted-local authority setters refuse with `Unavailable` while any opted-in
//! publication is active; refusal is NOT a successful revoke or kill. Their
//! original operation owner must separately supervise actual transport drain.
mod mutation;
pub(crate) use mutation::require_retirement_in as require_publication_retirement_in;

use crate::{Error, Result, Store, audit};
use coglet_proto::{
    peering::{
        PEERING_VERSION, PeeringContext, PeeringHandler, peer_accepted, peer_enrolled,
        peer_failure, validate_peering,
    },
    wire::{MAX_FRAME, encode},
};
use iroh::EndpointId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

pub const DEFAULT_MAX_PENDING_INBOX: usize = 256;
pub const DEFAULT_MAX_RECEIPT_TOMBSTONES: usize = 4096;
pub const DEFAULT_MAX_INBOX_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_MAX_CONCURRENT_ROUTES: usize = 16;

/// Capabilities forbidden from cross-router export under ADR-0046.
const FORBIDDEN_EXPORT_CAPABILITIES: &[&str] = &[
    "store.bulk",
    "store.bulk_export",
    "memory.bulk_export",
    "speech.raw_audio",
    "audio.raw",
    "audio.raw_export",
    "camera.raw",
    "camera.export",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerLinkPin {
    pub household: String,
    pub local_router: String,
    pub remote_router: String,
    pub attending: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRoutePin {
    pub household: String,
    pub sender: String,
    pub receiver: String,
    pub origin: String,
    pub target: String,
    pub capability: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginBinding {
    pub sender: String,
    pub origin: String,
    pub actor: String,
    pub ticket: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthorityLayer {
    SendingPolicy,
    ReceivingPolicy,
    Delegation,
    AdapterGrants,
}

impl AuthorityLayer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SendingPolicy => "sending_policy",
            Self::ReceivingPolicy => "receiving_policy",
            Self::Delegation => "delegation",
            Self::AdapterGrants => "adapter_grants",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::SendingPolicy,
        Self::ReceivingPolicy,
        Self::Delegation,
        Self::AdapterGrants,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivateClassification {
    Public,
    Private {
        source: String,
        owner: String,
        epoch: u64,
        active: bool,
    },
    MixedOrUnclassifiable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorOwnerBinding {
    pub actor: String,
    pub owner: String,
    pub source: String,
    pub epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeeringLimits {
    pub max_pending_inbox: usize,
    pub max_receipt_tombstones: usize,
    pub max_inbox_bytes: usize,
}

impl Default for PeeringLimits {
    fn default() -> Self {
        Self {
            max_pending_inbox: DEFAULT_MAX_PENDING_INBOX,
            max_receipt_tombstones: DEFAULT_MAX_RECEIPT_TOMBSTONES,
            max_inbox_bytes: DEFAULT_MAX_INBOX_BYTES,
        }
    }
}

/// Authoritative receiver-side admission context supplied by the transport and
/// local clock/link monitors (never from wire fields).
#[derive(Clone, Debug)]
pub struct RouteAdmissionInput {
    pub mutual_enrollment: bool,
    pub transport_peer_hub: String,
    pub local_router_hub: String,
    pub authority_current: bool,
    pub receiver_logical_now: Option<u64>,
    pub limits: PeeringLimits,
}

/// Prepared outbound route persisted before first network send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPeerRoute {
    pub correlation_id: String,
    pub request: Value,
    pub cbor_bytes: Vec<u8>,
}

/// Admitted inbound inbox record awaiting authorized dequeue/execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInboxItem {
    pub id: i64,
    pub sender: String,
    pub origin: String,
    pub correlation_id: String,
    pub capability: String,
    pub target: String,
    pub actor: String,
    pub ticket: Option<String>,
    pub payload: Value,
    pub private_meta: Option<Value>,
}

/// Independently provisioned local direct low-risk call grant (e.g., mini-local
/// room-voice call that keeps working during Softmax/attending-router outage).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalDirectGrant {
    pub actor: String,
    pub coglet: String,
    pub capability: String,
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS peering_links(
            household TEXT NOT NULL,
            local_router TEXT NOT NULL,
            remote_router TEXT NOT NULL,
            attending TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(household, local_router, remote_router)
        );
        CREATE TABLE IF NOT EXISTS peering_routes(
            household TEXT NOT NULL,
            sender TEXT NOT NULL,
            receiver TEXT NOT NULL,
            origin TEXT NOT NULL,
            target TEXT NOT NULL,
            capability TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(household, sender, receiver, origin, target, capability)
        );
        CREATE TABLE IF NOT EXISTS peering_origin_bindings(
            sender TEXT NOT NULL,
            origin TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(sender, origin, actor, ticket)
        );
        CREATE TABLE IF NOT EXISTS peering_policy_layers(
            layer TEXT NOT NULL,
            capability TEXT NOT NULL,
            kill_generation TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(layer, capability)
        );
        CREATE TABLE IF NOT EXISTS peering_private_records(
            route_key TEXT PRIMARY KEY,
            classification TEXT NOT NULL,
            source TEXT,
            owner TEXT,
            epoch TEXT,
            active INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS peering_actor_owners(
            actor TEXT NOT NULL,
            owner TEXT NOT NULL,
            source TEXT NOT NULL,
            epoch TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(actor, owner, source, epoch)
        );
        CREATE TABLE IF NOT EXISTS peering_outbound(
            sender TEXT NOT NULL,
            origin TEXT NOT NULL,
            correlation_id TEXT NOT NULL,
            intent_digest TEXT NOT NULL,
            request_json TEXT NOT NULL,
            cbor_bytes BLOB NOT NULL,
            PRIMARY KEY(sender, origin, correlation_id)
        );
        CREATE TABLE IF NOT EXISTS peering_receipts(
            sender TEXT NOT NULL,
            origin TEXT NOT NULL,
            correlation_id TEXT NOT NULL,
            request_digest TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            target TEXT NOT NULL,
            PRIMARY KEY(sender, origin, correlation_id)
        );
        CREATE TRIGGER IF NOT EXISTS peering_receipts_no_delete
            BEFORE DELETE ON peering_receipts
            BEGIN SELECT RAISE(ABORT, 'peering dedup tombstones are permanent'); END;
        CREATE TRIGGER IF NOT EXISTS peering_receipts_no_update
            BEFORE UPDATE ON peering_receipts
            BEGIN SELECT RAISE(ABORT, 'peering dedup tombstones are immutable'); END;
        CREATE TABLE IF NOT EXISTS peering_inbox(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sender TEXT NOT NULL,
            origin TEXT NOT NULL,
            correlation_id TEXT NOT NULL,
            household TEXT NOT NULL,
            receiver TEXT NOT NULL,
            capability TEXT NOT NULL,
            target TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            private_json TEXT,
            cbor_len INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS peering_kill_state(
            id INTEGER PRIMARY KEY CHECK(id=1),
            killed INTEGER NOT NULL,
            generation TEXT NOT NULL
        );
        INSERT OR IGNORE INTO peering_kill_state(id, killed, generation) VALUES(1, 0, '0');
        CREATE TABLE IF NOT EXISTS peering_local_direct_grants(
            actor TEXT NOT NULL,
            coglet TEXT NOT NULL,
            capability TEXT NOT NULL,
            kill_generation TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(actor, coglet, capability)
        );
        CREATE TABLE IF NOT EXISTS peering_local_risk_catalog(
            capability TEXT PRIMARY KEY,
            low_risk INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

fn valid_common(rule: &str, value: &Value) -> bool {
    encode(value).is_ok_and(|bytes| {
        coglet_types_current::decode_profile(&bytes)
            .is_ok_and(|v| coglet_types_current::validate(rule, &v).is_ok())
    })
}

fn route_key(
    household: &str,
    sender: &str,
    receiver: &str,
    origin: &str,
    target: &str,
    capability: &str,
) -> String {
    format!("{household}|{sender}|{receiver}|{origin}|{target}|{capability}")
}

fn parse_u64(s: &str) -> Result<u64> {
    let n = s.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != s {
        return Err(Error::Invalid);
    }
    Ok(n)
}

/// Same-Store transaction form; callers retain their writer through the effect.
pub(crate) fn prepare_outbound_in(
    tx: &Transaction<'_>,
    peer_online_and_enrolled: bool,
    mut request: Value,
    receiver_clock_offset: Option<i64>,
    retained_only: bool,
) -> Result<PreparedPeerRoute> {
    if !peer_online_and_enrolled {
        return Err(Error::Unavailable);
    }
    validate_peering("peer-route", &request).map_err(|_| Error::Invalid)?;
    let corr = request["correlation_id"]
        .as_str()
        .ok_or(Error::Invalid)?
        .to_owned();
    let household = request["household"]
        .as_str()
        .ok_or(Error::Invalid)?
        .to_owned();
    let sender = request["sender"].as_str().ok_or(Error::Invalid)?.to_owned();
    let receiver = request["receiver"]
        .as_str()
        .ok_or(Error::Invalid)?
        .to_owned();
    let origin = request["origin"].as_str().ok_or(Error::Invalid)?.to_owned();
    let target = request["target"].as_str().ok_or(Error::Invalid)?.to_owned();
    let capability = request["capability"]
        .as_str()
        .ok_or(Error::Invalid)?
        .to_owned();
    let raw_deadline = request["deadline"].as_u64().ok_or(Error::Invalid)?;

    if capability.starts_with("intent.") {
        crate::work_router::validate_peering_intent(tx, &request, true)?;
    } else {
        validate_capability_payload(&capability, &request["payload"])?;
    }

    let intent_digest = hex::encode(Sha256::digest(
        encode(&request).map_err(|_| Error::Invalid)?,
    ));

    let (killed, kill_gen) = kill_state_in(tx)?;
    if killed {
        return Err(Error::Denied);
    }
    let link_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_links
             WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1)",
        params![household, sender, receiver],
        |r| r.get(0),
    )?;
    if !link_active {
        return Err(Error::Unauthenticated);
    }
    let route_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![household, sender, receiver, origin, target, capability],
            |r| r.get(0),
        )?;
    if !route_active {
        return Err(Error::Denied);
    }
    let sending_ok: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_policy_layers
             WHERE layer='sending_policy' AND capability=?1 AND kill_generation=?2 AND active=1)",
        params![capability, kill_gen.to_string()],
        |r| r.get(0),
    )?;
    if !sending_ok {
        return Err(Error::Denied);
    }

    // Existing outbound entry: identical intent returns exact persisted bytes
    // without remapping deadline; conflicting reuse fails conflict.
    let existing: Option<(String, String, Vec<u8>)> = tx
        .query_row(
            "SELECT intent_digest, request_json, cbor_bytes FROM peering_outbound
                 WHERE sender=?1 AND origin=?2 AND correlation_id=?3",
            params![sender, origin, corr],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((old_digest, old_req, old_cbor)) = existing {
        return if old_digest == intent_digest {
            Ok(PreparedPeerRoute {
                correlation_id: corr,
                request: serde_json::from_str(&old_req)?,
                cbor_bytes: old_cbor,
            })
        } else {
            Err(Error::Conflict(0))
        };
    }

    if retained_only {
        return Err(Error::Denied);
    }

    // Map deadline once to receiver runtime epoch; missing mapping refuses.
    let offset = receiver_clock_offset.ok_or(Error::DeadlineExceeded)?;
    let mapped_deadline = raw_deadline
        .checked_add_signed(offset)
        .filter(|d| *d > 0)
        .ok_or(Error::DeadlineExceeded)?;
    request["deadline"] = json!(mapped_deadline);
    let cbor_bytes = encode(&request).map_err(|_| Error::Invalid)?;
    if cbor_bytes.len() > MAX_FRAME {
        return Err(Error::Full);
    }
    let (outbound_rows, outbound_bytes): (i64, i64) = tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(LENGTH(cbor_bytes)), 0) FROM peering_outbound",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if usize::try_from(outbound_rows).unwrap_or(usize::MAX) >= DEFAULT_MAX_RECEIPT_TOMBSTONES
        || usize::try_from(outbound_bytes)
            .unwrap_or(usize::MAX)
            .saturating_add(cbor_bytes.len())
            > DEFAULT_MAX_INBOX_BYTES
    {
        return Err(Error::Full);
    }
    tx.execute(
            "INSERT INTO peering_outbound(sender, origin, correlation_id, intent_digest, request_json, cbor_bytes)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                sender,
                origin,
                corr,
                intent_digest,
                serde_json::to_string(&request)?,
                cbor_bytes,
            ],
        )?;
    audit(
        tx,
        json!({
            "method": "peer.route.prepare",
            "correlation_id": corr,
            "sender": sender,
            "receiver": receiver,
            "origin": origin,
            "target": target,
            "capability": capability,
            "outcome": "retained",
        }),
    )?;
    Ok(PreparedPeerRoute {
        correlation_id: corr,
        request,
        cbor_bytes,
    })
}

pub(crate) fn authorize_disclosure_in(
    tx: &Transaction<'_>,
    route: &PeerRoutePin,
    actor: &str,
    ticket: Option<&str>,
    private_meta: Option<&Value>,
    authority_current: bool,
) -> Result<()> {
    let (killed, kill_gen) = kill_state_in(tx)?;
    if killed || !authority_current {
        return Err(Error::Denied);
    }
    let link_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_links
             WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1)",
        params![route.household, route.receiver, route.sender],
        |r| r.get(0),
    )?;
    let route_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![
                route.household,
                route.sender,
                route.receiver,
                route.origin,
                route.target,
                route.capability
            ],
            |r| r.get(0),
        )?;
    let origin_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_origin_bindings
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4 AND active=1)",
        params![route.sender, route.origin, actor, ticket.unwrap_or("")],
        |r| r.get(0),
    )?;
    if !link_active || !route_active || !origin_active {
        return Err(Error::Denied);
    }
    check_four_layer_intersection(tx, &route.capability, kill_gen)?;
    let rkey = route_key(
        &route.household,
        &route.sender,
        &route.receiver,
        &route.origin,
        &route.target,
        &route.capability,
    );
    check_private_gate(tx, &rkey, actor, &route.target, private_meta)?;
    Ok(())
}

fn kill_state_in(tx: &Transaction<'_>) -> Result<(bool, u64)> {
    let (killed, gen_text): (i64, String) = tx.query_row(
        "SELECT killed, generation FROM peering_kill_state WHERE id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((killed != 0, parse_u64(&gen_text)?))
}

/// Validate selected capability payloads beyond generic `profile-map` shape.
/// Rejects forbidden bulk/raw-audio/camera export capabilities and enforces
/// capability-specific payload constraints fail-closed.
pub fn validate_capability_payload(capability: &str, payload: &Value) -> Result<()> {
    if FORBIDDEN_EXPORT_CAPABILITIES.contains(&capability)
        || capability.contains("bulk_export")
        || capability.contains("raw_audio")
        || capability.contains("camera_export")
    {
        return Err(Error::Denied);
    }
    let obj = payload.as_object().ok_or(Error::Invalid)?;
    match capability {
        // ADR-0051: peering admission is never a permissive intent profile-map.
        // This checks shape only, not executor entry or disclosure authority.
        name if name.starts_with("intent.") => {
            crate::intent_contract::validate_payload(name, payload)?;
        }
        // Owner-scoped answer export: must specify bounded text or answer_id;
        // never authorizes writing to shared memory.
        "memory.export_answer" => {
            let valid_answer = obj
                .get("answer")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096);
            if !valid_answer || obj.contains_key("shared_target") {
                return Err(Error::Invalid);
            }
        }
        // Writing an answer to shared memory requires its own explicit capability
        // and explicit target key; never piggybacked on export_answer.
        "memory.write_shared" => {
            let valid_key = obj
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && s.len() <= 256);
            let valid_val = obj
                .get("value")
                .and_then(Value::as_str)
                .is_some_and(|s| s.len() <= 4096);
            if !valid_key || !valid_val {
                return Err(Error::Invalid);
            }
        }
        // Reject raw audio / camera blob fields even inside other capability payloads.
        _ => {
            for forbidden_field in ["raw_audio", "camera_frame", "bulk_dump"] {
                if obj.contains_key(forbidden_field) {
                    return Err(Error::Denied);
                }
            }
        }
    }
    Ok(())
}

fn check_private_gate(
    tx: &Transaction<'_>,
    rkey: &str,
    actor: &str,
    target: &str,
    claimed_private: Option<&Value>,
) -> Result<()> {
    type PrivateRecordRow = (String, Option<String>, Option<String>, Option<String>, i64);
    let row: Option<PrivateRecordRow> = tx
        .query_row(
            "SELECT classification, source, owner, epoch, active FROM peering_private_records WHERE route_key=?1",
            [rkey],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    match row {
        // Public record: wire `private` field MUST be absent.
        None => {
            if claimed_private.is_some() {
                return Err(Error::Denied);
            }
            Ok(())
        }
        Some((class, source, owner, epoch_str, active)) => match class.as_str() {
            "public" => {
                if claimed_private.is_some() {
                    return Err(Error::Denied);
                }
                Ok(())
            }
            "private" => {
                let source = source.ok_or(Error::Denied)?;
                let owner = owner.ok_or(Error::Denied)?;
                let epoch = parse_u64(&epoch_str.ok_or(Error::Denied)?)?;
                // ADR-0046 & spec/peering.md: epoch must be >= 1; omitting `private`
                // NEVER declassifies retained private data; target must be retained owner;
                // source must be active (not fenced); actor_owner binding must match.
                if epoch < 1 || active == 0 || target != owner {
                    return Err(Error::Denied);
                }
                let claimed = claimed_private.ok_or(Error::Denied)?;
                let expected = json!({
                    "source": source,
                    "owner": owner,
                    "epoch": epoch,
                });
                if *claimed != expected {
                    return Err(Error::Denied);
                }
                let actor_bound: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM peering_actor_owners
                     WHERE actor=?1 AND owner=?2 AND source=?3 AND epoch=?4 AND active=1)",
                    params![actor, owner, source, epoch.to_string()],
                    |r| r.get(0),
                )?;
                if !actor_bound {
                    return Err(Error::Denied);
                }
                Ok(())
            }
            // Mixed or unclassifiable results fail closed.
            _ => Err(Error::Denied),
        },
    }
}

fn check_four_layer_intersection(
    tx: &Transaction<'_>,
    capability: &str,
    kill_gen: u64,
) -> Result<()> {
    for layer in AuthorityLayer::ALL {
        let granted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_policy_layers
             WHERE layer=?1 AND capability=?2 AND kill_generation=?3 AND active=1)",
            params![layer.as_str(), capability, kill_gen.to_string()],
            |r| r.get(0),
        )?;
        if !granted {
            return Err(Error::Denied);
        }
    }
    Ok(())
}

// Caller owns the sole IMMEDIATE writer through subsequent custody application.
// Decode the exact head before deleting it; a parse/storage failure rolls back
// dequeue together with the caller's Work mutation, never a later transaction.
pub(crate) fn dequeue_authorized_in(
    tx: &Transaction<'_>,
    authority_current: bool,
) -> Result<Option<PeerInboxItem>> {
    let row = tx
            .query_row(
                "SELECT id, sender, origin, correlation_id, household, receiver, capability, target, actor, ticket, payload_json, private_json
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
                        r.get::<_, String>(10)?,
                        r.get::<_, Option<String>>(11)?,
                    ))
                },
            )
            .optional()?;
    let Some((
        id,
        sender,
        origin,
        correlation_id,
        household,
        receiver,
        capability,
        target,
        actor,
        ticket,
        payload_json,
        private_json,
    )) = row
    else {
        return Ok(None);
    };

    let (killed, kill_gen) = kill_state_in(tx)?;
    if killed || !authority_current {
        return Err(Error::Denied);
    }
    let link_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_links
             WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1)",
        params![household, receiver, sender],
        |r| r.get(0),
    )?;
    let route_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![household, sender, receiver, origin, target, capability],
            |r| r.get(0),
        )?;
    let origin_active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_origin_bindings
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4 AND active=1)",
        params![sender, origin, actor, ticket],
        |r| r.get(0),
    )?;
    if !link_active || !route_active || !origin_active {
        return Err(Error::Denied);
    }
    check_four_layer_intersection(tx, &capability, kill_gen)?;
    let private_val: Option<Value> = private_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    let rkey = route_key(
        &household,
        &sender,
        &receiver,
        &origin,
        &target,
        &capability,
    );
    check_private_gate(tx, &rkey, &actor, &target, private_val.as_ref())?;

    let item = PeerInboxItem {
        id,
        sender,
        origin,
        correlation_id,
        capability,
        target,
        actor,
        ticket: (!ticket.is_empty()).then_some(ticket),
        payload: serde_json::from_str(&payload_json)?,
        private_meta: private_val,
    };
    if tx.execute("DELETE FROM peering_inbox WHERE id=?1", [id])? != 1 {
        return Err(Error::Unavailable);
    }
    Ok(Some(item))
}

impl Store {
    /// Provision a durable bilateral link pin (local administrator action only).
    /// Installs NO grants.
    pub fn peering_pin_link(&mut self, pin: &PeerLinkPin) -> Result<()> {
        if !valid_common("correlation-id", &json!(pin.household))
            || !valid_common("hub-id", &json!(pin.local_router))
            || !valid_common("hub-id", &json!(pin.remote_router))
            || !valid_common("hub-id", &json!(pin.attending))
            || pin.local_router == pin.remote_router
            || (pin.attending != pin.local_router && pin.attending != pin.remote_router)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "INSERT INTO peering_links(household, local_router, remote_router, attending, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(household, local_router, remote_router) DO UPDATE SET
               attending=excluded.attending, active=1",
            params![
                pin.household,
                pin.local_router,
                pin.remote_router,
                pin.attending
            ],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.pin_link","household":pin.household,"remote":pin.remote_router,"attending":pin.attending,"outcome":"pinned"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke a bilateral link pin, fencing route admission and enrollment on
    /// success. Active publication owners cause `Unavailable` with no effect;
    /// refusal does not cancel them or claim a successful revoke.
    pub fn peering_revoke_link(
        &mut self,
        household: &str,
        local_router: &str,
        remote_router: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "UPDATE peering_links SET active=0 WHERE household=?1 AND local_router=?2 AND remote_router=?3",
            params![household, local_router, remote_router],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.revoke_link","household":household,"remote":remote_router,"outcome":"revoked"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Verify a peer's `peer.enroll` request against durable bilateral link pins.
    /// Installs NO grants.
    pub fn peering_verify_enroll(
        &self,
        transport_peer_hub: &str,
        local_router_hub: &str,
        request: &Value,
    ) -> Result<Value> {
        validate_peering("peer-enroll", request).map_err(|_| Error::Invalid)?;
        let corr = request["correlation_id"].as_str().ok_or(Error::Invalid)?;
        let household = request["household"].as_str().ok_or(Error::Invalid)?;
        let sender = request["sender"].as_str().ok_or(Error::Invalid)?;
        let receiver = request["receiver"].as_str().ok_or(Error::Invalid)?;
        let attending = request["attending"].as_str().ok_or(Error::Invalid)?;
        if sender != transport_peer_hub || receiver != local_router_hub || sender == receiver {
            return Err(Error::Unauthenticated);
        }
        let supports_01 = request["offer"]["versions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == PEERING_VERSION));
        if !supports_01 {
            return Err(Error::UnsupportedVersion);
        }
        let pinned_attending: Option<String> = self
            .db
            .query_row(
                "SELECT attending FROM peering_links
                 WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1",
                params![household, local_router_hub, transport_peer_hub],
                |r| r.get(0),
            )
            .optional()?;
        if pinned_attending.as_deref() != Some(attending) {
            return Err(Error::Unauthenticated);
        }
        Ok(peer_enrolled(corr))
    }

    /// Provision an exact 1-hop route pin (no wildcards, no onward forwarding).
    pub fn peering_pin_route(&mut self, route: &PeerRoutePin) -> Result<()> {
        if !valid_common("correlation-id", &json!(route.household))
            || !valid_common("hub-id", &json!(route.sender))
            || !valid_common("hub-id", &json!(route.receiver))
            || !valid_common("coglet-id", &json!(route.origin))
            || !valid_common("coglet-id", &json!(route.target))
            || !valid_common("capability-name", &json!(route.capability))
            || route.sender == route.receiver
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "INSERT INTO peering_routes(household, sender, receiver, origin, target, capability, active)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 1)
             ON CONFLICT(household, sender, receiver, origin, target, capability)
             DO UPDATE SET active=1",
            params![
                route.household,
                route.sender,
                route.receiver,
                route.origin,
                route.target,
                route.capability,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision an exact origin attestation binding pinned on the receiver.
    pub fn peering_pin_origin_binding(&mut self, binding: &OriginBinding) -> Result<()> {
        if !valid_common("hub-id", &json!(binding.sender))
            || !valid_common("coglet-id", &json!(binding.origin))
            || !valid_common("node-id", &json!(binding.actor))
            || binding
                .ticket
                .as_ref()
                .is_some_and(|t| !valid_common("correlation-id", &json!(t)))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "INSERT INTO peering_origin_bindings(sender, origin, actor, ticket, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(sender, origin, actor, ticket) DO UPDATE SET active=1",
            params![
                binding.sender,
                binding.origin,
                binding.actor,
                binding.ticket.as_deref().unwrap_or(""),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke an origin binding (e.g., ticket ended or actor revoked).
    pub fn peering_revoke_origin_binding(&mut self, binding: &OriginBinding) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "UPDATE peering_origin_bindings SET active=0
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4",
            params![
                binding.sender,
                binding.origin,
                binding.actor,
                binding.ticket.as_deref().unwrap_or(""),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Grant or revoke a capability in ONE specific authority layer, bound to
    /// the current local kill generation (cannot widen any other layer).
    pub fn peering_set_layer_grant(
        &mut self,
        layer: AuthorityLayer,
        capability: &str,
        granted: bool,
    ) -> Result<()> {
        if !valid_common("capability-name", &json!(capability)) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed && granted {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO peering_policy_layers(layer, capability, kill_generation, active)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(layer, capability) DO UPDATE SET
               kill_generation=excluded.kill_generation,
               active=excluded.active",
            params![
                layer.as_str(),
                capability,
                kill_gen.to_string(),
                i64::from(granted),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision retained receiver-side provenance classification for a route.
    pub fn peering_set_private_classification(
        &mut self,
        route: &PeerRoutePin,
        classification: &PrivateClassification,
    ) -> Result<()> {
        let rkey = route_key(
            &route.household,
            &route.sender,
            &route.receiver,
            &route.origin,
            &route.target,
            &route.capability,
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        match classification {
            PrivateClassification::Public => {
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'public', NULL, NULL, NULL, 1)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='public', source=NULL, owner=NULL, epoch=NULL, active=1",
                    [rkey],
                )?;
            }
            PrivateClassification::Private {
                source,
                owner,
                epoch,
                active,
            } => {
                if !valid_common("source-id", &json!(source))
                    || !valid_common("coglet-id", &json!(owner))
                {
                    return Err(Error::Invalid);
                }
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'private', ?2, ?3, ?4, ?5)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='private', source=excluded.source, owner=excluded.owner,
                       epoch=excluded.epoch, active=excluded.active",
                    params![rkey, source, owner, epoch.to_string(), i64::from(*active)],
                )?;
            }
            PrivateClassification::MixedOrUnclassifiable => {
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'mixed', NULL, NULL, NULL, 0)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='mixed', source=NULL, owner=NULL, epoch=NULL, active=0",
                    [rkey],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Provision or revoke a trusted-local actor-to-owner ADR-0038 binding.
    pub fn peering_set_actor_owner_binding(
        &mut self,
        binding: &ActorOwnerBinding,
        active: bool,
    ) -> Result<()> {
        if !valid_common("node-id", &json!(binding.actor))
            || !valid_common("coglet-id", &json!(binding.owner))
            || !valid_common("source-id", &json!(binding.source))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        tx.execute(
            "INSERT INTO peering_actor_owners(actor, owner, source, epoch, active)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(actor, owner, source, epoch) DO UPDATE SET active=excluded.active",
            params![
                binding.actor,
                binding.owner,
                binding.source,
                binding.epoch.to_string(),
                i64::from(active),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Sender-side outbound preparation:
    /// - Fails closed if peer link is offline/not enrolled or locally killed
    ///   (NO automatic offline cross-router queue!).
    /// - Maps deadline ONCE to receiver runtime epoch before retention.
    /// - Persists exact canonical CBOR bytes BEFORE first send.
    /// - Identical retry returns exact retained bytes without remapping deadline.
    pub fn peering_prepare_outbound_route(
        &mut self,
        peer_online_and_enrolled: bool,
        request: Value,
        receiver_clock_offset: Option<i64>,
    ) -> Result<PreparedPeerRoute> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prepared = prepare_outbound_in(
            &tx,
            peer_online_and_enrolled,
            request,
            receiver_clock_offset,
            false,
        )?;
        tx.commit()?;
        Ok(prepared)
    }

    /// Receiver-side atomic admission of one `peer.route` request.
    ///
    /// Evaluates EVERY ADR-0046 invariant (mutual enrollment, transport identity,
    /// bilateral link pin, exact 1-hop route, origin attestation binding, local
    /// kill latch, authority currency, receiver-logical deadline, 4-layer
    /// authority intersection, capability payload catalog, retained ADR-0038
    /// private classification/owner/epoch gate, and bounded inbox/tombstone
    /// capacity), then atomically commits inbox admission + permanent text-free
    /// dedup tombstone + metadata-only audit.
    pub fn peering_admit_route(
        &mut self,
        input: &RouteAdmissionInput,
        request: &Value,
    ) -> Result<Value> {
        self.peering_admit_route_sampled(input, request, || {
            (input.authority_current, input.receiver_logical_now)
        })
    }

    /// Installed callers sample after acquiring the writer, and once more after
    /// all admission work immediately before committing or returning a receipt.
    /// The callback is bounded/local; it must not acquire another Store writer.
    pub(crate) fn peering_admit_route_sampled(
        &mut self,
        input: &RouteAdmissionInput,
        request: &Value,
        sample: impl Fn() -> (bool, Option<u64>),
    ) -> Result<Value> {
        validate_peering("peer-route", request).map_err(|_| Error::Invalid)?;
        let canonical = encode(request).map_err(|_| Error::Invalid)?;
        if canonical.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let req_digest = hex::encode(Sha256::digest(&canonical));

        let corr = request["correlation_id"].as_str().ok_or(Error::Invalid)?;
        let household = request["household"].as_str().ok_or(Error::Invalid)?;
        let sender = request["sender"].as_str().ok_or(Error::Invalid)?;
        let receiver = request["receiver"].as_str().ok_or(Error::Invalid)?;
        let origin = request["origin"].as_str().ok_or(Error::Invalid)?;
        let target = request["target"].as_str().ok_or(Error::Invalid)?;
        let actor = request["actor"].as_str().ok_or(Error::Invalid)?;
        let ticket = request.get("ticket").and_then(Value::as_str);
        let capability = request["capability"].as_str().ok_or(Error::Invalid)?;
        let deadline = request["deadline"].as_u64().ok_or(Error::Invalid)?;

        // 1. Transport mutual enrollment & identity binding.
        if !input.mutual_enrollment
            || input.transport_peer_hub != sender
            || input.local_router_hub != receiver
            || sender == receiver
        {
            return Err(Error::Unauthenticated);
        }

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 2. Bilateral link pin & attending check.
        let attending: Option<String> = tx
            .query_row(
                "SELECT attending FROM peering_links
                 WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1",
                params![household, receiver, sender],
                |r| r.get(0),
            )
            .optional()?;
        let attending = attending.ok_or(Error::Denied)?;
        if attending != sender && attending != receiver {
            return Err(Error::Denied);
        }

        // 3. Exact origin attestation binding (never trust asserted strings).
        let origin_ok: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_origin_bindings
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4 AND active=1)",
            params![sender, origin, actor, ticket.unwrap_or("")],
            |r| r.get(0),
        )?;
        if !origin_ok {
            return Err(Error::Denied);
        }

        // 4. Exact 1-hop route pin.
        let route_ok: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![household, sender, receiver, origin, target, capability],
            |r| r.get(0),
        )?;
        if !route_ok {
            return Err(Error::Denied);
        }

        // 5. Local kill latch & authority currency.
        let (killed, kill_gen) = kill_state_in(&tx)?;
        let (authority_current, receiver_logical_now) = sample();
        if killed || !authority_current {
            return Err(Error::Denied);
        }

        // 6. Receiver-logical deadline (missing clock map or now >= deadline fails).
        let now = receiver_logical_now.ok_or(Error::DeadlineExceeded)?;
        if deadline == 0 || now >= deadline {
            return Err(Error::DeadlineExceeded);
        }

        // 7. Strict 4-layer authority intersection.
        check_four_layer_intersection(&tx, capability, kill_gen)?;

        // 8. Selected capability payload validation.
        if capability.starts_with("intent.") {
            crate::work_router::validate_peering_intent(&tx, request, false)?;
        } else {
            validate_capability_payload(capability, &request["payload"])?;
        }

        // 9. Retained ADR-0038 private observation classification & owner gate.
        let rkey = route_key(household, sender, receiver, origin, target, capability);
        check_private_gate(&tx, &rkey, actor, target, request.get("private"))?;

        // 10. Check permanent text-free dedup receipt AFTER current disclosure
        // authority has been verified (revoked callers never learn cached receipts).
        let existing: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT request_digest, actor, ticket, target FROM peering_receipts
                 WHERE sender=?1 AND origin=?2 AND correlation_id=?3",
                params![sender, origin, corr],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((old_digest, old_actor, old_ticket, old_target)) = existing {
            check_admission_clock(&sample, deadline)?;
            return if old_digest == req_digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
                && old_target == target
            {
                Ok(peer_accepted(corr))
            } else {
                Err(Error::Conflict(0))
            };
        }

        // 11. Bound pending inbox, retained bytes, and permanent receipt capacity
        // BEFORE admission (never evict dedup tombstones!).
        let pending_count: i64 =
            tx.query_row("SELECT count(*) FROM peering_inbox", [], |r| r.get(0))?;
        let pending_bytes: i64 = tx.query_row(
            "SELECT COALESCE(SUM(cbor_len), 0) FROM peering_inbox",
            [],
            |r| r.get(0),
        )?;
        let tombstone_count: i64 =
            tx.query_row("SELECT count(*) FROM peering_receipts", [], |r| r.get(0))?;
        if (pending_count as usize) >= input.limits.max_pending_inbox
            || (pending_bytes as usize)
                .checked_add(canonical.len())
                .is_none_or(|b| b > input.limits.max_inbox_bytes)
            || (tombstone_count as usize) >= input.limits.max_receipt_tombstones
        {
            return Err(Error::Full);
        }

        // 12. Atomic commit: inbox admission + text-free dedup tombstone +
        // metadata-only audit (NO private payload in audit or tombstone!).
        let private_json = request
            .get("private")
            .map(serde_json::to_string)
            .transpose()?;
        tx.execute(
            "INSERT INTO peering_inbox(sender, origin, correlation_id, household, receiver, capability, target, actor, ticket, payload_json, private_json, cbor_len)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                sender,
                origin,
                corr,
                household,
                receiver,
                capability,
                target,
                actor,
                ticket.unwrap_or(""),
                serde_json::to_string(&request["payload"])?,
                private_json,
                canonical.len() as i64,
            ],
        )?;
        tx.execute(
            "INSERT INTO peering_receipts(sender, origin, correlation_id, request_digest, actor, ticket, target)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                sender,
                origin,
                corr,
                req_digest,
                actor,
                ticket.unwrap_or(""),
                target,
            ],
        )?;
        audit(
            &tx,
            json!({
                "method": "peer.route",
                "correlation_id": corr,
                "household": household,
                "sender": sender,
                "receiver": receiver,
                "origin": origin,
                "target": target,
                "capability": capability,
                "private": request.get("private").is_some(),
                "outcome": "admitted",
            }),
        )?;
        check_admission_clock(&sample, deadline)?;
        tx.commit()?;
        Ok(peer_accepted(corr))
    }

    /// Re-verify ALL authoritative local state at dequeue / execution /
    /// disclosure boundary (including after blocked I/O). Revocation, kill,
    /// or private-source fencing immediately refuses without disclosing.
    pub fn peering_dequeue_authorized(
        &mut self,
        authority_current: bool,
    ) -> Result<Option<PeerInboxItem>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = dequeue_authorized_in(&tx, authority_current)?;
        tx.commit()?;
        Ok(out)
    }

    /// Re-verify current disclosure authority before emitting any reply/result
    /// for a previously admitted route (e.g. after blocked I/O).
    pub fn peering_authorize_disclosure(
        &self,
        route: &PeerRoutePin,
        actor: &str,
        ticket: Option<&str>,
        private_meta: Option<&Value>,
        authority_current: bool,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        authorize_disclosure_in(&tx, route, actor, ticket, private_meta, authority_current)
    }

    /// Provision a capability in the local pinned risk catalog (e.g. low-risk
    /// mini-local `speech.room_voice`).
    pub fn peering_set_local_risk(&mut self, capability: &str, low_risk: bool) -> Result<()> {
        if !valid_common("capability-name", &json!(capability)) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_local_risk_catalog(capability, low_risk)
             VALUES(?1, ?2)
             ON CONFLICT(capability) DO UPDATE SET low_risk=excluded.low_risk",
            params![capability, i64::from(low_risk)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision an independent local direct grant (bound to current local kill
    /// generation; does NOT depend on attending-router liveness).
    pub fn peering_grant_local_direct(&mut self, grant: &LocalDirectGrant) -> Result<()> {
        if !valid_common("node-id", &json!(grant.actor))
            || !valid_common("coglet-id", &json!(grant.coglet))
            || !valid_common("capability-name", &json!(grant.capability))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO peering_local_direct_grants(actor, coglet, capability, kill_generation, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(actor, coglet, capability) DO UPDATE SET
               kill_generation=excluded.kill_generation, active=1",
            params![grant.actor, grant.coglet, grant.capability, kill_gen.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Admit an independently granted local low-risk direct call (e.g. mini-local
    /// room-voice during Softmax outage). Uses ONLY local authentication, local
    /// kill state, local risk catalog, and local direct grants.
    pub fn peering_admit_local_direct_call(
        &self,
        local_runtime_authenticated: bool,
        actor: &str,
        coglet: &str,
        capability: &str,
    ) -> Result<()> {
        if !local_runtime_authenticated {
            return Err(Error::Unauthenticated);
        }
        let tx = self.db.unchecked_transaction()?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed {
            return Err(Error::Denied);
        }
        let low_risk: bool = tx
            .query_row(
                "SELECT low_risk FROM peering_local_risk_catalog WHERE capability=?1",
                [capability],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|v| v != 0);
        if !low_risk {
            return Err(Error::Denied);
        }
        let granted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_local_direct_grants
             WHERE actor=?1 AND coglet=?2 AND capability=?3 AND kill_generation=?4 AND active=1)",
            params![actor, coglet, capability, kill_gen.to_string()],
            |r| r.get(0),
        )?;
        if !granted {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Latch this router's LOCAL kill switch. Fences ONLY this router/runtime's
    /// adapters and grants; never fences a remote peer. `Unavailable` while a
    /// publication is active is NOT a successful latch or a cancellation ACK;
    /// the original operation owner must first stage and supervise its drain.
    pub fn peering_latch_local_kill(&mut self) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        let (_, kill_gen) = kill_state_in(&tx)?;
        tx.execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])?;
        audit(
            &tx,
            json!({"method":"operator.peering.local_kill","generation":kill_gen,"outcome":"latched"}),
        )?;
        tx.commit()?;
        Ok(kill_gen)
    }

    /// Reset this router's LOCAL kill switch and bump generation so ALL pre-kill
    /// grants remain invalidated and require explicit fresh provisioning.
    pub fn peering_reset_local_kill(&mut self) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        mutation::require_retirement_in(&tx)?;
        let (_, kill_gen) = kill_state_in(&tx)?;
        let next_gen = kill_gen.checked_add(1).ok_or(Error::Full)?;
        tx.execute(
            "UPDATE peering_kill_state SET killed=0, generation=?1 WHERE id=1",
            [next_gen.to_string()],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.local_kill_reset","generation":next_gen,"outcome":"reset"}),
        )?;
        tx.commit()?;
        Ok(next_gen)
    }

    /// A remote kill claim across a partition is NEVER accepted (ADR-0046).
    pub fn peering_reject_remote_kill(&self, _claimed_remote_router: &str) -> Result<()> {
        Err(Error::Denied)
    }

    pub fn peering_is_locally_killed(&self) -> Result<bool> {
        let killed: i64 = self.db.query_row(
            "SELECT killed FROM peering_kill_state WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        Ok(killed != 0)
    }

    pub fn peering_inbox_len(&self) -> Result<usize> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM peering_inbox", [], |r| r.get(0))?;
        usize::try_from(n).map_err(|_| Error::Invalid)
    }

    pub fn peering_receipt_count(&self) -> Result<usize> {
        let n: i64 = self
            .db
            .query_row("SELECT count(*) FROM peering_receipts", [], |r| r.get(0))?;
        usize::try_from(n).map_err(|_| Error::Invalid)
    }
}

/// Serving router implementation of `coglet_proto::peering::PeeringHandler`
/// backed by durable `Store` + local logical clock + authority currency check.
#[derive(Clone)]
pub struct PeeringRouter {
    local: EndpointId,
    store: Arc<Mutex<Store>>,
    logical_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
    limits: PeeringLimits,
}

impl PeeringRouter {
    pub fn new(
        local: EndpointId,
        store: Arc<Mutex<Store>>,
        logical_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
        limits: PeeringLimits,
    ) -> Self {
        Self {
            local,
            store,
            logical_clock,
            authority_current,
            limits,
        }
    }

    pub fn store(&self) -> &Arc<Mutex<Store>> {
        &self.store
    }
}

fn check_admission_clock(sample: &impl Fn() -> (bool, Option<u64>), deadline: u64) -> Result<()> {
    let (current, now) = sample();
    if !current {
        return Err(Error::Denied);
    }
    if now.is_none_or(|now| deadline == 0 || now >= deadline) {
        return Err(Error::DeadlineExceeded);
    }
    Ok(())
}

fn map_peering_error(corr: &str, err: Error) -> Value {
    // Non-disclosing bounded common errors: unknown, cross-owner, and fenced
    // private records receive indistinguishable `permission_denied`.
    match err {
        Error::Unauthenticated => peer_failure(corr, "unauthenticated", false),
        Error::UnsupportedVersion => peer_failure(corr, "unsupported_version", false),
        Error::DeadlineExceeded => peer_failure(corr, "deadline_exceeded", false),
        Error::Conflict(_) => peer_failure(corr, "conflict", false),
        Error::Full => peer_failure(corr, "resource_exhausted", true),
        Error::Invalid => peer_failure(corr, "invalid_argument", false),
        Error::Unavailable | Error::Storage(_) => peer_failure(corr, "unavailable", true),
        _ => peer_failure(corr, "permission_denied", false),
    }
}

impl PeeringHandler for PeeringRouter {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let peer_hub = format!("hub:{}", ctx.peer);
            let local_hub = format!("hub:{}", self.local);
            let store = self.store.clone();
            let result = tokio::task::spawn_blocking(move || {
                let guard = store.lock().map_err(|_| Error::Unavailable)?;
                guard.peering_verify_enroll(&peer_hub, &local_hub, &request)
            })
            .await
            .unwrap_or(Err(Error::Unavailable));
            match result {
                Ok(reply) => reply,
                Err(e) => map_peering_error(&corr, e),
            }
        })
    }

    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let input = RouteAdmissionInput {
                mutual_enrollment: ctx.mutual_enrolled,
                transport_peer_hub: format!("hub:{}", ctx.peer),
                local_router_hub: format!("hub:{}", self.local),
                // Only transport pins/limits are captured before blocking work.
                // Real authority/clock callbacks run under the acquired writer.
                authority_current: false,
                receiver_logical_now: None,
                limits: self.limits.clone(),
            };
            let store = self.store.clone();
            let clock = self.logical_clock.clone();
            let current = self.authority_current.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut guard = store.lock().map_err(|_| Error::Unavailable)?;
                guard.peering_admit_route_sampled(&input, &request, || (current(), clock()))
            })
            .await
            .unwrap_or(Err(Error::Unavailable));
            match result {
                Ok(reply) => reply,
                Err(e) => map_peering_error(&corr, e),
            }
        })
    }
}
