//! Append-only custody for the bounded trusted-local compiled query runner.
use super::*;

/// Digests of exact runtime configuration, current filesystem and complete trace.
/// These are trusted host observations, never guest-supplied authorization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimePin {
    pub configuration: String,
    pub snapshot: String,
    pub trace: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    original: String,
    pin: RuntimePin,
}
impl Store {
    /// Reserve a NEW target before WAL creation/readable-byte installation.
    /// Existing or incomplete custody cannot be replaced. Trusted-local only.
    pub fn memory_runtime_reserve(
        &mut self,
        w: &Witness,
        i: &Intent,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.memory_runtime_transition(w, i, pin, None, 0, now)
            .map(|_| ())
    }
    /// Complete the initial WAL installation against its exact original pins.
    pub fn memory_runtime_installed(
        &mut self,
        w: &Witness,
        i: &Intent,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.memory_runtime_transition(w, i, pin, Some(pin), 1, now)
            .map(|_| ())
    }
    /// Persist unresolved custody BEFORE any execution mutation. No reset API.
    pub fn memory_runtime_begin(
        &mut self,
        w: &Witness,
        i: &Intent,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.memory_runtime_transition(w, i, pin, Some(pin), 2, now)
            .map(|_| ())
    }
    /// Commit exact post-step pins; SQL audit failure leaves the attempt pending.
    pub fn memory_runtime_complete(
        &mut self,
        w: &Witness,
        i: &Intent,
        before: &RuntimePin,
        after: &RuntimePin,
        now: Option<u64>,
    ) -> Result<()> {
        self.memory_runtime_transition(w, i, after, Some(before), 3, now)
            .map(|_| ())
    }
    /// Authenticated metadata-only recovery observation. No WAL bytes are read.
    /// Pending, missing and malformed custody deny; this is not a disclosure lease.
    pub fn memory_runtime_expected(
        &mut self,
        w: &Witness,
        i: &Intent,
        now: Option<u64>,
    ) -> Result<(RuntimePin, bool)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let o = observe(&tx, w, &i.purpose, now, &[])?;
        if now.is_none_or(|n| n >= i.deadline_unix_s) {
            return Err(Error::Denied);
        }
        let row: Option<(i64,String)> = tx.query_row("SELECT sequence,body FROM scoped_memory_runtime WHERE target=?1 ORDER BY sequence DESC LIMIT 1",[&w.target],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (seq, body) = row.ok_or(Error::Denied)?;
        let e: Entry = decode(&body)?;
        if !matches!(seq, 1 | 3) || e.original != intent_body(w, i, &o)? {
            return Err(Error::Denied);
        }
        tx.commit()?;
        // Validate the entire immutable prefix and freshly authorize again.
        let completed = self.memory_runtime_check(w, i, &e.pin, now)?;
        Ok((e.pin, completed))
    }
    /// Reopen/step/read fence. Returns true only for the completed single step.
    pub fn memory_runtime_check(
        &mut self,
        w: &Witness,
        i: &Intent,
        pin: &RuntimePin,
        now: Option<u64>,
    ) -> Result<bool> {
        self.memory_runtime_transition(w, i, pin, Some(pin), 4, now)
    }
    fn memory_runtime_transition(
        &mut self,
        w: &Witness,
        i: &Intent,
        pin: &RuntimePin,
        expected: Option<&RuntimePin>,
        action: usize,
        now: Option<u64>,
    ) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let result = runtime_transition_tx(&tx, w, i, pin, expected, action, now)?;
        tx.commit()?;
        Ok(result)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn runtime_transition_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    i: &Intent,
    pin: &RuntimePin,
    expected: Option<&RuntimePin>,
    action: usize,
    now: Option<u64>,
) -> Result<bool> {
    if super::actor_session::aborted_pin(tx, &w.target, 0)?.is_some() {
        return Err(Error::Denied);
    }
    for value in [&pin.configuration, &pin.snapshot, &pin.trace] {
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
    let entries = {
        let mut q=tx.prepare("SELECT sequence,body FROM scoped_memory_runtime WHERE target=?1 ORDER BY sequence LIMIT 5")?;
        q.query_map([&w.target], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
    };
    if entries.len() > 4 {
        return Err(Error::Denied);
    }
    let mut previous: Option<Entry> = None;
    for (index, (seq, body)) in entries.iter().enumerate() {
        let e: Entry = decode(body)?;
        if *seq != index as i64
            || e.original != original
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
        require_one(tx.execute(
            "INSERT INTO scoped_memory_runtime VALUES(?1,?2,?3)",
            params![
                w.target,
                action as i64,
                encode(&Entry {
                    original,
                    pin: pin.clone()
                })?
            ],
        )?)?;
    }
    audit(
        tx,
        json!({"method":"memory.runtime.custody","target":w.target,"operation_id":i.id,"boundary":action,"outcome":"retained"}),
    )?;
    Ok(entries.len() == 4 || action == 3)
}
