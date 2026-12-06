//! Bounded private replay storage in the sole Store (ADR-0048 Amendment B).
//!
//! This layer retains exact opaque command/preparation bytes, not executable
//! authority. It has no historical-state recovery, runtime, transport or provider
//! adapter. Reads still require the ORIGINAL live Query intent. In particular,
//! adding these rows cannot adopt an existing runtime or resume an uncertain step.
use super::*;
use sha2::{Digest, Sha256};

pub const MAX_CAPSULE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_TARGET_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_STORE_BYTES: u64 = 512 * 1024 * 1024;
/// Epoch zero plus the existing bounded continuation profile; not an epoch allocator.
pub const MAX_COMMANDS_PER_TARGET: u64 = MAX_EPOCHS + 1;
/// Independent row-work ceiling; logical payload caps do not bound tiny rows.
pub const MAX_COMMANDS_PER_STORE: u64 = 65_536;

type CommandRow = (String, String, String, Vec<u8>, i64);
type PreparedRow = (String, String, String, Vec<u8>);

/// Exact local private bytes. Deliberately neither Serialize nor content Debug.
/// Possession is not permission to export or to execute a historical command.
pub struct Capsule(Vec<u8>);
impl Capsule {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}
impl std::fmt::Debug for Capsule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capsule([REDACTED])")
    }
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS scoped_memory_capsule_commands_v1(
      target TEXT NOT NULL,key TEXT NOT NULL,original TEXT NOT NULL,
      guest TEXT NOT NULL,digest TEXT NOT NULL,bytes BLOB NOT NULL,
      reserve INTEGER NOT NULL CHECK(reserve=8388608),
      CHECK(length(bytes)>0 AND length(bytes)<=8388608), PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_capsule_prepared_v1(
      target TEXT NOT NULL,key TEXT NOT NULL,admitted_digest TEXT NOT NULL,
      configuration TEXT NOT NULL,digest TEXT NOT NULL,bytes BLOB NOT NULL,
      CHECK(length(bytes)>0 AND length(bytes)<=8388608), PRIMARY KEY(target,key),
      FOREIGN KEY(target,key) REFERENCES scoped_memory_capsule_commands_v1(target,key));",
    )?;
    for table in [
        "scoped_memory_capsule_commands_v1",
        "scoped_memory_capsule_prepared_v1",
    ] {
        fence_rowid(db, table)?;
        for (op, suffix) in [("UPDATE", "u"), ("DELETE", "d")] {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_{suffix} BEFORE {op} ON {table} BEGIN SELECT RAISE(ABORT,'immutable replay custody'); END;"))?;
        }
        db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_i BEFORE INSERT ON {table} WHEN EXISTS(SELECT 1 FROM {table} WHERE target=NEW.target AND key=NEW.key) BEGIN SELECT RAISE(ABORT,'immutable replay custody'); END;"))?;
    }
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn size(bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_CAPSULE_BYTES {
        return Err(Error::Full);
    }
    Ok(())
}
fn live(tx: &Transaction<'_>, w: &Witness, i: &Intent, now: Option<u64>) -> Result<String> {
    if i.purpose != Purpose::Query || now.is_none_or(|n| n >= i.deadline_unix_s) {
        return Err(Error::Denied);
    }
    let o = observe(tx, w, &i.purpose, now, &[])?;
    intent_body(w, i, &o)
}
fn retained_intent(tx: &Transaction<'_>, w: &Witness, i: &Intent, original: &str) -> Result<()> {
    let retained: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![w.target, i.id],
            |r| r.get(0),
        )
        .optional()?;
    if retained.as_deref() != Some(original) {
        return Err(Error::Denied);
    }
    Ok(())
}
/// Read/validate a command only AFTER current full-union authorization. SQL
/// length guards avoid allocating an oversized corrupt BLOB before rejecting it.
pub(super) fn command(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    original: &str,
) -> Result<(String, Vec<u8>)> {
    retained_intent(tx, w, i, original)?;
    let row: Option<CommandRow> = tx.query_row(
        "SELECT original,guest,digest,bytes,reserve FROM scoped_memory_capsule_commands_v1 WHERE target=?1 AND key=?2 AND length(bytes) BETWEEN 1 AND ?3",
        params![w.target, i.id, MAX_CAPSULE_BYTES as i64], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let (old, guest, hash, bytes, reserve) = row.ok_or(Error::Denied)?;
    if old != original
        || !valid("hub-hash", &guest)
        || reserve != MAX_CAPSULE_BYTES as i64
        || hash != i.command_digest
        || digest(&bytes) != hash
    {
        return Err(Error::Denied);
    }
    Ok((guest, bytes))
}
pub(crate) fn prepare_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    configuration: &str,
    bytes: &[u8],
    now: Option<u64>,
) -> Result<()> {
    size(bytes)?;
    if !valid("hub-hash", configuration) {
        return Err(Error::Invalid);
    }
    let hash = digest(bytes);
    let original = live(tx, w, i, now)?;
    command(tx, w, i, &original)?;
    let old: Option<PreparedRow> = tx.query_row("SELECT admitted_digest,configuration,digest,bytes FROM scoped_memory_capsule_prepared_v1 WHERE target=?1 AND key=?2 AND length(bytes) BETWEEN 1 AND ?3", params![w.target,i.id,MAX_CAPSULE_BYTES as i64], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    match old {
        Some((a, c, h, b))
            if a == i.command_digest && c == configuration && h == hash && b == bytes => {}
        Some(_) => return Err(Error::Denied),
        None => {
            require_one(tx.execute(
                "INSERT INTO scoped_memory_capsule_prepared_v1 VALUES(?1,?2,?3,?4,?5,?6)",
                params![w.target, i.id, i.command_digest, configuration, hash, bytes],
            )?)?;
        }
    }
    audit(
        tx,
        json!({"method":"memory.capsule.prepare","target":w.target,"operation_id":i.id,"outcome":"retained"}),
    )?;
    Ok(())
}

impl Store {
    /// Admit exact canonical command bytes AND reserve one maximum preparation
    /// capsule BEFORE permanent intent-ID admission, in one Immediate transaction.
    /// `guest` is the trusted embedding's approved artifact digest, not a caller
    /// authentication mechanism. No existing metadata-only intent may be adopted.
    pub fn memory_capsule_admit(
        &mut self,
        w: &Witness,
        i: &Intent,
        guest: &str,
        bytes: &[u8],
        now: Option<u64>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        admit_tx(&tx, w, i, guest, bytes, now)?;
        tx.commit()?;
        Ok(())
    }
    /// Retain exact prepared bytes as a SECOND immutable row, linked to the
    /// original admission and configuration digest. No runtime state transition
    /// is implied. An unchanged retry reauthorizes the original pins/deadline.
    pub fn memory_capsule_prepare(
        &mut self,
        w: &Witness,
        i: &Intent,
        configuration: &str,
        bytes: &[u8],
        now: Option<u64>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        prepare_tx(&tx, w, i, configuration, bytes, now)?;
        tx.commit()?;
        Ok(())
    }
    /// Read ORIGINAL live-command bytes only, after full-union authorization and
    /// exact retained-intent comparison. Recheck fresh clock after allocation;
    /// audit failure or expiry drops the local value. NOT a historical mount API.
    pub fn memory_capsule_read(
        &mut self,
        w: &Witness,
        i: &Intent,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Capsule> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let original = live(&tx, w, i, clock())?;
        let (_, bytes) = command(&tx, w, i, &original)?;
        if live(&tx, w, i, clock())? != original {
            return Err(Error::Denied);
        }
        audit(
            &tx,
            json!({"method":"memory.capsule.read","target":w.target,"operation_id":i.id,"outcome":"authorized"}),
        )?;
        tx.commit()?;
        Ok(Capsule(bytes))
    }
    /// Prepared read additionally binds the trusted caller's exact expected
    /// configuration; it does not validate/execute a setup or import a trace.
    pub fn memory_capsule_read_prepared(
        &mut self,
        w: &Witness,
        i: &Intent,
        configuration: &str,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Capsule> {
        if !valid("hub-hash", configuration) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let original = live(&tx, w, i, clock())?;
        command(&tx, w, i, &original)?;
        let row: Option<PreparedRow> = tx.query_row("SELECT admitted_digest,configuration,digest,bytes FROM scoped_memory_capsule_prepared_v1 WHERE target=?1 AND key=?2 AND length(bytes) BETWEEN 1 AND ?3", params![w.target,i.id,MAX_CAPSULE_BYTES as i64], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let (admitted, config, hash, bytes) = row.ok_or(Error::Denied)?;
        if admitted != i.command_digest || config != configuration || digest(&bytes) != hash {
            return Err(Error::Denied);
        }
        if live(&tx, w, i, clock())? != original {
            return Err(Error::Denied);
        }
        audit(
            &tx,
            json!({"method":"memory.capsule.read.prepared","target":w.target,"operation_id":i.id,"outcome":"authorized"}),
        )?;
        tx.commit()?;
        Ok(Capsule(bytes))
    }
}
/// Caller owns the sole admission transaction.
pub(super) fn admit_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    guest: &str,
    bytes: &[u8],
    now: Option<u64>,
) -> Result<()> {
    size(bytes)?;
    if !valid("hub-hash", guest) || digest(bytes) != i.command_digest {
        return Err(Error::Invalid);
    }
    let original = live(tx, w, i, now)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM scoped_memory_capsule_commands_v1 WHERE target=?1 AND key=?2)",
        params![w.target, i.id],
        |r| r.get(0),
    )?;
    if exists {
        let (old_guest, old_bytes) = command(tx, w, i, &original)?;
        if old_guest != guest || old_bytes != bytes {
            return Err(Error::Denied);
        }
    } else {
        let intent_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2)",
            params![w.target, i.id],
            |r| r.get(0),
        )?;
        if intent_exists {
            return Err(Error::Denied);
        }
        // A fulfilled reservation is charged by actual immutable prepared
        // bytes; an unfinished command retains the FULL allowance forever.
        let (total, target, count, rows): (i64,i64,i64,i64) = tx.query_row(
                "SELECT COALESCE(SUM(length(c.bytes)+COALESCE(length(p.bytes),c.reserve)),0), COALESCE(SUM(CASE WHEN c.target=?1 THEN length(c.bytes)+COALESCE(length(p.bytes),c.reserve) ELSE 0 END),0), COALESCE(SUM(CASE WHEN c.target=?1 THEN 1 ELSE 0 END),0), COUNT(*) FROM scoped_memory_capsule_commands_v1 c LEFT JOIN scoped_memory_capsule_prepared_v1 p ON c.target=p.target AND c.key=p.key", [&w.target], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let [total, target, count, rows] =
            [total, target, count, rows].map(|n| u64::try_from(n).map_err(|_| Error::Denied));
        let (total, target, count, rows) = (total?, target?, count?, rows?);
        let cost = bytes.len() as u64 + MAX_CAPSULE_BYTES;
        if total.checked_add(cost).is_none_or(|n| n > MAX_STORE_BYTES)
            || target
                .checked_add(cost)
                .is_none_or(|n| n > MAX_TARGET_BYTES)
            || count >= MAX_COMMANDS_PER_TARGET
            || rows >= MAX_COMMANDS_PER_STORE
        {
            return Err(Error::Full);
        }
        require_one(tx.execute(
            "INSERT INTO scoped_memory_intents VALUES(?1,?2,?3)",
            params![w.target, i.id, original],
        )?)?;
        require_one(tx.execute(
            "INSERT INTO scoped_memory_capsule_commands_v1 VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                w.target,
                i.id,
                original,
                guest,
                i.command_digest,
                bytes,
                MAX_CAPSULE_BYTES as i64
            ],
        )?)?;
    }
    audit(
        tx,
        json!({"method":"memory.capsule.admit","target":w.target,"operation_id":i.id,"outcome":"retained"}),
    )?;
    Ok(())
}
