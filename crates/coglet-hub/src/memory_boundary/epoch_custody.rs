//! Append-only continuation ("epoch") custody for the persistent actor runner.
//!
//! The runtime exposes no public way to append inbox rows to a live, unsealed
//! WAL, so a later actor command batch runs in a NEW runtime epoch whose
//! initial files are the verified final files of the previous epoch. Epoch 0 is
//! the existing `scoped_memory_runtime` chain, untouched. Each epoch >= 1 has its
//! own immutable four-row chain (reserve, installed, begin, complete) bound to:
//! its own admitted intent, its exact runtime configuration, and the exact final
//! pin of the previous epoch (`parent`). Nothing here reads, writes or trusts
//! guest bytes; pins are host observations. No reset or reorder API exists.
use super::runtime_custody::RuntimePin;
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EpochEntry {
    original: String,
    parent: RuntimePin,
    pin: RuntimePin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    write_receipts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wal_location: Option<String>,
}

pub struct ActorEpochPreflight {
    target: String,
    epoch: u64,
    wal_location: String,
    clock_floor: u64,
    receipts: Vec<WriteReceipt>,
}

impl ActorEpochPreflight {
    pub fn receipts(&self) -> &[WriteReceipt] {
        &self.receipts
    }
}

/// Hard bound on continuation epochs per target (also bounds the chain walk).
pub const MAX_EPOCHS: u64 = 1024;

fn epoch_rows(tx: &Transaction<'_>, target: &str, epoch: u64) -> Result<Vec<(i64, String)>> {
    let mut q = tx.prepare(
        "SELECT sequence,body FROM scoped_memory_epochs WHERE target=?1 AND epoch=?2 ORDER BY sequence LIMIT 5",
    )?;
    let rows = q
        .query_map(params![target, epoch as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// True when the target has epoch-0 custody and every started epoch is complete.
/// A pending/begun epoch blocks new writes and new epochs (no reset API).
pub(super) fn custody_idle(tx: &Transaction<'_>, target: &str) -> Result<bool> {
    let base: i64 = tx.query_row(
        "SELECT COUNT(*) FROM scoped_memory_runtime WHERE target=?1",
        [target],
        |r| r.get(0),
    )?;
    if base != 4 {
        return Ok(false);
    }
    let latest: Option<i64> = tx.query_row(
        "SELECT MAX(epoch) FROM scoped_memory_epochs WHERE target=?1",
        [target],
        |r| r.get(0),
    )?;
    match latest {
        None => Ok(true),
        Some(e) => Ok(epoch_rows(tx, target, e as u64)?.len() == 4),
    }
}

fn final_pin_of_previous(tx: &Transaction<'_>, target: &str, epoch: u64) -> Result<RuntimePin> {
    if epoch == 1 {
        let rows: Vec<(i64, String)> = {
            let mut q = tx.prepare(
                "SELECT sequence,body FROM scoped_memory_runtime WHERE target=?1 ORDER BY sequence LIMIT 5",
            )?;
            q.query_map([target], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        if rows.len() != 4 {
            return Err(Error::Denied);
        }
        #[derive(Deserialize)]
        struct Base {
            pin: RuntimePin,
        }
        let b: Base = serde_json::from_str(&rows[3].1)?;
        Ok(b.pin)
    } else {
        let rows = epoch_rows(tx, target, epoch - 1)?;
        if rows.len() != 4 {
            return Err(Error::Denied);
        }
        let e: EpochEntry = decode(&rows[3].1)?;
        Ok(e.pin)
    }
}

impl Store {
    /// Reserve epoch `epoch` (>= 1) BEFORE its WAL exists. Requires the immediately
    /// preceding epoch to be complete with final pin exactly `parent`, a new
    /// intent never used by an earlier epoch, and fresh Query authority.
    pub fn memory_epoch_reserve(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.epoch_transition(w, i, epoch, parent, pin, None, 0, now)
            .map(|_| ())
    }
    pub fn memory_epoch_installed(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.epoch_transition(w, i, epoch, parent, pin, Some(pin), 1, now)
            .map(|_| ())
    }
    pub fn memory_epoch_begin(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.epoch_transition(w, i, epoch, parent, pin, Some(pin), 2, now)
            .map(|_| ())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn memory_epoch_complete(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        before: &RuntimePin,
        after: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.epoch_transition(w, i, epoch, parent, after, Some(before), 3, now)
            .map(|_| ())
    }
    /// Reopen/step/read fence. Returns true only once the epoch's step completed.
    pub fn memory_epoch_check(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<bool> {
        self.epoch_transition(w, i, epoch, parent, pin, Some(pin), 4, now)
    }
    /// Metadata-only recovery observation (no WAL bytes). Missing, pending and
    /// malformed custody deny.
    pub fn memory_epoch_expected(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        wal_location: &str,
        now: Option<u64>,
    ) -> Result<(RuntimePin, bool)> {
        if epoch == 0 || epoch > MAX_EPOCHS {
            return Err(Error::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let o = observe(&tx, w, &i.purpose, now, &[])?;
        if now.is_none_or(|n| n >= i.deadline_unix_s) {
            return Err(Error::Denied);
        }
        let rows = epoch_rows(&tx, &w.target, epoch)?;
        let (_, reservation) = rows.first().ok_or(Error::Denied)?;
        if decode::<EpochEntry>(reservation)?
            .wal_location
            .is_some_and(|location| location != wal_location)
        {
            return Err(Error::Denied);
        }
        let (seq, body) = rows.last().ok_or(Error::Denied)?;
        let e: EpochEntry = decode(body)?;
        if !matches!(seq, 1 | 3) || e.original != intent_body(w, i, &o)? || &e.parent != parent {
            return Err(Error::Denied);
        }
        tx.commit()?;
        let completed = self.memory_epoch_check(w, i, epoch, parent, &e.pin, now)?;
        Ok((e.pin, completed))
    }
    #[allow(clippy::too_many_arguments)]
    fn epoch_transition(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        expected: Option<&RuntimePin>,
        action: usize,
        now: Option<u64>,
    ) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result =
            epoch_transition_tx(&tx, w, i, epoch, parent, pin, expected, action, now, None)?;
        tx.commit()?;
        Ok(result)
    }

    /// Verify an exact pending actor reservation without any durable mutation.
    /// Absence is distinguished from an existing reservation that cannot recover.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_actor_epoch_verify_reservation(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        writes: &[ActorWrite],
        wal_location: &str,
        now: Option<u64>,
    ) -> Result<Option<ActorEpochPreflight>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipts =
            verify_reservation(&tx, w, i, epoch, parent, pin, writes, wal_location, now)?;
        // Authority observation uses the usual clock fence. Roll it back too.
        tx.rollback()?;
        receipts
            .map(|receipts| {
                Ok(ActorEpochPreflight {
                    target: w.target.clone(),
                    epoch,
                    wal_location: wal_location.into(),
                    clock_floor: now.ok_or(Error::Denied)?,
                    receipts,
                })
            })
            .transpose()
    }

    /// Publish installation after the runner verifies the initial WAL. Resample
    /// Query and Write authority in the same transaction as the custody append.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_actor_epoch_install(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        writes: &[ActorWrite],
        preflight: ActorEpochPreflight,
        now: Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        if preflight.target != w.target
            || preflight.epoch != epoch
            || now.is_none_or(|sample| sample < preflight.clock_floor)
        {
            return Err(Error::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipts = verify_reservation(
            &tx,
            w,
            i,
            epoch,
            parent,
            pin,
            writes,
            &preflight.wal_location,
            now,
        )?
        .ok_or(Error::Denied)?;
        epoch_transition_tx(
            &tx,
            w,
            i,
            epoch,
            parent,
            pin,
            Some(pin),
            1,
            now,
            Some((&preflight.wal_location, &receipts)),
        )?;
        tx.commit()?;
        Ok(receipts)
    }

    /// Admit a whole continuation write batch AND reserve its exact next epoch
    /// in one writer transaction. No partial sibling write or stale-parent fork
    /// may advance record revisions before the next runtime is reserved.
    /// The trusted runner supplies the canonical absolute WAL location.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_actor_epoch_admit(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        writes: &[ActorWrite],
        wal_location: &str,
        now: Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        if writes.len() > 8 {
            return Err(Error::Full);
        }
        if !std::path::Path::new(wal_location).is_absolute() {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut receipts = Vec::new();
        for write in writes {
            receipts.push(super::actor_write::actor_write_admit_tx(
                &tx, w, write, now, true, true, true,
            )?);
        }
        epoch_transition_tx(
            &tx,
            w,
            i,
            epoch,
            parent,
            pin,
            None,
            0,
            now,
            Some((wal_location, &receipts)),
        )?;
        tx.commit()?;
        Ok(receipts)
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_reservation(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    epoch: u64,
    parent: &RuntimePin,
    pin: &RuntimePin,
    writes: &[ActorWrite],
    wal_location: &str,
    now: Option<u64>,
) -> Result<Option<Vec<WriteReceipt>>> {
    if epoch == 0 || epoch > MAX_EPOCHS || writes.len() > 8 {
        return Err(Error::Denied);
    }
    let rows = epoch_rows(tx, &w.target, epoch)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let [(0, body)] = rows.as_slice() else {
        return Err(Error::Denied);
    };
    let entry: EpochEntry = decode(body)?;
    if entry.wal_location.as_deref() != Some(wal_location)
        || &entry.pin != pin
        || &entry.parent != parent
        || &final_pin_of_previous(tx, &w.target, epoch)? != parent
        || entry.original != authorized_epoch_intent(tx, w, i, now)?
    {
        return Err(Error::Denied);
    }
    let retained = entry.write_receipts.ok_or(Error::Denied)?;
    if retained.len() != writes.len() {
        return Err(Error::Denied);
    }
    let receipts = writes
        .iter()
        .zip(retained)
        .map(|(write, digest)| {
            let receipt =
                super::actor_write::actor_write_admit_tx(tx, w, write, now, true, false, false)?;
            if receipt.digest != digest {
                return Err(Error::Denied);
            }
            Ok(receipt)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(receipts))
}

#[allow(clippy::too_many_arguments)]
fn epoch_transition_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    epoch: u64,
    parent: &RuntimePin,
    pin: &RuntimePin,
    expected: Option<&RuntimePin>,
    action: usize,
    now: Option<u64>,
    actor_binding: Option<(&str, &[WriteReceipt])>,
) -> Result<bool> {
    if epoch == 0 || epoch > MAX_EPOCHS {
        return Err(Error::Denied);
    }
    for value in [
        &pin.configuration,
        &pin.snapshot,
        &pin.trace,
        &parent.configuration,
        &parent.snapshot,
        &parent.trace,
    ] {
        if !valid("hub-hash", value) {
            return Err(Error::Invalid);
        }
    }
    let original = authorized_epoch_intent(tx, w, i, now)?;
    let entries = epoch_rows(tx, &w.target, epoch)?;
    if entries.len() > 4 {
        return Err(Error::Denied);
    }
    if action == 0 {
        // Strictly sequential, one open epoch, exact parent final pin.
        if &final_pin_of_previous(tx, &w.target, epoch)? != parent {
            return Err(Error::Denied);
        }
        // Epoch intents are never reused by another epoch (0 included).
        let reused: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM scoped_memory_epochs WHERE target=?1 AND epoch<>?2 AND json_extract(body,'$.original')=?3) OR EXISTS(SELECT 1 FROM scoped_memory_runtime WHERE target=?1 AND json_extract(body,'$.original')=?3)",
                params![w.target, epoch as i64, original],
                |r| r.get(0),
            )?;
        if reused {
            return Err(Error::Denied);
        }
    }
    let mut previous: Option<EpochEntry> = None;
    for (index, (seq, body)) in entries.iter().enumerate() {
        let e: EpochEntry = decode(body)?;
        if *seq != index as i64
            || e.original != original
            || &e.parent != parent
            || e.pin.configuration != pin.configuration
            || (index == 1 || index == 2) && previous.as_ref().is_some_and(|p| p.pin != e.pin)
        {
            return Err(Error::Denied);
        }
        previous = Some(e);
    }
    if action == 1
        && actor_binding.is_none()
        && previous
            .as_ref()
            .is_some_and(|e| e.write_receipts.is_some() || e.wal_location.is_some())
    {
        return Err(Error::Denied);
    }
    if action == 4 {
        if !matches!(entries.len(), 2 | 4)
            || previous.as_ref().is_none_or(|e| Some(&e.pin) != expected)
        {
            return Err(Error::Denied);
        }
    } else {
        if entries.len() != action || previous.as_ref().is_some_and(|e| Some(&e.pin) != expected) {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO scoped_memory_epochs VALUES(?1,?2,?3,?4)",
            params![
                w.target,
                epoch as i64,
                action as i64,
                encode(&EpochEntry {
                    original,
                    parent: parent.clone(),
                    pin: pin.clone(),
                    write_receipts: actor_binding
                        .filter(|_| action == 0)
                        .map(|(_, batch)| batch.iter().map(|r| r.digest.clone()).collect()),
                    wal_location: actor_binding
                        .filter(|_| action == 0)
                        .map(|(location, _)| location.into()),
                })?
            ],
        )?;
    }
    audit(
        tx,
        json!({"method":"memory.epoch.custody","target":w.target,"operation_id":i.id,"epoch":epoch,"boundary":action,"outcome":"retained"}),
    )?;
    Ok(entries.len() == 4 || action == 3)
}

fn authorized_epoch_intent(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    now: Option<u64>,
) -> Result<String> {
    let o = observe(tx, w, &i.purpose, now, &[])?;
    if i.purpose != Purpose::Query || now.is_none_or(|n| n >= i.deadline_unix_s) {
        return Err(Error::Denied);
    }
    let original = intent_body(w, i, &o)?;
    let admitted: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![w.target, i.id],
            |r| r.get(0),
        )
        .optional()?;
    if admitted.as_deref() != Some(&original) {
        return Err(Error::Denied);
    }
    Ok(original)
}
