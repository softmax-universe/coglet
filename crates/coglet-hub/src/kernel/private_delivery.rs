//! Captured, exact-event local acknowledgments. No wire token or export lease.
use super::*;

/// Opaque evidence that this exact Store returned one private event under the
/// given scope. Not serializable or caller-constructible; cloning preserves the
/// original capture. The event digest binds its original correlation and bytes.
/// Holding this token never bypasses the current durable ownership check.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateDeliveryToken {
    store: Vec<u8>,
    target: String,
    source: String,
    epoch: u64,
    row: i64,
    event_sha256: [u8; 32],
}
impl std::fmt::Debug for PrivateDeliveryToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrivateDeliveryToken { .. }")
    }
}

fn identity(db: &Connection) -> Result<Vec<u8>> {
    let bytes: Vec<u8> = db.query_row(
        "SELECT nonce FROM private_delivery_identity WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if bytes.len() != 32 {
        return Err(Error::Denied);
    }
    Ok(bytes)
}

impl Store {
    /// Epoch-bound snapshot, NOT an export lease. A publisher must recheck at
    /// final disclosure. Each token acknowledges ONLY the event actually captured,
    /// never an unobserved range or a caller-selected watermark.
    pub(crate) fn private_deliveries(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
    ) -> Result<Vec<(PrivateDeliveryToken, Value)>> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.private_scope(target, source, epoch)?;
        let store = identity(&tx)?;
        let mut q = tx.prepare(
            "SELECT id,event FROM events WHERE target=?1 AND private_source=?2 AND private_epoch=?3 ORDER BY id",
        )?;
        q.query_map(params![target, source, epoch.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (row, event) = row?;
            let token = PrivateDeliveryToken {
                store: store.clone(),
                target: target.to_owned(),
                source: source.to_owned(),
                epoch,
                row,
                event_sha256: Sha256::digest(event.as_bytes()).into(),
            };
            Ok((token, serde_json::from_str(&event)?))
        })
        .collect()
    }

    pub(crate) fn private_ack(
        &mut self,
        target: &str,
        source: &str,
        epoch: u64,
        token: &PrivateDeliveryToken,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let p = policy(&tx, source)?.ok_or(Error::Denied)?;
        if p.fenced
            || p.owner != target
            || p.epoch != epoch
            || token.target != target
            || token.source != source
            || token.epoch != epoch
            || token.store != identity(&tx)?
        {
            return Err(Error::Denied);
        }
        let retained: Option<String> = tx.query_row(
            "SELECT event FROM events WHERE id=?1 AND target=?2 AND private_source=?3 AND private_epoch=?4",
            params![token.row, target, source, epoch.to_string()],
            |r| r.get(0),
        ).optional()?;
        if let Some(event) = retained {
            let digest: [u8; 32] = Sha256::digest(event.as_bytes()).into();
            if digest != token.event_sha256 {
                return Err(Error::Denied);
            }
            let deleted = tx.execute(
                "DELETE FROM events WHERE id=?1 AND target=?2 AND private_source=?3 AND private_epoch=?4",
                params![token.row, target, source, epoch.to_string()],
            )?;
            if deleted != 1 {
                return Err(Error::Denied);
            }
            audit(
                &tx,
                json!({"method":"kernel.private_events.ack","target":target,
                "source":source,"epoch":epoch,"count":1,"outcome":"consumed"}),
            )?;
        }
        // A duplicate token consumes nothing. AUTOINCREMENT prevents deleted
        // row IDs from acquiring new meaning; current scope is still mandatory.
        tx.commit()?;
        Ok(())
    }
}
