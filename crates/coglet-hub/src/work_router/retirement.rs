//! ADR-0053 trusted-local custody. Never execution completion or remote settlement.
use super::*;
use coglet_runtime::{DeviceHandler, WorkRetirementAdmission, WorkRetirementBinding};
#[path = "retirement_admin.rs"]
mod admin;
use admin::AdministrativeAuthority;
pub use admin::WorkRetirementPolicy;

#[cfg(test)]
#[path = "retirement_tests.rs"]
mod tests;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_retirement_policy(request TEXT PRIMARY KEY, policy TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS work_router_retirements(
            role TEXT NOT NULL CHECK(role='executor'), request TEXT NOT NULL,
            binding TEXT NOT NULL, operator TEXT NOT NULL, reason TEXT NOT NULL,
            PRIMARY KEY(role,request));
         CREATE TRIGGER IF NOT EXISTS work_retirements_u BEFORE UPDATE ON work_router_retirements
            BEGIN SELECT RAISE(ABORT,'immutable Work retirement'); END;
         CREATE TRIGGER IF NOT EXISTS work_retirements_d BEFORE DELETE ON work_router_retirements
            BEGIN SELECT RAISE(ABORT,'permanent Work retirement'); END;
         CREATE TRIGGER IF NOT EXISTS work_retired_item_u BEFORE UPDATE ON work_router_items
            WHEN EXISTS(SELECT 1 FROM work_router_retirements r WHERE r.role=OLD.role AND r.request=OLD.request)
            BEGIN SELECT RAISE(ABORT,'retired Work custody'); END;
         CREATE TRIGGER IF NOT EXISTS work_retired_msg_i BEFORE INSERT ON work_router_msgs
            WHEN EXISTS(SELECT 1 FROM work_router_retirements r WHERE r.role=NEW.role AND r.request=NEW.request)
            BEGIN SELECT RAISE(ABORT,'retired Work publication'); END;",
    )?;
    Ok(())
}

pub(super) fn contains(db: &Connection, role: WorkRole, request: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_router_retirements WHERE role=?1 AND request=?2)",
        params![role.as_str(), request],
        |r| r.get(0),
    )?)
}

pub(super) fn authorize(
    tx: &Transaction<'_>,
    link: &WorkLink,
    operator: &Witness,
    unix_s: Option<u64>,
) -> Result<()> {
    let pin = WitnessPin::of(operator);
    if link.role != WorkRole::Executor
        || link.private.is_some()
        || pin.method != "manage.write"
        || pin.hub != link.witness.hub
        || pin.device != link.witness.device
        || pin.target != link.executor
        || link.witness.target != link.executor
        || pin == link.witness
        || link.local_router != format!("hub:{}", pin.hub)
    {
        return Err(Error::Denied);
    }
    // Original consumer authority is mandatory, independent of the additional
    // current administrative authority. No original execution deadline is renewed.
    check_link_witness(tx, link, None, unix_s)?;
    check_witness(tx, &pin, Some(operator), unix_s)?;
    crate::peering::authorize_disclosure_in(
        tx,
        &inbound_pin(link, false),
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        None,
        true,
    )
}

// ADR-0053 Amendment B: one owner-qualified historical SQL locator. This is
// not an alias or authority grant: the original row is never re-keyed, and the
// ordinary current-authority/native-barrier checks still run. Pin the complete
// recomputed link as well as the original request and Witness so a changed route
// cannot borrow the exceptional locator. All other rows retain derived-ID checks.
fn original_locator_matches(locator: &str, body: &Value, link: &WorkLink) -> Result<bool> {
    let derived = link.id()?;
    if derived == locator {
        return Ok(true);
    }
    Ok(
        locator == "3fb44c86512ca89aed758a288db39a77c87f9c7a3568434216fbf328e6a78f8c"
            && derived == "f340aaaaa8bbccf1f2f3dde51c18c5ee9b9ae55c37d017c3e09b56e82e9f5d50"
            && digest(&serde_json::to_value(link)?)?
                == "d39964a1df7abe827f17241e2eaaa34aa956641e5f525de9f8bea5ad069beaf5"
            && body["request"] == "94d8d4add0ce0ba89894e96d76956818"
            && body["call"] == "e18b70e3c36a4f5eb36c4c285533e44e"
            && body["turn"] == "0bdcfdeebe444325872c8719bf19770a"
            && body["epoch"] == 16
            && digest(body)? == "5489882b610da76fc8da4058c1e87d0cd185bd2d076ffc1655345d3e03af26b6"
            && link.witness.digest()?
                == "2357d74fc9e4a4c805aba44b3e6649bfc296ad20dd133058f73c924aa897e724",
    )
}

pub(super) fn retained_original(
    tx: &Transaction<'_>,
    request: &str,
) -> Result<(Value, String, u64, WorkLink)> {
    let item = load_item(tx, WorkRole::Executor, request)?.ok_or(Error::Denied)?;
    let link = load_link(tx, &item.link)?;
    if item.state != "assigned"
        || !item.attempted
        || item.cancel
        || item.terminal.is_some()
        || item.remote_terminal
        || link.private.is_some()
        || link.role != WorkRole::Executor
        || link.witness.digest()? != item.witness_digest
        || browser::contains(tx, WorkRole::Executor, request)?
        || browser_local::pair(tx, &link)?.is_some()
    {
        return Err(Error::Denied);
    }
    let body = item.body.ok_or(Error::Denied)?;
    catalog::validate_tuple(&body)?;
    catalog::validate_opt(tx, &item.link, "intent.request", &body)?;
    if field(&body, "request")? != request
        || field(&body, "owner")? != link.owner
        || field(&body, "executor")? != link.executor
        || digest(&body)? != item.digest
        || num(&body, "deadline")? != item.deadline
        || item.deadline.checked_add_signed(link.clock_offset) != Some(item.local_deadline)
        || !original_locator_matches(&item.link, &body, &link)?
    {
        return Err(Error::Denied);
    }
    // Initial profile has no dispatched reports or transport ambiguities. They
    // cannot be silently consumed by administrative retirement.
    let messages: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_router_msgs WHERE role='executor' AND request=?1)
         OR EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE request=?1)
         OR EXISTS(SELECT 1 FROM work_memory_deliveries_v1 WHERE request=?1)
         OR EXISTS(SELECT 1 FROM work_adapter_actions WHERE request=?1 AND capability='intent.complete' AND accepted=1)",
        [request],
        |r| r.get(0),
    )?;
    if messages {
        return Err(Error::Denied);
    }
    Ok((body, item.witness_digest, item.local_deadline, link))
}

/// Startup accepts at most one retired assignment in this initial recovery
/// profile. Every exemption is joined to the actual authenticated live WAL;
/// the relation alone never weakens the ordinary pending-work predicate.
pub(crate) fn startup(
    tx: &Transaction<'_>,
    endpoint: Option<&coglet_runtime::WorkBarrierEndpoint>,
    unix_s: Option<u64>,
) -> Result<Option<(String, coglet_runtime::VerifiedWorkBarrier)>> {
    let mut stmt = tx.prepare(
        "SELECT request,binding,operator FROM work_router_retirements ORDER BY request LIMIT 2",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() != 1 {
        return Err(Error::Denied);
    }
    let (request, raw, op) = &rows[0];
    let binding: WorkRetirementBinding = serde_json::from_str(raw)?;
    let operator: AdministrativeAuthority = serde_json::from_str(op)?;
    let (body, witness, deadline, link) = retained_original(tx, request)?;
    if binding.request != body
        || binding.request_digest != digest(&body)?
        || binding.link != serde_json::to_value(&link)?
        || binding.link_digest != digest(&serde_json::to_value(&link)?)?
        || binding.witness_digest != witness
        || binding.local_deadline != deadline
    {
        return Err(Error::Denied);
    }
    operator.authorize(tx, &link, &binding, unix_s)?;
    let guard = coglet_runtime::VerifiedWorkBarrier::acquire_mapped(
        endpoint.ok_or(Error::Denied)?,
        &binding,
        Some(operator.custodian(&link)),
    )
    .map_err(|_| Error::Denied)?;
    Ok(Some((request.clone(), guard)))
}

impl Store {
    /// Offline trusted-local operator API, never registered as a guest/peer RPC.
    /// `operator` is an explicit current manage.write Witness for this executor,
    /// additional to the retained consumer. `admission` owns the authenticated
    /// canonical native WAL. Caller must sample CURRENT Unix time, never infer a
    /// new execution clock. The native barrier commits before immutable SQL.
    /// Startup separately requires the authenticated live original-WAL verifier.
    pub fn work_router_retire_unknown(
        &mut self,
        request: &str,
        operator: &Witness,
        reason: &str,
        handler: &DeviceHandler,
        admission: &WorkRetirementAdmission,
        unix_s: impl FnMut() -> Option<u64>,
    ) -> Result<Value> {
        self.retire_unknown_authorized(
            request,
            AdministrativeAuthority::Witness(WitnessPin::of(operator)),
            reason,
            handler,
            admission,
            unix_s,
        )
    }
    fn retire_unknown_authorized(
        &mut self,
        request: &str,
        operator: AdministrativeAuthority,
        reason: &str,
        handler: &DeviceHandler,
        admission: &WorkRetirementAdmission,
        mut unix_s: impl FnMut() -> Option<u64>,
    ) -> Result<Value> {
        if reason.is_empty() || reason.len() > 1024 || reason.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (body, witness_digest, local_deadline, link) = retained_original(&tx, request)?;
        let binding = admission
            .bind_original_work(
                body,
                serde_json::to_value(&link)?,
                witness_digest,
                local_deadline,
            )
            .map_err(|_| Error::Denied)?;
        operator.authorize(&tx, &link, &binding, unix_s())?;
        // Exact mapping is checked against authenticated native metadata BEFORE
        // install=true can append a barrier. Post-append comparison is too late.
        if admission.custodian() != operator.custodian(&link) {
            return Err(Error::Denied);
        }
        let op = serde_json::to_string(&operator)?;
        let serialized = serde_json::to_string(&binding)?;
        let old: Option<(String, String, String)> = tx.query_row(
            "SELECT binding,operator,reason FROM work_router_retirements WHERE role='executor' AND request=?1",
            [request], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional()?;
        if old
            .as_ref()
            .is_some_and(|r| r != &(serialized.clone(), op.clone(), reason.to_owned()))
        {
            return Err(Error::Conflict(0));
        }
        // Startup can authenticate only one retirement in this initial profile.
        // Refuse a second distinct disposition BEFORE installing its WAL barrier;
        // exact retries retain the already-consumed request and remain legal.
        if old.is_none()
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_router_retirements)",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Error::Denied);
        }
        handler.with_original_work_retirement(admission, &binding, true, |proof| {
            // Preserve the Store error type, while the native callback retains
            // WAL custody until after SQL commit (including fsync failures).
            Ok((|| -> Result<Value> {
                if proof.binding() != &binding
                    || proof.custodian() != Some(operator.custodian(&link))
                { return Err(Error::Denied); }
                operator.authorize(&tx, &link, &binding, unix_s())?;
                if old.is_none() {
                    let n = tx.execute(
                        "INSERT INTO work_router_retirements(role,request,binding,operator,reason) VALUES('executor',?1,?2,?3,?4)",
                        params![request,serialized,op,reason],
                    )?;
                    if n != 1 { return Err(Error::Unavailable); }
                    audit(&tx, json!({"method":"work_router.retire_unknown","request":request,
                        "binding_digest":digest(&serde_json::to_value(&binding)?)?,
                        "operator":operator,"reason":reason,
                        "administrative_disposition":"retired_unknown",
                        "execution_evidence":"unknown","remote_settlement":"not_established"}))?;
                }
                tx.commit()?;
                Ok(json!({"request":request,"administrative_disposition":"retired_unknown",
                    "execution_evidence":"unknown","remote_settlement":"not_established"}))
            })())
        }).map_err(|_| Error::Unavailable)?
    }
}
