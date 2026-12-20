//! Durable supervisor time in the sole hub Store, not transport Instant or wall
//! time. This foundation does not activate code or supervise probation by itself.
use crate::{Error, Result, audit, kernel::Kernel};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;

/// One committed local observation, not a lease or runtime logical timestamp.
/// Future promotion/probation transitions must resample within their own writer
/// transaction; retaining this value never grants authority for a later effect.
#[derive(Clone, Debug)]
pub struct SupervisorTime {
    boot: String,
    continuous_ms: u64,
}
impl SupervisorTime {
    pub fn boot_identity(&self) -> &str {
        &self.boot
    }
    pub fn continuous_ms(&self) -> u64 {
        self.continuous_ms
    }
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_clock_check(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        pending INTEGER NOT NULL CHECK(pending IN (0,1)),
        reported INTEGER NOT NULL CHECK(reported IN (0,1)));
        CREATE TRIGGER IF NOT EXISTS promotion_clock_check_no_delete
            BEFORE DELETE ON promotion_clock_check BEGIN SELECT RAISE(ABORT,'retained clock check'); END;
        CREATE TRIGGER IF NOT EXISTS promotion_clock_check_no_replace
            BEFORE INSERT ON promotion_clock_check WHEN EXISTS(SELECT 1 FROM promotion_clock_check)
            BEGIN SELECT RAISE(ABORT,'retained clock check'); END;
        CREATE TABLE IF NOT EXISTS promotion_supervisor_clock(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), boot TEXT NOT NULL,
        origin_ms TEXT NOT NULL, high_ms TEXT NOT NULL,
        faulted INTEGER NOT NULL CHECK(faulted IN (0,1)));
        CREATE TRIGGER IF NOT EXISTS promotion_supervisor_clock_no_delete
            BEFORE DELETE ON promotion_supervisor_clock BEGIN SELECT RAISE(ABORT,'retained supervisor clock'); END;
        CREATE TRIGGER IF NOT EXISTS promotion_supervisor_clock_no_replace
            BEFORE INSERT ON promotion_supervisor_clock WHEN EXISTS(SELECT 1 FROM promotion_supervisor_clock)
            BEGIN SELECT RAISE(ABORT,'retained supervisor clock'); END;
        CREATE TRIGGER IF NOT EXISTS promotion_supervisor_clock_pin
            BEFORE UPDATE ON promotion_supervisor_clock
            WHEN NEW.singleton != OLD.singleton OR NEW.boot != OLD.boot OR NEW.origin_ms != OLD.origin_ms OR NEW.faulted < OLD.faulted
            BEGIN SELECT RAISE(ABORT,'immutable supervisor anchor'); END;")?;
    Ok(())
}

fn integer(s: &str) -> Result<u64> {
    let n = s.parse::<u64>().map_err(|_| Error::Invalid)?;
    if n.to_string() != s {
        return Err(Error::Invalid);
    }
    Ok(n)
}

/// Write-ahead uncertainty guard. No OS sample may occur unless this COMMIT
/// succeeded. A crash, unavailable sampler or failed later audit/COMMIT leaves
/// the guard pending, so another connection/reopened process cannot forget an
/// observed regression just because its diagnostic could not be persisted.
/// A competing observation may refuse while the owner is in flight; it cannot
/// clear the guard or manufacture a definitive crash diagnosis.
fn begin_check(db: &mut Connection, reacquire: bool) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let check: Option<(bool, bool)> = tx
        .query_row(
            "SELECT pending,reported FROM promotion_clock_check WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((true, reported)) = check {
        if !reacquire {
            if !reported {
                audit(
                    &tx,
                    json!({"method":"operator.promotion_clock","outcome":"uncertain",
                    "reason":"uncompleted_or_inflight_observation"}),
                )?;
                tx.execute(
                    "UPDATE promotion_clock_check SET reported=1 WHERE singleton=1",
                    [],
                )?;
                tx.commit()?;
            }
            return Err(Error::Denied);
        }
        // Original-source reacquisition by the single process-exclusive owner:
        // the previous owner crashed/dropped. The pinned anchor, durable fault
        // flag and boot/high-water regression checks below still refuse; the
        // anchor is never reset and the reacquisition is audited.
        audit(
            &tx,
            json!({"method":"operator.promotion_clock","outcome":"reacquired",
            "reason":"previous_owner_not_retired"}),
        )?;
    }
    let faulted: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM promotion_supervisor_clock WHERE faulted=1)",
        [],
        |r| r.get(0),
    )?;
    if faulted {
        return Err(Error::Denied);
    }
    if check.is_none() {
        tx.execute("INSERT INTO promotion_clock_check VALUES(1,1,0)", [])?;
    } else {
        tx.execute(
            "UPDATE promotion_clock_check SET pending=1,reported=0 WHERE singleton=1",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Sampling occurs AFTER IMMEDIATE writer admission, so blocked writers cannot
/// bring a stale pre-lock sample into the retained high-water. Exposed only within
/// this module until a transition can share this exact transaction and audit.
fn sample_and_commit(
    db: &mut Connection,
    sample: impl FnOnce() -> Result<(String, u64)>,
) -> Result<SupervisorTime> {
    sample_with_custody(db, sample, false)
}

#[cfg(feature = "optimizer-operator")]
pub(crate) fn acquire_source(
    db: &mut Connection,
    sample: impl FnOnce() -> Result<(String, u64)>,
) -> Result<SupervisorTime> {
    sample_with_custody(db, sample, true)
}

fn sample_with_custody(
    db: &mut Connection,
    sample: impl FnOnce() -> Result<(String, u64)>,
    retain_pending: bool,
) -> Result<SupervisorTime> {
    begin_check(db, retain_pending)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let retained: Option<(String,String,String,bool)> = tx.query_row(
        "SELECT boot,origin_ms,high_ms,faulted FROM promotion_supervisor_clock WHERE singleton=1",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).optional()?;
    if retained.as_ref().is_some_and(|r| r.3) {
        return Err(Error::Denied);
    }
    let (boot, ms) = sample()?;
    if boot.is_empty()
        || boot.len() > 128
        || !boot
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-:._".contains(&b))
    {
        return Err(Error::Invalid);
    }
    let (origin, high) = if let Some((old_boot, origin, high, _)) = &retained {
        let (origin, high) = (integer(origin)?, integer(high)?);
        if high < origin {
            return Err(Error::Invalid);
        }
        if *old_boot != boot || ms < high {
            // Never automatically reanchor after an uncertain epoch, even if a
            // later sample looks healthy. No reset API is authorized here.
            tx.execute(
                "UPDATE promotion_supervisor_clock SET faulted=1 WHERE singleton=1",
                [],
            )?;
            audit(
                &tx,
                json!({"method":"operator.promotion_clock","outcome":"uncertain",
                "reason":if *old_boot != boot {"boot_changed"} else {"clock_regressed"}}),
            )?;
            tx.execute(
                "UPDATE promotion_clock_check SET pending=0 WHERE singleton=1",
                [],
            )?;
            tx.commit()?;
            return Err(Error::Denied);
        }
        (origin, high)
    } else {
        let inflight: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM promotion_state WHERE state IN ('activating','probation','rollback_required','rolling_back'))",[],|r|r.get(0))?;
        if inflight {
            return Err(Error::Denied);
        }
        (ms, ms)
    };
    if retained.is_none() {
        tx.execute(
            "INSERT INTO promotion_supervisor_clock VALUES(1,?1,?2,?3,0)",
            params![boot, origin.to_string(), ms.to_string()],
        )?;
    } else {
        tx.execute(
            "UPDATE promotion_supervisor_clock SET high_ms=?1 WHERE singleton=1",
            [ms.to_string()],
        )?;
    }
    audit(
        &tx,
        json!({"method":"operator.promotion_clock","outcome":"observed",
        "continuous_ms":ms,"previous_ms":high,"initial":retained.is_none()}),
    )?;
    tx.execute(
        "UPDATE promotion_clock_check SET pending=?1 WHERE singleton=1",
        [retain_pending],
    )?;
    tx.commit()?;
    Ok(SupervisorTime {
        boot,
        continuous_ms: ms,
    })
}

impl Kernel {
    /// Trusted-local clock observation with durable epoch/high-water and atomic
    /// audit. No wire endpoint, clock override, policy activation or wall fallback.
    /// Runs on the existing bounded blocking executor. On any error the caller
    /// must not complete probation; active-candidate output containment remains
    /// the supervisor's responsibility (not implemented by this observation API).
    pub async fn promotion_time(&self) -> Result<SupervisorTime> {
        self.work(|s| {
            sample_and_commit(&mut s.store.db, || {
                let (boot, micros) =
                    coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Denied)?;
                Ok((boot, micros / 1000))
            })
        })
        .await
    }
}

#[cfg(test)]
#[path = "supervisor_clock_tests.rs"]
mod tests;
