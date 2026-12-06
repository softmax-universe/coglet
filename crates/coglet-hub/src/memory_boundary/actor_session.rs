//! Atomic metadata admission only. No historical capsule/WAL reads or execution.
use super::*;

const MAX_SESSION_METADATA_BYTES: u64 = 128 * 1024 * 1024;

fn metadata_size_allowed(bytes: i64) -> bool {
    bytes >= 0 && bytes as u64 <= MAX_SESSION_METADATA_BYTES
}

#[cfg(test)]
mod metadata_limit_tests {
    use super::*;

    #[test]
    fn metadata_ceiling_stays_128m_independent_of_capsule_capacity() {
        let limit = 128 * 1024 * 1024;
        assert!(!metadata_size_allowed(-1));
        assert!(metadata_size_allowed(0));
        assert!(metadata_size_allowed(limit));
        assert!(!metadata_size_allowed(limit + 1));
        assert!(!metadata_size_allowed(
            replay_capsules::MAX_TARGET_BYTES as i64
        ));
    }
}

/// Immutable per-command session descriptor. Epoch zero has no parent; later
/// epochs name the exact completed predecessor. `runtime` is the reservation,
/// not an installed or completed snapshot. Guest identity is an artifact digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorSession {
    pub epoch: u64,
    pub parent: Option<RuntimePin>,
    pub runtime: RuntimePin,
    pub guest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    session: ActorSession,
    intent: Intent,
    original: String,
    writes: Vec<ActorWrite>,
    receipts: Vec<WriteReceipt>,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS scoped_memory_actor_sessions_v1(
        target TEXT NOT NULL, epoch INTEGER NOT NULL CHECK(epoch BETWEEN 0 AND 1024),
        key TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(target,epoch), UNIQUE(target,key));
        CREATE TRIGGER IF NOT EXISTS scoped_memory_actor_sessions_v1_u BEFORE UPDATE ON scoped_memory_actor_sessions_v1 BEGIN SELECT RAISE(ABORT,'immutable actor session'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_memory_actor_sessions_v1_d BEFORE DELETE ON scoped_memory_actor_sessions_v1 BEGIN SELECT RAISE(ABORT,'immutable actor session'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_memory_actor_sessions_v1_i BEFORE INSERT ON scoped_memory_actor_sessions_v1 WHEN EXISTS(SELECT 1 FROM scoped_memory_actor_sessions_v1 WHERE target=NEW.target AND (epoch=NEW.epoch OR key=NEW.key)) BEGIN SELECT RAISE(ABORT,'immutable actor session'); END;")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS scoped_memory_aborted_v1(target TEXT NOT NULL, epoch INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(target,epoch));
        CREATE TRIGGER IF NOT EXISTS scoped_memory_aborted_v1_u BEFORE UPDATE ON scoped_memory_aborted_v1 BEGIN SELECT RAISE(ABORT,'immutable abort'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_memory_aborted_v1_d BEFORE DELETE ON scoped_memory_aborted_v1 BEGIN SELECT RAISE(ABORT,'immutable abort'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_memory_aborted_v1_i BEFORE INSERT ON scoped_memory_aborted_v1 WHEN EXISTS(SELECT 1 FROM scoped_memory_aborted_v1 WHERE target=NEW.target AND epoch=NEW.epoch) BEGIN SELECT RAISE(ABORT,'immutable abort'); END;")?;
    fence_rowid(db, "scoped_memory_aborted_v1")?;
    fence_rowid(db, "scoped_memory_actor_sessions_v1")?;
    Ok(())
}

// Validate the complete bounded reservation prefix without reading runtime bytes
// or interpreting expired historical authority as permission. Original-live retry
// is allowed even while installed/begun/complete; it performs no transition.
fn reservation(
    tx: &Transaction<'_>,
    target: &str,
    e: &Entry,
    require_complete: bool,
) -> Result<RuntimePin> {
    let sql = if e.session.epoch == 0 {
        "SELECT sequence,body FROM scoped_memory_runtime WHERE target=?1 AND ?2=0 ORDER BY sequence LIMIT 5"
    } else {
        "SELECT sequence,body FROM scoped_memory_epochs WHERE target=?1 AND epoch=?2 ORDER BY sequence LIMIT 5"
    };
    let mut q = tx.prepare(sql)?;
    let rows = q
        .query_map(params![target, e.session.epoch as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.is_empty() || rows.len() > 4 || (require_complete && rows.len() != 4) {
        return Err(Error::Denied);
    }
    let mut last = e.session.runtime.clone();
    for (index, (seq, body)) in rows.iter().enumerate() {
        let v: serde_json::Value = decode(body)?;
        let pin: RuntimePin = serde_json::from_value(v.get("pin").cloned().ok_or(Error::Denied)?)?;
        let expected = if e.session.epoch == 0 {
            json!({"original":e.original,"pin":pin})
        } else {
            json!({"original":e.original,"parent":e.session.parent,"pin":pin})
        };
        if *seq != index as i64
            || v != expected
            || pin.configuration != e.session.runtime.configuration
            || (index < 3 && pin != e.session.runtime)
            || [&pin.configuration, &pin.snapshot, &pin.trace]
                .iter()
                .any(|s| !valid("hub-hash", s))
        {
            return Err(Error::Denied);
        }
        last = pin;
    }
    if let Some(aborted) = aborted_pin(tx, target, e.session.epoch)?
        && (rows.len() != 4 || aborted != last)
    {
        return Err(Error::Denied);
    }
    Ok(last)
}
pub(super) fn aborted_pin(
    tx: &Transaction<'_>,
    target: &str,
    epoch: u64,
) -> Result<Option<RuntimePin>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_aborted_v1 WHERE target=?1 AND epoch=?2",
            params![target, epoch as i64],
            |r| r.get(0),
        )
        .optional()?;
    body.map(|s| decode(&s)).transpose()
}

impl Store {
    /// Bind the append-only session head, original Query witness/intent, bounded
    /// command + preparation allowance, up to eight NEW actor writes and exact
    /// runtime reservation in ONE Immediate transaction. A target without session
    /// custody cannot adopt an old intent/runtime. Every retry reauthorizes Query
    /// and Write pins, returns unchanged receipts, and never renews or reapplies.
    /// This does not install bytes, resume work, or authorize historical reads.
    pub fn memory_actor_session_admit(
        &mut self,
        w: &Witness,
        i: &Intent,
        session: &ActorSession,
        bytes: &[u8],
        writes: &[ActorWrite],
        now: Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        self.memory_actor_session_admit_records(w, i, session, bytes, writes, &[], &[], now)
    }

    /// Actor entry with independently retained imported metadata and the entire
    /// proposed Query dependency union checked in the SAME admission transaction.
    /// This neither imports records nor admits a separate seed/query intent.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_actor_session_admit_records(
        &mut self,
        w: &Witness,
        i: &Intent,
        session: &ActorSession,
        bytes: &[u8],
        writes: &[ActorWrite],
        imported: &[Record],
        dependencies: &[SourceBinding],
        now: Option<u64>,
    ) -> Result<Vec<WriteReceipt>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let work: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE target=?1 AND operation=?2) OR EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE target=?1 AND operation=?2)",
            params![w.target, i.id],
            |r| r.get(0),
        )?;
        if work {
            return Err(Error::Denied);
        }
        let receipts = admit_records_tx(
            &tx,
            w,
            i,
            session,
            bytes,
            writes,
            imported,
            dependencies,
            now,
        )?;
        tx.commit()?;
        Ok(receipts)
    }
}

/// Private composing core. The caller owns the Immediate writer and commit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_records_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    session: &ActorSession,
    bytes: &[u8],
    writes: &[ActorWrite],
    imported: &[Record],
    dependencies: &[SourceBinding],
    now: Option<u64>,
) -> Result<Vec<WriteReceipt>> {
    if imported.len() > 4096 || dependencies.len() > 4096 {
        return Err(Error::Full);
    }
    if writes.len() > 8 {
        return Err(Error::Full);
    }
    if session.epoch > MAX_EPOCHS
        || (session.epoch == 0) != session.parent.is_none()
        || !valid("hub-hash", &session.guest)
    {
        return Err(Error::Invalid);
    }
    if i.purpose != Purpose::Query || now.is_none_or(|n| n >= i.deadline_unix_s) {
        return Err(Error::Denied);
    }
    let mut additions = dependencies.to_vec();
    additions.extend(writes.iter().map(|v| v.record.source.clone()));
    additions.extend(imported.iter().map(|v| v.source.clone()));
    // Authorize before inspecting any retained session metadata; include all
    // proposed additions, so Write permission cannot stand in for Query.
    let observation = observe(tx, w, &Purpose::Query, now, &additions)?;
    // Query authority cannot manufacture imported seed metadata. Compare the
    // exact text digest/provenance/revision before any write or reservation.
    for (index, record) in imported.iter().enumerate() {
        if imported[..index].iter().any(|r| r.id == record.id) {
            return Err(Error::Denied);
        }
        let body: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_records WHERE target=?1 AND key=?2",
                params![w.target, encode(&json!([record.id, record.revision]))?],
                |r| r.get(0),
            )
            .optional()?;
        if body.as_deref() != Some(&encode(record)?) {
            return Err(Error::Denied);
        }
    }
    let (entries, previous) = chain(tx, &w.target, false)?;
    let retained = entries.iter().find(|e| e.intent.id == i.id);
    let retry = retained.is_some();
    if let Some(e) = retained {
        if e.session != *session || e.intent != *i || e.writes != writes {
            return Err(Error::Denied);
        }
    } else {
        if session.epoch != entries.len() as u64 || session.parent != previous {
            return Err(Error::Denied);
        }
        // Neither old metadata-only intents nor independent write receipts
        // may be retroactively adopted as atomic session effects.
        let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2) OR EXISTS(SELECT 1 FROM scoped_memory_writes WHERE target=?1 AND key=?2)",
                params![w.target, i.id],
                |r| r.get(0),
            )?;
        if exists {
            return Err(Error::Denied);
        }
        for (index, write) in writes.iter().enumerate() {
            let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM scoped_memory_writes WHERE target=?1 AND key=?2) OR EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2)",
                    params![w.target, write.id],
                    |r| r.get(0),
                )?;
            if exists || write.id == i.id || writes[..index].iter().any(|v| v.id == write.id) {
                return Err(Error::Denied);
            }
        }
    }
    let old_dependencies = super::dependencies(tx, &w.target)?;
    for source in &observation.dependencies {
        if !old_dependencies.contains(source) {
            require_one(tx.execute(
                "INSERT INTO scoped_memory_dependencies VALUES(?1,?2,?3)",
                params![w.target, source.source, encode(source)?],
            )?)?;
        }
    }
    let mut receipts = Vec::new();
    for write in writes {
        receipts.push(super::actor_write::actor_write_admit_tx(
            tx,
            w,
            write,
            now,
            session.epoch > 0,
            !retry,
        )?);
    }
    // Writes append dependencies first; the original Query body therefore
    // pins exactly the resulting full union in the same transaction.
    replay_capsules::admit_tx(tx, w, i, &session.guest, bytes, now)?;
    let original = intent_body(w, i, &observe(tx, w, &Purpose::Query, now, &[])?)?;
    if let Some(e) = retained {
        if e.original != original || e.receipts != receipts {
            return Err(Error::Denied);
        }
    } else {
        if let Some(parent) = &session.parent {
            super::epoch_custody::epoch_transition_tx(
                tx,
                w,
                i,
                session.epoch,
                parent,
                &session.runtime,
                None,
                0,
                now,
            )?;
        } else {
            super::runtime_custody::runtime_transition_tx(
                tx,
                w,
                i,
                &session.runtime,
                None,
                0,
                now,
            )?;
        }
        let e = Entry {
            session: session.clone(),
            intent: i.clone(),
            original,
            writes: writes.to_vec(),
            receipts: receipts.clone(),
        };
        require_one(tx.execute(
            "INSERT INTO scoped_memory_actor_sessions_v1 VALUES(?1,?2,?3,?4)",
            params![w.target, session.epoch as i64, i.id, encode(&e)?],
        )?)?;
    }
    audit(
        tx,
        json!({"method":"memory.actor.session.admit","target":w.target,"operation_id":i.id,"epoch":session.epoch,"outcome":if retry {"retained"} else {"admitted"}}),
    )?;
    Ok(receipts)
}

/// Sole-Store full completed-chain loader, called only behind current gates.
pub(crate) fn completed_original_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    now: Option<u64>,
) -> Result<CompletedEpoch> {
    check_original_tx(tx, w, i, now)?;
    let current = observe(tx, w, &Purpose::Query, now, &[])?;
    let epochs = completed_tx(tx, w, &current)?;
    epochs
        .into_iter()
        .find(|e| e.intent == *i && !e.aborted)
        .ok_or(Error::Denied)
}
pub(crate) fn history_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    r: &SessionRequest,
    now: Option<u64>,
) -> Result<Vec<CompletedEpoch>> {
    refuse_child_target(tx, &w.target)?;
    combined_history_tx(tx, w, r, now)
}

// ONLY the combined child owner may bypass the public target fence, while
// retaining fresh current union authority and exact completed-head checks.
pub(crate) fn combined_check_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    r: &SessionRequest,
    now: Option<u64>,
) -> Result<()> {
    fresh(tx, w, r, now).map(|_| ())
}

pub(crate) fn combined_history_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    r: &SessionRequest,
    now: Option<u64>,
) -> Result<Vec<CompletedEpoch>> {
    let current = fresh(tx, w, r, now)?;
    completed_tx(tx, w, &current)
}
fn completed_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    current: &Observation,
) -> Result<Vec<CompletedEpoch>> {
    completed_mode(tx, w, current, false)
}
fn completed_mode(
    tx: &Transaction<'_>,
    w: &Witness,
    current: &Observation,
    pending: bool,
) -> Result<Vec<CompletedEpoch>> {
    use sha2::{Digest, Sha256};
    let (entries, _) = chain(tx, &w.target, !pending)?;
    let size: i64 = tx.query_row("SELECT COALESCE(SUM(length(c.bytes)+COALESCE(length(p.bytes),c.reserve)),0) FROM scoped_memory_capsule_commands_v1 c LEFT JOIN scoped_memory_capsule_prepared_v1 p ON p.target=c.target AND p.key=c.key WHERE c.target=?1",[&w.target],|v| v.get(0))?;
    if size < 0 || size as u64 > replay_capsules::MAX_TARGET_BYTES {
        return Err(Error::Denied);
    }
    let records = {
        let mut q = tx.prepare("SELECT body FROM scoped_memory_records WHERE target=?1 AND length(body)<=65536 LIMIT 12289")?;
        let rows = q
            .query_map([&w.target], |v| v.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if rows.len() > 12288 {
            return Err(Error::Denied);
        }
        rows.iter()
            .map(|s| decode::<Record>(s))
            .collect::<Result<Vec<_>>>()?
    };
    if records
        .iter()
        .any(|record| !current.dependencies.contains(&record.source))
    {
        return Err(Error::Denied);
    }
    let records = std::sync::Arc::new(records);
    let mut result = Vec::new();
    for e in entries {
        let (guest, command) = replay_capsules::command(tx, w, &e.intent, &e.original)?;
        let row: Option<(String,String,String,Vec<u8>)> = tx.query_row("SELECT admitted_digest,configuration,digest,bytes FROM scoped_memory_capsule_prepared_v1 WHERE target=?1 AND key=?2 AND length(bytes) BETWEEN 1 AND ?3",params![w.target,e.intent.id,replay_capsules::MAX_CAPSULE_BYTES as i64],|v|Ok((v.get(0)?,v.get(1)?,v.get(2)?,v.get(3)?))).optional()?;
        let (admitted, config, hash, prepared) = row.ok_or(Error::Denied)?;
        if admitted != e.intent.command_digest
            || config != e.session.runtime.configuration
            || guest != e.session.guest
            || hex::encode(Sha256::digest(&prepared)) != hash
        {
            return Err(Error::Denied);
        }
        let final_pin = reservation(tx, &w.target, &e, !pending)?;
        let aborted = aborted_pin(tx, &w.target, e.session.epoch)?.is_some();
        result.push(CompletedEpoch {
            aborted,
            session: e.session,
            intent: e.intent,
            receipts: e.receipts,
            final_pin,
            command,
            prepared,
            prepared_digest: hash,
            records: records.clone(),
        });
    }
    Ok(result)
}

pub(crate) fn transition_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    session: &ActorSession,
    after: Option<&RuntimePin>,
    action: usize,
    now: Option<u64>,
) -> Result<()> {
    let pin = after.unwrap_or(&session.runtime);
    if let Some(parent) = &session.parent {
        super::epoch_custody::epoch_transition_tx(
            tx,
            w,
            i,
            session.epoch,
            parent,
            pin,
            Some(&session.runtime),
            action,
            now,
        )?;
    } else {
        super::runtime_custody::runtime_transition_tx(
            tx,
            w,
            i,
            pin,
            Some(&session.runtime),
            action,
            now,
        )?;
    }
    Ok(())
}
/// Check-only grants; never looks at private capsule or runtime bytes.
pub(crate) fn check_new_authority_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    writes: &[ActorWrite],
    additions: &[SourceBinding],
    now: Option<u64>,
) -> Result<()> {
    if writes.len() > 8 || additions.len() > 4096 {
        return Err(Error::Full);
    }
    let mut union = additions.to_vec();
    union.extend(writes.iter().map(|v| v.record.source.clone()));
    observe(tx, w, &Purpose::Query, now, &union)?;
    if !writes.is_empty() {
        let o = observe_as(tx, w, &Purpose::Write, now, &union)?;
        for write in writes {
            if write.grant_generation == 0
                || !o.grants.iter().any(|g| {
                    g.source == write.record.source
                        && g.actor == w.scope.actor
                        && g.generation == write.grant_generation
                        && g.purpose == Purpose::Write
                })
            {
                return Err(Error::Denied);
            }
        }
    }
    Ok(())
}
pub(crate) fn check_original_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    now: Option<u64>,
) -> Result<()> {
    if i.purpose != Purpose::Query || now.is_none_or(|n| n >= i.deadline_unix_s) {
        return Err(Error::Denied);
    }
    let body = intent_body(w, i, &observe(tx, w, &Purpose::Query, now, &[])?)?;
    let old: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![w.target, i.id],
            |r| r.get(0),
        )
        .optional()?;
    if old.as_deref() != Some(&body) {
        return Err(Error::Denied);
    }
    Ok(())
}
fn chain(
    tx: &Transaction<'_>,
    target: &str,
    require_complete: bool,
) -> Result<(Vec<Entry>, Option<RuntimePin>)> {
    let metadata_bytes: i64 = tx.query_row(
        "SELECT COALESCE(SUM(length(body)),0) FROM scoped_memory_actor_sessions_v1 WHERE target=?1",
        [target],
        |v| v.get(0),
    )?;
    // Metadata decoding has an independent, unchanged 128 MiB ceiling; the
    // capsule payload allowance is not a metadata allocation budget.
    if !metadata_size_allowed(metadata_bytes) {
        return Err(Error::Denied);
    }
    let entries = {
        let mut q = tx.prepare("SELECT epoch,key,body FROM scoped_memory_actor_sessions_v1 WHERE target=?1 AND length(body)<=8388608 ORDER BY epoch LIMIT 1026")?;
        q.query_map([target], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
    };
    if entries.len() > (MAX_EPOCHS + 1) as usize {
        return Err(Error::Denied);
    }
    let mut validated = Vec::new();
    let mut previous = None;
    for (index, (epoch, key, body)) in entries.iter().enumerate() {
        let e: Entry = decode(body)?;
        let original: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
                params![target, key],
                |r| r.get(0),
            )
            .optional()?;
        if *epoch != index as i64
            || e.session.epoch != index as u64
            || e.intent.id != *key
            || e.intent.purpose != Purpose::Query
            || original.as_deref() != Some(&e.original)
            || e.writes.len() > 8
            || e.writes.len() != e.receipts.len()
            || e.session.parent != previous
            || !valid("hub-hash", &e.session.guest)
        {
            return Err(Error::Denied);
        }
        let original_body: serde_json::Value = decode(&e.original)?;
        let capsule: Option<(String,String,String)> = tx.query_row("SELECT original,guest,digest FROM scoped_memory_capsule_commands_v1 WHERE target=?1 AND key=?2",params![target,key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if original_body.get("intent") != Some(&serde_json::to_value(&e.intent)?)
            || capsule
                != Some((
                    e.original.clone(),
                    e.session.guest.clone(),
                    e.intent.command_digest.clone(),
                ))
        {
            return Err(Error::Denied);
        }
        for (write, receipt) in e.writes.iter().zip(&e.receipts) {
            receipt.intact()?;
            let retained_write: Option<String> = tx
                .query_row(
                    "SELECT body FROM scoped_memory_writes WHERE target=?1 AND key=?2",
                    params![target, write.id],
                    |r| r.get(0),
                )
                .optional()?;
            let retained_write: serde_json::Value = decode(&retained_write.ok_or(Error::Denied)?)?;
            let expected_write = json!({"request":{"kind":"actor-write","write":write,"witness":original_body.get("witness").ok_or(Error::Denied)?},"receipt":receipt});
            if retained_write != expected_write {
                return Err(Error::Denied);
            }
            if receipt.id != write.id
                || receipt.record != write.record
                || receipt.expected_revision != write.expected_revision
                || receipt.grant_generation != write.grant_generation
                || receipt.target != target
            {
                return Err(Error::Denied);
            }
        }
        // Only the current head may be a pending reservation prefix.
        // Equal final/reservation pins must not hide a missing completion.
        previous = Some(reservation(
            tx,
            target,
            &e,
            require_complete || index + 1 < entries.len(),
        )?);
        validated.push(e);
    }
    if !entries.is_empty() {
        let epochs: i64 = tx.query_row(
            "SELECT COUNT(DISTINCT epoch) FROM scoped_memory_epochs WHERE target=?1",
            [target],
            |r| r.get(0),
        )?;
        if epochs != entries.len() as i64 - 1 {
            return Err(Error::Denied);
        }
    }
    if entries.is_empty() {
        let custody: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM scoped_memory_runtime WHERE target=?1) OR EXISTS(SELECT 1 FROM scoped_memory_epochs WHERE target=?1)",[target],|r|r.get(0))?;
        if custody {
            return Err(Error::Denied);
        }
    }
    Ok((validated, previous))
}

/// Identity of the completed predecessor, not effect or disclosure authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionHead {
    pub epoch: u64,
    pub pin: RuntimePin,
}
/// Bounded NEW-command fence used before its full command can be derived.
/// The embedding independently authenticates Witness; these fields do not.
pub struct SessionRequest {
    pub id: String,
    pub deadline_unix_s: u64,
    pub head: SessionHead,
    pub additions: Vec<SourceBinding>,
}
/// Store-issued completed epoch custody. No Deserialize or public constructor.
/// Private bytes remain local-only and are never a continuing permission lease.
pub struct CompletedEpoch {
    aborted: bool,
    session: ActorSession,
    intent: Intent,
    receipts: Vec<WriteReceipt>,
    final_pin: RuntimePin,
    command: Vec<u8>,
    prepared: Vec<u8>,
    prepared_digest: String,
    records: std::sync::Arc<Vec<Record>>,
}
impl CompletedEpoch {
    /// Terminal non-committed attempt; never a successful query/write.
    pub fn aborted(&self) -> bool {
        self.aborted
    }
    pub fn session(&self) -> &ActorSession {
        &self.session
    }
    pub fn intent(&self) -> &Intent {
        &self.intent
    }
    pub fn receipts(&self) -> &[WriteReceipt] {
        &self.receipts
    }
    pub fn final_pin(&self) -> &RuntimePin {
        &self.final_pin
    }
    pub fn command(&self) -> &[u8] {
        &self.command
    }
    pub fn prepared(&self) -> &[u8] {
        &self.prepared
    }
    pub fn prepared_digest(&self) -> &str {
        &self.prepared_digest
    }
    pub fn records(&self) -> &[Record] {
        &self.records
    }
}
fn fresh(
    tx: &Transaction<'_>,
    w: &Witness,
    r: &SessionRequest,
    now: Option<u64>,
) -> Result<Observation> {
    fresh_mode(tx, w, r, now, false)
}
fn fresh_mode(
    tx: &Transaction<'_>,
    w: &Witness,
    r: &SessionRequest,
    now: Option<u64>,
    pending: bool,
) -> Result<Observation> {
    if !valid("correlation-id", &r.id)
        || r.head.epoch >= MAX_EPOCHS
        || now.is_none_or(|n| n >= r.deadline_unix_s)
        || r.additions.len() > 8
    {
        return Err(Error::Denied);
    }
    // This is the first access: no historical command/prepared/WAL bytes above it.
    let observation = observe(tx, w, &Purpose::Query, now, &r.additions)?;
    let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2) OR EXISTS(SELECT 1 FROM scoped_memory_writes WHERE target=?1 AND key=?2)", params![w.target,r.id], |v| v.get(0))?;
    if exists {
        return Err(Error::Denied);
    }
    let (entries, head) = chain(tx, &w.target, !pending)?;
    if entries.len() != r.head.epoch as usize + 1 || head.as_ref() != Some(&r.head.pin) {
        return Err(Error::Denied);
    }
    for e in &entries {
        let original: serde_json::Value = decode(&e.original)?;
        let retained_observation: Observation =
            serde_json::from_value(original.get("observation").cloned().ok_or(Error::Denied)?)?;
        // A damaged dependency index cannot hide a revoked historical source.
        // This is metadata-only and precedes every private capsule/WAL read;
        // old grant generations/expiry remain integrity, not current authority.
        if retained_observation.dependencies.is_empty()
            || retained_observation.dependencies.len() > 4096
            || retained_observation
                .dependencies
                .iter()
                .any(|source| !observation.dependencies.contains(source))
        {
            return Err(Error::Denied);
        }
        let witness = original.get("witness").ok_or(Error::Denied)?;
        if witness["hub"] != w.hub.to_string()
            || witness["device"] != w.device.to_string()
            || witness["actor"] != w.scope.actor
            || witness["target"] != w.target
        {
            return Err(Error::Denied);
        }
    }
    Ok(observation)
}
impl Store {
    /// Authenticated recovery fence. Only a begun HEAD is eligible; old deadlines
    /// are integrity evidence, not authority. No intent or receipt is renewed.
    pub fn memory_session_abort_history(
        &mut self,
        w: &Witness,
        r: &SessionRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<CompletedEpoch>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let current = fresh_mode(&tx, w, r, clock(), true)?;
        let history = completed_mode(&tx, w, &current, true)?;
        let head = history.last().ok_or(Error::Denied)?;
        let table = if head.session.epoch == 0 {
            "scoped_memory_runtime"
        } else {
            "scoped_memory_epochs"
        };
        let sql = if head.session.epoch == 0 {
            format!("SELECT COUNT(*) FROM {table} WHERE target=?1 AND ?2=0")
        } else {
            format!("SELECT COUNT(*) FROM {table} WHERE target=?1 AND epoch=?2")
        };
        let count: i64 = tx.query_row(&sql, params![w.target, head.session.epoch as i64], |v| {
            v.get(0)
        })?;
        if count != 3 || head.aborted {
            return Err(Error::Denied);
        }
        fresh_mode(&tx, w, r, clock(), true)?;
        tx.commit()?;
        Ok(history)
    }
    /// Trusted host's verified read-only aborted WAL observation. This method
    /// does not authenticate WAL bytes itself: Session owns that boundary.
    pub fn memory_session_abort(
        &mut self,
        w: &Witness,
        r: &SessionRequest,
        after: &RuntimePin,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<SessionHead> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        fresh_mode(&tx, w, r, clock(), true)?;
        let (entries, _) = chain(&tx, &w.target, false)?;
        let e = entries.last().ok_or(Error::Denied)?;
        if e.session.runtime.configuration != after.configuration
            || [&after.configuration, &after.snapshot, &after.trace]
                .iter()
                .any(|s| !valid("hub-hash", s))
        {
            return Err(Error::Denied);
        }
        let (table, filter) = if e.session.epoch == 0 {
            ("scoped_memory_runtime", "target=?1 AND ?2=0")
        } else {
            ("scoped_memory_epochs", "target=?1 AND epoch=?2")
        };
        let count: i64 = tx.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {filter}"),
            params![w.target, e.session.epoch as i64],
            |v| v.get(0),
        )?;
        let work: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_memory_attempts_v1 WHERE target=?1 AND operation=?2) OR EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE target=?1 AND operation=?2)",
            params![w.target, e.intent.id],
            |v| v.get(0),
        )?;
        if count != 3 || work {
            return Err(Error::Denied);
        }
        let body = if e.session.epoch == 0 {
            json!({"original":e.original,"pin":after})
        } else {
            json!({"original":e.original,"parent":e.session.parent,"pin":after})
        };
        require_one(tx.execute(
            "INSERT INTO scoped_memory_aborted_v1 VALUES(?1,?2,?3)",
            params![w.target, e.session.epoch as i64, encode(after)?],
        )?)?;
        if e.session.epoch == 0 {
            require_one(tx.execute(
                "INSERT INTO scoped_memory_runtime VALUES(?1,3,?2)",
                params![w.target, encode(&body)?],
            )?)?;
        } else {
            require_one(tx.execute(
                "INSERT INTO scoped_memory_epochs VALUES(?1,?2,3,?3)",
                params![w.target, e.session.epoch as i64, encode(&body)?],
            )?)?;
        }
        audit(
            &tx,
            json!({"method":"memory.session.abort","target":w.target,"operation_id":e.intent.id,"recovery_id":r.id,"epoch":e.session.epoch,"outcome":"aborted"}),
        )?;
        let now = clock();
        if now.is_none_or(|n| n >= r.deadline_unix_s) {
            return Err(Error::Denied);
        }
        observe(&tx, w, &Purpose::Query, now, &r.additions)?;
        tx.commit()?;
        Ok(SessionHead {
            epoch: r.head.epoch,
            pin: after.clone(),
        })
    }
    /// Current entire-union authorization, exact completed-head CAS and fresh ID
    /// check. Never admits/renews an old intent or returns historical bytes.
    pub fn memory_session_check(
        &mut self,
        w: &Witness,
        r: &SessionRequest,
        now: Option<u64>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        fresh(&tx, w, r, now)?;
        audit(
            &tx,
            json!({"method":"memory.session.check","target":w.target,"operation_id":r.id,"epoch":r.head.epoch,"outcome":"authorized"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Read only fully completed, bounded sole-Store history under a NEW current
    /// Query fence. Historical Write receipts are integrity, never authority.
    /// Recheck current time after allocation AND auditing before returning bytes.
    /// No WAL is opened here. Pending/uncertain HEAD is unconditionally refused.
    pub fn memory_session_history(
        &mut self,
        w: &Witness,
        r: &SessionRequest,
        clock: impl Fn() -> Option<u64>,
    ) -> Result<Vec<CompletedEpoch>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let current = fresh(&tx, w, r, clock())?;
        let result = completed_tx(&tx, w, &current)?;
        fresh(&tx, w, r, clock())?;
        audit(
            &tx,
            json!({"method":"memory.session.history","target":w.target,"operation_id":r.id,"epoch":r.head.epoch,"outcome":"authorized"}),
        )?;
        fresh(&tx, w, r, clock())?;
        tx.commit()?;
        Ok(result)
    }
}
