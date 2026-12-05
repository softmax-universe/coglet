//! Scoped ownership of the existing supervisor write-ahead uncertainty guard.
//! No report import, second clock registry, authority recovery or wall fallback.
use super::supervisor_clock::{SupervisorTime, begin_check, integer, sample_and_commit};
use crate::{Error, Result, Store, audit};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

type Sample = Arc<dyn Fn() -> Result<(String, u64)> + Send + Sync>;
struct State {
    path: PathBuf,
    boot: String,
    origin: String,
    retained_high: String,
    high: u64,
    uncertain: bool,
    sample: Sample,
}
impl State {
    fn guard(&self, db: &Connection) -> Result<()> {
        let (pending, reported, boot, origin, high, faulted): (bool,bool,String,String,String,bool) = db.query_row(
            "SELECT c.pending,c.reported,s.boot,s.origin_ms,s.high_ms,s.faulted FROM promotion_clock_check c JOIN promotion_supervisor_clock s ON s.singleton=c.singleton WHERE c.singleton=1",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
        )?;
        if !pending
            || reported
            || faulted
            || boot != self.boot
            || origin != self.origin
            || high != self.retained_high
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn observe(&mut self) -> Result<u64> {
        if self.uncertain {
            return Err(Error::Denied);
        }
        let result = (|| {
            let db = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            self.guard(&db)?;
            let (boot, now) = (self.sample)()?;
            if boot != self.boot || now < self.high {
                return Err(Error::Denied);
            }
            self.high = now;
            Ok(now)
        })();
        if result.is_err() {
            self.uncertain = true;
        }
        result
    }
}

/// Trusted-local OS-domain evidence clock with durable crash uncertainty. Begin
/// and finish run OUTSIDE any Kernel/Store transaction on the bounded executor.
/// While live, callbacks are read-only and safe inside the original Store writer.
/// Keep this owner and the original Operator/authority through connection reopen;
/// never create authority from historical reports after process death.
///
/// Ordinary `Kernel::promotion_time` and another evidence session refuse while
/// this owns the guard. Native probation has its separate durable claim/clock.
/// Dropping this owner NEVER clears pending; abandoned/crashed sessions fail closed.
#[must_use = "retain through every authority user, then explicitly retire; drop leaves durable uncertainty"]
pub struct SupervisorEvidenceSession {
    state: Arc<Mutex<State>>,
}
impl SupervisorEvidenceSession {
    pub fn begin(store: &mut Store) -> Result<Self> {
        Self::begin_with(
            store,
            Arc::new(|| {
                let (boot, micros) =
                    coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Denied)?;
                Ok((boot, micros / 1000))
            }),
        )
    }
    fn begin_with(store: &mut Store, sample: Sample) -> Result<Self> {
        let path = PathBuf::from(store.db.path().ok_or(Error::Denied)?);
        if !path.is_absolute() {
            return Err(Error::Denied);
        }
        // Existing committed anchor/highwater, including missing-anchor/in-flight
        // refusal and any older pending/fault. No new reset or recovery path.
        let time = sample_and_commit(&mut store.db, || sample())?;
        begin_check(&mut store.db)?;
        let (origin, high): (String, String) = store.db.query_row(
            "SELECT origin_ms,high_ms FROM promotion_supervisor_clock WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if integer(&high)? != time.continuous_ms() || integer(&origin)? > time.continuous_ms() {
            return Err(Error::Denied);
        }
        Ok(Self {
            state: Arc::new(Mutex::new(State {
                path,
                boot: time.boot_identity().into(),
                origin,
                retained_high: high,
                high: time.continuous_ms(),
                uncertain: false,
                sample,
            })),
        })
    }
    /// Every returned callback owns a counted reference. Retirement cannot clear
    /// pending while ANY original Operator, authority, qualification or callback
    /// can still invoke it. No serialized token can create such a reference.
    pub(crate) fn source_for_store_path(
        &self,
        path: &std::path::Path,
    ) -> Result<Arc<dyn Fn() -> Result<u64> + Send + Sync>> {
        if self.state.lock().map_err(|_| Error::Denied)?.path != path {
            return Err(Error::Denied);
        }
        Ok(self.source())
    }
    fn source(&self) -> Arc<dyn Fn() -> Result<u64> + Send + Sync> {
        let state = self.state.clone();
        Arc::new(move || state.lock().map_err(|_| Error::Denied)?.observe())
    }
    pub fn now_ms(&self) -> Result<u64> {
        self.state.lock().map_err(|_| Error::Denied)?.observe()
    }
    /// Terminal retirement only, not gate rearm or clock recovery. Drop ALL source
    /// users first. A failed finish consumes the owner and leaves the existing
    /// guard/fault terminal; errors never authorize a new session or clear pending.
    pub fn finish(self, store: &mut Store) -> Result<SupervisorTime> {
        let mutex = Arc::try_unwrap(self.state).map_err(|_| Error::Denied)?;
        let mut state = mutex.into_inner().map_err(|_| Error::Denied)?;
        if store.db.path() != state.path.to_str() {
            return Err(Error::Denied);
        }
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let observed = (|| {
            state.guard(&tx)?;
            if state.uncertain {
                return Err(Error::Denied);
            }
            let (boot, now) = (state.sample)()?;
            if boot != state.boot || now < state.high {
                return Err(Error::Denied);
            }
            Ok(now)
        })();
        let now = match observed {
            Ok(now) => now,
            Err(_) => {
                // Committing a diagnostic is optional for safety: on any failure
                // the previously COMMITTED pending guard still refuses reopen.
                tx.execute(
                    "UPDATE promotion_supervisor_clock SET faulted=1 WHERE singleton=1",
                    [],
                )?;
                audit(
                    &tx,
                    json!({"method":"operator.promotion_clock","outcome":"uncertain","reason":"evidence_session_retirement"}),
                )?;
                tx.commit()?;
                return Err(Error::Denied);
            }
        };
        state.high = now;
        tx.execute(
            "UPDATE promotion_supervisor_clock SET high_ms=?1 WHERE singleton=1",
            [now.to_string()],
        )?;
        audit(
            &tx,
            json!({"method":"operator.promotion_clock","outcome":"observed","reason":"evidence_session_retired","continuous_ms":now}),
        )?;
        if tx.execute("UPDATE promotion_clock_check SET pending=0 WHERE singleton=1 AND pending=1 AND reported=0", params![])? != 1 {
            return Err(Error::Denied);
        }
        tx.commit()?;
        Ok(SupervisorTime::from_evidence(state.boot, now))
    }
}

#[cfg(test)]
#[path = "supervisor_evidence_tests.rs"]
mod tests;
