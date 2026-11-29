//! Original-operation patch custody in Authority's SQL writer domain.
//! Admission is queued, not a code CAS. Preinstall completion atomically retains
//! verified files, watermark and terminal receipt; it never creates live state.
//! Installed effects belong to the runtime WAL; SQL mirrors their original receipt.
use super::{Authority, AuthorityError, Scope, delegation};
use crate::manage_patch::{Candidate, Patch, PatchError};
use iroh::EndpointId;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

mod cancellation;
mod custody;

pub(super) fn initialize(db: &mut Connection) -> Result<()> {
    custody::initialize(db)
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("conflict")]
    Conflict,
    #[error(transparent)]
    Authority(#[from] AuthorityError),
    #[error(transparent)]
    Patch(#[from] PatchError),
    #[error("patch storage unavailable or corrupt")]
    Storage,
}
impl From<rusqlite::Error> for StoreError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
type Result<T> = std::result::Result<T, StoreError>;

/// Trusted receiver pins. Scope is always recovered from the original request.
pub struct PatchPins {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub grant_generation: u64,
    pub delegation_generation: u64,
}
#[derive(Clone)]
pub struct PatchOperation {
    peer: EndpointId,
    request: Value,
    id: String,
    target: String,
    scope: Scope,
    digest: String,
}
impl PatchOperation {
    pub fn new(peer: EndpointId, request: &Value) -> Result<Self> {
        if !valid("hub-request", request) || request["method"] != "manage.patch" {
            return Err(AuthorityError::InvalidArgument.into());
        }
        let intent = json!({"method":request["method"],"params":request["params"],"context":request["context"]});
        let digest = hex::encode(Sha256::digest(
            crate::wire::encode(&intent).map_err(|_| StoreError::Storage)?,
        ));
        Ok(Self {
            peer,
            request: request.clone(),
            id: request["correlation_id"]
                .as_str()
                .ok_or(StoreError::Conflict)?
                .into(),
            target: request["target"]
                .as_str()
                .ok_or(StoreError::Conflict)?
                .into(),
            scope: Scope {
                actor: request["context"]["actor"]
                    .as_str()
                    .ok_or(StoreError::Conflict)?
                    .into(),
                ticket: request["context"]["ticket"].as_str().map(str::to_owned),
            },
            digest,
        })
    }
    pub fn intent(&self) -> &str {
        &self.digest
    }
    pub fn request(&self) -> &Value {
        &self.request
    }
}
#[derive(Clone)]
pub struct PatchStore {
    authority: Authority,
}
impl PatchStore {
    pub fn new(authority: Authority) -> Result<Self> {
        {
            let mut state = authority.0.lock().map_err(|_| StoreError::Storage)?;
            initialize(&mut state.db)?;
        }
        Ok(Self { authority })
    }
    /// Pre-credit/per-chunk authorization. Not a lease or durable admission.
    pub fn precheck(
        &self,
        op: &PatchOperation,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        Patch::check_size(
            op.request["params"]["size"]
                .as_u64()
                .ok_or(StoreError::Conflict)?,
        )?;
        let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        authorize(&state.db, op, pins, &clock)?;
        Ok(())
    }
    /// Retain signed bytes and original authority, with no candidate/live CAS.
    /// `fence` checks lifecycle/WAL ID collision and fences next-step pinning.
    /// It runs under the SQL writer guard and MUST NOT reenter Authority.
    pub fn admit(
        &self,
        op: &PatchOperation,
        patch: &Patch,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        fence: impl FnOnce() -> std::result::Result<(), String>,
    ) -> Result<Value> {
        self.admit_guarded(op, patch, pins, clock, fence, || Ok(()))
    }
    /// As `admit`, with a request-liveness gate AFTER final authority sampling
    /// and again immediately before commit. A dropped RPC cannot cancel blocking
    /// work, so production receivers check their monotonic admission deadline
    /// here. This gate must not reenter Authority or mutate the runtime WAL.
    pub fn admit_guarded(
        &self,
        op: &PatchOperation,
        patch: &Patch,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        fence: impl FnOnce() -> std::result::Result<(), String>,
        before_commit: impl Fn() -> std::result::Result<(), String>,
    ) -> Result<Value> {
        let bytes = crate::wire::encode(patch.value()).map_err(|_| StoreError::Storage)?;
        if op.request["params"]["size"].as_u64() != Some(bytes.len() as u64)
            || op.request["params"]["sha256"] != hex::encode(Sha256::digest(&bytes))
        {
            return Err(AuthorityError::InvalidArgument.into());
        }
        patch.verify(&pins.hub.to_string(), &op.target)?;
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = authorize(&tx, op, pins, &clock)?;
        if let Some(row) = lookup(&tx, op)? {
            if row.pins != (pins.grant_generation, pins.delegation_generation) {
                return Err(AuthorityError::PermissionDenied.into());
            }
            return Ok(row.receipt);
        }
        if super::runtime_boundary::operation_collision(&tx, op.peer, &op.id, &op.target)
            .map_err(|_| StoreError::Storage)?
        {
            return Err(StoreError::Conflict);
        }
        fence().map_err(|error| match error.as_str() {
            "unavailable" => StoreError::Storage,
            _ => StoreError::Conflict,
        })?;
        if authorize(&tx, op, pins, &clock)? < now {
            return Err(AuthorityError::PermissionDenied.into());
        }
        before_commit().map_err(|_| StoreError::Storage)?;
        let receipt = json!({"operation_id":op.id,"state":"queued","step":null,"error":null});
        tx.execute("INSERT INTO proto_patch_operations(peer,operation_id,target,digest,request,patch,grant_generation,delegation_generation,device,receipt) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![op.peer.to_string(),op.id,op.target,op.digest,serialize(&op.request)?,bytes,pins.grant_generation.to_string(),pins.delegation_generation.to_string(),pins.device.to_string(),serialize(&receipt)?])?;
        before_commit().map_err(|_| StoreError::Storage)?;
        tx.commit()?;
        Ok(receipt)
    }
    /// Internal recovery inventory, ordered by stable cursor even when an older
    /// page cannot currently apply. Start at zero; resume after the last row ID.
    /// No remote disclosure/grant is conveyed.
    pub fn pending(&self, hub: EndpointId, target: &str, after: i64) -> Result<Vec<(i64, Value)>> {
        let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let mut query = state.db.prepare("SELECT rowid,request FROM proto_patch_operations WHERE peer=?1 AND target=?2 AND rowid>?3 AND json_extract(receipt,'$.state')='queued' ORDER BY rowid LIMIT 128")?;
        query
            .query_map(params![hub.to_string(), target, after], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .map(|r| {
                let (cursor, request) = r?;
                Ok((cursor, parse(&request)?))
            })
            .collect()
    }
    /// Internal original-intent lookup, not a wire receipt handler. A wire
    /// handler must also authorize hub.receipt. Foreign scopes return no record.
    pub fn receipt(
        &self,
        op: &PatchOperation,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Option<Value>> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let original: Option<String> = tx.query_row("SELECT request FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3",params![op.peer.to_string(),op.id,op.target],|r|r.get(0)).optional()?;
        let Some(original) = original else {
            return Ok(None);
        };
        if parse(&original)?["context"] != op.request["context"] {
            return Ok(None);
        }
        let Some(row) = lookup(&tx, op)? else {
            return Ok(None);
        };
        let pins = PatchPins {
            hub: op.peer,
            device: row.device,
            grant_generation: row.pins.0,
            delegation_generation: row.pins.1,
        };
        let now = authorize(&tx, op, &pins, &clock)?;
        if authorize(&tx, op, &pins, &clock)? < now {
            return Err(AuthorityError::PermissionDenied.into());
        }
        Ok(Some(row.receipt))
    }
    /// Scoped receipt discovery by original ID. No request parameters are
    /// reconstructed from the poller; signed operation intent remains immutable.
    /// A production wire caller must independently authorize hub.receipt too.
    pub fn receipt_for_scope(
        &self,
        peer: EndpointId,
        target: &str,
        id: &str,
        scope: &Scope,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Option<Value>> {
        let request: Option<String> = {
            let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
            state.db.query_row("SELECT request FROM proto_patch_operations WHERE peer=?1 AND target=?2 AND operation_id=?3", params![peer.to_string(), target, id], |r| r.get(0)).optional()?
        };
        let Some(request) = request else {
            return Ok(None);
        };
        let op = PatchOperation::new(peer, &parse(&request)?)?;
        if op.scope.actor != scope.actor || op.scope.ticket != scope.ticket {
            return Ok(None);
        }
        self.receipt(&op, clock)
    }
    /// `absent` proves no installed runtime under the Authority writer guard.
    /// It MUST NOT reenter Authority. Install must share that writer domain.
    /// The mandatory verifier enforces real ABI/module/manifest/provenance policy;
    /// callback presence or success in a synthetic unit test is not qualification.
    pub fn complete_preinstall(
        &self,
        op: &PatchOperation,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        absent: impl FnOnce() -> std::result::Result<bool, String>,
        verify: impl FnOnce(&BTreeMap<String, String>) -> std::result::Result<(), PatchError>,
    ) -> Result<Value> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = lookup(&tx, op)?.ok_or(StoreError::Conflict)?;
        if row.receipt["state"] != "queued" {
            // Reconciliation never changes a terminal receipt, but returning it
            // to a caller still requires the original live authority/pins.
            authorize(&tx, op, pins, &clock)?;
            if row.pins != (pins.grant_generation, pins.delegation_generation)
                || row.device != pins.device
            {
                return Err(AuthorityError::PermissionDenied.into());
            }
            return Ok(row.receipt);
        }
        let now = clock().ok_or(StoreError::Storage)?;
        // Installed or uncertain WAL custody must never be terminalized here.
        if !absent().map_err(|_| StoreError::Storage)? {
            return Err(StoreError::Conflict);
        }
        let patch = Patch::decode(&row.patch)?;
        patch.verify(&op.peer.to_string(), &op.target)?;
        let authorized = |sample| -> Result<bool> {
            if row.pins != (pins.grant_generation, pins.delegation_generation)
                || row.device != pins.device
            {
                return Ok(false);
            }
            match authorize(&tx, op, pins, &|| Some(sample)) {
                Ok(_) => Ok(true),
                Err(StoreError::Authority(
                    AuthorityError::PermissionDenied | AuthorityError::Unauthenticated,
                )) => Ok(false),
                Err(error) => Err(error),
            }
        };
        let fresh = clock().ok_or(StoreError::Storage)?;
        if fresh < now {
            return Err(StoreError::Storage);
        }
        let denied = |sample| -> Result<Value> {
            let receipt = json!({"operation_id":op.id,"state":"failed","step":null,"error":{"code":"permission_denied","message":"Original patch authority no longer valid","retryable":false}});
            record_terminal(&tx, op, &patch, &receipt, sample)?;
            Ok(receipt)
        };
        if !authorized(fresh)? {
            let receipt = denied(fresh)?;
            tx.commit()?;
            return Ok(receipt);
        }
        let watermark = watermark(&tx, pins.hub, &op.target)?;
        let candidate = patch.prepare(
            &pins.hub.to_string(),
            &op.target,
            &BTreeMap::new(),
            None,
            watermark,
            verify,
        );
        let completed_at = clock().ok_or(StoreError::Storage)?;
        if completed_at < fresh {
            return Err(StoreError::Storage);
        }
        if !authorized(completed_at)? {
            let receipt = denied(completed_at)?;
            tx.commit()?;
            return Ok(receipt);
        }
        let fresh = completed_at;
        let candidate = match candidate {
            Ok(candidate) => candidate,
            Err(error) => {
                let receipt = json!({"operation_id":op.id,"state":"failed","step":null,"error":{"code":error.code(),"message":error.reason(),"retryable":false}});
                record_terminal(&tx, op, &patch, &receipt, fresh)?;
                tx.commit()?;
                return Ok(receipt);
            }
        };
        let receipt = json!({"operation_id":op.id,"state":"applied","step":0,"error":null});
        tx.execute("INSERT INTO proto_patch_staging(hub,target,generation,revision,files,operation_id) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(hub,target) DO UPDATE SET generation=excluded.generation,revision=excluded.revision,files=excluded.files,operation_id=excluded.operation_id",params![pins.hub.to_string(),op.target,candidate.generation().to_string(),candidate.revision(),serde_json::to_string(candidate.files()).map_err(|_|StoreError::Storage)?,op.id])?;
        record_terminal(&tx, op, &patch, &receipt, fresh)?;
        tx.commit()?;
        Ok(receipt)
    }
    /// Publish the scheduler fence under the same SQL writer as admission.
    /// Both ledgers count until historical Git custody has been retired.
    pub fn sync_installed_fence(
        &self,
        peer: EndpointId,
        target: &str,
        sync: impl FnOnce(bool) -> std::result::Result<(), String>,
    ) -> Result<()> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut pending: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM proto_patch_operations WHERE peer=?1 AND target=?2 AND json_extract(receipt,'$.state')='queued')",params![peer.to_string(),target],|r|r.get(0))?;
        let old: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='proto_git_operations')",[],|r|r.get(0))?;
        if old {
            pending |= tx.query_row("SELECT EXISTS(SELECT 1 FROM proto_git_operations WHERE peer=?1 AND target=?2 AND json_extract(receipt,'$.state')='queued')",params![peer.to_string(),target],|r|r.get::<_,bool>(0))?;
        }
        sync(pending).map_err(|_| StoreError::Storage)?;
        tx.commit()?;
        Ok(())
    }

    /// SQL writer -> runtime coordinator -> WAL. The callback must read its
    /// original WAL receipt BEFORE invoking `gate` or preparing a new effect.
    /// This permits an interrupted SQL mirror to recover after revocation,
    /// without borrowing current authority or executing a second code cut.
    pub fn reconcile_installed(
        &self,
        op: &PatchOperation,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        complete: impl FnOnce(
            &Patch,
            u64,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<Value, String>,
    ) -> Result<Value> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = lookup(&tx, op)?.ok_or(StoreError::Conflict)?;
        if row.receipt["state"] != "queued" {
            return Ok(row.receipt);
        }
        let patch = Patch::decode(&row.patch)?;
        patch.verify(&op.peer.to_string(), &op.target)?;
        let watermark = watermark(&tx, op.peer, &op.target)?;
        let floor = std::cell::Cell::new(None);
        let gate = || -> std::result::Result<u64, String> {
            let check = || -> Result<u64> {
                if row.device != pins.device
                    || row.pins != (pins.grant_generation, pins.delegation_generation)
                {
                    return Err(AuthorityError::PermissionDenied.into());
                }
                let now = authorize(&tx, op, pins, &clock)?;
                if floor.get().is_some_and(|f| now < f) {
                    return Err(AuthorityError::PermissionDenied.into());
                }
                floor.set(Some(now));
                if patch.value()["generation"]
                    .as_u64()
                    .is_none_or(|g| g <= watermark)
                {
                    return Err(StoreError::Conflict);
                }
                Ok(now)
            };
            check().map_err(|e| {
                match e {
                    StoreError::Conflict => "conflict",
                    StoreError::Authority(
                        AuthorityError::PermissionDenied | AuthorityError::Unauthenticated,
                    ) => "permission_denied",
                    StoreError::Authority(AuthorityError::InvalidArgument) => "invalid_argument",
                    _ => "unavailable",
                }
                .to_owned()
            })
        };
        let terminal = match complete(&patch, watermark, &gate) {
            Ok(receipt) => receipt,
            // Contract: only a pre-effect, original-receipt-checked capacity
            // refusal may lack a WAL receipt (the final WAL slot is for stop).
            Err(e) if e.starts_with("resource_exhausted: ") => {
                json!({"operation_id":op.id,"state":"failed","step":null,"error":{"code":"resource_exhausted","message":"Patch receipt capacity exhausted","retryable":false}})
            }
            Err(_) => return Err(StoreError::Storage),
        };
        if !valid("hub-mutation-receipt", &terminal)
            || terminal["operation_id"] != op.id
            || !matches!(terminal["state"].as_str(), Some("applied" | "failed"))
        {
            return Err(StoreError::Conflict);
        }
        if terminal["state"] == "applied" {
            let generation = patch.value()["generation"]
                .as_u64()
                .ok_or(StoreError::Storage)?;
            if generation > watermark {
                tx.execute("INSERT INTO proto_patch_watermarks(hub,target,generation) VALUES(?1,?2,?3) ON CONFLICT(hub,target) DO UPDATE SET generation=excluded.generation",params![op.peer.to_string(),op.target,generation.to_string()])?;
            }
        }
        record_terminal(
            &tx,
            op,
            &patch,
            &terminal,
            clock().ok_or(StoreError::Storage)?,
        )?;
        tx.commit()?;
        Ok(terminal)
    }
    /// Internal staged candidate read; this is NOT installed/live status.
    pub fn staged(&self, hub: &EndpointId, target: &str) -> Result<Option<Candidate>> {
        let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let request: Option<(String,Vec<u8>)> = state.db.query_row("SELECT o.request,o.patch FROM proto_patch_staging s JOIN proto_patch_operations o ON o.peer=s.hub AND o.target=s.target AND o.operation_id=s.operation_id WHERE s.hub=?1 AND s.target=?2 AND json_extract(o.receipt,'$.state')='applied'",params![hub.to_string(),target],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        request
            .map(|(_, bytes)| {
                Patch::decode(&bytes)?
                    .prepare(&hub.to_string(), target, &BTreeMap::new(), None, 0, |_| {
                        Ok(())
                    })
                    .map_err(Into::into)
            })
            .transpose()
    }
}
/// Exact original manage.patch custody consumed by an initial `hub.install`.
/// Every field is re-derived from retained SQL rows under the writer guard.
#[derive(Debug, Clone)]
pub struct InstallPatch {
    /// Original `manage.patch` operation id (never the install operation id).
    pub operation_id: String,
    /// SQL digest of the original method/params/context (same as WAL intent).
    pub intent: String,
    pub actor: String,
    pub ticket: Option<String>,
    pub request: Value,
    /// Original signed patch bytes and decoded canonical value.
    pub bytes: Vec<u8>,
    pub signed: Value,
    /// Complete root code tree, relative to /code (hex bytes), and its pins.
    pub files: BTreeMap<String, String>,
    pub tree: String,
    pub generation: u64,
    /// Highest generation ever recorded (staging/installed); install pins >= it.
    pub watermark: u64,
    pub grant_generation: u64,
    pub delegation_generation: u64,
}

/// Re-derive install authority from retained rows. Never trusts `staged()`
/// output, the staging table alone, or a caller-supplied request/patch.
pub(super) fn install_patch(
    db: &Connection,
    hub: EndpointId,
    device: EndpointId,
    target: &str,
    initial: &str,
) -> Result<InstallPatch> {
    let staged: Option<(String, String, String, String, String)> = db.query_row("SELECT generation,revision,files,operation_id,(SELECT receipt FROM proto_patch_operations o WHERE o.peer=s.hub AND o.target=s.target AND o.operation_id=s.operation_id) FROM proto_patch_staging s WHERE hub=?1 AND target=?2",params![hub.to_string(),target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get::<_,Option<String>>(4)?.unwrap_or_default()))).optional()?;
    let (generation, revision, files, id, receipt) = staged.ok_or(StoreError::Conflict)?;
    let receipt = parse(&receipt)?;
    if revision != initial
        || receipt["state"] != "applied"
        || receipt["operation_id"] != id.as_str()
    {
        return Err(StoreError::Conflict);
    }
    let row: (String, String, Vec<u8>, String, String, String) = db.query_row("SELECT digest,request,patch,grant_generation,delegation_generation,device FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3",params![hub.to_string(),id,target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    let request = parse(&row.1)?;
    let op = PatchOperation::new(hub, &request)?;
    if op.digest != row.0
        || op.id != id
        || op.target != target
        || row.5.parse::<EndpointId>().ok() != Some(device)
    {
        return Err(StoreError::Conflict);
    }
    let patch = Patch::decode(&row.2)?;
    // Re-verify signature/shape/revision from the retained bytes. Executable
    // policy was fixed by the terminal preinstall receipt; the caller still
    // re-runs local policy before any code is made live.
    let candidate = patch.prepare(&hub.to_string(), target, &BTreeMap::new(), None, 0, |_| {
        Ok(())
    })?;
    let stored: BTreeMap<String, String> = parse_files(&files)?;
    let generation: u64 = generation.parse().map_err(|_| StoreError::Storage)?;
    if candidate.files() != &stored
        || candidate.revision() != initial
        || candidate.generation() != generation
    {
        return Err(StoreError::Conflict);
    }
    Ok(InstallPatch {
        operation_id: id,
        intent: op.digest.clone(),
        actor: op.scope.actor.clone(),
        ticket: op.scope.ticket.clone(),
        request,
        bytes: row.2,
        signed: patch.value().clone(),
        files: stored,
        tree: initial.to_owned(),
        generation,
        watermark: watermark(db, hub, target)?,
        grant_generation: row.3.parse().map_err(|_| StoreError::Storage)?,
        delegation_generation: row.4.parse().map_err(|_| StoreError::Storage)?,
    })
}
fn parse_files(text: &str) -> Result<BTreeMap<String, String>> {
    serde_json::from_str(text).map_err(|_| StoreError::Storage)
}
fn watermark(db: &Connection, hub: EndpointId, target: &str) -> Result<u64> {
    let mut high = 0;
    for table in ["proto_patch_staging", "proto_patch_watermarks"] {
        let value: Option<String> = db
            .query_row(
                &format!("SELECT generation FROM {table} WHERE hub=?1 AND target=?2"),
                params![hub.to_string(), target],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = value {
            high = high.max(value.parse::<u64>().map_err(|_| StoreError::Storage)?);
        }
    }
    custody::staging_witness(db, hub, target)?;
    if high != custody::applied_floor(db, hub, target)? {
        return Err(StoreError::Storage);
    }
    Ok(high)
}
fn record_terminal(
    db: &Connection,
    op: &PatchOperation,
    patch: &Patch,
    receipt: &Value,
    now: u64,
) -> Result<()> {
    if !valid("hub-mutation-receipt", receipt) {
        return Err(StoreError::Storage);
    }
    db.execute("INSERT INTO proto_patch_audit(peer,operation_id,target,digest,actor,ticket,generation,revision,outcome,completed_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![op.peer.to_string(),op.id,op.target,op.digest,op.scope.actor,op.scope.ticket,patch.value()["generation"].as_u64().ok_or(StoreError::Storage)?.to_string(),patch.value()["revision"].as_str().ok_or(StoreError::Storage)?,serialize(receipt)?,now.to_string()])?;
    db.execute("UPDATE proto_patch_operations SET receipt=?1 WHERE peer=?2 AND operation_id=?3 AND target=?4",params![serialize(receipt)?,op.peer.to_string(),op.id,op.target])?;
    Ok(())
}
fn valid(rule: &str, value: &Value) -> bool {
    crate::wire::profile(value).is_ok_and(|v| coglet_router_types::validate(rule, &v).is_ok())
}
fn serialize(value: &Value) -> Result<String> {
    serde_json::to_string(value).map_err(|_| StoreError::Storage)
}
fn parse(value: &str) -> Result<Value> {
    serde_json::from_str(value).map_err(|_| StoreError::Storage)
}
struct Row {
    receipt: Value,
    patch: Vec<u8>,
    pins: (u64, u64),
    device: EndpointId,
}
fn lookup(db: &Connection, op: &PatchOperation) -> Result<Option<Row>> {
    let row: Option<(String,String,Vec<u8>,String,String,String)> = db.query_row("SELECT digest,receipt,patch,grant_generation,delegation_generation,device FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3",params![op.peer.to_string(),op.id,op.target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
    row.map(|(digest, receipt, patch, g, d, device)| {
        if digest != op.digest {
            return Err(StoreError::Conflict);
        }
        let receipt = parse(&receipt)?;
        if !valid("hub-mutation-receipt", &receipt) || receipt["operation_id"] != op.id {
            return Err(StoreError::Storage);
        }
        Ok(Row {
            receipt,
            patch,
            pins: (
                g.parse().map_err(|_| StoreError::Storage)?,
                d.parse().map_err(|_| StoreError::Storage)?,
            ),
            device: device.parse().map_err(|_| StoreError::Storage)?,
        })
    })
    .transpose()
}
fn authorize(
    db: &Connection,
    op: &PatchOperation,
    pins: &PatchPins,
    clock: &impl Fn() -> Option<u64>,
) -> Result<u64> {
    authorize_method(db, op, pins, "manage.patch", clock)
}

fn authorize_method(
    db: &Connection,
    op: &PatchOperation,
    pins: &PatchPins,
    method: &str,
    clock: &impl Fn() -> Option<u64>,
) -> Result<u64> {
    let deny = || StoreError::Authority(AuthorityError::PermissionDenied);
    let now = clock().ok_or_else(deny)?;
    if op.peer != pins.hub {
        return Err(deny());
    }
    let row: Option<(String,String,String,String)> = db.query_row("SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?5 AND s.target=?4 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",params![op.peer.to_string(),op.scope.actor,op.scope.ticket.as_deref().unwrap_or_default(),op.target,method],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if !row.is_some_and(|(ge, gg, se, sg)| {
        ge.parse::<u64>().is_ok_and(|e| now < e)
            && se.parse::<u64>().is_ok_and(|e| now < e)
            && gg.parse::<u64>() == Ok(pins.grant_generation)
            && sg.parse::<u64>() == Ok(pins.grant_generation)
    }) {
        return Err(deny());
    }
    let signed: Option<String> = db.query_row("SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND device=?3 AND purpose='delegation' AND active=1",params![pins.hub.to_string(),op.target,pins.device.to_string()],|r|r.get(0)).optional()?;
    let signed = parse(&signed.ok_or_else(deny)?)?;
    if delegation::verified(pins.hub, pins.device, &op.target, &signed, || Some(now))?
        != pins.delegation_generation
        || !signed["statement"]["methods"]
            .as_array()
            .is_some_and(|m| m.iter().any(|m| m == method))
    {
        return Err(deny());
    }
    Ok(now)
}
pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS proto_patch_cancellations(
 peer TEXT NOT NULL,operation_id TEXT NOT NULL,target TEXT NOT NULL,digest TEXT NOT NULL,
 request TEXT NOT NULL,receipt TEXT NOT NULL,device TEXT NOT NULL,grant_generation TEXT NOT NULL,
 delegation_generation TEXT NOT NULL,completed_at TEXT NOT NULL,PRIMARY KEY(peer,operation_id,target));
CREATE TRIGGER IF NOT EXISTS proto_patch_cancel_no_update BEFORE UPDATE ON proto_patch_cancellations
 BEGIN SELECT RAISE(ABORT,'immutable patch cancellation'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_cancel_no_delete BEFORE DELETE ON proto_patch_cancellations
 BEGIN SELECT RAISE(ABORT,'retained patch cancellation'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_cancel_no_replace BEFORE INSERT ON proto_patch_cancellations
 WHEN EXISTS(SELECT 1 FROM proto_patch_cancellations WHERE peer=NEW.peer AND operation_id=NEW.operation_id AND target=NEW.target)
 BEGIN SELECT RAISE(ABORT,'retained patch cancellation'); END;
CREATE TABLE IF NOT EXISTS proto_patch_operations(
 peer TEXT NOT NULL,operation_id TEXT NOT NULL,target TEXT NOT NULL,digest TEXT NOT NULL,
 request TEXT NOT NULL,patch BLOB NOT NULL,grant_generation TEXT NOT NULL,
 delegation_generation TEXT NOT NULL,device TEXT NOT NULL,receipt TEXT NOT NULL,
 PRIMARY KEY(peer,operation_id,target));
CREATE TABLE IF NOT EXISTS proto_patch_audit(
 peer TEXT NOT NULL,operation_id TEXT NOT NULL,target TEXT NOT NULL,digest TEXT NOT NULL,
 actor TEXT NOT NULL,ticket TEXT,generation TEXT NOT NULL,revision TEXT NOT NULL,
 outcome TEXT NOT NULL,completed_at TEXT NOT NULL,PRIMARY KEY(peer,operation_id,target));
CREATE TRIGGER IF NOT EXISTS proto_patch_audit_no_update BEFORE UPDATE ON proto_patch_audit
 BEGIN SELECT RAISE(ABORT,'immutable patch audit'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_audit_no_delete BEFORE DELETE ON proto_patch_audit
 BEGIN SELECT RAISE(ABORT,'retained patch audit'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_audit_no_replace BEFORE INSERT ON proto_patch_audit
 WHEN EXISTS(SELECT 1 FROM proto_patch_audit WHERE peer=NEW.peer AND operation_id=NEW.operation_id AND target=NEW.target)
 BEGIN SELECT RAISE(ABORT,'retained patch audit'); END;
CREATE TABLE IF NOT EXISTS proto_patch_watermarks(
 hub TEXT NOT NULL,target TEXT NOT NULL,generation TEXT NOT NULL,PRIMARY KEY(hub,target));
CREATE TABLE IF NOT EXISTS proto_patch_staging(
 hub TEXT NOT NULL,target TEXT NOT NULL,generation TEXT NOT NULL,revision TEXT NOT NULL,
 files TEXT NOT NULL,operation_id TEXT NOT NULL,PRIMARY KEY(hub,target));
CREATE TRIGGER IF NOT EXISTS proto_patch_no_delete BEFORE DELETE ON proto_patch_operations
 BEGIN SELECT RAISE(ABORT,'retained patch operation'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_no_replace BEFORE INSERT ON proto_patch_operations
 WHEN EXISTS(SELECT 1 FROM proto_patch_operations WHERE peer=NEW.peer AND operation_id=NEW.operation_id AND target=NEW.target)
 BEGIN SELECT RAISE(ABORT,'retained patch operation'); END;
CREATE TRIGGER IF NOT EXISTS proto_patch_completion_only BEFORE UPDATE ON proto_patch_operations
 WHEN json_extract(OLD.receipt,'$.state') IS NOT 'queued'
 OR NEW.peer!=OLD.peer OR NEW.operation_id!=OLD.operation_id OR NEW.target!=OLD.target
 OR NEW.digest!=OLD.digest OR NEW.request!=OLD.request OR NEW.patch!=OLD.patch
 OR NEW.grant_generation!=OLD.grant_generation OR NEW.delegation_generation!=OLD.delegation_generation OR NEW.device!=OLD.device
 OR json_extract(NEW.receipt,'$.operation_id') IS NOT OLD.operation_id
 OR COALESCE(json_extract(NEW.receipt,'$.state'),'') NOT IN ('applied','failed','cancelled')
 BEGIN SELECT RAISE(ABORT,'immutable patch operation'); END;
";
