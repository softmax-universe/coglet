//! Original evidence clock custody, not probation or receipt recovery.
//! A committed pending guard covers EVERY observation for the entire live owner
//! lifetime. Callback observations never write: they are safe inside the existing
//! signing writer/fence. A crash, Drop, sampler fault or failed retirement leaves
//! pending durable, including when an uncertainty diagnostic cannot be written.
use super::AuthorityEpoch;
use crate::{Error, Result, Store, audit};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::json;
use std::sync::{Arc, Mutex};

type Sample = dyn Fn() -> Result<(String, u64)> + Send + Sync;
type Callback = Arc<dyn Fn() -> Result<u64> + Send + Sync>;
struct State {
    boot: String,
    high: u64,
    uncertain: bool,
}
struct Owner {
    // Autocommit read-only handle: no transaction/reader snapshot survives a
    // callback. Reopening SQLite for every gate check can age native health.
    reader: Mutex<Connection>,
    epoch: Arc<AuthorityEpoch>,
    generation: u64,
    sample: Arc<Sample>,
    state: Mutex<State>,
}

/// Non-reconstructible original source. Keep it until all original Operator,
/// retained/restore authorities and installed qualifications have terminated.
/// Explicit retirement consumes it; dropping it deliberately does NOT clear the
/// guard. There is no reset/reanchor API, fallback, or authority from reports.
pub struct OriginalClockSource(Arc<Owner>);
impl OriginalClockSource {
    /// Fresh original-source observation, never a retained report timestamp.
    pub fn now_ms(&self) -> Result<u64> {
        self.0.read()
    }
    /// Qualification-only sampler pinned at acquisition, never a replacement.
    #[cfg(feature = "qualification-test-support")]
    pub fn qualification_sample(
        store: &mut Store,
        epoch: Arc<AuthorityEpoch>,
        sample: Arc<Sample>,
    ) -> Result<Self> {
        Self::acquire(store, epoch, sample)
    }
    pub fn open(store: &mut Store, epoch: Arc<AuthorityEpoch>) -> Result<Self> {
        Self::acquire(
            store,
            epoch,
            Arc::new(|| {
                let (boot, micros) =
                    coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Denied)?;
                Ok((boot, micros / 1000))
            }),
        )
    }
    fn acquire(store: &mut Store, epoch: Arc<AuthorityEpoch>, sample: Arc<Sample>) -> Result<Self> {
        if !epoch.same_store(store) {
            return Err(Error::Denied);
        }
        let generation = epoch.current()?;
        let time = crate::kernel::promotion::acquire_source(&mut store.db, || sample())?;
        Ok(Self(Arc::new(Owner {
            reader: Mutex::new(Connection::open_with_flags(
                &epoch.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?),
            epoch,
            generation,
            sample,
            state: Mutex::new(State {
                boot: time.boot_identity().into(),
                high: time.continuous_ms(),
                uncertain: false,
            }),
        })))
    }
    pub(super) fn callback(&self, epoch: &AuthorityEpoch) -> Result<Callback> {
        if epoch.path != self.0.epoch.path
            || epoch.id != self.0.epoch.id
            || epoch.current()? != self.0.generation
        {
            return Err(Error::Denied);
        }
        let owner = self.0.clone();
        Ok(Arc::new(move || owner.read()))
    }
    /// Retire only after every callback owner is gone. Even an unsuccessful
    /// retirement consumes the source and leaves durable uncertainty; no retry.
    /// No writer is held across receiver I/O (there is no I/O to a receiver here).
    pub fn retire(self, store: &mut Store) -> Result<()> {
        let owner = Arc::try_unwrap(self.0).map_err(|_| Error::Denied)?;
        if !owner.epoch.same_store(store) {
            return Err(Error::Denied);
        }
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ms = owner.observe(&tx)?;
        tx.execute(
            "UPDATE promotion_supervisor_clock SET high_ms=?1 WHERE singleton=1",
            [ms.to_string()],
        )?;
        audit(
            &tx,
            json!({"method":"local.optimizer.clock.retire","authority":owner.epoch.id,
            "generation":owner.generation,"continuous_ms":ms}),
        )?;
        tx.execute(
            "UPDATE promotion_clock_check SET pending=0 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}
impl Owner {
    fn read(&self) -> Result<u64> {
        let db = self.reader.lock().map_err(|_| Error::Denied)?;
        self.observe(&db)
    }
    fn observe(&self, db: &Connection) -> Result<u64> {
        // Serialize samplers, not just fetch_max: out-of-order callbacks cannot
        // mistake scheduling order for an OS regression. Lock order is always
        // Store writer (if present), then this read-only sampler lock.
        let mut state = self.state.lock().map_err(|_| Error::Denied)?;
        if state.uncertain {
            return Err(Error::Denied);
        }
        let result = (|| {
            let (boot, high, faulted, pending): (String,String,bool,bool) = db.query_row(
                "SELECT boot,high_ms,faulted,pending FROM promotion_supervisor_clock JOIN promotion_clock_check USING(singleton) WHERE singleton=1",
                [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            let high: u64 = high.parse().map_err(|_| Error::Denied)?;
            let generation: String = db.query_row(
                "SELECT generation FROM optimizer_authority_epochs_v1 WHERE id=?1",
                [&self.epoch.id],
                |r| r.get(0),
            )?;
            if faulted
                || !pending
                || boot != state.boot
                || generation != self.generation.to_string()
            {
                return Err(Error::Denied);
            }
            let (boot, ms) = (self.sample)()?;
            if boot != state.boot || ms < state.high || ms < high {
                return Err(Error::Denied);
            }
            state.high = ms;
            Ok(ms)
        })();
        if result.is_err() {
            state.uncertain = true;
        }
        result
    }
}

#[cfg(test)]
mod tests;
