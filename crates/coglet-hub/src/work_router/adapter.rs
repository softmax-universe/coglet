//! Durable original-action custody for a WorkRouter surface adapter.
//!
//! Trusted-local Store primitive, NOT a serving loop, socket, daemon wiring or
//! installed adapter. An outer supervisor (not written here) must authenticate
//! the runtime connection, stamp the `surface`, and call these methods. Nothing
//! here reads a wire, a clock, or guest bytes by itself.
//!
//! What it adds over [`Store::work_router_admit_request`] and friends:
//! * the complete adapter `act` envelope (`grant_epoch` + common action) and its
//!   runtime-stamped surface are retained byte-for-byte (canonical digest) with
//!   an immutable origin correlation;
//! * the WorkRouter mutation, the accept/rejection receipt, the correlation
//!   row and the audit record commit in ONE Store transaction. A storage or
//!   audit failure rolls the whole thing back, leaving the ID unrecorded so the
//!   identical retry can repair it;
//! * semantic refusals (denied, invalid, conflict, deadline, stale epoch) are
//!   retained as terminal rejections: an identical retry replays the same
//!   receipt and never re-admits; a new ID is required after a refusal;
//! * exact retries are resolved BEFORE any epoch/authority/clock check and are
//!   lookup-only: they renew no authority, deadline or Unix clock high-water.
//!   The terminal report is disclosed only through
//!   [`Store::work_adapter_disclose_report`], which re-checks the current pinned
//!   Witness, the current epoch pin and peering disclosure authority;
//! * a trusted administrator pins each grant epoch (surface, role, coglet,
//!   Witness, adapter-clock expiry). Epochs and the adapter source sequence are
//!   monotone in the Store (triggers forbid rollback), so a restart cannot
//!   reuse an epoch or sequence number.
//!
//! Clocks: `AdapterNow::adapter_us` is the ADAPTER clock for the action
//! envelope deadline and epoch expiry. `AdapterNow::work` is the router clock
//! used unchanged by the WorkRouter for the nested `intent.*` args deadline;
//! the two are never compared or converted here. Private links are refused
//! (no atomic revocation transport fence exists yet).
//!
//! Finite capacity: [`MAX_ACTIONS`] immutable rows (accepted and rejected alike,
//! never evicted, then `Error::Full` without recording), [`MAX_SURFACES`],
//! [`MAX_EPOCHS`] pins, envelopes of at most [`MAX_ENVELOPE_BYTES`].
use super::*;

pub const MAX_ACTIONS: i64 = 4096;
pub const MAX_SURFACES: i64 = 64;
pub const MAX_EPOCHS: i64 = 1024;
pub const MAX_ENVELOPE_BYTES: usize = 64 * 1024;
pub const MAX_SEQ_RESERVE: u64 = 128;
/// Farthest accepted action deadline ahead of the adapter clock (spec: 60 s).
pub const MAX_ACTION_AHEAD_US: u64 = 60_000_000;

/// Trusted-local pin of ONE grant epoch for one surface. Never wire-supplied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterEpoch {
    /// Supervisor-bound `surface:<64 hex>` identity.
    pub surface: String,
    pub role: WorkRole,
    /// The one enrolled runtime coglet this surface serves.
    pub coglet: String,
    pub grant_epoch: u64,
    /// Exclusive adapter-clock expiry of the grant entry.
    pub expires_us: u64,
    /// Authenticated runtime Witness for `coglet` on THIS router.
    pub witness: WitnessPin,
}

/// Samples taken by the trusted caller at the boundary. Missing means deny.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdapterNow {
    /// Adapter clock: action envelope deadline and epoch expiry only.
    pub adapter_us: Option<u64>,
    /// Router clocks forwarded unchanged to WorkRouter.
    pub work: WorkClock,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActOutcome {
    /// Exact common `action-accept` body to send (stored verbatim).
    pub receipt: Value,
    pub accepted: bool,
    /// True when an earlier durable record answered (lookup only).
    pub replayed: bool,
    /// WorkRouter state/outcome string for a first admission, else `None`.
    pub state: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionRecord {
    pub surface: String,
    pub coglet: String,
    pub id: String,
    pub grant_epoch: u64,
    pub capability: String,
    pub correlation: String,
    pub accepted: bool,
    pub receipt: Value,
    pub envelope: Value,
    pub request: Option<String>,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_adapter_surfaces(
            surface TEXT PRIMARY KEY NOT NULL, role TEXT NOT NULL, coglet TEXT NOT NULL,
            grant_epoch INTEGER NOT NULL, source_seq INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS work_adapter_epochs(
            surface TEXT NOT NULL, grant_epoch INTEGER NOT NULL, body TEXT NOT NULL,
            PRIMARY KEY(surface, grant_epoch));
         CREATE TABLE IF NOT EXISTS work_adapter_actions(
            coglet TEXT NOT NULL, id TEXT NOT NULL, surface TEXT NOT NULL,
            grant_epoch INTEGER NOT NULL, capability TEXT NOT NULL, correlation TEXT NOT NULL,
            envelope TEXT NOT NULL, envelope_digest TEXT NOT NULL, witness_digest TEXT NOT NULL,
            accepted INTEGER NOT NULL, receipt TEXT NOT NULL, request TEXT,
            PRIMARY KEY(coglet, id));
         CREATE TABLE IF NOT EXISTS work_adapter_outcomes(
            coglet TEXT NOT NULL, id TEXT NOT NULL, surface TEXT NOT NULL,
            seq INTEGER NOT NULL, delivered INTEGER NOT NULL,
            PRIMARY KEY(coglet, id));
         CREATE TRIGGER IF NOT EXISTS work_adapter_outcomes_d BEFORE DELETE ON work_adapter_outcomes
            BEGIN SELECT RAISE(ABORT,'work adapter custody is permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_outcomes_i BEFORE INSERT ON work_adapter_outcomes
            WHEN EXISTS(SELECT 1 FROM work_adapter_outcomes WHERE coglet=NEW.coglet AND id=NEW.id)
            BEGIN SELECT RAISE(ABORT,'work adapter outcome replacement'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_outcomes_u BEFORE UPDATE ON work_adapter_outcomes
            WHEN NEW.coglet!=OLD.coglet OR NEW.id!=OLD.id OR NEW.surface!=OLD.surface
              OR NEW.seq<OLD.seq OR (OLD.delivered=1 AND (NEW.delivered!=1 OR NEW.seq!=OLD.seq))
            BEGIN SELECT RAISE(ABORT,'work adapter outcome rollback'); END;
         CREATE UNIQUE INDEX IF NOT EXISTS work_adapter_origin_request
            ON work_adapter_actions(request) WHERE accepted=1 AND capability='intent.request';
         CREATE TRIGGER IF NOT EXISTS work_adapter_surfaces_i BEFORE INSERT ON work_adapter_surfaces
            WHEN EXISTS(SELECT 1 FROM work_adapter_surfaces WHERE surface=NEW.surface)
            BEGIN SELECT RAISE(ABORT,'work adapter surface is permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_origin_request_i BEFORE INSERT ON work_adapter_actions
            WHEN NEW.accepted=1 AND NEW.capability='intent.request' AND EXISTS(
                SELECT 1 FROM work_adapter_actions WHERE accepted=1 AND capability='intent.request' AND request=NEW.request)
            BEGIN SELECT RAISE(ABORT,'work adapter request is permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_surfaces_d BEFORE DELETE ON work_adapter_surfaces
            BEGIN SELECT RAISE(ABORT,'work adapter custody is permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_surfaces_u BEFORE UPDATE ON work_adapter_surfaces
            WHEN NEW.surface!=OLD.surface OR NEW.role!=OLD.role OR NEW.coglet!=OLD.coglet
              OR NEW.grant_epoch<OLD.grant_epoch OR NEW.source_seq<OLD.source_seq
            BEGIN SELECT RAISE(ABORT,'work adapter epoch/sequence rollback'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_epochs_u BEFORE UPDATE ON work_adapter_epochs
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_epochs_d BEFORE DELETE ON work_adapter_epochs
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_actions_u BEFORE UPDATE ON work_adapter_actions
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_actions_d BEFORE DELETE ON work_adapter_actions
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_actions_i BEFORE INSERT ON work_adapter_actions
            WHEN EXISTS(SELECT 1 FROM work_adapter_actions WHERE coglet=NEW.coglet AND id=NEW.id)
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_adapter_epochs_i BEFORE INSERT ON work_adapter_epochs
            WHEN EXISTS(SELECT 1 FROM work_adapter_epochs WHERE surface=NEW.surface AND grant_epoch=NEW.grant_epoch)
            BEGIN SELECT RAISE(ABORT,'work adapter custody is immutable'); END;",
    )?;
    Ok(())
}

pub(super) fn reserve_seq_in(tx: &Transaction<'_>, surface: &str, count: u64) -> Result<u64> {
    if count == 0 || count > MAX_SEQ_RESERVE {
        return Err(Error::Invalid);
    }
    let last: i64 = tx
        .query_row(
            "SELECT source_seq FROM work_adapter_surfaces WHERE surface=?1",
            [surface],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let last = u64::try_from(last).map_err(|_| Error::Denied)?;
    let next = last.checked_add(count).ok_or(Error::Full)?;
    if tx.execute(
        "UPDATE work_adapter_surfaces SET source_seq=?2 WHERE surface=?1",
        params![surface, i64_of(next)?],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(last + 1)
}

/// Validate the administrator-pinned session epoch without treating it as an
/// operation grant. Actual receiver admission independently checks those grants.
pub(super) fn check_event_epoch(
    tx: &Transaction<'_>,
    surface: &str,
    role: WorkRole,
    owner: &str,
    epoch: u64,
    w: &Witness,
    adapter_us: u64,
) -> Result<()> {
    let s = load_surface(tx, surface)?.ok_or(Error::Denied)?;
    let e = load_epoch(tx, surface, epoch)?.ok_or(Error::Denied)?;
    if s.role != role
        || s.coglet != owner
        || s.epoch != epoch
        || e.witness != WitnessPin::of(w)
        || adapter_us >= e.expires_us
    {
        return Err(Error::Denied);
    }
    Ok(())
}

fn valid_value(rule: &str, v: &Value) -> bool {
    encode(v).is_ok_and(|b| {
        coglet_types_current::decode_profile(&b)
            .is_ok_and(|d| coglet_types_current::validate(rule, &d).is_ok())
    })
}
fn i64_of(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Invalid)
}
fn role_of(s: &str) -> Result<WorkRole> {
    match s {
        "origin" => Ok(WorkRole::Origin),
        "executor" => Ok(WorkRole::Executor),
        _ => Err(Error::Encoding(serde::de::Error::custom("role"))),
    }
}
fn permitted(role: WorkRole, capability: &str) -> bool {
    match role {
        WorkRole::Origin => matches!(capability, CAP_REQUEST | CAP_CANCEL),
        WorkRole::Executor => capability == "intent.complete",
    }
}

/// Semantic refusals become durable terminal rejections. Everything else
/// (storage, audit, encoding, capacity, split authority) rolls the transaction
/// back and records nothing, so the identical retry can repair it.
fn refusal(e: &Error) -> Option<(&'static str, &'static str)> {
    use coglet_proto::authority::AuthorityError as A;
    Some(match e {
        Error::Denied | Error::Authority(A::PermissionDenied) => ("permission_denied", "refused"),
        Error::Unauthenticated | Error::Authority(A::Unauthenticated) => {
            ("unauthenticated", "refused")
        }
        Error::Invalid | Error::Authority(A::InvalidArgument) => ("invalid_argument", "refused"),
        Error::Conflict(_) => ("conflict", "refused"),
        Error::DeadlineExceeded => ("deadline_exceeded", "refused"),
        Error::UnsupportedVersion => ("unsupported_version", "refused"),
        _ => return None,
    })
}

struct Surface {
    role: WorkRole,
    coglet: String,
    epoch: u64,
}
fn load_surface(tx: &Transaction<'_>, surface: &str) -> Result<Option<Surface>> {
    tx.query_row(
        "SELECT role,coglet,grant_epoch FROM work_adapter_surfaces WHERE surface=?1",
        [surface],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(role, coglet, epoch)| {
        Ok(Surface {
            role: role_of(&role)?,
            coglet,
            epoch: u64::try_from(epoch).map_err(|_| Error::Denied)?,
        })
    })
    .transpose()
}
fn load_epoch(tx: &Transaction<'_>, surface: &str, epoch: u64) -> Result<Option<AdapterEpoch>> {
    tx.query_row(
        "SELECT body FROM work_adapter_epochs WHERE surface=?1 AND grant_epoch=?2",
        params![surface, i64_of(epoch)?],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .map(|b| Ok(serde_json::from_str(&b)?))
    .transpose()
}
pub(super) fn check_executor_epoch_tx(
    tx: &Transaction<'_>,
    pin: &AdapterEpoch,
    w: &Witness,
    now: &AdapterNow,
) -> Result<()> {
    let surf = load_surface(tx, &pin.surface)?.ok_or(Error::Denied)?;
    let current = load_epoch(tx, &pin.surface, surf.epoch)?.ok_or(Error::Denied)?;
    if current != *pin
        || surf.role != WorkRole::Executor
        || current.witness != WitnessPin::of(w)
        || now.adapter_us.ok_or(Error::Denied)? >= current.expires_us
    {
        return Err(Error::Denied);
    }
    Ok(())
}

struct Row {
    digest: String,
    accepted: bool,
    receipt: Value,
}
fn load_row(tx: &Transaction<'_>, coglet: &str, id: &str) -> Result<Option<Row>> {
    tx.query_row(
        "SELECT envelope_digest,accepted,receipt FROM work_adapter_actions WHERE coglet=?1 AND id=?2",
        params![coglet, id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
    )
    .optional()?
    .map(|(digest, accepted, receipt)| {
        Ok(Row {
            digest,
            accepted: accepted != 0,
            receipt: serde_json::from_str(&receipt)?,
        })
    })
    .transpose()
}

/// Everything the envelope proves about itself, validated before any write.
struct Envelope {
    surface: String,
    id: String,
    coglet: String,
    capability: String,
    correlation: String,
    grant_epoch: u64,
    deadline: u64,
    args: Value,
    stored: Value,
    digest: String,
}
fn parse_envelope(surface: &str, act: &Value) -> Result<Envelope> {
    if !valid_value("surface-id", &json!(surface)) || !valid_value("act", act) {
        return Err(Error::Invalid);
    }
    let a = &act["action"];
    let stored = json!({"surface": surface, "act": act});
    if encode(&stored).map_err(|_| Error::Invalid)?.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::Full);
    }
    Ok(Envelope {
        surface: surface.to_owned(),
        id: field(a, "id")?.to_owned(),
        coglet: field(a, "coglet")?.to_owned(),
        capability: field(a, "capability")?.to_owned(),
        correlation: field(a, "correlation_id")?.to_owned(),
        grant_epoch: num(act, "grant_epoch")?,
        deadline: num(a, "deadline")?,
        args: a.get("args").cloned().ok_or(Error::Invalid)?,
        digest: digest(&stored)?,
        stored,
    })
}

fn receipt_for(e: &Envelope, refusal: Option<(&str, &str)>) -> Result<Value> {
    let r = match refusal {
        None => json!({"id": e.id, "correlation_id": e.correlation, "accepted": true}),
        Some((code, message)) => json!({"id": e.id, "correlation_id": e.correlation,
            "accepted": false,
            "error": {"code": code, "message": message, "retryable": false}}),
    };
    if !valid_value("action-accept", &r) {
        return Err(Error::Invalid);
    }
    Ok(r)
}

struct Applied {
    state: String,
    request: Option<String>,
}
/// Semantic checks and the WorkRouter mutation, inside the caller's SAVEPOINT.
fn evaluate(
    tx: &Transaction<'_>,
    e: &Envelope,
    surf: &Surface,
    w: &Witness,
    now: &AdapterNow,
    adapter_us: u64,
    readiness: Option<&coglet_runtime::browser_work::BrowserExecutionReadiness>,
) -> Result<Applied> {
    // Old/unknown epochs fail for NEW IDs even if the coglet later regains it.
    if e.grant_epoch != surf.epoch {
        return Err(Error::Denied);
    }
    let pin = load_epoch(tx, &e.surface, e.grant_epoch)?.ok_or(Error::Denied)?;
    if adapter_us >= pin.expires_us || pin.coglet != e.coglet || pin.role != surf.role {
        return Err(Error::Denied);
    }
    if !permitted(surf.role, &e.capability) {
        return Err(Error::Denied);
    }
    if e.deadline <= adapter_us {
        return Err(Error::DeadlineExceeded);
    }
    if e.deadline - adapter_us > MAX_ACTION_AHEAD_US {
        return Err(Error::Invalid);
    }
    let (state, request) = match e.capability.as_str() {
        CAP_REQUEST => {
            if e.args["request"] != json!(e.id) {
                return Err(Error::Invalid);
            }
            let (r, _) = admit_request_tx(tx, w, &e.args, &now.work)?;
            (r.state, Some(r.request))
        }
        CAP_CANCEL => {
            let (s, _) = cancel_tx(tx, w, &e.args, &now.work)?;
            (s, Some(field(&e.args, "request")?.to_owned()))
        }
        _ => {
            let (s, _) = complete_browser_tx(tx, w, &e.args, &now.work, readiness)?;
            (s, Some(field(&e.args, "request")?.to_owned()))
        }
    };
    // No private enablement until an atomic revocation transport fence exists.
    let request = request.ok_or(Error::Denied)?;
    let (item, link) = guard_item(tx, surf.role, &request)?;
    let _ = item;
    if link.private.is_some() {
        return Err(Error::Denied);
    }
    Ok(Applied {
        state,
        request: Some(request),
    })
}

impl Store {
    // ----------------------------------------------------------------- admin
    /// Pin grant epoch `e.grant_epoch` for `e.surface`. Epochs strictly increase;
    /// pinning a higher epoch immediately fences the older one for NEW action
    /// IDs. Re-pinning identical bytes is a no-op; anything else is refused.
    pub fn work_adapter_pin_epoch(&mut self, e: &AdapterEpoch) -> Result<()> {
        if !valid_value("surface-id", &json!(e.surface))
            || !valid_value("coglet-id", &json!(e.coglet))
            || e.grant_epoch == 0
            || e.expires_us == 0
            || e.witness.target != e.coglet
        {
            return Err(Error::Invalid);
        }
        let epoch = i64_of(e.grant_epoch)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let body = serde_json::to_string(e)?;
        if let Some(old) = load_epoch(&tx, &e.surface, e.grant_epoch)? {
            return if serde_json::to_string(&old)? == body {
                Ok(())
            } else {
                Err(Error::Denied)
            };
        }
        match load_surface(&tx, &e.surface)? {
            None => {
                let n: i64 =
                    tx.query_row("SELECT COUNT(*) FROM work_adapter_surfaces", [], |r| {
                        r.get(0)
                    })?;
                if n >= MAX_SURFACES {
                    return Err(Error::Full);
                }
                tx.execute(
                    "INSERT INTO work_adapter_surfaces VALUES(?1,?2,?3,?4,0)",
                    params![e.surface, e.role.as_str(), e.coglet, epoch],
                )?;
            }
            Some(s) => {
                if s.role != e.role || s.coglet != e.coglet || e.grant_epoch <= s.epoch {
                    return Err(Error::Denied);
                }
                tx.execute(
                    "UPDATE work_adapter_surfaces SET grant_epoch=?2 WHERE surface=?1",
                    params![e.surface, epoch],
                )?;
            }
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_adapter_epochs", [], |r| r.get(0))?;
        if n >= MAX_EPOCHS {
            return Err(Error::Full);
        }
        tx.execute(
            "INSERT INTO work_adapter_epochs VALUES(?1,?2,?3)",
            params![e.surface, epoch, body],
        )?;
        audit(
            &tx,
            json!({"method":"work_adapter.epoch.pin","surface":e.surface,"coglet":e.coglet,
                   "role":e.role.as_str(),"grant_epoch":e.grant_epoch,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Reserve `count` (1..=[`MAX_SEQ_RESERVE`]) consecutive adapter source
    /// sequence numbers; returns the first. Persisted before use, never reused.
    pub fn work_adapter_reserve_seq(&mut self, surface: &str, count: u64) -> Result<u64> {
        if count == 0 || count > MAX_SEQ_RESERVE {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first = reserve_seq_in(&tx, surface, count)?;
        tx.commit()?;
        Ok(first)
    }

    // ------------------------------------------------------------------ acts
    /// Lookup-only: the retained receipt for this exact envelope, `None` when no
    /// record exists, `Conflict` for the same (coglet, id) with different bytes.
    /// Needs no Witness and no clock; renews nothing and writes nothing.
    pub fn work_adapter_lookup(
        &mut self,
        surface: &str,
        act: &Value,
    ) -> Result<Option<ActOutcome>> {
        let e = parse_envelope(surface, act)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Deferred)?;
        lookup_tx(&tx, &e)
    }

    /// Admit ONE `act` from an authenticated trusted-local supervisor. For NEW
    /// IDs, `w` must equal the surface's current Witness. Exact historical retry
    /// metadata is lookup-only, including after revocation; it is NOT current
    /// execution or disclosure authority. The caller authenticates the runtime.
    /// Order:
    /// 1 exact retry lookup (no authority, no clock, no writes) -> stored receipt
    ///   or `Conflict`; 2 unauthenticated/clock failures return an error and
    ///   record nothing; 3 SAVEPOINT: epoch/expiry/role/deadline checks and the
    ///   WorkRouter mutation; a semantic refusal rolls the savepoint back and is
    ///   retained as a terminal rejection; 4 receipt, correlation and audit are
    ///   written in the same transaction. Any storage/audit error drops the whole
    ///   transaction (nothing recorded; the identical retry may repair it).
    pub fn work_adapter_act(
        &mut self,
        surface: &str,
        w: &Witness,
        act: &Value,
        now: &AdapterNow,
    ) -> Result<ActOutcome> {
        self.work_adapter_act_inner(surface, w, act, Some(now), None)
    }

    /// Ordinary `intent.complete` envelope + terminal + receipt in ONE Store
    /// writer, with current opaque browser readiness sampled inside that writer.
    /// This does not run a consumer, grant consent, deliver a report or qualify
    /// an installed host. The trusted supervisor supplies the ORIGINAL runtime-
    /// stamped act from its authenticated router session, never a native report.
    ///
    /// Exact retries are historical receipt lookup before any observation. For
    /// a new action, observation failures record nothing. A final fence/time
    /// failure rolls back terminal, envelope and receipt together. Retrying that
    /// unchanged action cannot repeat open/keep; it only attempts completion.
    pub fn work_browser_adapter_complete(
        &mut self,
        surface: &str,
        w: &Witness,
        act: &Value,
        mut observe: impl FnMut() -> Result<(
            AdapterNow,
            coglet_runtime::browser_work::BrowserExecutionReadiness,
        )>,
    ) -> Result<ActOutcome> {
        self.work_adapter_act_inner(surface, w, act, None, Some(&mut observe))
    }

    fn work_adapter_act_inner(
        &mut self,
        surface: &str,
        w: &Witness,
        act: &Value,
        now: Option<&AdapterNow>,
        mut observe: Option<
            &mut dyn FnMut() -> Result<(
                AdapterNow,
                coglet_runtime::browser_work::BrowserExecutionReadiness,
            )>,
        >,
    ) -> Result<ActOutcome> {
        let e = parse_envelope(surface, act)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(done) = lookup_tx(&tx, &e)? {
            return Ok(done);
        }
        let surf = load_surface(&tx, surface)?.ok_or(Error::Denied)?;
        if surf.coglet != e.coglet {
            return Err(Error::Denied);
        }
        let current = load_epoch(&tx, surface, surf.epoch)?.ok_or(Error::Denied)?;
        if current.witness != WitnessPin::of(w) {
            return Err(Error::Denied);
        }
        // A browser completion observer is not a generic request/admission
        // escape hatch. Only an already admitted browser executor item can use
        // this branch; the legacy path still refuses browser completion.
        let sampled = match observe.as_mut() {
            Some(observe) => {
                if surf.role != WorkRole::Executor || e.capability != "intent.complete" {
                    return Err(Error::Denied);
                }
                let request = field(&e.args, "request")?;
                if !browser::guard(&tx, WorkRole::Executor, request)? {
                    return Err(Error::Denied);
                }
                Some(observe()?)
            }
            None => None,
        };
        let now = sampled
            .as_ref()
            .map(|(now, _)| now)
            .or(now)
            .ok_or(Error::Denied)?;
        let readiness = sampled.as_ref().map(|(_, ready)| ready);
        let (Some(adapter_us), Some(_), Some(_)) =
            (now.adapter_us, now.work.unix_s, now.work.logical_us)
        else {
            return Err(Error::Denied);
        };
        let (total,): (i64,) =
            tx.query_row("SELECT COUNT(*) FROM work_adapter_actions", [], |r| {
                Ok((r.get(0)?,))
            })?;
        if total >= MAX_ACTIONS {
            return Err(Error::Full);
        }
        tx.execute_batch("SAVEPOINT work_adapter_act")?;
        let applied = match evaluate(&tx, &e, &surf, w, now, adapter_us, readiness) {
            Ok(a) => {
                tx.execute_batch("RELEASE work_adapter_act")?;
                Ok(a)
            }
            Err(err) => match refusal(&err) {
                Some(r) => {
                    tx.execute_batch("ROLLBACK TO work_adapter_act; RELEASE work_adapter_act")?;
                    Err(r)
                }
                None => return Err(err),
            },
        };
        let (receipt, accepted, state, request) = match &applied {
            Ok(a) => (
                receipt_for(&e, None)?,
                true,
                Some(a.state.clone()),
                a.request.clone(),
            ),
            Err(r) => (receipt_for(&e, Some(*r))?, false, None, None),
        };
        if tx.execute(
            "INSERT INTO work_adapter_actions VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                e.coglet,
                e.id,
                e.surface,
                i64_of(e.grant_epoch)?,
                e.capability,
                e.correlation,
                serde_json::to_string(&e.stored)?,
                e.digest,
                current.witness.digest()?,
                i64::from(accepted),
                serde_json::to_string(&receipt)?,
                request
            ],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_adapter.act","surface":e.surface,"coglet":e.coglet,
                   "action":e.id,"capability":e.capability,"grant_epoch":e.grant_epoch,
                   "correlation":e.correlation,
                   "outcome":if accepted {"accepted"} else {"rejected"}}),
        )?;
        if accepted && let Some(observe) = observe.as_mut() {
            let (fresh, ready) = observe()?;
            let fresh_adapter = fresh.adapter_us.ok_or(Error::Denied)?;
            if fresh.work.unix_s.is_none()
                || fresh.work.logical_us.is_none()
                || fresh.work.unix_s < now.work.unix_s
                || fresh.work.logical_us < now.work.logical_us
                || fresh_adapter < adapter_us
                || fresh_adapter >= e.deadline
                || fresh_adapter >= current.expires_us
            {
                return Err(Error::DeadlineExceeded);
            }
            let request = field(&e.args, "request")?;
            browser::check_work_readiness(&tx, WorkRole::Executor, request, &ready, &fresh.work)?;
            let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
            if fresh.work.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
                return Err(Error::DeadlineExceeded);
            }
            check_link_witness(&tx, &link, Some(w), fresh.work.unix_s)?;
        }
        tx.commit()?;
        Ok(ActOutcome {
            receipt,
            accepted,
            replayed: false,
            state,
        })
    }

    /// Disclose the terminal report of an accepted `intent.request` with its
    /// ORIGINAL correlation. Re-checks the current pinned Witness (Authority),
    /// the current unexpired epoch pin and peering disclosure authority; a
    /// retained receipt alone never authorizes disclosure.
    pub fn work_adapter_disclose_report(
        &mut self,
        surface: &str,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &AdapterNow,
    ) -> Result<(String, Value)> {
        self.work_adapter_disclose_report_inner(surface, None, w, request, authority_current, now)
    }

    /// Installed supervisor form: the calling connection must still own the
    /// exact grant epoch in the FINAL report-release writer transaction.
    pub fn work_adapter_disclose_report_for(
        &mut self,
        pin: &AdapterEpoch,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &AdapterNow,
    ) -> Result<(String, Value)> {
        self.work_adapter_disclose_report_inner(
            &pin.surface,
            Some(pin.grant_epoch),
            w,
            request,
            authority_current,
            now,
        )
    }
    fn work_adapter_disclose_report_inner(
        &mut self,
        surface: &str,
        expected_epoch: Option<u64>,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &AdapterNow,
    ) -> Result<(String, Value)> {
        let (report, corr) = self.work_router_take_report_guarded(
            w, request, authority_current, &now.work, |tx| {
            let surf = load_surface(tx, surface)?.ok_or(Error::Denied)?;
            let pin = load_epoch(tx, surface, surf.epoch)?.ok_or(Error::Denied)?;
            let adapter_us = now.adapter_us.ok_or(Error::Denied)?;
            if surf.role != WorkRole::Origin
                || expected_epoch.is_some_and(|e| e != surf.epoch)
                || pin.witness != WitnessPin::of(w)
                || adapter_us >= pin.expires_us
            {
                return Err(Error::Denied);
            }
            let (corr, owner_surface): (String, String) = tx.query_row(
                "SELECT correlation,surface FROM work_adapter_actions WHERE request=?1 AND accepted=1 AND capability='intent.request'",
                [request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
            if owner_surface != surface {
                return Err(Error::Denied);
            }
            Ok(corr)
        })?;
        Ok((corr, report))
    }

    /// Assignment with the installed connection's exact current grant epoch,
    /// checked again in the final assignment transaction after peer disclosure.
    pub fn work_adapter_assign_for(
        &mut self,
        pin: &AdapterEpoch,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &AdapterNow,
    ) -> Result<Value> {
        self.work_adapter_assign_for_sampled(pin, w, request, authority_current, || *now)
    }

    /// Installed assignment samples all host clocks inside the sole writer,
    /// including after current peer/Authority checks. This does not authorize
    /// the later socket write or qualify private execution/disclosure.
    pub fn work_adapter_assign_for_sampled(
        &mut self,
        pin: &AdapterEpoch,
        w: &Witness,
        request: &str,
        authority_current: bool,
        mut clock: impl FnMut() -> AdapterNow,
    ) -> Result<Value> {
        let mut previous_adapter_us = None;
        self.work_router_assign_inner(Some(w), request, authority_current, |tx| {
            let now = clock();
            let adapter_us = now.adapter_us.ok_or(Error::Denied)?;
            if previous_adapter_us.is_some_and(|previous| adapter_us < previous) {
                return Err(Error::DeadlineExceeded);
            }
            previous_adapter_us = Some(adapter_us);
            check_executor_epoch_tx(tx, pin, w, &now)?;
            Ok(now.work)
        })
    }

    // ------------------------------------------------------- service support
    /// The ONE active, non-private pinned link Witness for `coglet` in `role`.
    /// The installed service derives its runtime Witness from the administrator
    /// pinned link (never from a wire or discovery). Zero or several matching
    /// links, or a private binding, fail closed.
    pub fn work_router_pinned_witness(&self, role: WorkRole, coglet: &str) -> Result<Witness> {
        self.work_router_pinned_witness_for(role, coglet, None)
    }
    /// Select an exact administrator-pinned origin/router tuple; ambiguity denies.
    pub fn work_router_pinned_witness_for(
        &self,
        role: WorkRole,
        coglet: &str,
        peer: Option<(&str, &str, &str)>,
    ) -> Result<Witness> {
        let col = match role {
            WorkRole::Origin => "origin",
            WorkRole::Executor => "executor",
        };
        let mut st = self.db.prepare(&format!(
            "SELECT body FROM work_router_links WHERE role=?1 AND active=1 AND {col}=?2"
        ))?;
        let bodies = st
            .query_map(params![role.as_str(), coglet], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let bodies = bodies
            .into_iter()
            .filter(|body| {
                peer.is_none_or(|(origin, local, remote)| {
                    serde_json::from_str::<WorkLink>(body).is_ok_and(|l| {
                        l.origin == origin && l.local_router == local && l.remote_router == remote
                    })
                })
            })
            .collect::<Vec<_>>();
        let [body] = bodies.as_slice() else {
            return Err(Error::Denied);
        };
        let link: WorkLink = serde_json::from_str(body)?;
        if link.private.is_some() || link.witness.target != coglet {
            return Err(Error::Denied);
        }
        link.witness.witness()
    }
    /// Next claimed executor request for this coglet awaiting `intent.assign`
    /// disclosure, or terminal origin request owned by this surface awaiting
    /// `intent.report` disclosure. Lookup only.
    pub fn work_adapter_next_delivery(
        &self,
        role: WorkRole,
        surface: &str,
        coglet: &str,
        skip: &std::collections::BTreeSet<String>,
    ) -> Result<Option<String>> {
        self.work_adapter_next_delivery_scoped(role, surface, coglet, skip, None)
    }
    pub fn work_adapter_next_delivery_scoped(
        &self,
        role: WorkRole,
        surface: &str,
        coglet: &str,
        skip: &std::collections::BTreeSet<String>,
        remote: Option<&str>,
    ) -> Result<Option<String>> {
        let sql = match role {
            WorkRole::Executor => {
                "SELECT i.request FROM work_router_items i JOIN work_router_links l ON l.link=i.link \
                 WHERE i.role='executor' AND i.state='claimed' AND l.executor=?2 AND l.active=1 \
                 AND ?1=?1 AND (?3 IS NULL OR json_extract(l.body,'$.remote_router')=?3) ORDER BY i.request"
            }
            WorkRole::Origin => {
                "SELECT i.request FROM work_router_items i JOIN work_router_links l ON l.link=i.link \
                 JOIN work_adapter_actions a ON a.request=i.request AND a.accepted=1 AND a.surface=?1 \
                 WHERE i.role='origin' AND i.state='terminal' AND l.origin=?2 AND l.active=1 AND (?3 IS NULL OR json_extract(l.body,'$.remote_router')=?3) \
                 ORDER BY i.request"
            }
        };
        let mut st = self.db.prepare(sql)?;
        let all = st
            .query_map(params![surface, coglet, remote], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(all.into_iter().find(|r| !skip.contains(r)))
    }
    /// Accepted actions of `surface` whose `action.outcome` event is not yet
    /// durably delivered (bounded). Recovery after a lost connection reuses the
    /// ORIGINAL action id and correlation from the retained envelope.
    pub fn work_adapter_outcomes_pending(&self, surface: &str) -> Result<Vec<(String, String)>> {
        let mut st = self.db.prepare(
            "SELECT a.id,a.correlation FROM work_adapter_actions a \
             LEFT JOIN work_adapter_outcomes o ON o.coglet=a.coglet AND o.id=a.id \
             WHERE a.surface=?1 AND a.accepted=1 AND COALESCE(o.delivered,0)=0 \
             ORDER BY a.rowid LIMIT 128",
        )?;
        Ok(st
            .query_map([surface], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
    /// Durably reserve a FRESH source sequence for this action's outcome event
    /// BEFORE it is sent. `None` when already delivered. Never reuses a number.
    pub fn work_adapter_outcome_reserve(&mut self, surface: &str, id: &str) -> Result<Option<u64>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let coglet = load_surface(&tx, surface)?.ok_or(Error::Denied)?.coglet;
        let accepted: Option<i64> = tx
            .query_row(
                "SELECT accepted FROM work_adapter_actions WHERE coglet=?1 AND id=?2 AND surface=?3",
                params![coglet, id, surface],
                |r| r.get(0),
            )
            .optional()?;
        if accepted != Some(1) {
            return Err(Error::Denied);
        }
        let done: Option<i64> = tx
            .query_row(
                "SELECT delivered FROM work_adapter_outcomes WHERE coglet=?1 AND id=?2",
                params![coglet, id],
                |r| r.get(0),
            )
            .optional()?;
        if done == Some(1) {
            return Ok(None);
        }
        let last: i64 = tx.query_row(
            "SELECT source_seq FROM work_adapter_surfaces WHERE surface=?1",
            [surface],
            |r| r.get(0),
        )?;
        let seq = last.checked_add(1).ok_or(Error::Full)?;
        tx.execute(
            "UPDATE work_adapter_surfaces SET source_seq=?2 WHERE surface=?1",
            params![surface, seq],
        )?;
        match done {
            None => {
                tx.execute(
                    "INSERT INTO work_adapter_outcomes VALUES(?1,?2,?3,?4,0)",
                    params![coglet, id, surface, seq],
                )?;
            }
            Some(_) => {
                tx.execute(
                "UPDATE work_adapter_outcomes SET seq=?4 WHERE coglet=?1 AND id=?2 AND surface=?3",
                params![coglet, id, surface, seq],
            )?;
            }
        }
        tx.commit()?;
        Ok(Some(u64::try_from(seq).map_err(|_| Error::Full)?))
    }
    pub fn work_adapter_outcome_delivered(&mut self, surface: &str, id: &str) -> Result<()> {
        let n = self.db.execute(
            "UPDATE work_adapter_outcomes SET delivered=1 WHERE id=?2 AND surface=?1",
            params![surface, id],
        )?;
        if n != 1 {
            return Err(Error::Denied);
        }
        Ok(())
    }

    // ------------------------------------------------------------------ reads
    pub fn work_adapter_action(&self, coglet: &str, id: &str) -> Result<Option<ActionRecord>> {
        self.db
            .query_row(
                "SELECT surface,grant_epoch,capability,correlation,envelope,accepted,receipt,request
                 FROM work_adapter_actions WHERE coglet=?1 AND id=?2",
                params![coglet, id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?
            .map(|(surface, epoch, capability, correlation, env, accepted, receipt, request)| {
                Ok(ActionRecord {
                    surface,
                    coglet: coglet.to_owned(),
                    id: id.to_owned(),
                    grant_epoch: u64::try_from(epoch).map_err(|_| Error::Denied)?,
                    capability,
                    correlation,
                    accepted: accepted != 0,
                    receipt: serde_json::from_str(&receipt)?,
                    envelope: serde_json::from_str(&env)?,
                    request,
                })
            })
            .transpose()
    }
    /// (current grant epoch, last reserved source sequence) for a surface.
    pub fn work_adapter_surface_state(&self, surface: &str) -> Result<Option<(u64, u64)>> {
        self.db
            .query_row(
                "SELECT grant_epoch,source_seq FROM work_adapter_surfaces WHERE surface=?1",
                [surface],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .map(|(a, b)| {
                Ok((
                    u64::try_from(a).map_err(|_| Error::Denied)?,
                    u64::try_from(b).map_err(|_| Error::Denied)?,
                ))
            })
            .transpose()
    }
}

fn lookup_tx(tx: &Transaction<'_>, e: &Envelope) -> Result<Option<ActOutcome>> {
    // Surface must be bound to this exact coglet before anything is revealed.
    let surf = load_surface(tx, &e.surface)?.ok_or(Error::Denied)?;
    if surf.coglet != e.coglet {
        return Err(Error::Denied);
    }
    match load_row(tx, &e.coglet, &e.id)? {
        None => Ok(None),
        Some(r) if r.digest != e.digest => Err(Error::Conflict(0)),
        Some(r) => Ok(Some(ActOutcome {
            receipt: r.receipt,
            accepted: r.accepted,
            replayed: true,
            state: None,
        })),
    }
}
