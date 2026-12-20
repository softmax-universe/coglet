//! Read-only installed-basis custody. Not a remote protocol or a generation lease.
use super::*;

/// Current authenticated reader context, separate from any mutation operation.
/// The embedding owner authenticates `peer` and `scope`; these are not credentials.
#[derive(Clone, Copy)]
pub struct BasisReader<'a> {
    pub peer: EndpointId,
    pub target: &'a str,
    pub scope: &'a Scope,
}

impl PatchStore {
    /// Observe an installed runtime under SQL writer -> coordinator -> WAL custody.
    ///
    /// This trusted-local seam does not authenticate a caller by itself. The owner
    /// must supply its authenticated reader context and configured receiver pins.
    /// Both historical Git and patch queues must be empty, and the witnessed
    /// receiver high-water is independent of the live runtime generation. The
    /// callback MUST NOT reenter Authority, execute a guest or mutate code. It
    /// should invoke `gate` again while holding the final runtime observation lock,
    /// and use `verify` to cross-check the original applied patch identity against
    /// retained SQL custody. `verify` alone does not establish a live runtime.
    /// A successful observation neither reserves a generation nor renews authority
    /// for later signing/dispatch; the normal receiving CAS remains mandatory.
    pub fn with_installed_basis<T>(
        &self,
        reader: BasisReader<'_>,
        pins: &PatchPins,
        clock: impl Fn() -> Option<u64>,
        observe: impl FnOnce(u64, &dyn Fn() -> Result<u64>, &dyn Fn(&Value) -> Result<()>) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let floor = std::cell::Cell::new(None);
        let gate = || {
            let now = authorize_reader(&tx, reader, pins, "manage.patch", &clock)?;
            if floor.get().is_some_and(|prior| now < prior) {
                return Err(AuthorityError::PermissionDenied.into());
            }
            floor.set(Some(now));
            Ok(now)
        };
        gate()?;
        if pending(&tx, reader.peer, reader.target)? {
            return Err(StoreError::Conflict);
        }
        let high = watermark(&tx, reader.peer, reader.target)?;
        let verify = |applied: &Value| verify_applied(&tx, reader, pins, applied);
        let snapshot = observe(high, &gate, &verify)?;
        // A callback may wait or validate substantial retained history. Never
        // disclose its result on the authority sampled before that work.
        gate()?;
        tx.commit()?;
        Ok(snapshot)
    }
}

pub(super) fn pending(db: &Connection, peer: EndpointId, target: &str) -> Result<bool> {
    let mut queued: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM proto_patch_operations WHERE peer=?1 AND target=?2 AND json_extract(receipt,'$.state')='queued')", params![peer.to_string(), target], |r| r.get(0))?;
    let old: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='proto_git_operations')", [], |r| r.get(0))?;
    if old {
        queued |= db.query_row("SELECT EXISTS(SELECT 1 FROM proto_git_operations WHERE peer=?1 AND target=?2 AND json_extract(receipt,'$.state')='queued')", params![peer.to_string(), target], |r| r.get::<_, bool>(0))?;
    }
    Ok(queued)
}

pub(super) fn authorize_reader(
    db: &Connection,
    reader: BasisReader<'_>,
    pins: &PatchPins,
    method: &str,
    clock: &impl Fn() -> Option<u64>,
) -> Result<u64> {
    let deny = || StoreError::Authority(AuthorityError::PermissionDenied);
    let now = clock().ok_or_else(deny)?;
    if reader.peer != pins.hub {
        return Err(deny());
    }
    let row: Option<(String,String,String,String)> = db.query_row("SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?5 AND s.target=?4 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",params![reader.peer.to_string(),reader.scope.actor,reader.scope.ticket.as_deref().unwrap_or_default(),reader.target,method],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if !row.is_some_and(|(ge, gg, se, sg)| {
        ge.parse::<u64>().is_ok_and(|e| now < e)
            && se.parse::<u64>().is_ok_and(|e| now < e)
            && gg.parse::<u64>() == Ok(pins.grant_generation)
            && sg.parse::<u64>() == Ok(pins.grant_generation)
    }) {
        return Err(deny());
    }
    let signed: Option<String> = db.query_row("SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND device=?3 AND purpose='delegation' AND active=1",params![pins.hub.to_string(),reader.target,pins.device.to_string()],|r|r.get(0)).optional()?;
    let signed = parse(&signed.ok_or_else(deny)?)?;
    if delegation::verified(pins.hub, pins.device, reader.target, &signed, || Some(now))?
        != pins.delegation_generation
        || !signed["statement"]["methods"]
            .as_array()
            .is_some_and(|m| m.iter().any(|m| m == method))
    {
        return Err(deny());
    }
    Ok(now)
}
// Cross-check the producer's original applied identity against the independent
// SQL operation/terminal. Current reader authority is checked separately: never
// borrow the reader's actor/ticket for the original mutation.
fn verify_applied(
    db: &Connection,
    reader: BasisReader<'_>,
    pins: &PatchPins,
    applied: &Value,
) -> Result<()> {
    let code = &applied["code"];
    let id = code["operation_id"].as_str().ok_or(StoreError::Conflict)?;
    let request: Option<String> = db.query_row(
        "SELECT request FROM proto_patch_operations WHERE peer=?1 AND target=?2 AND operation_id=?3",
        params![reader.peer.to_string(), reader.target, id], |r| r.get(0),
    ).optional()?;
    let request = parse(&request.ok_or(StoreError::Conflict)?)?;
    let op = PatchOperation::new(reader.peer, &request)?;
    let retained = lookup(db, &op)?.ok_or(StoreError::Conflict)?;
    let patch = Patch::decode(&retained.patch)?;
    patch.verify(&reader.peer.to_string(), reader.target)?;
    if op.target != reader.target
        || op.id != id
        || code["intent"] != op.digest
        || code["scope"]["method"] != "manage.patch"
        || code["scope"]["actor"] != op.scope.actor
        || code["scope"]["ticket"].as_str() != op.scope.ticket.as_deref()
        || !code["signed_ref"].is_null()
        || code["patch"] != *patch.value()
        || applied["router"] != reader.peer.to_string()
        || applied["target"] != reader.target
        || applied["generation"] != patch.value()["generation"]
        || applied["commit"] != patch.value()["revision"]
        || retained.device != pins.device
        || retained.receipt["state"] != "applied"
    {
        return Err(StoreError::Conflict);
    }
    match applied["boundary"]["kind"].as_str() {
        Some("code") if applied["receipt"] == retained.receipt => {}
        // Installation's applied receipt belongs to hub.install in the runtime
        // WAL, NOT the original preinstall patch's staging receipt in SQL.
        Some("install")
            if patch.value().get("base").is_none()
                && code == &applied["initial"]["code"]
                && applied["receipt"]["state"] == "applied"
                && applied["receipt"]["operation_id"]
                    == applied["initial"]["install"]["operation_id"]
                && applied["boundary"]["operation_id"] == applied["receipt"]["operation_id"] => {}
        _ => return Err(StoreError::Conflict),
    }
    Ok(())
}
