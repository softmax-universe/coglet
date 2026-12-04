//! Atomic metadata admission only. No historical capsule/WAL reads or execution.
use super::*;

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
    Ok(last)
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if i.purpose != Purpose::Query || now.is_none_or(|n| n >= i.deadline_unix_s) {
            return Err(Error::Denied);
        }
        let mut additions = dependencies.to_vec();
        additions.extend(writes.iter().map(|v| v.record.source.clone()));
        additions.extend(imported.iter().map(|v| v.source.clone()));
        // Authorize before inspecting any retained session metadata; include all
        // proposed additions, so Write permission cannot stand in for Query.
        let observation = observe(&tx, w, &Purpose::Query, now, &additions)?;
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
        let entries = {
            let mut q = tx.prepare("SELECT epoch,key,body FROM scoped_memory_actor_sessions_v1 WHERE target=?1 ORDER BY epoch LIMIT 1026")?;
            q.query_map([&w.target], |r| {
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
        let mut retained = None;
        let mut previous = None;
        for (index, (epoch, key, body)) in entries.iter().enumerate() {
            let e: Entry = decode(body)?;
            let original: Option<String> = tx
                .query_row(
                    "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
                    params![w.target, key],
                    |r| r.get(0),
                )
                .optional()?;
            if *epoch != index as i64
                || e.session.epoch != index as u64
                || e.intent.id != *key
                || original.as_deref() != Some(&e.original)
                || e.writes.len() > 8
                || e.writes.len() != e.receipts.len()
                || e.session.parent != previous
                || !valid("hub-hash", &e.session.guest)
            {
                return Err(Error::Denied);
            }
            let original_body: serde_json::Value = decode(&e.original)?;
            let capsule: Option<(String,String,String)> = tx.query_row("SELECT original,guest,digest FROM scoped_memory_capsule_commands_v1 WHERE target=?1 AND key=?2",params![w.target,key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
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
                        params![w.target, write.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let retained_write: serde_json::Value =
                    decode(&retained_write.ok_or(Error::Denied)?)?;
                let expected_write = json!({"request":{"kind":"actor-write","write":write,"witness":original_body.get("witness").ok_or(Error::Denied)?},"receipt":receipt});
                if retained_write != expected_write {
                    return Err(Error::Denied);
                }
                if receipt.id != write.id
                    || receipt.record != write.record
                    || receipt.expected_revision != write.expected_revision
                    || receipt.grant_generation != write.grant_generation
                    || receipt.target != w.target
                {
                    return Err(Error::Denied);
                }
            }
            // Only the current head may be a pending reservation prefix.
            // Equal final/reservation pins must not hide a missing completion.
            previous = Some(reservation(&tx, &w.target, &e, index + 1 < entries.len())?);
            if key == &i.id {
                retained = Some(e);
            }
        }
        if !entries.is_empty() {
            let epochs: i64 = tx.query_row(
                "SELECT COUNT(DISTINCT epoch) FROM scoped_memory_epochs WHERE target=?1",
                [&w.target],
                |r| r.get(0),
            )?;
            if epochs != entries.len() as i64 - 1 {
                return Err(Error::Denied);
            }
        }
        if entries.is_empty() {
            let custody: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM scoped_memory_runtime WHERE target=?1) OR EXISTS(SELECT 1 FROM scoped_memory_epochs WHERE target=?1)",[&w.target],|r|r.get(0))?;
            if custody {
                return Err(Error::Denied);
            }
        }
        let retry = retained.is_some();
        if let Some(e) = &retained {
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
                "SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2)",
                params![w.target, i.id],
                |r| r.get(0),
            )?;
            if exists {
                return Err(Error::Denied);
            }
            for (index, write) in writes.iter().enumerate() {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM scoped_memory_writes WHERE target=?1 AND key=?2)",
                    params![w.target, write.id],
                    |r| r.get(0),
                )?;
                if exists || writes[..index].iter().any(|v| v.id == write.id) {
                    return Err(Error::Denied);
                }
            }
        }
        let old_dependencies = super::dependencies(&tx, &w.target)?;
        for source in &observation.dependencies {
            if !old_dependencies.contains(source) {
                tx.execute(
                    "INSERT INTO scoped_memory_dependencies VALUES(?1,?2,?3)",
                    params![w.target, source.source, encode(source)?],
                )?;
            }
        }
        let mut receipts = Vec::new();
        for write in writes {
            receipts.push(super::actor_write::actor_write_admit_tx(
                &tx,
                w,
                write,
                now,
                session.epoch > 0,
                !retry,
            )?);
        }
        // Writes append dependencies first; the original Query body therefore
        // pins exactly the resulting full union in the same transaction.
        replay_capsules::admit_tx(&tx, w, i, &session.guest, bytes, now)?;
        let original = intent_body(w, i, &observe(&tx, w, &Purpose::Query, now, &[])?)?;
        if let Some(e) = retained {
            if e.original != original || e.receipts != receipts {
                return Err(Error::Denied);
            }
        } else {
            if let Some(parent) = &session.parent {
                super::epoch_custody::epoch_transition_tx(
                    &tx,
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
                    &tx,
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
            tx.execute(
                "INSERT INTO scoped_memory_actor_sessions_v1 VALUES(?1,?2,?3,?4)",
                params![w.target, session.epoch as i64, i.id, encode(&e)?],
            )?;
        }
        audit(
            &tx,
            json!({"method":"memory.actor.session.admit","target":w.target,"operation_id":i.id,"epoch":session.epoch,"outcome":if retry {"retained"} else {"admitted"}}),
        )?;
        tx.commit()?;
        Ok(receipts)
    }
}
