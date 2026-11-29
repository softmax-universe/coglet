//! Preinstall cancellation shares the original patch's SQL writer/absence fence.
//! No installed WAL effect may be inferred from a queued SQL mirror.
use super::*;

const CANCELLATION_LIMIT: i64 = 4096;

impl PatchStore {
    /// Returns None for unknown/foreign originals. Callbacks run beneath the
    /// Authority writer and MUST NOT reenter it. `fence` rejects WAL-owned IDs;
    /// `absent` proves no installed runtime; `before_commit` checks RPC liveness.
    /// A retry checks the exact retained intent and fresh authority, never absence
    /// or a new effect. The returned receipt belongs to the ORIGINAL patch ID.
    #[allow(clippy::too_many_arguments)]
    pub fn cancel_preinstall(
        &self,
        peer: EndpointId,
        request: &Value,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        absent: impl FnOnce() -> std::result::Result<bool, String>,
        fence: impl FnOnce() -> std::result::Result<(), String>,
        before_commit: impl Fn() -> std::result::Result<(), String>,
    ) -> Result<Option<Value>> {
        let cancel = cancel_operation(peer, request)?;
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = authorize_method(&tx, &cancel, pins, "hub.cancel", &clock)?;
        let saved: Option<(String, String, String, String, String, String)> = tx.query_row(
            "SELECT request,digest,receipt,device,grant_generation,delegation_generation FROM proto_patch_cancellations WHERE peer=?1 AND operation_id=?2 AND target=?3",
            params![peer.to_string(),cancel.id,cancel.target],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
        ).optional()?;
        if let Some((original, digest, receipt, device, grant, delegation)) = saved {
            let stored = cancel_operation(peer, &parse(&original)?)?;
            if stored.scope.actor != cancel.scope.actor
                || stored.scope.ticket != cancel.scope.ticket
            {
                return Ok(None);
            }
            if stored.digest != digest {
                return Err(StoreError::Storage);
            }
            if digest != cancel.digest {
                return Err(StoreError::Conflict);
            }
            if device != pins.device.to_string()
                || grant != pins.grant_generation.to_string()
                || delegation != pins.delegation_generation.to_string()
            {
                return Err(AuthorityError::PermissionDenied.into());
            }
            let receipt = parse(&receipt)?;
            let Some((op, row)) = original_patch(&tx, &cancel)? else {
                return Err(StoreError::Storage);
            };
            let fresh = check_both(&tx, &op, &row, &cancel, pins, &clock, now)?;
            if receipt != row.receipt || receipt["state"] != "cancelled" {
                return Err(StoreError::Storage);
            }
            before_commit().map_err(|_| StoreError::Storage)?;
            check_both(&tx, &op, &row, &cancel, pins, &clock, fresh)?;
            before_commit().map_err(|_| StoreError::Storage)?;
            return Ok(Some(receipt));
        }
        if super::super::runtime_boundary::operation_collision(
            &tx,
            peer,
            &cancel.id,
            &cancel.target,
        )
        .map_err(|_| StoreError::Storage)?
        {
            return Err(StoreError::Conflict);
        }
        let Some((op, row)) = original_patch(&tx, &cancel)? else {
            return Ok(None);
        };
        check_original(&tx, &op, &row, pins, &clock, now)?;
        if row.receipt["state"] != "queued" {
            return Err(StoreError::Conflict);
        }
        if !absent().map_err(|_| StoreError::Storage)? {
            return Err(StoreError::Conflict);
        }
        fence().map_err(|e| {
            if e == "conflict" {
                StoreError::Conflict
            } else {
                StoreError::Storage
            }
        })?;
        let count: i64 =
            tx.query_row("SELECT count(*) FROM proto_patch_cancellations", [], |r| {
                r.get(0)
            })?;
        if count >= CANCELLATION_LIMIT {
            return Err(AuthorityError::ResourceExhausted.into());
        }
        let patch = Patch::decode(&row.patch)?;
        patch.verify(&peer.to_string(), &op.target)?;
        let fresh = check_both(&tx, &op, &row, &cancel, pins, &clock, now)?;
        before_commit().map_err(|_| StoreError::Storage)?;
        let receipt = json!({"operation_id":op.id,"state":"cancelled","step":null,"error":null});
        record_terminal(&tx, &op, &patch, &receipt, fresh)?;
        tx.execute("INSERT INTO proto_patch_cancellations(peer,operation_id,target,digest,request,receipt,device,grant_generation,delegation_generation,completed_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![peer.to_string(),cancel.id,cancel.target,cancel.digest,serialize(request)?,serialize(&receipt)?,pins.device.to_string(),pins.grant_generation.to_string(),pins.delegation_generation.to_string(),fresh.to_string()])?;
        before_commit().map_err(|_| StoreError::Storage)?;
        check_both(&tx, &op, &row, &cancel, pins, &clock, fresh)?;
        before_commit().map_err(|_| StoreError::Storage)?;
        tx.commit()?;
        Ok(Some(receipt))
    }

    /// Internal lookup only; the receiver separately authorizes hub.receipt and
    /// hub.cancel before disclosure. Reads do not cancel or resample the original.
    pub fn cancellation_receipt_for_scope(
        &self,
        peer: EndpointId,
        target: &str,
        id: &str,
        scope: &Scope,
    ) -> Result<Option<Value>> {
        let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let saved: Option<(String,String)> = state.db.query_row("SELECT request,receipt FROM proto_patch_cancellations WHERE peer=?1 AND operation_id=?2 AND target=?3", params![peer.to_string(),id,target], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((request, receipt)) = saved else {
            return Ok(None);
        };
        let op = cancel_operation(peer, &parse(&request)?)?;
        if op.scope.actor != scope.actor || op.scope.ticket != scope.ticket {
            return Ok(None);
        }
        let receipt = parse(&receipt)?;
        if !valid("hub-mutation-receipt", &receipt)
            || receipt["state"] != "cancelled"
            || receipt["operation_id"] != op.request["params"]["operation_id"]
        {
            return Err(StoreError::Storage);
        }
        Ok(Some(receipt))
    }
}

fn cancel_operation(peer: EndpointId, request: &Value) -> Result<PatchOperation> {
    if !valid("hub-request", request) || request["method"] != "hub.cancel" {
        return Err(AuthorityError::InvalidArgument.into());
    }
    let intent =
        json!({"method":request["method"],"params":request["params"],"context":request["context"]});
    Ok(PatchOperation {
        peer,
        request: request.clone(),
        id: request["correlation_id"]
            .as_str()
            .ok_or(StoreError::Storage)?
            .into(),
        target: request["target"]
            .as_str()
            .ok_or(StoreError::Storage)?
            .into(),
        scope: Scope {
            actor: request["context"]["actor"]
                .as_str()
                .ok_or(StoreError::Storage)?
                .into(),
            ticket: request["context"]["ticket"].as_str().map(str::to_owned),
        },
        digest: hex::encode(Sha256::digest(
            crate::wire::encode(&intent).map_err(|_| StoreError::Storage)?,
        )),
    })
}
fn original_patch(
    db: &Connection,
    cancel: &PatchOperation,
) -> Result<Option<(PatchOperation, Row)>> {
    let request: Option<String> = db.query_row("SELECT request FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3", params![cancel.peer.to_string(),cancel.request["params"]["operation_id"].as_str(),cancel.target], |r| r.get(0)).optional()?;
    let Some(request) = request else {
        return Ok(None);
    };
    let op = PatchOperation::new(cancel.peer, &parse(&request)?)?;
    if op.scope.actor != cancel.scope.actor || op.scope.ticket != cancel.scope.ticket {
        return Ok(None);
    }
    let row = lookup(db, &op)?.ok_or(StoreError::Storage)?;
    Ok(Some((op, row)))
}
#[allow(clippy::too_many_arguments)]
fn check_both(
    db: &Connection,
    op: &PatchOperation,
    row: &Row,
    cancel: &PatchOperation,
    pins: &PatchPins,
    clock: &impl Fn() -> Option<u64>,
    floor: u64,
) -> Result<u64> {
    let now = clock().ok_or(StoreError::Storage)?;
    check_original(db, op, row, pins, &|| Some(now), floor)?;
    authorize_method(db, cancel, pins, "hub.cancel", &|| Some(now))?;
    Ok(now)
}

fn check_original(
    db: &Connection,
    op: &PatchOperation,
    row: &Row,
    pins: &PatchPins,
    clock: &impl Fn() -> Option<u64>,
    floor: u64,
) -> Result<u64> {
    if row.device != pins.device || row.pins != (pins.grant_generation, pins.delegation_generation)
    {
        return Err(AuthorityError::PermissionDenied.into());
    }
    let now = authorize(db, op, pins, clock)?;
    if now < floor {
        return Err(AuthorityError::PermissionDenied.into());
    }
    Ok(now)
}
