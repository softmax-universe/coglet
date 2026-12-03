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
        let result = epoch_transition_tx(&tx, w, i, epoch, parent, pin, expected, action, now)?;
        tx.commit()?;
        Ok(result)
    }

    /// Admit a whole continuation write batch AND reserve its exact next epoch
    /// in one writer transaction. No partial sibling write or stale-parent fork
    /// may advance record revisions before the next runtime is reserved.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_actor_epoch_admit(
        &mut self,
        w: &Witness,
        i: &Intent,
        epoch: u64,
        parent: &RuntimePin,
        pin: &RuntimePin,
        writes: &[ActorWrite],
        now: Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        if writes.len() > 8 {
            return Err(Error::Full);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut receipts = Vec::new();
        for write in writes {
            receipts.push(super::actor_write::actor_write_admit_tx(
                &tx, w, write, now, true, true,
            )?);
        }
        epoch_transition_tx(&tx, w, i, epoch, parent, pin, None, 0, now)?;
        tx.commit()?;
        Ok(receipts)
    }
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
                    pin: pin.clone()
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
