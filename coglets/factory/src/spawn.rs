//! Deterministic Factory coglet-spawn workflow (ADR-0054 slice 2).
//!
//! Guest Wasm never mints keys, holds signing authority, or contacts `coglet-hub`
//! / `cogletd`. Authenticated requesters submit spawn requests through
//! `runtime.inbox`; once code is attached, Factory atomically enqueues an inert
//! `factory.spawn_proposal` outbox row for the trusted host `SpawnProvisioner`
//! to compile, gate, register, provision, install, and start, then records the
//! authenticated terminal `factory.spawn_result` delivered back via inbox.
use super::{Object, Repository, SemanticEvent};
use coglet_guest_rust::{Context, Host, HostError, database::DbHost};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, HostError>;

pub const AUTHORITY_ID: &str = "factory-spawn-authority";
pub const OUTBOX_KIND: &str = "factory.spawn_proposal";
pub const EVENT_SUBMIT: &str = "factory.spawn_coglet";
pub const EVENT_CODE: &str = "factory.spawn_code";
pub const EVENT_RESULT: &str = "factory.spawn_result";

const MAX_WAT: usize = 16 * 1024;
const MAX_EVENT_PAYLOAD: usize = 24 * 1024;
/// Matches `coglet-db`'s 4,096-byte `db-statement` `Cell::Text` bound.
const MAX_DB_TEXT: usize = 4096;
const MAX_MEMORY_PAGES: u32 = 65_536;
const MAX_POLICY_SOURCES: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnAuthority {
    pub requesters: Vec<String>,
    pub provisioners: Vec<String>,
    pub max_operations: usize,
    pub max_resources: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnBudgets {
    pub compute: u64,
    pub memory_pages: u32,
    pub wall_time_us: u64,
    pub max_events: u32,
    pub host_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnRequest {
    pub ticket: String,
    pub device: String,
    pub name: String,
    pub goal: String,
    pub operations: Vec<String>,
    pub resources: Vec<String>,
    pub methods: Vec<String>,
    pub budgets: SpawnBudgets,
    /// Absolute logical deadline, fixed at admission; no renewal.
    pub expires_at: u64,
    /// Optional inline WAT source; if omitted, attached later via `factory.spawn_code`.
    #[serde(default)]
    pub source_wat: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnCode {
    pub owner: String,
    pub ticket: String,
    pub source_wat: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnResult {
    pub owner: String,
    pub ticket: String,
    /// Terminal status: `"running"` or `"failed"`.
    pub status: String,
    #[serde(default)]
    pub coglet_id: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnSpec {
    pub ticket: String,
    pub device: String,
    pub name: String,
    pub goal: String,
    pub operations: Vec<String>,
    pub resources: Vec<String>,
    pub methods: Vec<String>,
    pub budgets: SpawnBudgets,
    /// Absolute logical deadline, fixed at admission; no renewal.
    pub expires_at: u64,
}

impl SpawnRequest {
    fn to_spec(&self) -> SpawnSpec {
        SpawnSpec {
            ticket: self.ticket.clone(),
            device: self.device.clone(),
            name: self.name.clone(),
            goal: self.goal.clone(),
            operations: self.operations.clone(),
            resources: self.resources.clone(),
            methods: self.methods.clone(),
            budgets: self.budgets.clone(),
            expires_at: self.expires_at,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnRecord {
    pub owner: String,
    pub spec: SpawnSpec,
    /// SHA-256 hex digest of attached WAT; raw WAT flows only via `outbox`.
    pub source_wat_sha256: Option<String>,
    /// Lifecycle state: `"queued"`, `"proposed"`, `"running"`, or `"failed"`.
    pub state: String,
    pub coglet_id: Option<String>,
    pub revision: Option<String>,
    pub failure: Option<String>,
}

/// Inert outbox payload consumed by the trusted host `SpawnProvisioner`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnProposal {
    pub owner: String,
    pub ticket: String,
    pub device: String,
    pub name: String,
    pub goal: String,
    pub source_wat: String,
    pub operations: Vec<String>,
    pub resources: Vec<String>,
    pub methods: Vec<String>,
    pub budgets: SpawnBudgets,
    pub expires_at: u64,
}

pub fn protected(id: &str, object_type: &str) -> bool {
    id == AUTHORITY_ID || object_type.starts_with("factory_spawn")
}

fn bad() -> HostError {
    HostError::InvalidArgument
}

fn db(e: coglet_guest_rust::database::DbError) -> HostError {
    match e {
        coglet_guest_rust::database::DbError::Host(e) => e,
        _ => bad(),
    }
}

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn is_cap_name(s: &str) -> bool {
    coglet_types::validate("capability-name", &coglet_types::Value::Text(s.to_owned())).is_ok()
}

fn is_hub_method(s: &str) -> bool {
    coglet_types::validate("hub-method", &coglet_types::Value::Text(s.to_owned())).is_ok()
}

fn wat_sha256(wat: &str) -> String {
    format!("{:x}", Sha256::digest(wat.as_bytes()))
}

fn forbidden_method(m: &str) -> bool {
    matches!(
        m,
        "hub.enroll" | "hub.provision" | "hub.realtime_token" | "hub.health"
    )
}

pub fn object_key(owner: &str, ticket: &str) -> String {
    let raw = serde_json::to_vec(&(owner, ticket)).expect("tuple");
    format!("factory-spawn-{:x}", Sha256::digest(raw))
}

pub fn proposal_intent_id(owner: &str, ticket: &str) -> String {
    let raw = serde_json::to_vec(&("factory-spawn-proposal", owner, ticket)).expect("tuple");
    format!("{:x}", Sha256::digest(raw))[..32].to_owned()
}

fn load_authority<H: DbHost>(repo: &mut Repository<'_, H>) -> Result<SpawnAuthority> {
    let obj = repo.get_object(AUTHORITY_ID).map_err(db)?.ok_or_else(bad)?;
    if obj.object_type != "policy" || obj.status != "active" {
        return Err(bad());
    }
    let auth: SpawnAuthority = serde_json::from_str(&obj.data_json).map_err(|_| bad())?;
    if auth.requesters.len() > MAX_POLICY_SOURCES
        || auth.provisioners.len() > MAX_POLICY_SOURCES
        || auth.max_operations > 64
        || auth.max_resources > 32
    {
        return Err(bad());
    }
    Ok(auth)
}

fn check_unique_caps(list: &[String], max: usize) -> Result<()> {
    if list.len() > max {
        return Err(bad());
    }
    let mut seen = BTreeSet::new();
    for item in list {
        if !is_cap_name(item) || !seen.insert(item.as_str()) {
            return Err(bad());
        }
    }
    Ok(())
}

fn check_wat(wat: &str) -> Result<()> {
    if wat.trim().is_empty() || wat.len() > MAX_WAT {
        return Err(bad());
    }
    Ok(())
}

fn enqueue_proposal<H: DbHost>(
    repo: &mut Repository<'_, H>,
    record: &SpawnRecord,
    wat: &str,
) -> Result<()> {
    let proposal = SpawnProposal {
        owner: record.owner.clone(),
        ticket: record.spec.ticket.clone(),
        device: record.spec.device.clone(),
        name: record.spec.name.clone(),
        goal: record.spec.goal.clone(),
        source_wat: wat.to_owned(),
        operations: record.spec.operations.clone(),
        resources: record.spec.resources.clone(),
        methods: record.spec.methods.clone(),
        budgets: record.spec.budgets.clone(),
        expires_at: record.spec.expires_at,
    };
    let proposal_json = serde_json::to_string(&proposal).map_err(|_| bad())?;
    let intent = proposal_intent_id(&record.owner, &record.spec.ticket);
    repo.enqueue_outbox(&coglet_types::DatabaseDbEnqueue {
        operation: "enqueue".into(),
        intent_id: intent.clone(),
        idempotency_key: intent.clone(),
        kind: OUTBOX_KIND.into(),
        correlation_id: record.spec.ticket.clone(),
        payload: [
            (
                "proposal_json".into(),
                coglet_types::Value::Text(proposal_json),
            ),
            (
                "owner".into(),
                coglet_types::Value::Text(record.owner.clone()),
            ),
            (
                "ticket".into(),
                coglet_types::Value::Text(record.spec.ticket.clone()),
            ),
        ]
        .into(),
    })
    .map_err(db)?;
    Ok(())
}

fn save_record<H: DbHost>(
    repo: &mut Repository<'_, H>,
    id: String,
    old: Option<&Object>,
    record: &SpawnRecord,
    now: u64,
) -> Result<()> {
    let data_json = serde_json::to_string(record).map_err(|_| bad())?;
    if data_json.len() > MAX_DB_TEXT {
        return Err(bad());
    }
    let object = Object {
        id,
        object_type: "factory_spawn".into(),
        status: record.state.clone(),
        data_json,
        version: old.map_or(1, |o| o.version),
        created_at: old.map_or(now, |o| o.created_at),
        updated_at: now,
    };
    if old.is_some() {
        repo.update_object(&object)
    } else {
        repo.create_object(&object)
    }
    .map_err(db)?;
    Ok(())
}

fn append_terminal_event<H: DbHost>(
    repo: &mut Repository<'_, H>,
    object_id: String,
    record: &SpawnRecord,
    now: u64,
) -> Result<()> {
    let payload_json = serde_json::to_string(record).map_err(|_| bad())?;
    if payload_json.len() > MAX_DB_TEXT {
        return Err(bad());
    }
    let event_id = format!(
        "factory-spawn-ev-{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&record.owner, &record.spec.ticket, &record.state))
                .expect("tuple")
        )
    );
    repo.append_event(&SemanticEvent {
        id: event_id,
        object_id: Some(object_id),
        event_type: format!("factory.spawn.{}", record.state),
        payload_json,
        created_at: now,
    })
    .map_err(db)?;
    Ok(())
}

/// Submit a new coglet-spawn ticket from an authorized requester (`owner`).
/// If `request.source_wat` is already present, transitions immediately to
/// `"proposed"` and enqueues the durable `factory.spawn_proposal` outbox row.
pub fn apply_submit<H: DbHost>(
    repo: &mut Repository<'_, H>,
    owner: &str,
    request: &SpawnRequest,
    now: u64,
) -> Result<SpawnRecord> {
    let auth = load_authority(repo)?;
    if !auth.requesters.iter().any(|s| s == owner)
        || !is_text(owner, 256)
        || !is_hex(&request.ticket, 32)
        || !is_hex(&request.device, 64)
        || !is_slug(&request.name)
        || !is_text(&request.goal, 1024)
        || request.budgets.compute == 0
        || request.budgets.memory_pages == 0
        || request.budgets.memory_pages > MAX_MEMORY_PAGES
        || request.budgets.wall_time_us == 0
        || request.budgets.max_events == 0
        || request.budgets.host_bytes == 0
        || now > i64::MAX as u64
    {
        return Err(bad());
    }
    check_unique_caps(&request.operations, auth.max_operations)?;
    check_unique_caps(&request.resources, auth.max_resources)?;
    if request.methods.is_empty() || request.methods.len() > 17 {
        return Err(bad());
    }
    let mut seen_methods = BTreeSet::new();
    for m in &request.methods {
        if !is_hub_method(m) || forbidden_method(m) || !seen_methods.insert(m.as_str()) {
            return Err(bad());
        }
    }
    let wat_hash = match &request.source_wat {
        Some(wat) => {
            check_wat(wat)?;
            Some(wat_sha256(wat))
        }
        None => None,
    };
    let spec = request.to_spec();
    let id = object_key(owner, &request.ticket);
    if let Some(old) = repo.get_object(&id).map_err(db)? {
        if old.object_type != "factory_spawn" {
            return Err(bad());
        }
        let existing: SpawnRecord = serde_json::from_str(&old.data_json).map_err(|_| bad())?;
        if existing.owner == owner
            && existing.spec == spec
            && existing.source_wat_sha256 == wat_hash
        {
            return Ok(existing);
        }
        return Err(HostError::Conflict);
    }
    if request.expires_at <= now || request.expires_at > i64::MAX as u64 {
        return Err(bad());
    }
    let state = if wat_hash.is_some() {
        "proposed".to_owned()
    } else {
        "queued".to_owned()
    };
    let record = SpawnRecord {
        owner: owner.to_owned(),
        spec,
        source_wat_sha256: wat_hash,
        state,
        coglet_id: None,
        revision: None,
        failure: None,
    };
    save_record(repo, id, None, &record, now)?;
    if let Some(wat) = &request.source_wat {
        enqueue_proposal(repo, &record, wat)?;
    }
    Ok(record)
}

/// Attach generated WAT code to a `"queued"` spawn ticket and atomically
/// enqueue the `factory.spawn_proposal` outbox row for the host provisioner.
pub fn apply_code<H: DbHost>(
    repo: &mut Repository<'_, H>,
    sender: &str,
    code: &SpawnCode,
    now: u64,
) -> Result<SpawnRecord> {
    let auth = load_authority(repo)?;
    let authorized_owner = sender == code.owner && auth.requesters.iter().any(|s| s == sender);
    let authorized_provisioner = auth.provisioners.iter().any(|s| s == sender);
    if (!authorized_owner && !authorized_provisioner)
        || !is_text(&code.owner, 256)
        || !is_hex(&code.ticket, 32)
        || now > i64::MAX as u64
    {
        return Err(bad());
    }
    check_wat(&code.source_wat)?;
    let wat_hash = wat_sha256(&code.source_wat);
    let id = object_key(&code.owner, &code.ticket);
    let old = repo.get_object(&id).map_err(db)?.ok_or_else(bad)?;
    if old.object_type != "factory_spawn" || now < old.updated_at {
        return Err(bad());
    }
    let mut record: SpawnRecord = serde_json::from_str(&old.data_json).map_err(|_| bad())?;
    if record.owner != code.owner || record.state != old.status {
        return Err(bad());
    }
    if record.state == "proposed" && record.source_wat_sha256.as_deref() == Some(wat_hash.as_str())
    {
        return Ok(record);
    }
    if record.state != "queued" {
        return Err(HostError::Conflict);
    }
    if now >= record.spec.expires_at {
        record.state = "failed".into();
        record.failure = Some("deadline_exceeded".into());
        save_record(repo, id.clone(), Some(&old), &record, now)?;
        append_terminal_event(repo, id, &record, now)?;
        return Ok(record);
    }
    record.source_wat_sha256 = Some(wat_hash);
    record.state = "proposed".into();
    save_record(repo, id, Some(&old), &record, now)?;
    enqueue_proposal(repo, &record, &code.source_wat)?;
    Ok(record)
}

/// Record the terminal outcome reported by an authorized host `SpawnProvisioner`.
pub fn apply_result<H: DbHost>(
    repo: &mut Repository<'_, H>,
    sender: &str,
    result: &SpawnResult,
    now: u64,
) -> Result<SpawnRecord> {
    let auth = load_authority(repo)?;
    if !auth.provisioners.iter().any(|s| s == sender)
        || !is_text(&result.owner, 256)
        || !is_hex(&result.ticket, 32)
        || now > i64::MAX as u64
    {
        return Err(bad());
    }
    let id = object_key(&result.owner, &result.ticket);
    let old = repo.get_object(&id).map_err(db)?.ok_or_else(bad)?;
    if old.object_type != "factory_spawn" || now < old.updated_at {
        return Err(bad());
    }
    let mut record: SpawnRecord = serde_json::from_str(&old.data_json).map_err(|_| bad())?;
    if record.owner != result.owner || record.state != old.status {
        return Err(bad());
    }
    if matches!(record.state.as_str(), "running" | "failed") {
        if record.state == result.status
            && record.coglet_id == result.coglet_id
            && record.revision == result.revision
            && record.failure == result.reason
        {
            return Ok(record);
        }
        return Err(HostError::Conflict);
    }
    if record.state != "proposed" {
        return Err(HostError::Conflict);
    }
    match result.status.as_str() {
        "running" => {
            let coglet_id = result.coglet_id.as_deref().ok_or_else(bad)?;
            let revision = result.revision.as_deref().ok_or_else(bad)?;
            if !coglet_id.starts_with("coglet:")
                || !is_hex(&coglet_id[7..], 64)
                || !is_hex(revision, 64)
                || result.reason.is_some()
            {
                return Err(bad());
            }
            record.state = "running".into();
            record.coglet_id = Some(coglet_id.to_owned());
            record.revision = Some(revision.to_owned());
            record.failure = None;
        }
        "failed" => {
            let reason = result.reason.as_deref().ok_or_else(bad)?;
            if !is_text(reason, 1024) || result.coglet_id.is_some() || result.revision.is_some() {
                return Err(bad());
            }
            record.state = "failed".into();
            record.coglet_id = None;
            record.revision = None;
            record.failure = Some(reason.to_owned());
        }
        _ => return Err(bad()),
    }
    save_record(repo, id.clone(), Some(&old), &record, now)?;
    append_terminal_event(repo, id, &record, now)?;
    Ok(record)
}

/// Handle `factory.spawn_coglet`, `factory.spawn_code`, or `factory.spawn_result`
/// delivered through `runtime.inbox`, with `(source, seq)` replay deduplication.
pub fn handle<H: Host + DbHost>(
    context: &mut Context<'_, H>,
    event: &coglet_guest_rust::Event,
) -> Result<()> {
    if !matches!(
        event.kind.as_str(),
        EVENT_SUBMIT | EVENT_CODE | EVENT_RESULT
    ) {
        return Ok(());
    }
    let raw = serde_json::to_string(&event.payload).map_err(|_| bad())?;
    if raw.len() > MAX_EVENT_PAYLOAD {
        return Err(bad());
    }
    let now = context.logical_time;
    let mut repo = Repository {
        client: context.database(),
    };
    // Validate active authority before reading or replaying any cached receipt.
    let auth = load_authority(&mut repo)?;
    let permitted = match event.kind.as_str() {
        EVENT_SUBMIT => auth.requesters.iter().any(|s| s == &event.source),
        EVENT_CODE => {
            auth.requesters.iter().any(|s| s == &event.source)
                || auth.provisioners.iter().any(|s| s == &event.source)
        }
        EVENT_RESULT => auth.provisioners.iter().any(|s| s == &event.source),
        _ => false,
    };
    if !permitted {
        return Err(bad());
    }
    let receipt_id = format!(
        "factory-spawn-event-{:x}",
        Sha256::digest(serde_json::to_vec(&(&event.source, event.seq)).map_err(|_| bad())?)
    );
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(event).map_err(|_| bad())?)
    );
    let record = if let Some(previous) = repo.get_object(&receipt_id).map_err(db)? {
        let (saved_digest, record): (String, SpawnRecord) =
            serde_json::from_str(&previous.data_json).map_err(|_| bad())?;
        if previous.object_type != "factory_spawn_receipt" || saved_digest != digest {
            return Err(HostError::Conflict);
        }
        record
    } else {
        let record = match event.kind.as_str() {
            EVENT_SUBMIT => {
                let req: SpawnRequest = serde_json::from_str(&raw).map_err(|_| bad())?;
                apply_submit(&mut repo, &event.source, &req, now)?
            }
            EVENT_CODE => {
                let code: SpawnCode = serde_json::from_str(&raw).map_err(|_| bad())?;
                apply_code(&mut repo, &event.source, &code, now)?
            }
            EVENT_RESULT => {
                let res: SpawnResult = serde_json::from_str(&raw).map_err(|_| bad())?;
                apply_result(&mut repo, &event.source, &res, now)?
            }
            _ => unreachable!(),
        };
        let receipt_json = serde_json::to_string(&(digest, &record)).map_err(|_| bad())?;
        if receipt_json.len() > MAX_DB_TEXT {
            return Err(bad());
        }
        repo.create_object(&Object {
            id: receipt_id,
            object_type: "factory_spawn_receipt".into(),
            status: "processed".into(),
            data_json: receipt_json,
            version: 1,
            created_at: now,
            updated_at: now,
        })
        .map_err(db)?;
        record
    };
    let serialized = serde_json::to_string(&record).map_err(|_| bad())?;
    context.log(&coglet_guest_rust::LogEntry {
        level: "info".into(),
        message: event.kind.clone(),
        fields: [
            (
                "ticket".into(),
                coglet_types::Value::Text(record.spec.ticket),
            ),
            ("state".into(), coglet_types::Value::Text(record.state)),
            ("record".into(), coglet_types::Value::Text(serialized)),
        ]
        .into(),
    })
}
