//! Restart-continuous monotonic samples. Caller must hold the state-directory lock.
use crate::{Result, Store, presence::MonotonicSample};
use rusqlite::OptionalExtension;
use std::{path::Path, sync::Arc, time::Instant};

pub fn resume(root: &Path) -> Result<Arc<dyn Fn() -> Option<MonotonicSample> + Send + Sync>> {
    let mut store = Store::open(root.join("kernel.db"))?;
    let tx = store.db.transaction()?;
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT epoch,last_ms FROM presence_clock WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (epoch, prior) = match stored {
        Some((epoch, ms)) => (epoch, ms.parse::<u64>().map_err(|_| crate::Error::Invalid)?),
        None => {
            let epoch = hex::encode(crate::face_presence::random16());
            tx.execute(
                "INSERT INTO presence_clock(id,epoch,last_ms) VALUES(1,?1,'0')",
                [&epoch],
            )?;
            (epoch, 0)
        }
    };
    if epoch.len() != 32 || !epoch.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(crate::Error::Invalid);
    }
    tx.commit()?;
    let started = Instant::now();
    Ok(Arc::new(move || {
        Some(MonotonicSample {
            epoch: epoch.clone(),
            ms: prior.saturating_add(started.elapsed().as_millis().min(u64::MAX as u128) as u64),
        })
    }))
}
