//! ADR-0046 durable router peering, authority intersection, ADR-0038 private
//! provenance gate, outage degradation, and local latched kill isolation.
//!
//! Single-Store durable custody (`kernel.db`): bilateral pins, 1-hop routes,
//! origin attestation bindings, 4-layer authority intersection, retained private
//! provenance, outbound byte retention, permanent text-free dedup tombstones,
//! metadata-only audit, and local kill latches all share `Store`.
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
            let retained: Value = serde_json::from_str(&old_req)?;
            if capability == "intent.report" && retained["deadline"] != raw_deadline {
                return Err(Error::Denied);
            }
            Ok(PreparedPeerRoute {
                correlation_id: corr,
                request: retained,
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
    // intent.report already carries the origin/receiver's immutable deadline.
    let offset = if capability == "intent.report" {
        0
    } else {
        receiver_clock_offset.ok_or(Error::DeadlineExceeded)?
    };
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

mod local;
mod pins;
mod router;
mod routing;
pub use router::PeeringRouter;
