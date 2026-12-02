//! ADR-0038 router-side durable private-observation ownership (FOUNDATION).
//!
//! Compiled only with the default-off `private-ownership-foundation` feature.
//! It adds an effective private-policy overlay and a transfer journal INSIDE the
//! existing router `Store` (`kernel.db`) and audit chain: no second database, no
//! mutation of the immutable `Registration` JSON, no wire method. The artifacts
//! are `coglet_proto::private_ownership` (`Preparation`/`Ack`/`Commit`).
//!
//! Status: nothing here connects to the runtime manage transport or the
//! runtime-side `DeviceHandler` APIs, so the transfer saga is not end-to-end and
//! H-private is NOT qualified. Local, administrator-only library operations.
use super::{Kernel, Registration};
use crate::{Error, Result, Store, audit, number};
use coglet_proto::private_ownership::{Ack, Commit, OwnershipError, Preparation, Terms};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const TOMBSTONE: &[u8] = b"coglet/private-batch-tombstone/1:";

/// Effective private policy for one exact source. For private (`speech.*`)
/// events this, not `Registration.events`, is authoritative.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivatePolicy {
    pub source: String,
    pub owner: String,
    pub epoch: u64,
    pub kinds: Vec<String>,
    /// A prepared transfer exists: nobody owns the source until commit.
    pub fenced: bool,
}

/// Exact operator intent for [`Kernel::prepare_private_transfer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferRequest {
    pub transfer_id: String,
    pub source: String,
    pub old_coglet: String,
    pub expected_epoch: u64,
    pub new_coglet: String,
    /// Nonempty, sorted, unique exact `speech.*` kinds; subset of the old policy.
    pub event_kinds: Vec<String>,
}

fn ownership(e: OwnershipError) -> Error {
    match e {
        OwnershipError::Invalid(_) => Error::Invalid,
        OwnershipError::Signature => Error::Unauthenticated,
        OwnershipError::Conflict(_) => Error::Conflict(0),
    }
}
fn actor_ok(actor: &str) -> bool {
    (1..=128).contains(&actor.len())
        && actor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:@-".contains(&b))
}
fn is_private(kind: &str) -> bool {
    kind.starts_with("speech.")
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    // One writer owns both schema changes and classification. Never swallow
    // ALTER failures: a partially migrated store must not serve legacy payloads.
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS private_policy(
           source TEXT PRIMARY KEY, owner TEXT NOT NULL, epoch TEXT NOT NULL,
           kinds TEXT NOT NULL, phase TEXT NOT NULL CHECK(phase IN('active','fenced')));
         CREATE TABLE IF NOT EXISTS private_transfer(
           transfer_id TEXT PRIMARY KEY, source TEXT NOT NULL, old_coglet TEXT NOT NULL,
           new_coglet TEXT NOT NULL, actor TEXT NOT NULL, terms TEXT NOT NULL,
           state TEXT NOT NULL CHECK(state IN('prepared','committed')),
           ack_digests TEXT, commit_actor TEXT);
         CREATE TRIGGER IF NOT EXISTS private_policy_epoch_monotonic BEFORE UPDATE ON private_policy
           WHEN length(NEW.epoch)<length(OLD.epoch) OR (length(NEW.epoch)=length(OLD.epoch) AND NEW.epoch<OLD.epoch)
           BEGIN SELECT RAISE(ABORT,'epoch is monotonic'); END;
         CREATE TRIGGER IF NOT EXISTS private_policy_no_delete BEFORE DELETE ON private_policy
           BEGIN SELECT RAISE(ABORT,'ownership is durable'); END;
         CREATE TRIGGER IF NOT EXISTS private_transfer_no_delete BEFORE DELETE ON private_transfer
           BEGIN SELECT RAISE(ABORT,'transfer journal is append only'); END;",
    )?;
    for column in ["private_source", "private_epoch"] {
        let has: bool = tx.query_row(
            "SELECT count(*)>0 FROM pragma_table_info('events') WHERE name=?1",
            [column],
            |r| r.get(0),
        )?;
        if !has {
            tx.execute_batch(&format!("ALTER TABLE events ADD COLUMN {column} TEXT"))?;
        }
    }
    // Old rows have no authenticated epoch classification. Do not turn them
    // public simply because their nullable metadata was introduced by ALTER.
    // Keep them inaccessible (epoch zero) rather than inventing provenance.
    let rows = tx
        .prepare("SELECT id,event FROM events WHERE private_source IS NULL")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (id, text) in rows {
        let event = serde_json::from_str::<Value>(&text).ok();
        let classification = event.as_ref().and_then(|v| v["kind"].as_str());
        let source = match classification {
            Some(kind) if is_private(kind) => Some(
                event
                    .as_ref()
                    .and_then(|v| v["source"].as_str())
                    .unwrap_or("!unclassified"),
            ),
            None => Some("!unclassified"),
            _ => None,
        };
        if let Some(source) = source {
            tx.execute(
                "UPDATE events SET private_source=?1,private_epoch='0' WHERE id=?2",
                params![source, id],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn policy(db: &Connection, source: &str) -> Result<Option<PrivatePolicy>> {
    db.query_row(
        "SELECT owner,epoch,kinds,phase FROM private_policy WHERE source=?1",
        [source],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        },
    )
    .optional()?
    .map(|(owner, epoch, kinds, phase)| {
        Ok(PrivatePolicy {
            source: source.to_owned(),
            owner,
            epoch: number(epoch)?,
            kinds: serde_json::from_str(&kinds)?,
            fenced: phase == "fenced",
        })
    })
    .transpose()
}
fn registration(db: &Connection, target: &str) -> Result<Option<Registration>> {
    db.query_row(
        "SELECT config FROM registry WHERE target=?1",
        [target],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .map(|text| Ok(serde_json::from_str(&text)?))
    .transpose()
}
/// source -> sorted exact speech kinds named by this registration.
fn speech_sources(r: &Registration) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for g in r.events.iter().filter(|g| is_private(&g.kind)) {
        out.entry(g.source.clone())
            .or_default()
            .insert(g.kind.clone());
    }
    out
}
fn generation(r: &Registration) -> Result<u64> {
    r.delegation["statement"]["generation"]
        .as_u64()
        .ok_or(Error::Denied)
}
fn terms_json(t: &Terms) -> Value {
    json!({"router":t.router,"source":t.source,"transfer_id":t.transfer_id,
      "old_coglet":t.old_coglet,"new_coglet":t.new_coglet,"old_runtime":t.old_runtime,
      "new_runtime":t.new_runtime,"old_delegation_generation":t.old_delegation_generation,
      "new_delegation_generation":t.new_delegation_generation,
      "old_epoch":t.old_epoch,"new_epoch":t.new_epoch,"event_kinds":t.event_kinds})
}
fn terms_from(text: &str) -> Result<Terms> {
    let v: Value = serde_json::from_str(text)?;
    let s = |k: &str| v[k].as_str().map(str::to_owned).ok_or(Error::Invalid);
    let n = |k: &str| v[k].as_u64().ok_or(Error::Invalid);
    Ok(Terms {
        router: s("router")?,
        source: s("source")?,
        transfer_id: s("transfer_id")?,
        old_coglet: s("old_coglet")?,
        new_coglet: s("new_coglet")?,
        old_runtime: s("old_runtime")?,
        new_runtime: s("new_runtime")?,
        old_delegation_generation: n("old_delegation_generation")?,
        new_delegation_generation: n("new_delegation_generation")?,
        old_epoch: n("old_epoch")?,
        new_epoch: n("new_epoch")?,
        event_kinds: serde_json::from_value(v["event_kinds"].clone())?,
    })
}
fn meta(phase: &str, actor: &str, t: &Terms, extra: Value) -> Value {
    let mut v = json!({"method":"operator.private_transfer","phase":phase,"actor":actor,
      "terms":terms_json(t)});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    v
}

/// Replacement for a purged retry-retention batch: exact decision stays, the
/// private plaintext does not. Equality is by digest of the original encoding.
fn tombstone(input: &[u8]) -> Vec<u8> {
    let mut out = TOMBSTONE.to_vec();
    out.extend_from_slice(Sha256::digest(input).as_slice());
    out
}
pub(crate) fn tombstone_matches(stored: &[u8], encoded: &[u8]) -> bool {
    stored.starts_with(TOMBSTONE) && stored == tombstone(encoded)
}

impl Store {
    /// Unclassified operator observations cannot be scoped to a source/epoch.
    /// Check under the caller's writer transaction or consistent read snapshot.
    pub(crate) fn private_attach_guard_in(db: &Connection, target: &str) -> Result<()> {
        let pending: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM private_transfer WHERE state='prepared' AND (old_coglet=?1 OR new_coglet=?1))",
            [target], |r| r.get(0),
        )?;
        if pending {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Retained results have no authenticated source/epoch classification, so
    /// retire the entire target, including reservations and historical devices.
    fn private_purge_attach_in(tx: &Transaction<'_>, target: &str) -> Result<()> {
        let devices = tx.prepare(
            "SELECT DISTINCT device FROM operator_private WHERE target=?1 AND state IN ('reserved','committed')",
        )?.query_map([target], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for device in devices {
            crate::operator::private::attach_purge_authority_in(tx, &device, Some(target), None)?;
        }
        Ok(())
    }

    /// Fail-closed admission for private kinds, inside the caller's IMMEDIATE
    /// writer transaction (so independent connections observe the same fence).
    /// Returns the captured epoch for a private event, `None` for nonprivate.
    pub(crate) fn private_admission(
        tx: &Transaction<'_>,
        target: &str,
        event: &Value,
    ) -> Result<Option<(String, u64)>> {
        let kind = event["kind"].as_str().ok_or(Error::Invalid)?;
        if !is_private(kind) {
            return Ok(None);
        }
        let source = event["source"].as_str().ok_or(Error::Invalid)?;
        let p = policy(tx, source)?.ok_or(Error::Denied)?;
        if p.fenced || p.owner != target || !p.kinds.iter().any(|k| k == kind) {
            return Err(Error::Denied);
        }
        Ok(Some((p.source, p.epoch)))
    }

    pub(crate) fn private_registration_guard(&self, r: &Registration) -> Result<()> {
        Self::private_registration_guard_in(&self.db, r)
    }

    pub(crate) fn private_registration_guard_in(db: &Connection, r: &Registration) -> Result<()> {
        let mut q = db.prepare(
            "SELECT source,old_coglet,new_coglet FROM private_transfer WHERE state='prepared'",
        )?;
        let pending = q
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let sources = speech_sources(r);
        for (source, old, new) in pending {
            if r.coglet == old || r.coglet == new || sources.contains_key(&source) {
                return Err(Error::Conflict(0));
            }
        }
        for source in sources.keys() {
            if policy(db, source)?.is_some_and(|p| p.owner != r.coglet) {
                return Err(Error::Denied);
            }
        }
        // Repeat source reservation checks under the caller's writer fence;
        // a preflight read alone races another connection's pending admission.
        for text in db
            .prepare("SELECT config FROM registry UNION ALL SELECT config FROM provisioning")?
            .query_map([], |row| row.get::<_, String>(0))?
        {
            let other: Registration = serde_json::from_str(&text?)?;
            if other.coglet != r.coglet
                && speech_sources(&other)
                    .keys()
                    .any(|source| sources.contains_key(source))
            {
                return Err(Error::Denied);
            }
        }
        Ok(())
    }
    /// Final registry admission establishes epoch-one ownership atomically.
    pub(crate) fn private_registration_admit(tx: &Transaction<'_>, r: &Registration) -> Result<()> {
        Self::private_registration_guard_in(tx, r)?;
        for (source, kinds) in speech_sources(r) {
            if policy(tx, &source)?.is_some() {
                continue;
            }
            let kinds: Vec<_> = kinds.into_iter().collect();
            tx.execute(
                "INSERT INTO private_policy VALUES(?1,?2,'1',?3,'active')",
                params![source, r.coglet, serde_json::to_string(&kinds)?],
            )?;
            audit(
                tx,
                json!({"method":"operator.private_owner","outcome":"established","source":source,
                  "owner":r.coglet,"epoch":1,"event_kinds":kinds}),
            )?;
        }
        Ok(())
    }

    pub(crate) fn private_adopt(&mut self, actor: &str, source: &str) -> Result<PrivatePolicy> {
        if !actor_ok(actor) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(p) = policy(&tx, source)? {
            return Ok(p);
        }
        let mut owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for config in tx
            .prepare("SELECT config FROM registry")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            let r: Registration = serde_json::from_str(&config?)?;
            if let Some(kinds) = speech_sources(&r).remove(source) {
                owners.insert(r.coglet, kinds);
            }
        }
        // A pending-only registration is never activated, and any pending claim
        // by anyone makes the committed owner ambiguous.
        for config in tx
            .prepare("SELECT config FROM provisioning")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            let r: Registration = serde_json::from_str(&config?)?;
            if speech_sources(&r).contains_key(source) {
                return Err(Error::Conflict(0));
            }
        }
        let (owner, kinds) = match (owners.len(), owners.into_iter().next()) {
            (1, Some(one)) => one,
            _ => return Err(Error::Denied),
        };
        let kinds: Vec<_> = kinds.into_iter().collect();
        tx.execute(
            "INSERT INTO private_policy VALUES(?1,?2,'1',?3,'active')",
            params![source, owner, serde_json::to_string(&kinds)?],
        )?;
        audit(
            &tx,
            json!({"method":"operator.private_owner","outcome":"adopted","actor":actor,
              "source":source,"owner":owner,"epoch":1,"event_kinds":kinds}),
        )?;
        tx.commit()?;
        Ok(PrivatePolicy {
            source: source.to_owned(),
            owner,
            epoch: 1,
            kinds,
            fenced: false,
        })
    }

    pub(crate) fn private_policy(&self, source: &str) -> Result<Option<PrivatePolicy>> {
        policy(&self.db, source)
    }

    pub(crate) fn private_prepare(
        &mut self,
        hub: &str,
        actor: &str,
        req: &TransferRequest,
    ) -> Result<Terms> {
        if !actor_ok(actor) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let retained: Option<(String, String)> = tx
            .query_row(
                "SELECT terms,actor FROM private_transfer WHERE transfer_id=?1",
                [&req.transfer_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((text, retained_actor)) = retained {
            let t = terms_from(&text)?;
            return if retained_actor == actor
                && t.source == req.source
                && t.old_coglet == req.old_coglet
                && t.new_coglet == req.new_coglet
                && t.old_epoch == req.expected_epoch
                && t.event_kinds == req.event_kinds
            {
                Ok(t)
            } else {
                Err(Error::Conflict(0))
            };
        }
        let p = policy(&tx, &req.source)?.ok_or(Error::Denied)?;
        if p.fenced || p.owner != req.old_coglet || p.epoch != req.expected_epoch {
            return Err(Error::Conflict(0));
        }
        if req.event_kinds.is_empty()
            || !req.event_kinds.windows(2).all(|w| w[0] < w[1])
            || !req.event_kinds.iter().all(|k| p.kinds.contains(k))
        {
            return Err(Error::Invalid);
        }
        let new_epoch = p.epoch.checked_add(1).ok_or(Error::Full)?;
        let pending: i64 = tx.query_row(
            "SELECT count(*) FROM private_transfer WHERE state='prepared' AND (source=?1 OR old_coglet IN(?2,?3) OR new_coglet IN(?2,?3))",
            params![req.source, req.old_coglet, req.new_coglet],
            |r| r.get(0),
        )?;
        if pending != 0 {
            return Err(Error::Conflict(0));
        }
        for config in tx
            .prepare("SELECT config FROM provisioning")?
            .query_map([], |r| r.get::<_, String>(0))?
        {
            let r: Registration = serde_json::from_str(&config?)?;
            if r.coglet == req.old_coglet
                || r.coglet == req.new_coglet
                || r.events.iter().any(|g| g.source == req.source)
            {
                return Err(Error::Conflict(0));
            }
        }
        let old = registration(&tx, &req.old_coglet)?.ok_or(Error::Denied)?;
        let new = registration(&tx, &req.new_coglet)?.ok_or(Error::Denied)?;
        // The new registration need not (and, unless it is a previous owner
        // returning in a reverse transfer, must not) already claim the source.
        let was_owner: bool = tx.query_row(
            "SELECT count(*)>0 FROM private_transfer WHERE source=?1 AND old_coglet=?2 AND state='committed'",
            params![req.source, req.new_coglet],
            |r| r.get(0),
        )?;
        if new.events.iter().any(|g| g.source == req.source) && !was_owner {
            return Err(Error::Conflict(0));
        }
        let terms = Terms {
            router: hub.to_owned(),
            source: req.source.clone(),
            transfer_id: req.transfer_id.clone(),
            old_coglet: req.old_coglet.clone(),
            new_coglet: req.new_coglet.clone(),
            old_runtime: old.device.clone(),
            new_runtime: new.device.clone(),
            old_delegation_generation: generation(&old)?,
            new_delegation_generation: generation(&new)?,
            old_epoch: p.epoch,
            new_epoch,
            event_kinds: req.event_kinds.clone(),
        };
        terms.validate().map_err(ownership)?;
        Self::private_purge_attach_in(&tx, &terms.old_coglet)?;
        Self::private_purge_attach_in(&tx, &terms.new_coglet)?;
        tx.execute(
            "INSERT INTO private_transfer(transfer_id,source,old_coglet,new_coglet,actor,terms,state) VALUES(?1,?2,?3,?4,?5,?6,'prepared')",
            params![
                terms.transfer_id,
                terms.source,
                terms.old_coglet,
                terms.new_coglet,
                actor,
                serde_json::to_string(&terms_json(&terms))?
            ],
        )?;
        let fenced = tx.execute(
            "UPDATE private_policy SET phase='fenced' WHERE source=?1 AND phase='active' AND epoch=?2",
            params![terms.source, terms.old_epoch.to_string()],
        )?;
        if fenced != 1 {
            return Err(Error::Conflict(0));
        }
        audit(
            &tx,
            meta("prepared", actor, &terms, json!({"outcome":"fenced"})),
        )?;
        tx.commit()?;
        Ok(terms)
    }

    pub(crate) fn private_transfer_terms(&self, transfer_id: &str) -> Result<Terms> {
        let text: String = self
            .db
            .query_row(
                "SELECT terms FROM private_transfer WHERE transfer_id=?1",
                [transfer_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        terms_from(&text)
    }

    /// Returns `true` when this call performed the commit, `false` for an
    /// identical retry of an already committed receipt.
    pub(crate) fn private_commit(
        &mut self,
        actor: &str,
        terms: &Terms,
        preparation_digest: &str,
        ack_digests: &[String],
    ) -> Result<bool> {
        if !actor_ok(actor) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (stored, state, receipt): (String, String, Option<String>) = tx
            .query_row(
                "SELECT terms,state,ack_digests FROM private_transfer WHERE transfer_id=?1",
                [&terms.transfer_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if terms_from(&stored)? != *terms {
            return Err(Error::Conflict(0));
        }
        let digests = serde_json::to_string(ack_digests)?;
        if state == "committed" {
            return if receipt.as_deref() == Some(digests.as_str()) {
                Ok(false)
            } else {
                Err(Error::Conflict(0))
            };
        }
        let p = policy(&tx, &terms.source)?.ok_or(Error::Denied)?;
        if !p.fenced || p.owner != terms.old_coglet || p.epoch != terms.old_epoch {
            return Err(Error::Conflict(0));
        }
        // Revalidate participants: identity, device and pinned generation.
        for (coglet, runtime, gen_) in [
            (
                &terms.old_coglet,
                &terms.old_runtime,
                terms.old_delegation_generation,
            ),
            (
                &terms.new_coglet,
                &terms.new_runtime,
                terms.new_delegation_generation,
            ),
        ] {
            let r = registration(&tx, coglet)?.ok_or(Error::Denied)?;
            if r.device != *runtime || generation(&r)? != gen_ {
                return Err(Error::Conflict(0));
            }
        }
        let kinds = serde_json::to_string(&terms.event_kinds)?;
        // Only the first commit retires payloads; terminal retries above must
        // never purge observations admitted under the subsequently active owner.
        Self::private_purge_attach_in(&tx, &terms.old_coglet)?;
        Self::private_purge_attach_in(&tx, &terms.new_coglet)?;
        let changed = tx.execute(
            "UPDATE private_policy SET owner=?1,epoch=?2,kinds=?3,phase='active' WHERE source=?4 AND phase='fenced' AND epoch=?5",
            params![terms.new_coglet, terms.new_epoch.to_string(), kinds, terms.source, terms.old_epoch.to_string()],
        )?;
        if changed != 1 {
            return Err(Error::Conflict(0));
        }
        // Purge undelivered old-owner private payloads from storage.
        let purged = tx.execute(
            "DELETE FROM events WHERE target=?1 AND private_source=?2",
            params![terms.old_coglet, terms.source],
        )?;
        // Retry-retention keeps the exact decision, never the plaintext.
        let mut tombstoned = 0usize;
        let rows = tx
            .prepare("SELECT peer,target,offset,input FROM batches WHERE target=?1")?
            .query_map([&terms.old_coglet], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (peer, target, offset, input) in rows {
            if input.starts_with(TOMBSTONE) {
                continue;
            }
            let carries_private = coglet_proto::wire::decode(&input)
                .ok()
                .and_then(|v| v.as_array().cloned())
                .is_some_and(|events| {
                    events.iter().any(|e| {
                        e["source"] == terms.source && e["kind"].as_str().is_some_and(is_private)
                    })
                });
            // An undecodable batch cannot be classified: tombstone it too.
            if carries_private || coglet_proto::wire::decode(&input).is_err() {
                tx.execute(
                    "UPDATE batches SET input=?1 WHERE peer=?2 AND target=?3 AND offset=?4",
                    params![tombstone(&input), peer, target, offset],
                )?;
                tombstoned += 1;
            }
        }
        // The source sequence watermark follows the source: old envelopes can
        // never become admissible to the new owner.
        let carried: Option<u64> = tx
            .query_row(
                "SELECT seq FROM watermarks WHERE target=?1 AND source=?2",
                params![terms.old_coglet, terms.source],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(number)
            .transpose()?;
        if let Some(old) = carried {
            let existing: Option<u64> = tx
                .query_row(
                    "SELECT seq FROM watermarks WHERE target=?1 AND source=?2",
                    params![terms.new_coglet, terms.source],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .map(number)
                .transpose()?;
            tx.execute(
                "INSERT INTO watermarks VALUES(?1,?2,?3) ON CONFLICT(target,source) DO UPDATE SET seq=excluded.seq",
                params![terms.new_coglet, terms.source, existing.map_or(old, |e| e.max(old)).to_string()],
            )?;
        }
        tx.execute(
            "UPDATE private_transfer SET state='committed',ack_digests=?2,commit_actor=?3 WHERE transfer_id=?1 AND state='prepared'",
            params![terms.transfer_id, digests, actor],
        )?;
        audit(
            &tx,
            meta(
                "committed",
                actor,
                terms,
                json!({"preparation_digest":preparation_digest,"ack_digests":ack_digests,
                  "purged_events":purged,"tombstoned_batches":tombstoned,"outcome":"activated"}),
            ),
        )?;
        tx.commit()?;
        Ok(true)
    }

    fn private_scope(&self, target: &str, source: &str, epoch: u64) -> Result<()> {
        let p = policy(&self.db, source)?.ok_or(Error::Denied)?;
        if p.fenced || p.owner != target || p.epoch != epoch {
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Epoch-bound scoped local snapshot, NOT an export lease. Any publisher
    /// must recheck current ownership at its final disclosure boundary.
    /// Legacy `event_deliveries` never returns these.
    pub(crate) fn private_deliveries(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
    ) -> Result<Vec<(i64, Value)>> {
        // Order authorization and row capture together against independent
        // prepare writers. No network wait occurs while this fence is held.
        let _read_fence = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.private_scope(target, source, epoch)?;
        let mut q = self.db.prepare(
            "SELECT id,event FROM events WHERE target=?1 AND private_source=?2 AND private_epoch=?3 ORDER BY id",
        )?;
        q.query_map(params![target, source, epoch.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (id, event) = row?;
            Ok((id, serde_json::from_str(&event)?))
        })
        .collect()
    }
    pub(crate) fn private_ack(
        &mut self,
        target: &str,
        source: &str,
        epoch: u64,
        through: i64,
    ) -> Result<()> {
        if through < 1 {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let p = policy(&tx, source)?.ok_or(Error::Denied)?;
        if p.fenced || p.owner != target || p.epoch != epoch {
            return Err(Error::Denied);
        }
        let count = tx.execute(
            "DELETE FROM events WHERE target=?1 AND private_source=?2 AND private_epoch=?3 AND id<=?4",
            params![target, source, epoch.to_string(), through],
        )?;
        if count > 0 {
            audit(
                &tx,
                json!({"method":"kernel.private_events.ack","target":target,"source":source,
                  "epoch":epoch,"through":through,"count":count,"outcome":"consumed"}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Trusted-local administrator API. Not reachable from any transport.
impl Kernel {
    /// Adopt the sole existing registered owner at epoch one (idempotent).
    pub async fn adopt_private_ownership(
        &self,
        actor: &str,
        source: &str,
    ) -> Result<PrivatePolicy> {
        let (actor, source) = (actor.to_owned(), source.to_owned());
        self.work(move |s| s.store.private_adopt(&actor, &source))
            .await
    }
    pub async fn private_policy(&self, source: &str) -> Result<Option<PrivatePolicy>> {
        let source = source.to_owned();
        self.work(move |s| s.store.private_policy(&source)).await
    }
    /// Durably fence the source, then sign the exact retained preparation.
    /// `router_key` must be this router's node key. A signing failure leaves
    /// the durable fence in place; an identical retry signs the same bytes.
    pub async fn prepare_private_transfer(
        &self,
        actor: &str,
        request: TransferRequest,
        router_key: &iroh::SecretKey,
    ) -> Result<Preparation> {
        let actor = actor.to_owned();
        let hub = router_key.public().to_string();
        let terms = self
            .work(move |s| {
                if s.hub.to_string() != hub {
                    return Err(Error::Denied);
                }
                s.store.private_prepare(&hub, &actor, &request)
            })
            .await?;
        Preparation::sign(terms, router_key).map_err(ownership)
    }
    /// Verify every distinct participant's acknowledgment, activate, purge and
    /// retain the receipt, then sign the certificate. Identical retries return
    /// the original receipt without purging or incrementing again.
    pub async fn commit_private_transfer(
        &self,
        actor: &str,
        transfer_id: &str,
        acks: &[Ack],
        router_key: &iroh::SecretKey,
    ) -> Result<Commit> {
        let (actor_s, id) = (actor.to_owned(), transfer_id.to_owned());
        let hub = router_key.public().to_string();
        let terms = self
            .work(move |s| {
                if s.hub.to_string() != hub {
                    return Err(Error::Denied);
                }
                s.store.private_transfer_terms(&id)
            })
            .await?;
        let preparation = Preparation::sign(terms.clone(), router_key).map_err(ownership)?;
        let runtimes = terms.runtimes();
        if acks.len() != runtimes.len() {
            return Err(Error::Invalid);
        }
        let mut digests = Vec::new();
        for runtime in runtimes {
            let mut matching = acks.iter().filter(|a| a.runtime() == runtime);
            let ack = matching.next().ok_or(Error::Invalid)?;
            if matching.next().is_some() {
                return Err(Error::Invalid);
            }
            ack.verify(&preparation, runtime).map_err(ownership)?;
            digests.push(ack.digest());
        }
        digests.sort_unstable();
        digests.dedup();
        let prep_digest = preparation.digest();
        let (t, d) = (terms.clone(), digests);
        self.work(move |s| s.store.private_commit(&actor_s, &t, &prep_digest, &d))
            .await?;
        // Signature failure after this point leaves the committed receipt;
        // an identical retry signs the same certificate.
        Commit::sign(&preparation, acks, router_key).map_err(ownership)
    }
    /// Epoch-bound scoped delivery tokens for the current owner only.
    pub async fn private_deliveries(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
    ) -> Result<Vec<(i64, Value)>> {
        let (t, src) = (target.to_owned(), source.to_owned());
        self.work(move |s| s.store.private_deliveries(&t, &src, epoch))
            .await
    }
    pub async fn ack_private_events(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
        through: i64,
    ) -> Result<()> {
        let (t, src) = (target.to_owned(), source.to_owned());
        self.work(move |s| s.store.private_ack(&t, &src, epoch, through))
            .await
    }
}
