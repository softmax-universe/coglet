//! Request transport correlation retains the original common action correlation.
//! No wire field is added. Existing prepared/attempted messages keep their exact
//! original correlation/bytes; old rows cannot be upgraded into native evidence.
//! A correlation is metadata, never execution authority: native admission still
//! authenticates the complete original action through the original runtime.
use super::*;
#[cfg(test)]
#[path = "request_correlation_tests.rs"]
mod tests;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_request_correlations(
            role TEXT NOT NULL, request TEXT NOT NULL, correlation TEXT NOT NULL,
            PRIMARY KEY(role,request));
         CREATE TRIGGER IF NOT EXISTS work_request_correlations_u BEFORE UPDATE ON work_request_correlations
            BEGIN SELECT RAISE(ABORT,'Work request correlation is immutable'); END;
         CREATE TRIGGER IF NOT EXISTS work_request_correlations_d BEFORE DELETE ON work_request_correlations
            BEGIN SELECT RAISE(ABORT,'Work request correlation is permanent'); END;
         CREATE TRIGGER IF NOT EXISTS work_request_correlations_i BEFORE INSERT ON work_request_correlations
            WHEN EXISTS(SELECT 1 FROM work_request_correlations WHERE role=NEW.role AND request=NEW.request)
            BEGIN SELECT RAISE(ABORT,'Work request correlation replacement'); END;",
    )?;
    Ok(())
}

pub(super) fn retained(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT correlation FROM work_request_correlations WHERE role=?1 AND request=?2",
            params![role.as_str(), request],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn retain_executor(
    tx: &Transaction<'_>,
    request: &str,
    correlation: Option<&str>,
    existing: bool,
) -> Result<()> {
    let old = retained(tx, WorkRole::Executor, request)?;
    if let Some(old) = old {
        if Some(old.as_str()) != correlation {
            return Err(Error::Conflict(0));
        }
        return Ok(());
    }
    // Recovery of a legacy staged row has no correlation. Never fabricate one
    // or retrofit an already claimed/assigned original under a new meaning.
    if existing || correlation.is_none() {
        return Ok(());
    }
    let correlation = correlation.ok_or(Error::Denied)?;
    if !valid_common("correlation-id", correlation) {
        return Err(Error::Invalid);
    }
    if tx.execute(
        "INSERT INTO work_request_correlations VALUES('executor',?1,?2)",
        params![request, correlation],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}

pub(super) fn dispatch(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    kind: MsgKind,
) -> Result<String> {
    // Retry/reopen always uses the historical message; no re-key or clock repair.
    let previous: Option<String> = tx
        .query_row(
            "SELECT corr FROM work_router_msgs WHERE role=?1 AND request=?2 AND kind=?3",
            params![role.as_str(), request, kind.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(correlation) = previous {
        return Ok(correlation);
    }
    if kind != MsgKind::Request {
        return Ok(derived_corr(kind.as_str(), request));
    }
    let (item, link) = guard_item(tx, role, request)?;
    if link.private.is_some()
        || browser::contains(tx, role, request)?
        || !matches!(
            item.body.as_ref().and_then(|v| v["kind"].as_str()),
            Some("ask" | "remember" | "recall")
        )
    {
        return Ok(request.to_owned());
    }
    // Upgrade/recovery can find the legacy peering preparation committed BEFORE
    // WorkRouter's attempted row. Those bytes are already possibly sent: keep
    // the old key rather than emitting the same request under a second identity.
    let legacy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM peering_outbound WHERE sender=?1 AND origin=?2 AND correlation_id=?3)",
        params![link.local_router,link.origin,request], |r| r.get(0),
    )?;
    if legacy {
        return Ok(request.to_owned());
    }
    let row: Option<(String,String)> = tx.query_row(
        "SELECT correlation,envelope FROM work_adapter_actions WHERE request=?1 AND coglet=?2 AND accepted=1 AND capability='intent.request'",
        params![request,link.origin], |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional()?;
    let correlation = if let Some((correlation, envelope)) = row {
        let envelope: Value = serde_json::from_str(&envelope)?;
        let action = &envelope["act"]["action"];
        if action["coglet"] != link.origin
            || action["args"] != *item.body.as_ref().ok_or(Error::Denied)?
            || action["correlation_id"] != correlation
            || !valid_common("correlation-id", &correlation)
        {
            return Err(Error::Denied);
        }
        correlation
    } else {
        // Legacy trusted-local body-only admission remains supported, but cannot
        // create the native original-emission evidence required by WorkExecutor.
        request.to_owned()
    };
    // The message table's global correlation key must not alias another request
    // or kind. Refuse before prepare/send; never mutate another attempt's state.
    let collision: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_router_msgs WHERE corr=?1)",
        [&correlation],
        |r| r.get(0),
    )?;
    if collision {
        return Err(Error::Conflict(0));
    }
    Ok(correlation)
}

impl Store {
    /// Current unattempted native candidate, assembled only from authenticated
    /// retained peering bytes. This is not a deadline mapping or effect permit.
    /// The receiver must subsequently calibrate with the exact live origin peer
    /// and recheck all Store/native custody during once-only admission.
    pub fn work_executor_original(&mut self, consumer: &Witness, request: &str) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        if item.state != "claimed"
            || item.attempted
            || item.cancel
            || item.terminal.is_some()
            || !matches!(
                item.body.as_ref().and_then(|v| v["kind"].as_str()),
                Some("ask" | "remember" | "recall")
            )
            || link.private.is_some()
            || browser::guard(&tx, WorkRole::Executor, request)?
            || browser_local::pair(&tx, &link)?.is_some()
        {
            return Err(Error::Denied);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::DeadlineExceeded)?
            .as_secs();
        check_link_witness(&tx, &link, Some(consumer), Some(now))?;
        crate::peering::authorize_disclosure_in(
            &tx,
            &inbound_pin(&link, false),
            &link.recv_actor,
            link.recv_ticket.as_deref(),
            None,
            true,
        )?;
        let correlation = retained(&tx, WorkRole::Executor, request)?.ok_or(Error::Unavailable)?;
        let action = json!({"capability":"intent.request","coglet":link.origin,
            "args":item.body.ok_or(Error::Denied)?,"correlation_id":correlation});
        tx.commit()?;
        Ok(action)
    }
}
