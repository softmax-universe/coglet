//! ADR-0045 & ADR-0036 durable presence and attention state machine inside `Store`.
//!
//! Single-Store durable custody (`kernel.db`): state, CAS receipts, durable
//! monotonic clock epoch, per-coglet holds, drop counters, correlation call
//! provenance, and pre-encoded notification outbox all commit atomically.
use crate::{Error, Result, Store, audit};
use coglet_proto::wire::{MAX_FRAME, encode};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const DEFAULT_LIMIT: u8 = 4;
pub const DEFAULT_HOLD_CAP: usize = 64;
pub const MAX_HOLD_CAP: usize = 64;
pub const MAX_HELD_RECORD_BYTES: usize = 524_288;
pub const MAX_STATUS_BYTES: usize = 16_384;
pub const MAX_REASON_BYTES: usize = 1024;
pub const EARLY_CHECK_IN_INTERVAL_MS: u64 = 10_000;
pub const REQUEST_RATE_LIMIT_MS: u64 = 60_000;
pub const DEFAULT_HELD_BYTE_BUDGET: usize = 4 * 1024 * 1024;
pub const DEFAULT_OUTBOX_CAPACITY: usize = 256;
pub const DEFAULT_NON_EMPTY_CADENCE_MS: u64 = 180_000;
pub const DEFAULT_EMPTY_CADENCE_MS: u64 = 600_000;

/// Trusted monotonic clock sample belonging to one durable router epoch.
/// Unprovable continuity (None, changed epoch, or backwards ms) fails closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonotonicSample {
    pub epoch: String,
    pub ms: u64,
}

/// Router-local presence policy configuration (not remotely self-authorizing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceConfig {
    /// Per-absent-coglet hold capacity (`1..=64`; cannot exceed 64).
    pub hold_cap: usize,
    /// Total encoded held bytes across all absent coglets in this cogent.
    pub max_held_bytes: usize,
    /// Maximum unacknowledged durable outbox notifications for this cogent.
    pub outbox_capacity: usize,
    /// Periodic check-in cadence when holds are non-empty (ms).
    pub non_empty_cadence_ms: u64,
    /// Slower periodic check-in cadence when holds are empty (ms).
    pub empty_cadence_ms: u64,
}

impl Default for PresenceConfig {
    fn default() -> Self {
        Self {
            hold_cap: DEFAULT_HOLD_CAP,
            max_held_bytes: DEFAULT_HELD_BYTE_BUDGET,
            outbox_capacity: DEFAULT_OUTBOX_CAPACITY,
            non_empty_cadence_ms: DEFAULT_NON_EMPTY_CADENCE_MS,
            empty_cadence_ms: DEFAULT_EMPTY_CADENCE_MS,
        }
    }
}

impl PresenceConfig {
    fn validate(&self) -> Result<()> {
        if self.hold_cap == 0
            || self.hold_cap > MAX_HOLD_CAP
            || self.max_held_bytes == 0
            || self.outbox_capacity == 0
            || self.non_empty_cadence_ms == 0
            || self.empty_cadence_ms < self.non_empty_cadence_ms
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Member coglet + hosting device registration for a cogent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceMember {
    pub coglet: String,
    pub device: String,
}

/// Pre-encoded durable notification waiting for delivery and acknowledgement.
/// Retries MUST emit the exact retained `id` and `cbor_bytes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceOutboxEntry {
    pub id: String,
    pub cogent: String,
    pub method: String,
    pub recipient_device: String,
    pub recipient_coglet: Option<String>,
    pub request: Value,
    pub cbor_bytes: Vec<u8>,
}

/// Outcome of routing a message from a cogent member to another coglet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageRouteOutcome {
    /// Delivered immediately (present sender, non-attention target, self, or
    /// authenticated active correlated answer/follow-up).
    DeliveredImmediately(Value),
    /// Held in the absent sender's bounded FIFO queue.
    Held,
    /// Triggered an immediate early check-in committed into the durable outbox.
    CheckInQueued(Vec<PresenceOutboxEntry>),
}

#[derive(Clone, Debug)]
struct CogentState {
    cogent: String,
    attention: String,
    present: Vec<String>,
    limit: u8,
    revision: u64,
    hold_cap: usize,
    max_held_bytes: usize,
    outbox_capacity: usize,
    non_empty_cadence_ms: u64,
    empty_cadence_ms: u64,
}

impl CogentState {
    fn as_value(&self) -> Value {
        json!({
            "cogent": self.cogent,
            "attention": self.attention,
            "present": self.present,
            "limit": self.limit,
            "revision": self.revision,
        })
    }
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS presence_clock(
            id INTEGER PRIMARY KEY CHECK(id=1),
            epoch TEXT NOT NULL,
            last_ms TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS presence_state(
            cogent TEXT PRIMARY KEY,
            attention TEXT NOT NULL,
            present_json TEXT NOT NULL,
            limit_cap INTEGER NOT NULL,
            revision TEXT NOT NULL,
            hold_cap INTEGER NOT NULL,
            max_held_bytes INTEGER NOT NULL,
            outbox_capacity INTEGER NOT NULL,
            non_empty_cadence_ms TEXT NOT NULL,
            empty_cadence_ms TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS presence_members(
            cogent TEXT NOT NULL,
            coglet TEXT NOT NULL,
            device TEXT NOT NULL,
            PRIMARY KEY(cogent, coglet)
        );
        CREATE TABLE IF NOT EXISTS presence_grants(
            cogent TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            permission TEXT NOT NULL,
            PRIMARY KEY(cogent, actor, ticket, permission)
        );
        CREATE TABLE IF NOT EXISTS presence_subscribers(
            cogent TEXT NOT NULL,
            actor TEXT NOT NULL,
            device TEXT NOT NULL,
            PRIMARY KEY(cogent, actor, device)
        );
        CREATE TABLE IF NOT EXISTS presence_holds(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            cogent TEXT NOT NULL,
            coglet TEXT NOT NULL,
            cbor_bytes BLOB NOT NULL,
            delivery_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS presence_hold_meta(
            cogent TEXT NOT NULL,
            coglet TEXT NOT NULL,
            dropped TEXT NOT NULL,
            last_early_ms TEXT,
            last_check_in_ms TEXT,
            PRIMARY KEY(cogent, coglet)
        );
        CREATE TABLE IF NOT EXISTS presence_requests_rate(
            cogent TEXT NOT NULL,
            coglet TEXT NOT NULL,
            last_request_ms TEXT NOT NULL,
            PRIMARY KEY(cogent, coglet)
        );
        CREATE TABLE IF NOT EXISTS presence_calls(
            cogent TEXT NOT NULL,
            origin_attention TEXT NOT NULL,
            sender TEXT NOT NULL,
            correlation_id TEXT NOT NULL,
            PRIMARY KEY(cogent, origin_attention, sender, correlation_id)
        );
        CREATE TABLE IF NOT EXISTS presence_receipts(
            correlation_id TEXT PRIMARY KEY,
            method TEXT NOT NULL,
            intent_digest TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            result_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS presence_outbox(
            id TEXT PRIMARY KEY,
            cogent TEXT NOT NULL,
            method TEXT NOT NULL,
            recipient_device TEXT NOT NULL,
            recipient_coglet TEXT,
            request_json TEXT NOT NULL,
            cbor_bytes BLOB NOT NULL,
            created_order INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS presence_seq(
            id INTEGER PRIMARY KEY CHECK(id=1),
            next_seq TEXT NOT NULL
        );
        INSERT OR IGNORE INTO presence_seq(id, next_seq) VALUES(1, '1');
        CREATE TABLE IF NOT EXISTS domain_unread_updates(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            cogent TEXT NOT NULL,
            domain TEXT NOT NULL,
            delivery_id TEXT NOT NULL,
            text TEXT NOT NULL,
            UNIQUE(cogent, delivery_id)
        );
        CREATE INDEX IF NOT EXISTS idx_domain_unread_cogent_domain
            ON domain_unread_updates(cogent, domain, id);",
    )?;
    waiting::initialize(db)?;
    Ok(())
}

mod waiting;

fn valid(rule: &str, value: &Value) -> bool {
    encode(value).is_ok_and(|bytes| {
        coglet_types::decode_profile(&bytes).is_ok_and(|v| coglet_types::validate(rule, &v).is_ok())
    })
}

fn valid_permission(permission: &str) -> bool {
    matches!(
        permission,
        "presence.get"
            | "presence.set"
            | "presence.attention"
            | "presence.request"
            | "presence.changed"
            | "presence.check_in"
    )
}

fn parse_u64(text: &str) -> Result<u64> {
    let n = text.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != text {
        return Err(Error::Invalid);
    }
    Ok(n)
}

fn next_notification_id(tx: &Transaction<'_>, domain: &str, seed: &str) -> Result<(u64, String)> {
    let seq_text: String =
        tx.query_row("SELECT next_seq FROM presence_seq WHERE id=1", [], |r| {
            r.get(0)
        })?;
    let seq = parse_u64(&seq_text)?;
    let next = seq.checked_add(1).ok_or(Error::Full)?;
    tx.execute(
        "UPDATE presence_seq SET next_seq=?1 WHERE id=1",
        [next.to_string()],
    )?;
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update(b":");
    hasher.update(seq.to_be_bytes());
    hasher.update(b":");
    hasher.update(seed.as_bytes());
    let digest = hasher.finalize();
    Ok((seq, hex::encode(&digest[..16])))
}

fn advance_clock(tx: &Transaction<'_>, sample: Option<&MonotonicSample>) -> Result<u64> {
    let sample = sample.ok_or(Error::Unavailable)?;
    if sample.epoch.is_empty() {
        return Err(Error::Unavailable);
    }
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT epoch, last_ms FROM presence_clock WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match stored {
        None => {
            tx.execute(
                "INSERT INTO presence_clock(id, epoch, last_ms) VALUES(1, ?1, ?2)",
                params![sample.epoch, sample.ms.to_string()],
            )?;
            Ok(sample.ms)
        }
        Some((epoch, last_text)) => {
            if epoch != sample.epoch {
                return Err(Error::Unavailable);
            }
            let last_ms = parse_u64(&last_text).map_err(|_| Error::Unavailable)?;
            if sample.ms < last_ms {
                return Err(Error::Unavailable);
            }
            tx.execute(
                "UPDATE presence_clock SET last_ms=?1 WHERE id=1",
                [sample.ms.to_string()],
            )?;
            Ok(sample.ms)
        }
    }
}

fn load_state(tx: &Transaction<'_>, cogent: &str) -> Result<CogentState> {
    let row = tx
        .query_row(
            "SELECT attention, present_json, limit_cap, revision, hold_cap, max_held_bytes, outbox_capacity, non_empty_cadence_ms, empty_cadence_ms
             FROM presence_state WHERE cogent=?1",
            [cogent],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let present: Vec<String> = serde_json::from_str(&row.1)?;
    Ok(CogentState {
        cogent: cogent.to_owned(),
        attention: row.0,
        present,
        limit: u8::try_from(row.2).map_err(|_| Error::Invalid)?,
        revision: parse_u64(&row.3)?,
        hold_cap: usize::try_from(row.4).map_err(|_| Error::Invalid)?,
        max_held_bytes: usize::try_from(row.5).map_err(|_| Error::Invalid)?,
        outbox_capacity: usize::try_from(row.6).map_err(|_| Error::Invalid)?,
        non_empty_cadence_ms: parse_u64(&row.7)?,
        empty_cadence_ms: parse_u64(&row.8)?,
    })
}

fn load_members(tx: &Transaction<'_>, cogent: &str) -> Result<BTreeMap<String, String>> {
    let mut stmt = tx.prepare("SELECT coglet, device FROM presence_members WHERE cogent=?1")?;
    let rows = stmt.query_map([cogent], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut map = BTreeMap::new();
    for row in rows {
        let (coglet, device) = row?;
        map.insert(coglet, device);
    }
    Ok(map)
}

fn has_grant(
    tx: &Transaction<'_>,
    cogent: &str,
    actor: &str,
    ticket: Option<&str>,
    permission: &str,
) -> Result<bool> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presence_grants WHERE cogent=?1 AND actor=?2 AND ticket=?3 AND permission=?4)",
        params![cogent, actor, ticket.unwrap_or(""), permission],
        |r| r.get(0),
    )?;
    Ok(exists)
}

fn outbox_len(tx: &Transaction<'_>, cogent: &str) -> Result<usize> {
    let n: i64 = tx.query_row(
        "SELECT count(*) FROM presence_outbox WHERE cogent=?1",
        [cogent],
        |r| r.get(0),
    )?;
    usize::try_from(n).map_err(|_| Error::Full)
}

fn insert_outbox(tx: &Transaction<'_>, entry: &PresenceOutboxEntry, order: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO presence_outbox(id, cogent, method, recipient_device, recipient_coglet, request_json, cbor_bytes, created_order)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            entry.id,
            entry.cogent,
            entry.method,
            entry.recipient_device,
            entry.recipient_coglet,
            serde_json::to_string(&entry.request)?,
            entry.cbor_bytes,
            order as i64,
        ],
    )?;
    Ok(())
}

fn enqueue_presence_changed(
    tx: &Transaction<'_>,
    state: &CogentState,
    members: &BTreeMap<String, String>,
    entering: &BTreeSet<String>,
    leaving: &BTreeSet<String>,
) -> Result<Vec<PresenceOutboxEntry>> {
    // Collect target (recipient_device, recipient_coglet) pairs without duplicates:
    // 1. Every runtime hosting a member of this cogent (so runtimes learn presence
    //    to forward local absent messages to the router).
    // 2. Every authorized subscriber with `presence.changed` grant.
    // 3. Every entering or leaving coglet (self-only implicit notification grant).
    let mut targets: BTreeSet<(String, Option<String>)> = BTreeSet::new();
    for device in members.values() {
        targets.insert((device.clone(), None));
    }
    {
        let mut stmt = tx.prepare(
            "SELECT s.actor, s.device FROM presence_subscribers s
             JOIN presence_grants g ON g.cogent=s.cogent AND g.actor=s.actor AND g.permission='presence.changed' AND g.ticket=''
             WHERE s.cogent=?1",
        )?;
        let rows = stmt.query_map([&state.cogent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (actor, device) = row?;
            let recipient_coglet = if actor.starts_with("coglet:") {
                Some(actor)
            } else {
                None
            };
            targets.insert((device, recipient_coglet));
        }
    }
    for coglet in entering.iter().chain(leaving.iter()) {
        if let Some(device) = members.get(coglet) {
            targets.insert((device.clone(), Some(coglet.clone())));
        }
    }
    let current_outbox = outbox_len(tx, &state.cogent)?;
    if current_outbox + targets.len() > state.outbox_capacity {
        return Err(Error::Full);
    }
    let snapshot = state.as_value();
    let mut entries = Vec::with_capacity(targets.len());
    for (device, coglet) in targets {
        let seed = format!(
            "{}:{}:{}:{}",
            state.cogent,
            state.revision,
            device,
            coglet.as_deref().unwrap_or("")
        );
        let (order, id) = next_notification_id(tx, "presence.changed", &seed)?;
        let request = json!({
            "method": "presence.changed",
            "target": Value::Null,
            "correlation_id": id,
            "timeout_ms": 5000,
            "params": snapshot,
            "context": {"actor": state.cogent},
        });
        if !valid("presence-changed-request", &request) {
            return Err(Error::Invalid);
        }
        let cbor_bytes = encode(&request).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let entry = PresenceOutboxEntry {
            id,
            cogent: state.cogent.clone(),
            method: "presence.changed".into(),
            recipient_device: device,
            recipient_coglet: coglet,
            request,
            cbor_bytes,
        };
        insert_outbox(tx, &entry, order)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn validate_check_in_status(status: Option<&Value>) -> Result<&Value> {
    let status = status.ok_or(Error::Unavailable)?;
    if !valid("hub-status", status) {
        return Err(Error::Unavailable);
    }
    let bytes = encode(status).map_err(|_| Error::Unavailable)?;
    if bytes.len() > MAX_STATUS_BYTES {
        return Err(Error::Unavailable);
    }
    Ok(status)
}

fn build_and_enqueue_check_in(
    tx: &Transaction<'_>,
    state: &CogentState,
    attention_device: &str,
    coglet: &str,
    status: &Value,
    held: &[Value],
    dropped: u64,
) -> Result<Vec<PresenceOutboxEntry>> {
    // Split held records at record boundaries so EVERY check-in frame has
    // <= 64 records and deterministic CBOR length <= MAX_FRAME (1048576).
    // Accumulated `dropped` is reported ONLY in the first committed batch.
    let mut batches: Vec<Vec<Value>> = Vec::new();
    if held.is_empty() {
        batches.push(Vec::new());
    } else {
        let mut current: Vec<Value> = Vec::new();
        for record in held {
            let mut candidate = current.clone();
            candidate.push(record.clone());
            let batch_dropped = if batches.is_empty() { dropped } else { 0 };
            let probe = json!({
                "method": "presence.check_in",
                "target": Value::Null,
                "correlation_id": "00".repeat(16),
                "timeout_ms": 5000,
                "params": {
                    "cogent": state.cogent,
                    "coglet": coglet,
                    "status": status,
                    "held": candidate,
                    "dropped": batch_dropped,
                },
                "context": {"actor": state.cogent},
            });
            let fits = candidate.len() <= MAX_HOLD_CAP
                && encode(&probe).is_ok_and(|bytes| bytes.len() <= MAX_FRAME);
            if fits {
                current.push(record.clone());
            } else {
                if current.is_empty() {
                    // A single bounded record + bounded status should always fit;
                    // fail closed without draining if it somehow cannot.
                    return Err(Error::Full);
                }
                batches.push(current);
                current = vec![record.clone()];
                let single_probe = json!({
                    "method": "presence.check_in",
                    "target": Value::Null,
                    "correlation_id": "00".repeat(16),
                    "timeout_ms": 5000,
                    "params": {
                        "cogent": state.cogent,
                        "coglet": coglet,
                        "status": status,
                        "held": current,
                        "dropped": 0,
                    },
                    "context": {"actor": state.cogent},
                });
                if !encode(&single_probe).is_ok_and(|bytes| bytes.len() <= MAX_FRAME) {
                    return Err(Error::Full);
                }
            }
        }
        if !current.is_empty() {
            batches.push(current);
        }
    }

    let existing_outbox = outbox_len(tx, &state.cogent)?;
    if existing_outbox + batches.len() > state.outbox_capacity {
        return Err(Error::Full);
    }

    let mut entries = Vec::with_capacity(batches.len());
    for (idx, batch) in batches.into_iter().enumerate() {
        let batch_dropped = if idx == 0 { dropped } else { 0 };
        let seed = format!("{}:{}:{}:{idx}", state.cogent, state.attention, coglet);
        let (order, id) = next_notification_id(tx, "presence.check_in", &seed)?;
        let request = json!({
            "method": "presence.check_in",
            "target": Value::Null,
            "correlation_id": id,
            "timeout_ms": 5000,
            "params": {
                "cogent": state.cogent,
                "coglet": coglet,
                "status": status,
                "held": batch,
                "dropped": batch_dropped,
            },
            "context": {"actor": state.cogent},
        });
        if !valid("presence-check_in-request", &request) {
            return Err(Error::Invalid);
        }
        let cbor_bytes = encode(&request).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let entry = PresenceOutboxEntry {
            id,
            cogent: state.cogent.clone(),
            method: "presence.check_in".into(),
            recipient_device: attention_device.to_owned(),
            recipient_coglet: Some(state.attention.clone()),
            request,
            cbor_bytes,
        };
        insert_outbox(tx, &entry, order)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn load_hold_meta(
    tx: &Transaction<'_>,
    cogent: &str,
    coglet: &str,
) -> Result<(u64, Option<u64>, Option<u64>)> {
    let row = tx
        .query_row(
            "SELECT dropped, last_early_ms, last_check_in_ms FROM presence_hold_meta WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    match row {
        None => Ok((0, None, None)),
        Some((dropped, early, checkin)) => Ok((
            parse_u64(&dropped)?,
            early.as_deref().map(parse_u64).transpose()?,
            checkin.as_deref().map(parse_u64).transpose()?,
        )),
    }
}

fn save_hold_meta(
    tx: &Transaction<'_>,
    cogent: &str,
    coglet: &str,
    dropped: u64,
    last_early_ms: Option<u64>,
    last_check_in_ms: Option<u64>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO presence_hold_meta(cogent, coglet, dropped, last_early_ms, last_check_in_ms)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(cogent, coglet) DO UPDATE SET
           dropped=excluded.dropped,
           last_early_ms=excluded.last_early_ms,
           last_check_in_ms=excluded.last_check_in_ms",
        params![
            cogent,
            coglet,
            dropped.to_string(),
            last_early_ms.map(|v| v.to_string()),
            last_check_in_ms.map(|v| v.to_string()),
        ],
    )?;
    Ok(())
}

fn load_holds(
    tx: &Transaction<'_>,
    cogent: &str,
    coglet: &str,
) -> Result<Vec<(i64, usize, Value)>> {
    let mut stmt = tx.prepare(
        "SELECT id, length(cbor_bytes), delivery_json FROM presence_holds
         WHERE cogent=?1 AND coglet=?2 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![cogent, coglet], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, len, json_text) = row?;
        out.push((
            id,
            usize::try_from(len).map_err(|_| Error::Invalid)?,
            serde_json::from_str(&json_text)?,
        ));
    }
    Ok(out)
}

fn total_held_bytes(tx: &Transaction<'_>, cogent: &str) -> Result<usize> {
    let total: i64 = tx.query_row(
        "SELECT COALESCE(SUM(length(cbor_bytes)), 0) FROM presence_holds WHERE cogent=?1",
        [cogent],
        |r| r.get(0),
    )?;
    usize::try_from(total).map_err(|_| Error::Full)
}

fn check_reason_utf8(params: &Value) -> Result<()> {
    if let Some(reason) = params.get("reason") {
        let text = reason.as_str().ok_or(Error::Invalid)?;
        if text.is_empty() || text.len() > MAX_REASON_BYTES {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn intent_digest(
    method: &str,
    params: &Value,
    actor: &str,
    ticket: Option<&str>,
) -> Result<String> {
    let bytes = encode(&json!({
        "method": method,
        "params": params,
        "actor": actor,
        "ticket": ticket.unwrap_or(""),
    }))
    .map_err(|_| Error::Invalid)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

mod delivery;
mod registry;
mod updates;

#[cfg(test)]
mod overflow_tests;
