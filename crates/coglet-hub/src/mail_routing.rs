//! External worker capabilities and dynamic Erlang `hub.routing` mail splitting
//! inside `coglet-hub`.
//!
//! Subscriptions in `Registration.events` remain fixed at admission. Once
//! subscribed mail arrives for a supervisor Coglet (`coglet:<64-hex>`), if the
//! supervisor holds an active `HubWorkerCapability` over an external worker
//! Coglet (`coglet:<64-hex>`) in the same Hub/cogent, `hub.routing` (`replace`
//! or git-style unified `diff` fenced by `base_revision`) lets the Hub divert
//! matching public events directly into the external worker's delivery queue.

use crate::{Error, Registration, Result, Store, audit, number};
use coglet_types::{
    Action as TypedAction, Event as TypedEvent,
    mail_routing::{
        ErlangMailTable, HUB_ROUTING_CAPABILITY, HeadPattern, RouteTarget, TermPat, is_atom_ident,
        is_nondivertible_kind, is_reserved_nondivertible_domain, split_kind_segments,
    },
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn revision_sha256(table: &ErlangMailTable) -> String {
    hex::encode(Sha256::digest(table.canonical_bytes()))
}

pub const MAX_WORKERS_PER_SUPERVISOR: i64 = 64;
pub const MAX_ROUTE_OP_RECEIPTS: i64 = 256;
const MAX_TARGET_PENDING_EVENTS: i64 = 256;

/// Context of an admissions batch for live worker-authority and watermark checks.
pub(crate) struct DeliveryContext<'a> {
    pub supervisor_target: &'a str,
    pub compiled_table: Option<&'a ErlangMailTable>,
    pub trusted_unix: Option<u64>,
    pub require_live_authority: bool,
    pub is_private_overlay: bool,
}

/// Caller scope and clock context for `apply_hub_routing_in`.
pub(crate) struct RouteApplyOptions<'a> {
    pub actor: &'a str,
    pub ticket: Option<&'a str>,
    pub runtime_logical_now: Option<u64>,
    pub trusted_unix: Option<u64>,
    pub require_clock: bool,
    pub require_live_authority: bool,
}

/// External worker capability grant on `coglet-hub` authorizing `supervisor`
/// to divert matching subscribed public events in `allowed_prefixes` directly
/// to `worker`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubWorkerCapability {
    pub supervisor: String,
    pub worker: String,
    pub generation: u64,
    pub allowed_prefixes: BTreeSet<String>,
}

impl HubWorkerCapability {
    pub fn validate(&self) -> Result<()> {
        if !valid_coglet_id(&self.supervisor)
            || !valid_coglet_id(&self.worker)
            || self.supervisor == self.worker
            || self.generation == 0
            || self.allowed_prefixes.is_empty()
            || self.allowed_prefixes.len() > 32
        {
            return Err(Error::Invalid);
        }
        for p in &self.allowed_prefixes {
            if !is_atom_ident(p) {
                return Err(Error::Invalid);
            }
            if is_reserved_nondivertible_domain(p) {
                return Err(Error::Denied);
            }
        }
        Ok(())
    }
}

pub(crate) fn valid_coglet_id(id: &str) -> bool {
    coglet_types::validate("coglet-id", &coglet_types::Value::Text(id.to_owned())).is_ok()
}

pub(crate) fn initialize(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS worker_capabilities(
            supervisor TEXT NOT NULL,
            worker TEXT NOT NULL UNIQUE,
            generation TEXT NOT NULL,
            prefixes_json TEXT NOT NULL,
            PRIMARY KEY(supervisor, worker)
        );
        CREATE TABLE IF NOT EXISTS worker_capability_generations(
            worker TEXT PRIMARY KEY,
            generation TEXT NOT NULL
        );
        INSERT OR IGNORE INTO worker_capability_generations(worker, generation)
            SELECT worker, generation FROM worker_capabilities;
        CREATE TABLE IF NOT EXISTS hub_mail_routes(
            supervisor TEXT PRIMARY KEY,
            epoch TEXT NOT NULL,
            revision TEXT NOT NULL,
            erlang_source TEXT NOT NULL,
            compiled_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS hub_mail_route_ops(
            rowid INTEGER PRIMARY KEY AUTOINCREMENT,
            supervisor TEXT NOT NULL,
            action_id TEXT NOT NULL,
            action_digest TEXT NOT NULL,
            failed_code TEXT,
            reply_json TEXT NOT NULL,
            UNIQUE(supervisor, action_id)
        );
        CREATE TABLE IF NOT EXISTS diverted_watermarks(
            worker TEXT NOT NULL,
            source TEXT NOT NULL,
            seq TEXT NOT NULL,
            PRIMARY KEY(worker, source)
        );",
    )?;
    Ok(())
}

fn table_exists(tx: &Transaction<'_>, name: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )?)
}

pub(crate) fn same_cogent_allowed(
    tx: &Transaction<'_>,
    supervisor: &str,
    worker: &str,
) -> Result<bool> {
    let presence_configured: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM presence_state)
             OR EXISTS(SELECT 1 FROM presence_members WHERE coglet IN (?1, ?2))",
        params![supervisor, worker],
        |r| r.get(0),
    )?;
    if !presence_configured {
        return Ok(true);
    }
    Ok(tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM presence_members m1
             JOIN presence_members m2 ON m1.cogent = m2.cogent
             WHERE m1.coglet = ?1 AND m2.coglet = ?2
         ) AND (
             SELECT count(DISTINCT cogent) FROM presence_members
             WHERE coglet IN (?1, ?2)
         ) = 1",
        params![supervisor, worker],
        |r| r.get(0),
    )?)
}

fn worker_authority_live(
    tx: &Transaction<'_>,
    worker: &str,
    trusted_unix: Option<u64>,
    require_live_authority: bool,
) -> Result<bool> {
    let has_registry = table_exists(tx, "registry")?;
    if !require_live_authority && !has_registry {
        return Ok(true);
    }
    if !has_registry {
        return Ok(false);
    }
    let Some(cfg_str) = tx
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [worker],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let has_proto = table_exists(tx, "proto_peers")?;
    if !require_live_authority && !has_proto && trusted_unix.is_none() {
        return Ok(true);
    }
    let Some(now) = trusted_unix else {
        return Ok(false);
    };
    let reg: Registration = serde_json::from_str(&cfg_str)?;
    let allows_hub_events = reg.delegation["statement"]["methods"]
        .as_array()
        .is_some_and(|ms| ms.iter().any(|m| m.as_str() == Some("hub.events")));
    let Some(del_expires) = reg.delegation["statement"]["expires"].as_u64() else {
        return Ok(false);
    };
    if !allows_hub_events || now >= del_expires || !has_proto {
        return Ok(false);
    }
    let peer_alive: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
        [&reg.device],
        |r| r.get(0),
    )?;
    if !peer_alive {
        return Ok(false);
    }
    let grant_row: Option<(String, String)> = tx
        .query_row(
            "SELECT expires, generation FROM proto_grants
             WHERE peer=?1 AND method='hub.events' AND target=?2",
            params![reg.device, worker],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((grant_exp_s, grant_gen_s)) = grant_row else {
        return Ok(false);
    };
    if number(grant_gen_s)? != reg.grant_generation || now >= number(grant_exp_s)? {
        return Ok(false);
    }
    let del_active: bool = tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM proto_delegations
             WHERE coglet=?1 AND purpose='delegation' AND device=?2 AND active=1
         )",
        params![worker, reg.device],
        |r| r.get(0),
    )?;
    Ok(del_active)
}

pub(crate) fn grant_worker_capability_in(
    tx: &Transaction<'_>,
    cap: &HubWorkerCapability,
) -> Result<()> {
    cap.validate()?;
    if table_exists(tx, "registry")? {
        let both_registered: bool = tx.query_row(
            "SELECT (SELECT count(*) FROM registry WHERE target IN (?1, ?2)) = 2",
            params![cap.supervisor, cap.worker],
            |r| r.get(0),
        )?;
        if !both_registered {
            return Err(Error::Denied);
        }
    }
    if !same_cogent_allowed(tx, &cap.supervisor, &cap.worker)? {
        return Err(Error::Denied);
    }

    let sup_is_worker: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM worker_capabilities WHERE worker=?1)",
        [&cap.supervisor],
        |r| r.get(0),
    )?;
    let worker_is_sup: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM worker_capabilities WHERE supervisor=?1)",
        [&cap.worker],
        |r| r.get(0),
    )?;
    if sup_is_worker || worker_is_sup {
        return Err(Error::Denied);
    }

    let existing_for_worker: Option<(String, String)> = tx
        .query_row(
            "SELECT supervisor, generation FROM worker_capabilities WHERE worker=?1",
            [&cap.worker],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    if existing_for_worker
        .as_ref()
        .is_some_and(|(owner, _)| owner != &cap.supervisor)
    {
        return Err(Error::Denied);
    }
    let previous = tx
        .query_row(
            "SELECT generation FROM worker_capability_generations WHERE worker=?1",
            [&cap.worker],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(number)
        .transpose()?;
    if let Some(generation) = previous
        && cap.generation <= generation
    {
        return Err(Error::Conflict(generation));
    }
    if existing_for_worker.is_none() {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM worker_capabilities WHERE supervisor=?1",
            [&cap.supervisor],
            |r| r.get(0),
        )?;
        if count >= MAX_WORKERS_PER_SUPERVISOR {
            return Err(Error::Full);
        }
    }

    tx.execute(
        "INSERT INTO worker_capabilities(supervisor, worker, generation, prefixes_json)
         VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(supervisor, worker) DO UPDATE
         SET generation=excluded.generation, prefixes_json=excluded.prefixes_json",
        params![
            cap.supervisor,
            cap.worker,
            cap.generation.to_string(),
            serde_json::to_string(&cap.allowed_prefixes)?
        ],
    )?;

    tx.execute(
        "INSERT INTO worker_capability_generations(worker,generation) VALUES(?1,?2)
         ON CONFLICT(worker) DO UPDATE SET generation=excluded.generation",
        params![cap.worker, cap.generation.to_string()],
    )?;
    scrub_disallowed_worker_clauses(
        tx,
        &cap.supervisor,
        &cap.worker,
        Some(&cap.allowed_prefixes),
    )?;

    audit(
        tx,
        json!({
            "method": "operator.worker_capability.grant",
            "supervisor": cap.supervisor,
            "worker": cap.worker,
            "generation": cap.generation,
            "allowed_prefixes": cap.allowed_prefixes,
            "outcome": "granted"
        }),
    )?;
    Ok(())
}

pub(crate) fn revoke_worker_capability_in(
    tx: &Transaction<'_>,
    supervisor: &str,
    worker: &str,
) -> Result<bool> {
    if !valid_coglet_id(supervisor) || !valid_coglet_id(worker) {
        return Err(Error::Invalid);
    }
    let deleted = tx.execute(
        "DELETE FROM worker_capabilities WHERE supervisor=?1 AND worker=?2",
        params![supervisor, worker],
    )?;
    if deleted > 0 {
        scrub_disallowed_worker_clauses(tx, supervisor, worker, None)?;
        audit(
            tx,
            json!({
                "method": "operator.worker_capability.revoke",
                "supervisor": supervisor,
                "worker": worker,
                "outcome": "revoked"
            }),
        )?;
    }
    Ok(deleted > 0)
}

pub(crate) fn revoke_all_for_coglet_in(tx: &Transaction<'_>, coglet: &str) -> Result<usize> {
    let pairs: Vec<(String, String)> = {
        let mut q = tx.prepare(
            "SELECT supervisor, worker FROM worker_capabilities
             WHERE supervisor=?1 OR worker=?1",
        )?;
        q.query_map([coglet], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    let mut removed = 0usize;
    for (sup, wrk) in pairs {
        if revoke_worker_capability_in(tx, &sup, &wrk)? {
            removed += 1;
        }
    }
    Ok(removed)
}

pub(crate) fn revoke_all_for_peer_in(tx: &Transaction<'_>, peer_str: &str) -> Result<usize> {
    if !table_exists(tx, "registry")? {
        return Ok(0);
    }
    let hosted_coglets: Vec<String> = {
        let mut q = tx.prepare("SELECT target, config FROM registry")?;
        let rows = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        for (target, cfg_str) in rows {
            let cfg: Value = serde_json::from_str(&cfg_str)?;
            if cfg["device"].as_str() == Some(peer_str) {
                out.push(target);
            }
        }
        out
    };
    let mut removed = 0usize;
    for coglet in hosted_coglets {
        removed += revoke_all_for_coglet_in(tx, &coglet)?;
    }
    Ok(removed)
}

fn scrub_disallowed_worker_clauses(
    tx: &Transaction<'_>,
    supervisor: &str,
    worker: &str,
    allowed_prefixes: Option<&BTreeSet<String>>,
) -> Result<()> {
    let Some((epoch_str, compiled_json)) = tx
        .query_row(
            "SELECT epoch, compiled_json FROM hub_mail_routes WHERE supervisor=?1",
            [supervisor],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };
    let table: ErlangMailTable = serde_json::from_str(&compiled_json)?;
    if !table.referenced_workers().contains(worker) {
        return Ok(());
    }
    let next_table = table.scrub_worker_prefixes(worker, allowed_prefixes);
    if next_table != table {
        let next_epoch = number(epoch_str)?.checked_add(1).ok_or(Error::Full)?;
        let rev = revision_sha256(&next_table);
        let src = next_table.to_canonical_erlang();
        let json_str = serde_json::to_string(&next_table)?;
        tx.execute(
            "UPDATE hub_mail_routes
             SET epoch=?2, revision=?3, erlang_source=?4, compiled_json=?5
             WHERE supervisor=?1",
            params![supervisor, next_epoch.to_string(), rev, src, json_str],
        )?;
    }
    Ok(())
}

fn compute_route_op_digest(encoded_action: &[u8], actor: &str, ticket: Option<&str>) -> String {
    let mut h = Sha256::new();
    h.update(encoded_action);
    h.update([0u8]);
    h.update(actor.as_bytes());
    h.update([0u8]);
    if let Some(t) = ticket {
        h.update(t.as_bytes());
    }
    hex::encode(h.finalize())
}

fn insert_and_prune_route_op(
    tx: &Transaction<'_>,
    supervisor: &str,
    action_id: &str,
    action_digest: &str,
    failed_code: Option<&str>,
    reply: &Value,
) -> Result<()> {
    tx.execute(
        "INSERT INTO hub_mail_route_ops(supervisor, action_id, action_digest, failed_code, reply_json)
         VALUES(?1, ?2, ?3, ?4, ?5)",
        params![
            supervisor,
            action_id,
            action_digest,
            failed_code,
            serde_json::to_string(reply)?
        ],
    )?;
    tx.execute(
        "DELETE FROM hub_mail_route_ops
         WHERE supervisor=?1
           AND rowid NOT IN (
               SELECT rowid FROM hub_mail_route_ops
               WHERE supervisor=?1
               ORDER BY rowid DESC
               LIMIT ?2
           )",
        params![supervisor, MAX_ROUTE_OP_RECEIPTS],
    )?;
    Ok(())
}

fn decode_failed_code(code: &str, epoch: u64) -> Error {
    match code {
        "conflict" => Error::Conflict(epoch),
        "deadline_exceeded" => Error::DeadlineExceeded,
        "invalid" => Error::Invalid,
        _ => Error::Denied,
    }
}

/// Execute `hub.routing` inside `tx`. Returns `Ok(Ok(reply))` when applied or
/// idempotently replayed, `Ok(Err(terminal_err))` when a terminal failure
/// tombstone was written to `hub_mail_route_ops` (caller should commit `tx` and
/// return `Err(terminal_err)`), or `Err(pre_op_err)` for malformed envelopes.
pub(crate) fn apply_hub_routing_in(
    tx: &Transaction<'_>,
    supervisor: &str,
    action: &Value,
    opts: &RouteApplyOptions<'_>,
) -> Result<std::result::Result<Value, Error>> {
    if !valid_coglet_id(supervisor) {
        return Err(Error::Invalid);
    }
    let encoded_action = coglet_proto::wire::encode(action).map_err(|_| Error::Invalid)?;
    let typed_action = TypedAction::from_cbor(&encoded_action).map_err(|_| Error::Invalid)?;
    if typed_action.coglet != supervisor {
        return Err(Error::Invalid);
    }
    if typed_action.capability != HUB_ROUTING_CAPABILITY {
        return Err(Error::Denied);
    }

    let existing_route: Option<(String, String)> = tx
        .query_row(
            "SELECT epoch, compiled_json FROM hub_mail_routes WHERE supervisor=?1",
            [supervisor],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (current_epoch, current_table) = match existing_route {
        Some((ep_s, json_s)) => (number(ep_s)?, serde_json::from_str(&json_s)?),
        None => (0u64, ErlangMailTable::default_self()),
    };

    let action_digest = compute_route_op_digest(&encoded_action, opts.actor, opts.ticket);
    if let Some((old_digest, failed_code, old_reply)) = tx
        .query_row(
            "SELECT action_digest, failed_code, reply_json
             FROM hub_mail_route_ops
             WHERE supervisor=?1 AND action_id=?2",
            params![supervisor, typed_action.id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    {
        if old_digest != action_digest {
            return Err(Error::Conflict(0));
        }
        return match failed_code {
            Some(code) => Ok(Err(decode_failed_code(&code, current_epoch))),
            None => Ok(Ok(serde_json::from_str(&old_reply)?)),
        };
    }

    let fail_with_tombstone =
        |code: &str, err: Error| -> Result<std::result::Result<Value, Error>> {
            insert_and_prune_route_op(
                tx,
                supervisor,
                &typed_action.id,
                &action_digest,
                Some(code),
                &json!({"failed": code}),
            )?;
            audit(
                tx,
                json!({
                    "method": HUB_ROUTING_CAPABILITY,
                    "supervisor": supervisor,
                    "action_id": typed_action.id,
                    "actor": opts.actor,
                    "outcome": code
                }),
            )?;
            Ok(Err(err))
        };

    match (opts.require_clock, opts.runtime_logical_now) {
        (true, None) => return fail_with_tombstone("denied", Error::Denied),
        (true, Some(t)) if t >= typed_action.deadline => {
            return fail_with_tombstone("denied", Error::Denied);
        }
        (false, Some(t)) if t >= typed_action.deadline => {
            return fail_with_tombstone("deadline_exceeded", Error::DeadlineExceeded);
        }
        _ => {}
    }

    let Ok(update) = ErlangMailTable::update_from_action_args(&typed_action.args) else {
        return fail_with_tombstone("invalid", Error::Invalid);
    };
    if update.base_revision != revision_sha256(&current_table) {
        return fail_with_tombstone("conflict", Error::Conflict(current_epoch));
    }
    let Ok(next_table) = current_table.apply_update(&update, &revision_sha256(&current_table))
    else {
        return fail_with_tombstone("invalid", Error::Invalid);
    };

    for clause in next_table.clauses() {
        let RouteTarget::Worker(worker_id) = &clause.target else {
            continue;
        };
        if !same_cogent_allowed(tx, supervisor, worker_id)?
            || !worker_authority_live(
                tx,
                worker_id,
                opts.trusted_unix,
                opts.require_live_authority,
            )?
        {
            return fail_with_tombstone("denied", Error::Denied);
        }
        let Some(prefixes_json) = tx
            .query_row(
                "SELECT prefixes_json FROM worker_capabilities WHERE supervisor=?1 AND worker=?2",
                params![supervisor, worker_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            return fail_with_tombstone("denied", Error::Denied);
        };
        let allowed: BTreeSet<String> = serde_json::from_str(&prefixes_json)?;
        let HeadPattern::Tuple { segments, .. } = &clause.pattern else {
            return fail_with_tombstone("denied", Error::Denied);
        };
        let Some(TermPat::Atom { value: domain }) = segments.first() else {
            return fail_with_tombstone("denied", Error::Denied);
        };
        if is_reserved_nondivertible_domain(domain) || !allowed.contains(domain) {
            return fail_with_tombstone("denied", Error::Denied);
        }
    }

    let next_epoch = current_epoch.checked_add(1).ok_or(Error::Full)?;
    let revision = revision_sha256(&next_table);
    let canonical_src = next_table.to_canonical_erlang();
    let compiled_json = serde_json::to_string(&next_table)?;

    tx.execute(
        "INSERT INTO hub_mail_routes(supervisor, epoch, revision, erlang_source, compiled_json)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(supervisor) DO UPDATE
         SET epoch=excluded.epoch, revision=excluded.revision,
             erlang_source=excluded.erlang_source, compiled_json=excluded.compiled_json",
        params![
            supervisor,
            next_epoch.to_string(),
            revision,
            canonical_src,
            compiled_json
        ],
    )?;

    let reply = json!({
        "supervisor": supervisor,
        "epoch": next_epoch,
        "revision": revision,
        "clause_count": next_table.clauses().len(),
    });
    insert_and_prune_route_op(
        tx,
        supervisor,
        &typed_action.id,
        &action_digest,
        None,
        &reply,
    )?;
    audit(
        tx,
        json!({
            "method": HUB_ROUTING_CAPABILITY,
            "supervisor": supervisor,
            "action_id": typed_action.id,
            "actor": opts.actor,
            "epoch": next_epoch,
            "revision": revision,
            "outcome": "applied"
        }),
    )?;
    Ok(Ok(reply))
}

pub(crate) fn load_compiled_table(
    tx: &Transaction<'_>,
    supervisor: &str,
) -> Result<Option<ErlangMailTable>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT compiled_json FROM hub_mail_routes WHERE supervisor=?1",
            [supervisor],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
}

pub(crate) fn resolve_delivery_target(
    tx: &Transaction<'_>,
    ctx: &DeliveryContext<'_>,
    event: &Value,
    seq: u64,
) -> Result<String> {
    let supervisor_target = ctx.supervisor_target;
    let Some(table) = ctx.compiled_table else {
        return Ok(supervisor_target.to_owned());
    };
    let kind = event["kind"].as_str().ok_or(Error::Invalid)?;
    if ctx.is_private_overlay || is_nondivertible_kind(kind) {
        return Ok(supervisor_target.to_owned());
    }

    let ev_bytes = coglet_proto::wire::encode(event).map_err(|_| Error::Invalid)?;
    let typed_event = TypedEvent::from_cbor(&ev_bytes).map_err(|_| Error::Invalid)?;
    let Some((RouteTarget::Worker(worker_id), _bindings)) = table.route_event(&typed_event) else {
        return Ok(supervisor_target.to_owned());
    };

    let leading = split_kind_segments(kind).first().copied();
    let prefixes_json: Option<String> = tx
        .query_row(
            "SELECT prefixes_json FROM worker_capabilities WHERE supervisor=?1 AND worker=?2",
            params![supervisor_target, worker_id],
            |r| r.get(0),
        )
        .optional()?;
    let permitted = match (leading, prefixes_json) {
        (Some(domain), Some(raw)) if !is_reserved_nondivertible_domain(domain) => {
            let allowed: BTreeSet<String> = serde_json::from_str(&raw)?;
            allowed.contains(domain)
        }
        _ => false,
    };
    if !permitted {
        audit(
            tx,
            json!({
                "method": "hub.routing.deliver",
                "supervisor": supervisor_target,
                "worker": worker_id,
                "kind": kind,
                "outcome": "fallback_to_supervisor"
            }),
        )?;
        return Ok(supervisor_target.to_owned());
    }

    if !same_cogent_allowed(tx, supervisor_target, worker_id)?
        || !worker_authority_live(tx, worker_id, ctx.trusted_unix, ctx.require_live_authority)?
    {
        audit(
            tx,
            json!({
                "method": "hub.routing.deliver",
                "supervisor": supervisor_target,
                "worker": worker_id,
                "kind": kind,
                "outcome": "fallback_worker_authority_inactive"
            }),
        )?;
        return Ok(supervisor_target.to_owned());
    }

    // Never wedge `supervisor_target`'s sequential cursor when an external
    // worker stalls at 256 pending events; fall back safely to supervisor.
    let worker_pending: i64 = tx.query_row(
        "SELECT count(*) FROM events WHERE target=?1",
        [worker_id],
        |r| r.get(0),
    )?;
    if worker_pending >= MAX_TARGET_PENDING_EVENTS {
        audit(
            tx,
            json!({
                "method": "hub.routing.deliver",
                "supervisor": supervisor_target,
                "worker": worker_id,
                "kind": kind,
                "outcome": "fallback_worker_full"
            }),
        )?;
        return Ok(supervisor_target.to_owned());
    }

    // Track diverted sequence monotonicity in `diverted_watermarks` so we never
    // advance or wedge `worker_id`'s direct `hub.events` `watermarks` row.
    let source = typed_event.source.as_str();
    let diverted_wm = tx
        .query_row(
            "SELECT seq FROM diverted_watermarks WHERE worker=?1 AND source=?2",
            params![worker_id, source],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(number)
        .transpose()?;
    if diverted_wm.is_some_and(|old| seq <= old) {
        audit(
            tx,
            json!({
                "method": "hub.routing.deliver",
                "supervisor": supervisor_target,
                "worker": worker_id,
                "source": source,
                "seq": seq,
                "outcome": "fallback_watermark_conflict"
            }),
        )?;
        return Ok(supervisor_target.to_owned());
    }
    tx.execute(
        "INSERT INTO diverted_watermarks(worker, source, seq) VALUES(?1, ?2, ?3)
         ON CONFLICT(worker, source) DO UPDATE SET seq=excluded.seq",
        params![worker_id, source, seq.to_string()],
    )?;
    Ok(worker_id.clone())
}

impl Store {
    pub fn grant_worker_capability(&mut self, cap: &HubWorkerCapability) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        grant_worker_capability_in(&tx, cap)?;
        tx.commit()?;
        Ok(())
    }

    pub fn revoke_worker_capability(&mut self, supervisor: &str, worker: &str) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = revoke_worker_capability_in(&tx, supervisor, worker)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn revoke_all_worker_capabilities_for(&mut self, coglet: &str) -> Result<usize> {
        if !valid_coglet_id(coglet) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = revoke_all_for_coglet_in(&tx, coglet)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn revoke_all_worker_capabilities_for_peer(&mut self, peer_str: &str) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = revoke_all_for_peer_in(&tx, peer_str)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn worker_capabilities(&self, supervisor: &str) -> Result<Vec<HubWorkerCapability>> {
        let mut q = self.db.prepare(
            "SELECT worker, generation, prefixes_json
             FROM worker_capabilities
             WHERE supervisor=?1
             ORDER BY worker",
        )?;
        q.query_map([supervisor], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .map(|row| {
            let (worker, gen_s, prefixes_s) = row?;
            Ok(HubWorkerCapability {
                supervisor: supervisor.to_owned(),
                worker,
                generation: number(gen_s)?,
                allowed_prefixes: serde_json::from_str(&prefixes_s)?,
            })
        })
        .collect()
    }

    pub fn apply_hub_routing(&mut self, supervisor: &str, action: &Value) -> Result<Value> {
        self.apply_hub_routing_at(supervisor, action, None)
    }

    pub fn apply_hub_routing_at(
        &mut self,
        supervisor: &str,
        action: &Value,
        runtime_logical_now: Option<u64>,
    ) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = apply_hub_routing_in(
            &tx,
            supervisor,
            action,
            &RouteApplyOptions {
                actor: supervisor,
                ticket: None,
                runtime_logical_now,
                trusted_unix: None,
                require_clock: false,
                require_live_authority: false,
            },
        )?;
        tx.commit()?;
        outcome
    }

    pub fn hub_routing_state(&self, supervisor: &str) -> Result<(u64, String, ErlangMailTable)> {
        let row: Option<(String, String, String)> = self
            .db
            .query_row(
                "SELECT epoch, revision, compiled_json FROM hub_mail_routes WHERE supervisor=?1",
                [supervisor],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match row {
            Some((ep, rev, json_s)) => Ok((number(ep)?, rev, serde_json::from_str(&json_s)?)),
            None => {
                let default_t = ErlangMailTable::default_self();
                let rev = revision_sha256(&default_t);
                Ok((0, rev, default_t))
            }
        }
    }
}
