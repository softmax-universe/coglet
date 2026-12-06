//! ADR-0048 amendment: bounded actor-authorized `memory.write` admission.
//!
//! This is a Store library API, not a hub RPC or transport. The caller (an outer
//! trusted-local runner) must already have authenticated the actor and built the
//! exact `Witness`; nothing here mints or upgrades trust. Authorization is a
//! locally installed exact `Purpose::Write` `AccessGrant` (actor + source binding
//! incl. owner/scope/target/source generation + grant generation + expiry), kept
//! separate from `Query`/`ProviderDisclosure`. The existing `memory_write_admit`
//! remains the trusted-local administrator path and is not callable on behalf of
//! an actor. Everything below commits in ONE immediate SQLite transaction.
use super::*;
use sha2::{Digest, Sha256};

/// Hard bound on admitted record revisions per target.
const MAX_TARGET_RECORDS: i64 = 65_536;

/// One actor write bound to an original operation ID. `record.source` must equal
/// the provisioned source binding exactly (owner, scope, target, source
/// generation); `grant_generation` pins the exact current Write grant generation.
/// Text bytes are never carried here; only the digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorWrite {
    pub id: String,
    pub record: Record,
    pub expected_revision: Option<u64>,
    pub grant_generation: u64,
}

/// Retained, immutable admission receipt. Returned unchanged for an identical
/// retry of the original operation ID. It names only the written record and the
/// pins it was admitted under, never other dependencies or owners. It is
/// evidence of metadata admission, NOT an export/disclosure lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteReceipt {
    pub id: String,
    pub target: String,
    pub actor: String,
    pub record: Record,
    pub expected_revision: Option<u64>,
    pub grant_generation: u64,
    pub grant_expires_unix_s: u64,
    pub delegation_generation: u64,
    pub admitted_unix_s: u64,
    /// Lowercase hex SHA-256 over the canonical JSON of every other field.
    pub digest: String,
}
impl WriteReceipt {
    fn seal(mut self) -> Result<Self> {
        self.digest = String::new();
        self.digest = hex::encode(Sha256::digest(encode(&self)?.as_bytes()));
        Ok(self)
    }
    pub(super) fn intact(&self) -> Result<()> {
        let mut copy = self.clone();
        copy.digest = String::new();
        if hex::encode(Sha256::digest(encode(&copy)?.as_bytes())) != self.digest {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

impl Store {
    /// Admit one actor-authorized local memory write. Requires, in one
    /// serialized transaction: current exact Authority witness; the exact
    /// provisioned unfenced source binding; a current unexpired exact
    /// `Purpose::Write` grant for `w.scope.actor` on that source whose generation
    /// equals `write.grant_generation`; and the same current Write grant for EVERY
    /// source already in the target's dependency union (a mixed-audience target
    /// is refused, never partially written). Rejects wildcards, a foreign
    /// owner/scope/target/source generation, an expired or revoked grant, a
    /// changed source for an existing record ID, revision conflicts and reuse of
    /// an operation ID with any different request. Writes are installed with the
    /// initial runtime bytes only: a target with runtime custody refuses.
    ///
    /// Commits record metadata, the dependency union entry, the receipt and the
    /// audit row atomically BEFORE any guest-readable bytes may exist; an audit
    /// failure rolls everything back. `None` time or a clock rollback denies.
    pub fn memory_actor_write_admit(
        &mut self,
        w: &Witness,
        write: &ActorWrite,
        now: Option<u64>,
    ) -> Result<WriteReceipt> {
        self.actor_write_admit_inner(w, write, now, false)
    }
    /// Lookup/recheck an already admitted continuation write receipt. New IDs
    /// refuse: new continuation revisions must be admitted with their entire
    /// batch and epoch reserve by `memory_actor_epoch_admit`, never piecemeal.
    /// Identical retries retain independent current Write-grant checks.
    pub fn memory_actor_continuation_write_admit(
        &mut self,
        w: &Witness,
        write: &ActorWrite,
        now: Option<u64>,
    ) -> Result<WriteReceipt> {
        self.actor_write_admit_inner(w, write, now, true)
    }
    fn actor_write_admit_inner(
        &mut self,
        w: &Witness,
        write: &ActorWrite,
        now: Option<u64>,
        continuation: bool,
    ) -> Result<WriteReceipt> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refuse_child_target(&tx, &w.target)?;
        let receipt = actor_write_admit_tx(&tx, w, write, now, continuation, !continuation)?;
        tx.commit()?;
        Ok(receipt)
    }
}

/// Current metadata-only full Write-union and exact-generation authorization.
/// No record/receipt admission, audit, independent writer or publication lease.
pub(crate) fn authorize_in(
    tx: &Transaction<'_>,
    w: &Witness,
    write: &ActorWrite,
    now: Option<u64>,
) -> Result<AccessGrant> {
    let r = &write.record;
    if !valid("correlation-id", &write.id)
        || !opaque(&r.id)
        || r.revision == 0
        || !valid("hub-hash", &r.text_digest)
        || write.expected_revision == Some(0)
        || write.grant_generation == 0
    {
        return Err(Error::Invalid);
    }
    let o = observe_as(tx, w, &Purpose::Write, now, std::slice::from_ref(&r.source))?;
    let actor_grant = o
        .grants
        .iter()
        .find(|g| g.source == r.source && g.actor == w.scope.actor)
        .ok_or(Error::Denied)?;
    if actor_grant.generation != write.grant_generation || actor_grant.purpose != Purpose::Write {
        return Err(Error::Denied);
    }
    Ok(actor_grant.clone())
}

/// Shared transaction seam: continuation batch admission uses this without an
/// independent commit, so a refused sibling write or stale epoch rolls back ALL
/// record revisions, receipts and audits together with the epoch reservation.
pub(super) fn actor_write_admit_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    write: &ActorWrite,
    now: Option<u64>,
    continuation: bool,
    allow_new: bool,
) -> Result<WriteReceipt> {
    let actor_grant = authorize_in(tx, w, write, now)?;
    let r = &write.record;
    let now = now.ok_or(Error::Denied)?;
    let mut witness = json!({"hub":w.hub.to_string(),"device":w.device.to_string(),"target":w.target,"actor":w.scope.actor,"grant":w.grant,"delegation_generation":w.delegation_generation});
    if let Some(ticket) = &w.scope.ticket {
        witness["ticket"] = json!(ticket);
    }
    let request = json!({"kind":"actor-write","write":write,"witness":witness});
    let old: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_writes WHERE target=?1 AND key=?2",
            params![w.target, write.id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(old) = old {
        let stored: serde_json::Value = decode(&old)?;
        if stored.get("request") != Some(&request) {
            return Err(Error::Denied);
        }
        let receipt: WriteReceipt =
            serde_json::from_value(stored.get("receipt").cloned().ok_or(Error::Denied)?)?;
        receipt.intact()?;
        audit(
            tx,
            json!({"method":"memory.write.actor.admit","target":w.target,"operation_id":write.id,"actor":w.scope.actor,"source":r.source.source,"outcome":"retained"}),
        )?;
        return Ok(receipt);
    }
    if !allow_new {
        return Err(Error::Denied);
    }
    let custody: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM scoped_memory_runtime WHERE target=?1)",
        [&w.target],
        |row| row.get(0),
    )?;
    if continuation != custody
        || (continuation && !super::epoch_custody::custody_idle(tx, &w.target)?)
    {
        return Err(Error::Denied);
    }
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM scoped_memory_records WHERE target=?1",
        [&w.target],
        |row| row.get(0),
    )?;
    if count >= MAX_TARGET_RECORDS {
        return Err(Error::Full);
    }
    // Provenance is immutable per record ID (imported/admin records included).
    let source = encode(&r.source)?;
    let binding: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_record_bindings WHERE target=?1 AND key=?2",
            params![w.target, r.id],
            |row| row.get(0),
        )
        .optional()?;
    if binding.as_ref().is_some_and(|b| *b != source) {
        return Err(Error::Denied);
    }
    let prefix = format!("{},", encode(&json!([r.id]))?.trim_end_matches(']'));
    let mut latest: Option<u64> = None;
    {
        let mut q = tx.prepare(
            "SELECT body FROM scoped_memory_records WHERE target=?1 AND substr(key,1,?2)=?3",
        )?;
        for row in q.query_map(params![w.target, prefix.len() as i64, prefix], |row| {
            row.get::<_, String>(0)
        })? {
            let existing: Record = decode(&row?)?;
            if existing.id == r.id {
                latest = Some(latest.map_or(existing.revision, |l| l.max(existing.revision)));
            }
        }
    }
    let next = match latest {
        None => 1,
        Some(l) => l.checked_add(1).ok_or(Error::Denied)?,
    };
    if write.expected_revision != latest || r.revision != next {
        return Err(Error::Denied);
    }
    if binding.is_none() {
        require_one(tx.execute(
            "INSERT INTO scoped_memory_record_bindings VALUES(?1,?2,?3)",
            params![w.target, r.id, source],
        )?)?;
    }
    require_one(tx.execute(
        "INSERT INTO scoped_memory_records VALUES(?1,?2,?3)",
        params![w.target, encode(&json!([r.id, r.revision]))?, encode(r)?],
    )?)?;
    if !dependencies(tx, &w.target)?.contains(&r.source) {
        require_one(tx.execute(
            "INSERT INTO scoped_memory_dependencies VALUES(?1,?2,?3)",
            params![w.target, r.source.source, source],
        )?)?;
    }
    let receipt = WriteReceipt {
        id: write.id.clone(),
        target: w.target.clone(),
        actor: w.scope.actor.clone(),
        record: r.clone(),
        expected_revision: write.expected_revision,
        grant_generation: actor_grant.generation,
        grant_expires_unix_s: actor_grant.expires_unix_s,
        delegation_generation: w.delegation_generation,
        admitted_unix_s: now,
        digest: String::new(),
    }
    .seal()?;
    require_one(tx.execute(
        "INSERT INTO scoped_memory_writes VALUES(?1,?2,?3)",
        params![
            w.target,
            write.id,
            encode(&json!({"request":request,"receipt":receipt}))?
        ],
    )?)?;
    audit(
        tx,
        json!({"method":"memory.write.actor.admit","target":w.target,"operation_id":write.id,"actor":w.scope.actor,"source":r.source.source,"record":r.id,"revision":r.revision,"grant_generation":actor_grant.generation,"outcome":"admitted"}),
    )?;
    Ok(receipt)
}
