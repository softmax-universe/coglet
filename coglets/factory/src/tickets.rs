//! Private, trusted-local Factory work protocol, NOT the draft ticket wire API.
//! The embedding authenticates the source before delivering these events. A
//! ticket is descriptive work custody, never a patch/approval/signing authority.
//! All state and replies commit with the enclosing guest DB/journal step.
use super::{Object, Repository};
use coglet_guest_rust::{Context, Host, HostError, database::DbHost};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, HostError>;
const MAX_JSON: usize = 16_384;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub target: String,
    pub base: String,
    pub goal: String,
    /// Absolute logical deadline, fixed at original admission; no renewal.
    pub expires_at: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub candidate: String,
    /// Exact native reports and final proposal are retained by the host; these
    /// pins identify their bytes, not evidence of a passing trial by themselves.
    pub proposal_sha256: String,
    pub reports_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Submit { request: Request },
    Building {},
    Trial {},
    Done { completion: Completion },
    Failed { reason: String },
    Result {},
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    /// Must be the authenticated Optimizer source selected by the embedding.
    pub owner: String,
    pub ticket: String,
    pub command: Command,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub owner: String,
    pub request: Request,
    pub state: String,
    pub completion: Option<Completion>,
    pub failure: Option<String>,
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
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn text(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}
fn key(owner: &str, ticket: &str) -> String {
    let raw = serde_json::to_vec(&(owner, ticket)).expect("string tuple");
    format!("factory-ticket-{:x}", Sha256::digest(raw))
}
/// Native embedding and guest use the identical reducer. The caller must commit
/// the host transaction before treating its return as a receipt/result.
pub fn apply<H: DbHost>(repo: &mut Repository<'_, H>, e: &Envelope, now: u64) -> Result<Record> {
    if !text(&e.owner) || !hex(&e.ticket, 32) || now > i64::MAX as u64 {
        return Err(bad());
    }
    let id = key(&e.owner, &e.ticket);
    let old = repo.get_object(&id).map_err(db)?;
    let mut record = match &old {
        Some(o) if o.object_type == "factory_ticket" => {
            let r: Record = serde_json::from_str(&o.data_json).map_err(|_| bad())?;
            if r.owner != e.owner || r.state != o.status || now < o.updated_at {
                return Err(bad());
            }
            r
        }
        Some(_) => return Err(bad()),
        None => {
            let Command::Submit { request } = &e.command else {
                return Err(bad());
            };
            if !request.target.starts_with("coglet:")
                || !hex(&request.target[7..], 64)
                || !hex(&request.base, 64)
                || !text(&request.goal)
                || request.expires_at <= now
                || request.expires_at > i64::MAX as u64
            {
                return Err(bad());
            }
            Record {
                owner: e.owner.clone(),
                request: request.clone(),
                state: "queued".into(),
                completion: None,
                failure: None,
            }
        }
    };
    match &e.command {
        Command::Result {} => return Ok(record),
        Command::Submit { request } => {
            if record.request != *request {
                return Err(HostError::Conflict);
            }
            if old.is_some() {
                return Ok(record);
            }
        }
        command => {
            if record.state == "done" || record.state == "failed" {
                return Err(HostError::Conflict);
            }
            // Expiry is a terminal failure, never a renewed build or a done result.
            if now >= record.request.expires_at {
                record.state = "failed".into();
                record.failure = Some("deadline_exceeded".into());
            } else {
                match command {
                    Command::Building {} if record.state == "queued" => {
                        record.state = "building".into()
                    }
                    Command::Trial {} if record.state == "building" => {
                        record.state = "gate_running".into()
                    }
                    Command::Done { completion } if record.state == "gate_running" => {
                        if !hex(&completion.candidate, 64)
                            || !hex(&completion.proposal_sha256, 64)
                            || !hex(&completion.reports_sha256, 64)
                        {
                            return Err(bad());
                        }
                        record.completion = Some(completion.clone());
                        record.state = "done".into();
                    }
                    Command::Failed { reason } if text(reason) => {
                        record.state = "failed".into();
                        record.failure = Some(reason.clone());
                    }
                    _ => return Err(HostError::Conflict),
                }
            }
        }
    }
    let data_json = serde_json::to_string(&record).map_err(|_| bad())?;
    if data_json.len() > MAX_JSON {
        return Err(bad());
    }
    let object = Object {
        id,
        object_type: "factory_ticket".into(),
        status: record.state.clone(),
        data_json,
        version: old.as_ref().map_or(1, |o| o.version),
        created_at: old.as_ref().map_or(now, |o| o.created_at),
        updated_at: now,
    };
    if old.is_some() {
        repo.update_object(&object)
    } else {
        repo.create_object(&object)
    }
    .map_err(db)?;
    Ok(record)
}

pub fn handle<H: Host + DbHost>(
    context: &mut Context<'_, H>,
    event: &coglet_guest_rust::Event,
) -> Result<()> {
    if event.kind != "factory.ticket" {
        return Ok(());
    }
    // No caller-supplied logical clock or owner alias. The authenticated immutable
    // inbox source is the local Optimizer selected by protected embedding policy.
    let raw = serde_json::to_string(&event.payload).map_err(|_| bad())?;
    if raw.len() > MAX_JSON {
        return Err(bad());
    }
    let envelope: Envelope = serde_json::from_str(&raw).map_err(|_| bad())?;
    if envelope.owner != event.source {
        return Err(bad());
    }
    let now = context.logical_time;
    let mut repo = Repository {
        client: context.database(),
    };
    let policy = repo
        .get_object("factory-ticket-authority")
        .map_err(db)?
        .ok_or_else(bad)?;
    let sources: Vec<String> = serde_json::from_str(&policy.data_json).map_err(|_| bad())?;
    if policy.object_type != "policy"
        || policy.status != "active"
        || !sources.contains(&event.source)
    {
        return Err(bad());
    }
    let receipt_id = format!(
        "factory-ticket-event-{:x}",
        Sha256::digest(serde_json::to_vec(&(&event.source, event.seq)).map_err(|_| bad())?)
    );
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(event).map_err(|_| bad())?)
    );
    let record = if let Some(previous) = repo.get_object(&receipt_id).map_err(db)? {
        let (saved_digest, record): (String, Record) =
            serde_json::from_str(&previous.data_json).map_err(|_| bad())?;
        if previous.object_type != "factory_ticket_receipt" || saved_digest != digest {
            return Err(HostError::Conflict);
        }
        record
    } else {
        let record = apply(&mut repo, &envelope, now)?;
        repo.create_object(&Object {
            id: receipt_id,
            object_type: "factory_ticket_receipt".into(),
            status: "processed".into(),
            data_json: serde_json::to_string(&(digest, &record)).map_err(|_| bad())?,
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
        message: "factory.ticket".into(),
        fields: [
            ("ticket".into(), coglet_types::Value::Text(envelope.ticket)),
            ("record".into(), coglet_types::Value::Text(serialized)),
        ]
        .into(),
    })
}
