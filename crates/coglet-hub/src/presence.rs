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
pub const MAX_LIMIT: u8 = 255;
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
        INSERT OR IGNORE INTO presence_seq(id, next_seq) VALUES(1, '1');",
    )?;
    Ok(())
}

fn valid(rule: &str, value: &Value) -> bool {
    encode(value).is_ok_and(|bytes| {
        coglet_types_current::decode_profile(&bytes)
            .is_ok_and(|v| coglet_types_current::validate(rule, &v).is_ok())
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

impl Store {
    /// Trusted-local provisioning of a cogent's initial presence state and
    /// default ADR-0036/0045 authority policy:
    /// - `owner_actor` gets `presence.get`, `presence.set`, `presence.attention`
    /// - `attention` gets `presence.get`, `presence.set`
    /// - Every member coglet gets `presence.request` as itself
    ///
    /// Never inferred from transport peer or claimed actor.
    pub fn presence_init_cogent(
        &mut self,
        cogent: &str,
        attention: &str,
        owner_actor: &str,
        members: &[PresenceMember],
        config: PresenceConfig,
    ) -> Result<Value> {
        config.validate()?;
        if !valid("hub-id", &json!(cogent))
            || !valid("coglet-id", &json!(attention))
            || !valid("source-id", &json!(owner_actor))
            || members.is_empty()
        {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        for m in members {
            if !valid("coglet-id", &json!(m.coglet))
                || !valid("node-id", &json!(m.device))
                || !seen.insert(&m.coglet)
            {
                return Err(Error::Invalid);
            }
        }
        if !seen.contains(&attention.to_owned()) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM presence_state WHERE cogent=?1)",
            [cogent],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Conflict(0));
        }
        tx.execute(
            "INSERT INTO presence_state(cogent, attention, present_json, limit_cap, revision, hold_cap, max_held_bytes, outbox_capacity, non_empty_cadence_ms, empty_cadence_ms)
             VALUES(?1, ?2, '[]', ?3, '0', ?4, ?5, ?6, ?7, ?8)",
            params![
                cogent,
                attention,
                i64::from(DEFAULT_LIMIT),
                config.hold_cap as i64,
                config.max_held_bytes as i64,
                config.outbox_capacity as i64,
                config.non_empty_cadence_ms.to_string(),
                config.empty_cadence_ms.to_string(),
            ],
        )?;
        for m in members {
            tx.execute(
                "INSERT INTO presence_members(cogent, coglet, device) VALUES(?1, ?2, ?3)",
                params![cogent, m.coglet, m.device],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', 'presence.request')",
                params![cogent, m.coglet],
            )?;
        }
        for perm in ["presence.get", "presence.set", "presence.attention"] {
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', ?3)",
                params![cogent, owner_actor, perm],
            )?;
        }
        for perm in ["presence.get", "presence.set"] {
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', ?3)",
                params![cogent, attention, perm],
            )?;
        }
        audit(
            &tx,
            json!({"method":"operator.presence.init","cogent":cogent,"attention":attention,"outcome":"initialized"}),
        )?;
        let snapshot = load_state(&tx, cogent)?.as_value();
        tx.commit()?;
        Ok(snapshot)
    }

    /// Trusted-local operator grant provisioning for a cogent presence scope.
    pub fn presence_grant(
        &mut self,
        cogent: &str,
        actor: &str,
        ticket: Option<&str>,
        permission: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || ticket.is_some_and(|t| !valid("correlation-id", &json!(t)))
            || !valid_permission(permission)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = load_state(&tx, cogent)?;
        tx.execute(
            "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, ?3, ?4)",
            params![cogent, actor, ticket.unwrap_or(""), permission],
        )?;
        audit(
            &tx,
            json!({"method":"operator.presence.grant","cogent":cogent,"actor":actor,"permission":permission,"outcome":"granted"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted-local operator grant revocation.
    pub fn presence_revoke_grant(
        &mut self,
        cogent: &str,
        actor: &str,
        ticket: Option<&str>,
        permission: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || ticket.is_some_and(|t| !valid("correlation-id", &json!(t)))
            || !valid_permission(permission)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM presence_grants WHERE cogent=?1 AND actor=?2 AND ticket=?3 AND permission=?4",
            params![cogent, actor, ticket.unwrap_or(""), permission],
        )?;
        audit(
            &tx,
            json!({"method":"operator.presence.revoke","cogent":cogent,"actor":actor,"permission":permission,"outcome":"revoked"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Register an authorized `presence.changed` subscriber device routing entry.
    pub fn presence_subscribe_changed(
        &mut self,
        cogent: &str,
        actor: &str,
        device: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || !valid("node-id", &json!(device))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = load_state(&tx, cogent)?;
        if !has_grant(&tx, cogent, actor, None, "presence.changed")? {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT OR IGNORE INTO presence_subscribers(cogent, actor, device) VALUES(?1, ?2, ?3)",
            params![cogent, actor, device],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Look up the registered hosting device for a cogent member.
    pub fn presence_member_device(&self, cogent: &str, coglet: &str) -> Result<Option<String>> {
        self.db
            .query_row(
                "SELECT device FROM presence_members WHERE cogent=?1 AND coglet=?2",
                params![cogent, coglet],
                |r| r.get(0),
            )
            .optional()
            .map_err(Error::Storage)
    }

    /// Execute `presence.get` under explicit authenticated actor/ticket scope.
    pub fn presence_get(&self, params: &Value, actor: &str, ticket: Option<&str>) -> Result<Value> {
        if !valid("presence-get-params", params) {
            return Err(Error::Invalid);
        }
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let tx = self.db.unchecked_transaction()?;
        let state = load_state(&tx, cogent)?;
        if !has_grant(&tx, cogent, actor, ticket, "presence.get")? {
            return Err(Error::Denied);
        }
        Ok(state.as_value())
    }

    /// Execute `presence.set` atomically: CAS revision check, exact + attention
    /// grant check, membership/uniqueness/disjointness/cap check, idempotent
    /// receipt retention, and durable `presence.changed` outbox fanout.
    pub fn presence_set(
        &mut self,
        correlation_id: &str,
        params: &Value,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<Value> {
        if !valid("correlation-id", &json!(correlation_id)) || !valid("presence-set-params", params)
        {
            return Err(Error::Invalid);
        }
        check_reason_utf8(params)?;
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let digest = intent_digest("presence.set", params, actor, ticket)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;

        // Admission and application both recheck current authority.
        if !has_grant(&tx, cogent, actor, ticket, "presence.set")? {
            return Err(Error::Denied);
        }
        let touches_attention = params.get("attention").is_some() || params.get("limit").is_some();
        if touches_attention && !has_grant(&tx, cogent, actor, ticket, "presence.attention")? {
            return Err(Error::Denied);
        }

        // Exact-ID idempotent retry or conflicting reuse.
        let prior: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT method, intent_digest, actor, ticket, result_json FROM presence_receipts WHERE correlation_id=?1",
                [correlation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((old_method, old_digest, old_actor, old_ticket, result_json)) = prior {
            return if old_method == "presence.set"
                && old_digest == digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
            {
                Ok(serde_json::from_str(&result_json)?)
            } else {
                Err(Error::Conflict(state.revision))
            };
        }

        let base = params["base"].as_u64().ok_or(Error::Invalid)?;
        if base != state.revision {
            return Err(Error::Conflict(state.revision));
        }

        let members = load_members(&tx, cogent)?;
        let add_arr = params["add"].as_array().ok_or(Error::Invalid)?;
        let remove_arr = params["remove"].as_array().ok_or(Error::Invalid)?;
        let mut add_set = BTreeSet::new();
        for item in add_arr {
            let id = item.as_str().ok_or(Error::Invalid)?.to_owned();
            if !add_set.insert(id.clone()) || !members.contains_key(&id) {
                return Err(Error::Invalid);
            }
        }
        let mut remove_set = BTreeSet::new();
        for item in remove_arr {
            let id = item.as_str().ok_or(Error::Invalid)?.to_owned();
            if !remove_set.insert(id.clone()) || add_set.contains(&id) || !members.contains_key(&id)
            {
                return Err(Error::Invalid);
            }
        }

        let next_attention = params
            .get("attention")
            .and_then(Value::as_str)
            .unwrap_or(&state.attention)
            .to_owned();
        if !members.contains_key(&next_attention) {
            return Err(Error::Invalid);
        }
        let next_limit = match params.get("limit") {
            Some(v) => {
                u8::try_from(v.as_u64().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?
            }
            None => state.limit,
        };

        let old_present_set: BTreeSet<String> = state.present.iter().cloned().collect();
        let mut next_present_set: BTreeSet<String> =
            old_present_set.difference(&remove_set).cloned().collect();
        for id in &add_set {
            next_present_set.insert(id.clone());
        }
        if next_present_set.contains(&next_attention)
            || next_present_set.len() > usize::from(next_limit)
        {
            return Err(Error::Invalid);
        }
        let next_present: Vec<String> = next_present_set.iter().cloned().collect();

        let changed = next_present != state.present
            || next_attention != state.attention
            || next_limit != state.limit;

        let next_state = if changed {
            let next_revision = state.revision.checked_add(1).ok_or(Error::Full)?;
            let updated = CogentState {
                attention: next_attention.clone(),
                present: next_present,
                limit: next_limit,
                revision: next_revision,
                ..state.clone()
            };
            tx.execute(
                "UPDATE presence_state SET attention=?2, present_json=?3, limit_cap=?4, revision=?5 WHERE cogent=?1",
                params![
                    cogent,
                    updated.attention,
                    serde_json::to_string(&updated.present)?,
                    i64::from(updated.limit),
                    updated.revision.to_string(),
                ],
            )?;
            let mut entering: BTreeSet<String> = next_present_set
                .difference(&old_present_set)
                .cloned()
                .collect();
            let mut leaving: BTreeSet<String> = old_present_set
                .difference(&next_present_set)
                .cloned()
                .collect();
            if updated.attention != state.attention {
                entering.insert(updated.attention.clone());
                leaving.insert(state.attention.clone());
            }
            enqueue_presence_changed(&tx, &updated, &members, &entering, &leaving)?;
            updated
        } else {
            state
        };

        let result = next_state.as_value();
        tx.execute(
            "INSERT INTO presence_receipts(correlation_id, method, intent_digest, actor, ticket, result_json)
             VALUES(?1, 'presence.set', ?2, ?3, ?4, ?5)",
            params![
                correlation_id,
                digest,
                actor,
                ticket.unwrap_or(""),
                serde_json::to_string(&result)?,
            ],
        )?;
        audit(
            &tx,
            json!({
                "method": "presence.set",
                "cogent": cogent,
                "correlation_id": correlation_id,
                "actor": actor,
                "revision": next_state.revision,
                "changed": changed,
                "outcome": "applied",
            }),
        )?;
        tx.commit()?;
        Ok(result)
    }

    /// Execute `presence.request` atomically:
    /// - verifies runtime-stamped `authenticated_source == params.coglet`
    /// - verifies UTF-8 byte bound (`1..=1024`)
    /// - checks idempotent receipt BEFORE consuming a second rate slot
    /// - enforces 60,000 ms durable monotonic rate limit (exact boundary admitted)
    /// - checks outbox capacity BEFORE consuming rate timestamp
    /// - forwards immediately to current `attention` via durable outbox
    pub fn presence_request(
        &mut self,
        correlation_id: &str,
        params: &Value,
        actor: &str,
        ticket: Option<&str>,
        authenticated_source: &str,
        sample: Option<&MonotonicSample>,
    ) -> Result<Value> {
        if !valid("correlation-id", &json!(correlation_id))
            || !valid("presence-request-params", params)
        {
            return Err(Error::Invalid);
        }
        check_reason_utf8(params)?;
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let claimed = params["coglet"].as_str().ok_or(Error::Invalid)?;
        let digest = intent_digest("presence.request", params, actor, ticket)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;

        if !has_grant(&tx, cogent, actor, ticket, "presence.request")?
            || claimed != authenticated_source
            || !members.contains_key(authenticated_source)
        {
            return Err(Error::Denied);
        }

        // Exact-ID retry returns saved {} without consuming a second rate slot
        // or creating another forward.
        let prior: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT method, intent_digest, actor, ticket, result_json FROM presence_receipts WHERE correlation_id=?1",
                [correlation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((old_method, old_digest, old_actor, old_ticket, result_json)) = prior {
            return if old_method == "presence.request"
                && old_digest == digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
            {
                Ok(serde_json::from_str(&result_json)?)
            } else {
                Err(Error::Conflict(0))
            };
        }

        let now_ms = advance_clock(&tx, sample)?;
        let last_ms: Option<u64> = tx
            .query_row(
                "SELECT last_request_ms FROM presence_requests_rate WHERE cogent=?1 AND coglet=?2",
                params![cogent, authenticated_source],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .map(parse_u64)
            .transpose()?;
        if let Some(prev) = last_ms
            && now_ms.saturating_sub(prev) < REQUEST_RATE_LIMIT_MS
        {
            return Err(Error::Full);
        }

        // Missing capacity returns resource_exhausted WITHOUT consuming timestamp.
        if outbox_len(&tx, cogent)? + 1 > state.outbox_capacity {
            return Err(Error::Full);
        }

        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let (order, forward_id) =
            next_notification_id(&tx, "presence.request.forward", correlation_id)?;
        let mut context = json!({"actor": actor});
        if let Some(t) = ticket {
            context["ticket"] = json!(t);
        }
        let forward_request = json!({
            "method": "presence.request",
            "target": Value::Null,
            "correlation_id": forward_id,
            "timeout_ms": 5000,
            "params": params,
            "context": context,
        });
        if !valid("presence-request-request", &forward_request) {
            return Err(Error::Invalid);
        }
        let cbor_bytes = encode(&forward_request).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let entry = PresenceOutboxEntry {
            id: forward_id.clone(),
            cogent: cogent.to_owned(),
            method: "presence.request".into(),
            recipient_device: attention_device.clone(),
            recipient_coglet: Some(state.attention.clone()),
            request: forward_request,
            cbor_bytes,
        };
        insert_outbox(&tx, &entry, order)?;

        tx.execute(
            "INSERT INTO presence_requests_rate(cogent, coglet, last_request_ms)
             VALUES(?1, ?2, ?3)
             ON CONFLICT(cogent, coglet) DO UPDATE SET last_request_ms=excluded.last_request_ms",
            params![cogent, authenticated_source, now_ms.to_string()],
        )?;
        let result = json!({});
        tx.execute(
            "INSERT INTO presence_receipts(correlation_id, method, intent_digest, actor, ticket, result_json)
             VALUES(?1, 'presence.request', ?2, ?3, ?4, '{}')",
            params![correlation_id, digest, actor, ticket.unwrap_or("")],
        )?;
        audit(
            &tx,
            json!({
                "method": "presence.request",
                "cogent": cogent,
                "coglet": authenticated_source,
                "correlation_id": correlation_id,
                "forward_id": forward_id,
                "urgency": params["urgency"],
                "outcome": "forwarded",
            }),
        )?;
        tx.commit()?;
        Ok(result)
    }

    /// Record an authenticated call originated by the cogent's CURRENT attention
    /// to `sender` with `correlation_id`. Only retained authenticated calls
    /// permit correlated answers and follow-up updates to bypass holds.
    pub fn presence_record_attention_call(
        &mut self,
        cogent: &str,
        sender: &str,
        correlation_id: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("coglet-id", &json!(sender))
            || !valid("correlation-id", &json!(correlation_id))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(sender) {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT OR IGNORE INTO presence_calls(cogent, origin_attention, sender, correlation_id)
             VALUES(?1, ?2, ?3, ?4)",
            params![cogent, state.attention, sender, correlation_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Retire a previously recorded call by its ORIGINAL `origin_attention`
    /// identity (not today's attention), so handoff-then-return cannot resurrect
    /// a retired or revoked call.
    pub fn presence_end_attention_call(
        &mut self,
        cogent: &str,
        origin_attention: &str,
        sender: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM presence_calls WHERE cogent=?1 AND origin_attention=?2 AND sender=?3 AND correlation_id=?4",
            params![cogent, origin_attention, sender, correlation_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Route an inbox delivery from `sender` addressed to `target` under ADR-0045
    /// holding, correlation bypass, per-record byte cap, hold-byte budget,
    /// 10s early check-in boundary, and counted oldest-drop rules.
    pub fn presence_route_message(
        &mut self,
        cogent: &str,
        sender: &str,
        target: &str,
        delivery: Value,
        status_provider: impl FnOnce(&str) -> Option<Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<MessageRouteOutcome> {
        if !valid("hub-inbox-delivery", &delivery)
            || !valid("coglet-id", &json!(sender))
            || !valid("coglet-id", &json!(target))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        let now_ms = advance_clock(&tx, sample)?;

        if !members.contains_key(sender)
            || delivery["sender"].as_str() != Some(sender)
            || delivery["event"]["source"].as_str() != Some(sender)
        {
            return Err(Error::Denied);
        }

        let correlation_id = delivery["event"]["correlation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let has_authenticated_call: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM presence_calls WHERE cogent=?1 AND origin_attention=?2 AND sender=?3 AND correlation_id=?4)",
            params![cogent, target, sender, correlation_id],
            |r| r.get(0),
        )?;

        if target != state.attention
            || sender == target
            || state.present.iter().any(|p| p == sender)
            || has_authenticated_call
        {
            tx.commit()?;
            return Ok(MessageRouteOutcome::DeliveredImmediately(delivery));
        }

        // Absent coglet unsolicited message addressed to attention -> hold path.
        let cbor_bytes = encode(&delivery).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_HELD_RECORD_BYTES {
            return Err(Error::Full);
        }

        let holds = load_holds(&tx, cogent, sender)?;
        let (dropped, last_early_ms, last_check_in_ms) = load_hold_meta(&tx, cogent, sender)?;
        let total_bytes = total_held_bytes(&tx, cogent)?;
        let hold_cap = state.hold_cap;

        let early_eligible = holds.len() >= hold_cap - 1
            && last_early_ms
                .is_none_or(|prev| now_ms.saturating_sub(prev) >= EARLY_CHECK_IN_INTERVAL_MS);

        if early_eligible {
            let status_val = status_provider(sender);
            let status = validate_check_in_status(status_val.as_ref())?;
            let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;

            if holds.len() == hold_cap {
                // Already full from earlier rate-limited period: drain old 64
                // first and retain the incoming message for the next batch
                // (never emit 65 entries in a single check-in).
                let old_bytes: usize = holds.iter().map(|(_, len, _)| *len).sum();
                if total_bytes
                    .saturating_sub(old_bytes)
                    .checked_add(cbor_bytes.len())
                    .is_none_or(|b| b > state.max_held_bytes)
                {
                    return Err(Error::Full);
                }
                let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
                let entries = build_and_enqueue_check_in(
                    &tx,
                    &state,
                    attention_device,
                    sender,
                    status,
                    &held_values,
                    dropped,
                )?;
                tx.execute(
                    "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
                    params![cogent, sender],
                )?;
                tx.execute(
                    "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
                    params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
                )?;
                save_hold_meta(&tx, cogent, sender, 0, Some(now_ms), Some(now_ms))?;
                audit(
                    &tx,
                    json!({"method":"presence.check_in.early","cogent":cogent,"coglet":sender,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
                )?;
                tx.commit()?;
                return Ok(MessageRouteOutcome::CheckInQueued(entries));
            } else {
                // Reached capacity with this incoming message: include it and drain.
                let mut held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
                held_values.push(delivery);
                let entries = build_and_enqueue_check_in(
                    &tx,
                    &state,
                    attention_device,
                    sender,
                    status,
                    &held_values,
                    dropped,
                )?;
                tx.execute(
                    "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
                    params![cogent, sender],
                )?;
                save_hold_meta(&tx, cogent, sender, 0, Some(now_ms), Some(now_ms))?;
                audit(
                    &tx,
                    json!({"method":"presence.check_in.early","cogent":cogent,"coglet":sender,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
                )?;
                tx.commit()?;
                return Ok(MessageRouteOutcome::CheckInQueued(entries));
            }
        }

        if holds.len() == hold_cap {
            // Rate-limited overflow: drop oldest and increment dropped atomically.
            let next_dropped = dropped.checked_add(1).ok_or(Error::Full)?;
            let (oldest_id, oldest_len, _) = holds.first().ok_or(Error::Invalid)?;
            let projected_bytes = total_bytes
                .saturating_sub(*oldest_len)
                .checked_add(cbor_bytes.len())
                .ok_or(Error::Full)?;
            if projected_bytes > state.max_held_bytes {
                return Err(Error::Full);
            }
            tx.execute("DELETE FROM presence_holds WHERE id=?1", [oldest_id])?;
            tx.execute(
                "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
                params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
            )?;
            save_hold_meta(
                &tx,
                cogent,
                sender,
                next_dropped,
                last_early_ms,
                last_check_in_ms,
            )?;
            tx.commit()?;
            return Ok(MessageRouteOutcome::Held);
        }

        // Room in hold queue.
        let projected_bytes = total_bytes
            .checked_add(cbor_bytes.len())
            .ok_or(Error::Full)?;
        if projected_bytes > state.max_held_bytes {
            return Err(Error::Full);
        }
        tx.execute(
            "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
            params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
        )?;
        tx.commit()?;
        Ok(MessageRouteOutcome::Held)
    }

    /// Trigger a scheduled or handoff check-in for one absent coglet, atomically
    /// committing dequeue, dropped-counter reset, and pre-encoded outbox frames.
    /// If `status` is missing or exceeds 16384 CBOR bytes, returns `Unavailable`
    /// WITHOUT draining the hold.
    pub fn presence_check_in(
        &mut self,
        cogent: &str,
        coglet: &str,
        status: Option<&Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<Vec<PresenceOutboxEntry>> {
        let status = validate_check_in_status(status)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(coglet) {
            return Err(Error::Denied);
        }
        let now_ms = advance_clock(&tx, sample)?;
        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let holds = load_holds(&tx, cogent, coglet)?;
        let (dropped, last_early_ms, _) = load_hold_meta(&tx, cogent, coglet)?;
        let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
        let entries = build_and_enqueue_check_in(
            &tx,
            &state,
            attention_device,
            coglet,
            status,
            &held_values,
            dropped,
        )?;
        tx.execute(
            "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
        )?;
        save_hold_meta(&tx, cogent, coglet, 0, last_early_ms, Some(now_ms))?;
        audit(
            &tx,
            json!({"method":"presence.check_in","cogent":cogent,"coglet":coglet,"attention":state.attention,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
        )?;
        tx.commit()?;
        Ok(entries)
    }

    /// Handle a coglet stopping or being removed: leaves presence (emitting
    /// `presence.changed` if it was present) and delivers its hold in a final
    /// check-in to `attention`.
    pub fn presence_stop_coglet(
        &mut self,
        cogent: &str,
        coglet: &str,
        status: Option<&Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<(Value, Vec<PresenceOutboxEntry>)> {
        let status = validate_check_in_status(status)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(coglet) {
            return Err(Error::Denied);
        }
        let now_ms = advance_clock(&tx, sample)?;
        let mut outbox = Vec::new();
        if state.present.iter().any(|p| p == coglet) {
            state.present.retain(|p| p != coglet);
            state.revision = state.revision.checked_add(1).ok_or(Error::Full)?;
            tx.execute(
                "UPDATE presence_state SET present_json=?2, revision=?3 WHERE cogent=?1",
                params![
                    cogent,
                    serde_json::to_string(&state.present)?,
                    state.revision.to_string(),
                ],
            )?;
            let entering = BTreeSet::new();
            let mut leaving = BTreeSet::new();
            leaving.insert(coglet.to_owned());
            outbox.extend(enqueue_presence_changed(
                &tx, &state, &members, &entering, &leaving,
            )?);
        }
        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let holds = load_holds(&tx, cogent, coglet)?;
        let (dropped, last_early_ms, _) = load_hold_meta(&tx, cogent, coglet)?;
        let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
        let check_ins = build_and_enqueue_check_in(
            &tx,
            &state,
            attention_device,
            coglet,
            status,
            &held_values,
            dropped,
        )?;
        tx.execute(
            "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
        )?;
        save_hold_meta(&tx, cogent, coglet, 0, last_early_ms, Some(now_ms))?;
        outbox.extend(check_ins);
        audit(
            &tx,
            json!({"method":"presence.coglet_stopped","cogent":cogent,"coglet":coglet,"revision":state.revision,"outcome":"applied"}),
        )?;
        let snapshot = state.as_value();
        tx.commit()?;
        Ok((snapshot, outbox))
    }

    /// Return absent coglets due for periodic check-in under router cadence
    /// (slower cadence when hold is empty and dropped == 0).
    pub fn presence_due_check_ins(
        &mut self,
        cogent: &str,
        sample: Option<&MonotonicSample>,
    ) -> Result<Vec<String>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        let now_ms = advance_clock(&tx, sample)?;
        let mut due = Vec::new();
        for coglet in members.keys() {
            if coglet == &state.attention || state.present.iter().any(|p| p == coglet) {
                continue;
            }
            let holds = load_holds(&tx, cogent, coglet)?;
            let (dropped, _, last_check_in_ms) = load_hold_meta(&tx, cogent, coglet)?;
            let cadence = if !holds.is_empty() || dropped > 0 {
                state.non_empty_cadence_ms
            } else {
                state.empty_cadence_ms
            };
            let is_due = match last_check_in_ms {
                None => now_ms >= cadence,
                Some(prev) => now_ms.saturating_sub(prev) >= cadence,
            };
            if is_due {
                due.push(coglet.clone());
            }
        }
        tx.commit()?;
        Ok(due)
    }

    /// Inspect retained outbox entries for retry with identical IDs and CBOR bytes.
    pub fn presence_pending_outbox(&self, cogent: &str) -> Result<Vec<PresenceOutboxEntry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, cogent, method, recipient_device, recipient_coglet, request_json, cbor_bytes
             FROM presence_outbox WHERE cogent=?1 ORDER BY created_order ASC",
        )?;
        let rows = stmt.query_map([cogent], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Vec<u8>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, cogent, method, recipient_device, recipient_coglet, req, cbor_bytes) = row?;
            out.push(PresenceOutboxEntry {
                id,
                cogent,
                method,
                recipient_device,
                recipient_coglet,
                request: serde_json::from_str(&req)?,
                cbor_bytes,
            });
        }
        Ok(out)
    }

    /// Remove a retained outbox notification only after recipient acknowledgement.
    pub fn presence_ack_outbox(&mut self, notification_id: &str) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute("DELETE FROM presence_outbox WHERE id=?1", [notification_id])?;
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Inspect a coglet's current held count and dropped counter (trusted-local).
    pub fn presence_hold_counts(&self, cogent: &str, coglet: &str) -> Result<(usize, u64)> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
            |r| r.get(0),
        )?;
        let dropped: Option<String> = self
            .db
            .query_row(
                "SELECT dropped FROM presence_hold_meta WHERE cogent=?1 AND coglet=?2",
                params![cogent, coglet],
                |r| r.get(0),
            )
            .optional()?;
        Ok((
            usize::try_from(count).map_err(|_| Error::Invalid)?,
            dropped.as_deref().map(parse_u64).transpose()?.unwrap_or(0),
        ))
    }

    /// Test-only helper to position revision/dropped counters near `u64::MAX` for
    /// overflow verification without mutating production interfaces.
    #[cfg(any(test, feature = "test-controls"))]
    pub fn presence_test_set_counters(
        &mut self,
        cogent: &str,
        revision: Option<u64>,
        dropped_for: Option<(&str, u64)>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(rev) = revision {
            tx.execute(
                "UPDATE presence_state SET revision=?2 WHERE cogent=?1",
                params![cogent, rev.to_string()],
            )?;
        }
        if let Some((coglet, dropped)) = dropped_for {
            let (_, early, checkin) = load_hold_meta(&tx, cogent, coglet)?;
            save_hold_meta(&tx, cogent, coglet, dropped, early, checkin)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod overflow_tests {
    use super::*;

    fn status() -> Value {
        json!({
            "state": "running",
            "live_tree": Value::Null,
            "generation": 1,
            "step": 1,
            "pending": 0,
            "error": Value::Null
        })
    }

    #[test]
    fn revision_and_dropped_u64_max_overflow_refuses_admission_without_wrap() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
        let cogent = format!("hub:{}", "bb".repeat(32));
        let owner = format!("hub:{}", "aa".repeat(32));
        let att = format!("coglet:{:064x}", 0);
        let worker = format!("coglet:{:064x}", 1);
        store
            .presence_init_cogent(
                &cogent,
                &att,
                &owner,
                &[
                    PresenceMember {
                        coglet: att.clone(),
                        device: format!("{:064x}", 1),
                    },
                    PresenceMember {
                        coglet: worker.clone(),
                        device: format!("{:064x}", 1),
                    },
                ],
                PresenceConfig {
                    hold_cap: 2,
                    ..PresenceConfig::default()
                },
            )
            .unwrap();

        // Revision u64::MAX refuses set with resource_exhausted (never wraps).
        store
            .presence_test_set_counters(&cogent, Some(u64::MAX), None)
            .unwrap();
        assert!(matches!(
            store.presence_set(
                &"aa".repeat(16),
                &json!({"cogent": cogent, "base": u64::MAX, "add": [worker], "remove": []}),
                &owner,
                None
            ),
            Err(Error::Full)
        ));

        // Fill hold + trigger early check-in at t=0, then fill to cap at t=1 (rate-limited),
        // then set dropped=u64::MAX -> overflow refuses admission!
        let sample = |ms| MonotonicSample {
            epoch: "e1".into(),
            ms,
        };
        let msg = |seq: u64| {
            json!({
                "id": format!("{seq:032x}"),
                "sender": worker,
                "event": {
                    "source": worker,
                    "kind": "test.report",
                    "seq": seq,
                    "logical_time": seq,
                    "payload": {},
                    "correlation_id": format!("{seq:032x}")
                }
            })
        };
        assert_eq!(
            store
                .presence_route_message(
                    &cogent,
                    &worker,
                    &att,
                    msg(0),
                    |_| Some(status()),
                    Some(&sample(0))
                )
                .unwrap(),
            MessageRouteOutcome::Held
        );
        assert!(matches!(
            store
                .presence_route_message(
                    &cogent,
                    &worker,
                    &att,
                    msg(1),
                    |_| Some(status()),
                    Some(&sample(0))
                )
                .unwrap(),
            MessageRouteOutcome::CheckInQueued(_)
        ));
        assert_eq!(
            store
                .presence_route_message(
                    &cogent,
                    &worker,
                    &att,
                    msg(2),
                    |_| Some(status()),
                    Some(&sample(1))
                )
                .unwrap(),
            MessageRouteOutcome::Held
        );
        assert_eq!(
            store
                .presence_route_message(
                    &cogent,
                    &worker,
                    &att,
                    msg(3),
                    |_| Some(status()),
                    Some(&sample(1))
                )
                .unwrap(),
            MessageRouteOutcome::Held
        );
        store
            .presence_test_set_counters(&cogent, None, Some((&worker, u64::MAX)))
            .unwrap();
        assert!(matches!(
            store.presence_route_message(
                &cogent,
                &worker,
                &att,
                msg(4),
                |_| Some(status()),
                Some(&sample(2))
            ),
            Err(Error::Full)
        ));
        assert_eq!(
            store.presence_hold_counts(&cogent, &worker).unwrap(),
            (2, u64::MAX)
        );
    }
}
