//! ADR-0048 sole-Store boundary. Trusted-local library, not a hub RPC.
//! Most custody is metadata; replay_capsules explicitly retains bounded private
//! command/preparation bytes under Amendment B. Audit remains metadata-only.
//! Returned observations are NOT disclosure leases. An outer runner must append
//! dependencies before installing bytes, retain runtime custody, and re-enter
//! publication at each actual export boundary. No runtime/provider is attached here.
use crate::{Error, Result, Store, audit};
use coglet_proto::authority::{Authority, Grant, Scope};
use iroh::EndpointId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(crate) mod actor_session;
mod actor_write;
pub use actor_session::{ActorSession, CompletedEpoch, SessionHead, SessionRequest};
mod epoch_custody;
pub mod replay_capsules;
mod runtime_custody;
#[cfg(test)]
mod tests;
pub use actor_write::{ActorWrite, WriteReceipt};
pub use epoch_custody::MAX_EPOCHS;
pub use runtime_custody::RuntimePin;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Purpose {
    Query,
    ProviderDisclosure {
        provider: String,
    },
    /// Actor-authorized `memory.write` (ADR-0048 amendment). Never a read/query
    /// purpose: only `Store::memory_actor_write_admit` accepts it, and a `Query`
    /// grant never authorizes a write by an actor.
    Write,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceBinding {
    pub source: String,
    pub target: String,
    pub owner: String,
    pub scope: String,
    pub generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessGrant {
    pub source: SourceBinding,
    pub actor: String,
    pub purpose: Purpose,
    pub generation: u64,
    pub expires_unix_s: u64,
}
/// Exact shared-Authority witness supplied by an authenticated outer runner.
/// This struct never authenticates a caller by itself.
pub struct Witness {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub target: String,
    pub scope: Scope,
    pub grant: Grant,
    pub delegation_generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub id: String,
    pub command_digest: String,
    pub corpus_revision: String,
    pub deadline_unix_s: u64,
    pub purpose: Purpose,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub revision: u64,
    pub source: SourceBinding,
    pub text_digest: String,
}
/// One trusted-local administrator write, bound to an original operation ID.
/// `record.source` must equal the PROVISIONED source binding exactly; caller or
/// guest provenance strings are compared against it, never adopted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalWrite {
    pub id: String,
    pub record: Record,
    pub expected_revision: Option<u64>,
}
/// Exact pins, not bytes or a renewable permission token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub dependencies: Vec<SourceBinding>,
    pub grants: Vec<AccessGrant>,
}

pub(crate) fn initialize(db: &Transaction<'_>) -> Result<()> {
    // Registry custody and memory invalidator triggers share this schema writer;
    // do not depend on whether Authority or Store happens to open first.
    Authority::initialize_publication_custody_in(db)?;
    let (clock_exists, sources_exist):(bool,bool)=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scoped_memory_clock'),EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scoped_memory_sources')",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if sources_exist && !clock_exists {
        return Err(Error::Denied);
    }
    if clock_exists {
        let high: String =
            db.query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
                r.get(0)
            })?;
        if high
            .parse::<u64>()
            .ok()
            .is_none_or(|n| n.to_string() != high)
        {
            return Err(Error::Denied);
        }
    }
    db.execute_batch("CREATE TABLE IF NOT EXISTS scoped_memory_sources(key TEXT PRIMARY KEY NOT NULL,body TEXT NOT NULL,generation TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS scoped_memory_fences(key TEXT PRIMARY KEY NOT NULL,body TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS scoped_memory_dependencies(target TEXT NOT NULL,key TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_grant_history(key TEXT NOT NULL,generation TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(key,generation));
      CREATE TABLE IF NOT EXISTS scoped_memory_grants(key TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL,body TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS scoped_memory_intents(target TEXT NOT NULL,key TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_records(target TEXT NOT NULL,key TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_record_bindings(target TEXT NOT NULL,key TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_writes(target TEXT NOT NULL,key TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,key));
      CREATE TABLE IF NOT EXISTS scoped_memory_runtime(target TEXT NOT NULL,sequence INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,sequence));
      CREATE TABLE IF NOT EXISTS scoped_memory_epochs(target TEXT NOT NULL,epoch INTEGER NOT NULL,sequence INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,epoch,sequence));
      CREATE TABLE IF NOT EXISTS scoped_memory_clock(id INTEGER PRIMARY KEY CHECK(id=1),high TEXT NOT NULL);
      CREATE TRIGGER IF NOT EXISTS scoped_memory_clock_i BEFORE INSERT ON scoped_memory_clock WHEN EXISTS(SELECT 1 FROM scoped_memory_clock) BEGIN SELECT RAISE(ABORT,'clock custody'); END;
      CREATE TRIGGER IF NOT EXISTS scoped_memory_clock_d BEFORE DELETE ON scoped_memory_clock BEGIN SELECT RAISE(ABORT,'clock custody'); END;
      CREATE TRIGGER IF NOT EXISTS scoped_memory_clock_u BEFORE UPDATE ON scoped_memory_clock WHEN NEW.id!=OLD.id OR NEW.high='' OR NEW.high GLOB '*[^0-9]*' OR (length(NEW.high)>1 AND substr(NEW.high,1,1)='0') OR length(NEW.high)>20 OR (length(NEW.high)=20 AND NEW.high>'18446744073709551615') OR length(NEW.high)<length(OLD.high) OR (length(NEW.high)=length(OLD.high) AND NEW.high<OLD.high) BEGIN SELECT RAISE(ABORT,'clock rollback'); END;")?;
    if !clock_exists {
        db.execute("INSERT INTO scoped_memory_clock SELECT 1,'0' WHERE NOT EXISTS(SELECT 1 FROM scoped_memory_clock)",[])?;
    }
    for (table, key) in [
        (
            "scoped_memory_runtime",
            "target=NEW.target AND sequence=NEW.sequence",
        ),
        (
            "scoped_memory_epochs",
            "target=NEW.target AND epoch=NEW.epoch AND sequence=NEW.sequence",
        ),
        ("scoped_memory_sources", "key=NEW.key"),
        ("scoped_memory_fences", "key=NEW.key"),
        (
            "scoped_memory_dependencies",
            "target=NEW.target AND key=NEW.key",
        ),
        (
            "scoped_memory_grant_history",
            "key=NEW.key AND generation=NEW.generation",
        ),
        ("scoped_memory_intents", "target=NEW.target AND key=NEW.key"),
        ("scoped_memory_records", "target=NEW.target AND key=NEW.key"),
        (
            "scoped_memory_record_bindings",
            "target=NEW.target AND key=NEW.key",
        ),
        ("scoped_memory_writes", "target=NEW.target AND key=NEW.key"),
    ] {
        for (op, suffix) in [("UPDATE", "u"), ("DELETE", "d")] {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_{suffix} BEFORE {op} ON {table} BEGIN SELECT RAISE(ABORT,'immutable memory custody'); END;"))?;
        }
        fence_rowid(db, table)?;
        // REPLACE bypasses DELETE triggers with recursive_triggers off.
        db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_i BEFORE INSERT ON {table} WHEN EXISTS(SELECT 1 FROM {table} WHERE {key}) BEGIN SELECT RAISE(ABORT,'immutable memory custody'); END;"))?;
    }
    replay_capsules::initialize(db)?;
    actor_session::initialize(db)?;
    // Conservative domain-wide invalidation fence. Existing immutable custody
    // triggers still apply. Cover direct Store APIs, supplied operator writers,
    // independent connections, and SQLite REPLACE/UPSERT aliases alike. A
    // successful invalidator may not precede actual last-owner retirement.
    // Successful normal runtime progress and monotone dependency extension are
    // NOT retirement claims; their own per-poll union checks remain mandatory.
    for table in [
        "scoped_memory_sources",
        "scoped_memory_fences",
        "scoped_memory_grants",
        "scoped_memory_aborted_v1",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_publication_{event}
                 BEFORE {event} ON {table}
                 WHEN EXISTS(SELECT 1 FROM proto_publications WHERE active=1)
                 BEGIN SELECT RAISE(ABORT,'live publication requires drain'); END;"
            ))?;
        }
    }
    Ok(())
}
// Additive fence also upgrades existing databases without rewriting custody.
// SQLite REPLACE can delete an OLD row via its implicit rowid even when every
// named key differs, and DELETE triggers need not run. Names are internal only.
fn fence_rowid(db: &Connection, table: &str) -> Result<()> {
    db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {table}_rowid_i BEFORE INSERT ON {table} WHEN EXISTS(SELECT 1 FROM {table} WHERE rowid=NEW.rowid) BEGIN SELECT RAISE(ABORT,'immutable memory rowid'); END;"))?;
    Ok(())
}
// Required custody writes cannot acknowledge a trigger-suppressed mutation.
// Call only when the current transaction has established that ONE row is due;
// legitimate unchanged retries bypass the mutation instead.
fn require_one(affected: usize) -> Result<()> {
    if affected != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}
fn opaque(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
fn valid(rule: &str, s: &str) -> bool {
    coglet_proto::wire::encode(&json!(s)).is_ok_and(|b| {
        coglet_types_current::decode_profile(&b)
            .is_ok_and(|v| coglet_types_current::validate(rule, &v).is_ok())
    })
}
pub(crate) fn purpose(p: &Purpose) -> Result<()> {
    if matches!(p, Purpose::ProviderDisclosure { provider } if !opaque(provider)) {
        return Err(Error::Invalid);
    }
    Ok(())
}
impl SourceBinding {
    pub(crate) fn validate(&self) -> Result<()> {
        if !opaque(&self.source)
            || !opaque(&self.owner)
            || !opaque(&self.scope)
            || !valid("coglet-id", &self.target)
            || self.generation == 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
impl AccessGrant {
    pub(crate) fn validate(&self) -> Result<()> {
        self.source.validate()?;
        purpose(&self.purpose)?;
        if !valid("source-id", &self.actor) || self.generation == 0 {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn key(&self) -> Result<String> {
        Ok(serde_json::to_string(&json!([
            self.source,
            self.actor,
            self.purpose
        ]))?)
    }
}
fn encode<T: Serialize>(v: &T) -> Result<String> {
    Ok(serde_json::to_string(v)?)
}
fn decode<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    Ok(serde_json::from_str(s)?)
}
pub(crate) fn clock(tx: &Transaction<'_>, now: Option<u64>) -> Result<u64> {
    // Fence before ANY read even when invoked with a Deferred transaction.
    tx.execute("UPDATE scoped_memory_clock SET high=high WHERE 0", [])?;
    let now = now.ok_or(Error::Denied)?;
    let high: String =
        tx.query_row("SELECT high FROM scoped_memory_clock WHERE id=1", [], |r| {
            r.get(0)
        })?;
    let parsed = high.parse::<u64>().map_err(|_| Error::Denied)?;
    if parsed.to_string() != high || now < parsed {
        return Err(Error::Denied);
    }
    require_one(tx.execute(
        "UPDATE scoped_memory_clock SET high=?1 WHERE id=1",
        [now.to_string()],
    )?)?;
    Ok(now)
}
fn bound(tx: &Transaction<'_>, s: &SourceBinding) -> Result<()> {
    s.validate()?;
    let body: Option<String> = tx.query_row("SELECT body FROM scoped_memory_sources WHERE key=?1 AND NOT EXISTS(SELECT 1 FROM scoped_memory_fences WHERE key=?1)", [&s.source], |r| r.get(0)).optional()?;
    if body.as_deref() != Some(&encode(s)?) {
        return Err(Error::Denied);
    }
    Ok(())
}
/// Configuration effects MUST use the operator receipt's exact transaction.
pub(crate) fn bind_in(tx: &Transaction<'_>, s: &SourceBinding) -> Result<()> {
    s.validate()?;
    let body = encode(s)?;
    let old: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_sources WHERE key=?1",
            [&s.source],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = old {
        return if old == body {
            bound(tx, s)
        } else {
            Err(Error::Denied)
        };
    }
    require_one(tx.execute(
        "INSERT INTO scoped_memory_sources VALUES(?1,?2,?3)",
        params![s.source, body, s.generation.to_string()],
    )?)?;
    audit(
        tx,
        json!({"method":"memory.source.bind","source":s.source,"target":s.target,"outcome":"bound"}),
    )
}
pub(crate) fn grant_in(
    tx: &Transaction<'_>,
    g: &AccessGrant,
    revoke: bool,
    now: Option<u64>,
) -> Result<()> {
    g.validate()?;
    let now = clock(tx, now)?;
    bound(tx, &g.source)?;
    if (!revoke && g.expires_unix_s <= now) || (revoke && g.expires_unix_s != 0) {
        return Err(Error::Denied);
    }
    let key = g.key()?;
    let body = encode(g)?;
    let old: Option<(String, String)> = tx
        .query_row(
            "SELECT generation,body FROM scoped_memory_grants WHERE key=?1",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((generation, previous)) = old {
        let n = generation.parse::<u64>().map_err(|_| Error::Denied)?;
        if n.to_string() != generation {
            return Err(Error::Denied);
        }
        if previous == body {
            return Ok(());
        }
        if g.generation <= n {
            return Err(Error::Denied);
        }
    }
    require_one(tx.execute(
        "INSERT INTO scoped_memory_grant_history VALUES(?1,?2,?3)",
        params![key, g.generation.to_string(), body],
    )?)?;
    require_one(tx.execute("INSERT INTO scoped_memory_grants VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET generation=excluded.generation,body=excluded.body",params![key,g.generation.to_string(),body])?)?;
    audit(
        tx,
        json!({"method":if revoke {"memory.grant.revoke"} else {"memory.grant.provision"},"source":g.source.source,"target":g.source.target,"generation":g.generation,"outcome":"retained"}),
    )
}
fn dependencies(tx: &Transaction<'_>, target: &str) -> Result<Vec<SourceBinding>> {
    let mut q =
        tx.prepare("SELECT body FROM scoped_memory_dependencies WHERE target=?1 ORDER BY key")?;
    q.query_map([target], |r| r.get::<_, String>(0))?
        .map(|r| decode(&r?))
        .collect()
}
fn observe(
    tx: &Transaction<'_>,
    w: &Witness,
    p: &Purpose,
    now: Option<u64>,
    additions: &[SourceBinding],
) -> Result<Observation> {
    // Read/query/provider paths can never be satisfied by a Write grant.
    if *p == Purpose::Write {
        return Err(Error::Denied);
    }
    observe_as(tx, w, p, now, additions)
}
fn observe_as(
    tx: &Transaction<'_>,
    w: &Witness,
    p: &Purpose,
    now: Option<u64>,
    additions: &[SourceBinding],
) -> Result<Observation> {
    let now = clock(tx, now)?;
    purpose(p)?;
    Authority::authorize_runtime_in(
        tx,
        w.hub,
        w.device,
        &w.target,
        &w.scope,
        &w.grant,
        w.delegation_generation,
        Some(now),
    )?;
    let mut union = dependencies(tx, &w.target)?;
    for s in additions {
        if !union.contains(s) {
            union.push(s.clone());
        }
    }
    union.sort_by_key(|s| s.source.clone());
    if union.is_empty() || union.len() > 4096 {
        return Err(Error::Denied);
    }
    let mut grants = Vec::with_capacity(union.len());
    for s in &union {
        if s.target != w.target {
            return Err(Error::Denied);
        }
        bound(tx, s)?;
        let lookup = encode(&json!([s, w.scope.actor, p]))?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT generation,body FROM scoped_memory_grants WHERE key=?1",
                [&lookup],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (generation, body) = row.ok_or(Error::Denied)?;
        let g: AccessGrant = decode(&body)?;
        g.validate()?;
        if g.key()? != lookup || g.generation.to_string() != generation || now >= g.expires_unix_s {
            return Err(Error::Denied);
        }
        grants.push(g);
    }
    Ok(Observation {
        dependencies: union,
        grants,
    })
}
fn intent_body(w: &Witness, i: &Intent, o: &Observation) -> Result<String> {
    purpose(&i.purpose)?;
    if !valid("correlation-id", &i.id)
        || !valid("hub-hash", &i.command_digest)
        || !valid("hub-hash", &i.corpus_revision)
    {
        return Err(Error::Invalid);
    }
    let mut witness = json!({"hub":w.hub.to_string(),"device":w.device.to_string(),"target":w.target,"actor":w.scope.actor,"grant":w.grant,"delegation_generation":w.delegation_generation});
    if let Some(ticket) = &w.scope.ticket {
        witness["ticket"] = json!(ticket);
    }
    encode(&json!({"intent":i,"observation":o,"witness":witness}))
}
impl Store {
    /// Trusted-local administrator API. Remote actor grants never authorize this.
    pub fn memory_bind_source(&mut self, s: &SourceBinding) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        bind_in(&tx, s)?;
        tx.commit()?;
        Ok(())
    }
    /// Trusted-local administrator API; operator calls grant_in in its receipt transaction.
    pub fn memory_provision_grant(&mut self, g: &AccessGrant, now: Option<u64>) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        grant_in(&tx, g, false, now)?;
        tx.commit()?;
        Ok(())
    }
    pub fn memory_revoke_grant(
        &mut self,
        g: &AccessGrant,
        generation: u64,
        now: Option<u64>,
    ) -> Result<()> {
        let mut g = g.clone();
        g.generation = generation;
        g.expires_unix_s = 0;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        grant_in(&tx, &g, true, now)?;
        tx.commit()?;
        Ok(())
    }
    /// Irreversible source fence. Owner transfer/rebinding is not supported.
    pub fn memory_fence_source(&mut self, s: &SourceBinding) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        bound(&tx, s)?;
        require_one(tx.execute(
            "INSERT INTO scoped_memory_fences VALUES(?1,?2)",
            params![s.source, encode(s)?],
        )?)?;
        audit(
            &tx,
            json!({"method":"memory.source.fence","source":s.source,"outcome":"fenced"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Commit BEFORE installing any corresponding guest-readable bytes. Caller
    /// owns runtime/WAL custody; this metadata API cannot atomically install bytes.
    pub fn memory_append_dependencies(
        &mut self,
        w: &Witness,
        p: &Purpose,
        additions: &[SourceBinding],
        now: Option<u64>,
    ) -> Result<Observation> {
        if additions.len() > 4096 {
            return Err(Error::Full);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let o = observe(&tx, w, p, now, additions)?;
        let old = dependencies(&tx, &w.target)?;
        for s in &o.dependencies {
            if !old.contains(s) {
                require_one(tx.execute(
                    "INSERT INTO scoped_memory_dependencies VALUES(?1,?2,?3)",
                    params![w.target, s.source, encode(s)?],
                )?)?;
            }
        }
        audit(
            &tx,
            json!({"method":"memory.dependencies.append","target":w.target,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(o)
    }
    pub fn memory_admit(
        &mut self,
        w: &Witness,
        i: &Intent,
        now: Option<u64>,
    ) -> Result<Observation> {
        self.memory_intent_boundary(w, i, now, false)
    }
    /// Fresh synchronous publication observation. NOT permission to cache output,
    /// await, send, poll a transport, or call a provider later. Unsupported exports
    /// must remain disabled until an outer adapter preserves the live fence.
    pub fn memory_publication(
        &mut self,
        w: &Witness,
        i: &Intent,
        now: Option<u64>,
    ) -> Result<Observation> {
        self.memory_intent_boundary(w, i, now, true)
    }
    fn memory_intent_boundary(
        &mut self,
        w: &Witness,
        i: &Intent,
        now: Option<u64>,
        publication: bool,
    ) -> Result<Observation> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let o = observe(&tx, w, &i.purpose, now, &[])?;
        if now.is_none_or(|n| n >= i.deadline_unix_s) {
            return Err(Error::Denied);
        }
        let body = intent_body(w, i, &o)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
                params![w.target, i.id],
                |r| r.get(0),
            )
            .optional()?;
        match old {
            Some(old) if old != body => return Err(Error::Denied),
            None if publication => return Err(Error::Denied),
            None => {
                require_one(tx.execute(
                    "INSERT INTO scoped_memory_intents VALUES(?1,?2,?3)",
                    params![w.target, i.id, body],
                )?)?;
            }
            _ => {}
        }
        audit(
            &tx,
            json!({"method":if publication {"memory.publication.observe"} else {"memory.query.admit"},"target":w.target,"operation_id":i.id,"outcome":"authorized"}),
        )?;
        tx.commit()?;
        Ok(o)
    }
    /// Resolve exact candidates and materialize a bounded LOCAL result while the
    /// SQL writer fence is held. The trusted callback must not perform I/O, await,
    /// disclose bytes, or call Authority/Store. Fresh time and authority are checked
    /// again after it returns; audit failure drops the result. A returned result is
    /// still NOT a transport/provider lease: those adapters remain unwired.
    pub fn memory_materialize<T>(
        &mut self,
        w: &Witness,
        i: &Intent,
        candidates: &[Record],
        clock: impl Fn() -> Option<u64>,
        materialize: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        if candidates.len() > 256 {
            return Err(Error::Full);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let check = |now: Option<u64>| -> Result<Observation> {
            let o = observe(&tx, w, &i.purpose, now, &[])?;
            if now.is_none_or(|n| n >= i.deadline_unix_s) {
                return Err(Error::Denied);
            }
            let original: Option<String> = tx
                .query_row(
                    "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
                    params![w.target, i.id],
                    |r| r.get(0),
                )
                .optional()?;
            if original.as_deref() != Some(&intent_body(w, i, &o)?) {
                return Err(Error::Denied);
            }
            Ok(o)
        };
        let o = check(clock())?;
        for (index, r) in candidates.iter().enumerate() {
            if !o.dependencies.contains(&r.source)
                || candidates[..index].iter().any(|old| old.id == r.id)
            {
                return Err(Error::Denied);
            }
            let body: Option<String> = tx
                .query_row(
                    "SELECT body FROM scoped_memory_records WHERE target=?1 AND key=?2",
                    params![w.target, encode(&json!([r.id, r.revision]))?],
                    |row| row.get(0),
                )
                .optional()?;
            if body.as_deref() != Some(&encode(r)?) {
                return Err(Error::Denied);
            }
        }
        let result = materialize()?;
        check(clock())?;
        audit(
            &tx,
            json!({"method":"memory.publication.materialize","target":w.target,"operation_id":i.id,"outcome":"authorized"}),
        )?;
        tx.commit()?;
        Ok(result)
    }
    /// Trusted-local administrator write admission (the outer runner requires its
    /// non-serializable local capability; Store additionally requires exact current
    /// Authority, the exact provisioned source binding and a current actor grant).
    /// Commits the record metadata and dependency union BEFORE any guest-readable
    /// write bytes exist, and only while the target has no runtime custody. Original
    /// operation ID is immutable: identical retry re-authorizes without new rows;
    /// any changed field, actor or witness is refused.
    pub fn memory_write_admit(
        &mut self,
        w: &Witness,
        write: &LocalWrite,
        now: Option<u64>,
    ) -> Result<Observation> {
        let r = &write.record;
        if !valid("correlation-id", &write.id)
            || !opaque(&r.id)
            || r.revision == 0
            || !valid("hub-hash", &r.text_digest)
            || write.expected_revision == Some(0)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Exact provisioned binding + current grant for this actor/target.
        let o = observe(
            &tx,
            w,
            &Purpose::Query,
            now,
            std::slice::from_ref(&r.source),
        )?;
        let mut witness = json!({"hub":w.hub.to_string(),"device":w.device.to_string(),"target":w.target,"actor":w.scope.actor,"grant":w.grant,"delegation_generation":w.delegation_generation});
        if let Some(ticket) = &w.scope.ticket {
            witness["ticket"] = json!(ticket);
        }
        let body = encode(&json!({"write":write,"witness":witness}))?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_writes WHERE target=?1 AND key=?2",
                params![w.target, write.id],
                |row| row.get(0),
            )
            .optional()?;
        match old {
            Some(old) if old != body => return Err(Error::Denied),
            Some(_) => {
                audit(
                    &tx,
                    json!({"method":"memory.write.admit","target":w.target,"operation_id":write.id,"outcome":"retained"}),
                )?;
                tx.commit()?;
                return Ok(o);
            }
            None => {}
        }
        // Writes are installed with the initial runtime bytes only.
        let custody: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_memory_runtime WHERE target=?1)",
            [&w.target],
            |row| row.get(0),
        )?;
        if custody {
            return Err(Error::Denied);
        }
        // Provenance is immutable per record ID (imported records included).
        let binding: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_record_bindings WHERE target=?1 AND key=?2",
                params![w.target, r.id],
                |row| row.get(0),
            )
            .optional()?;
        let source = encode(&r.source)?;
        if binding.as_ref().is_some_and(|b| *b != source) {
            return Err(Error::Denied);
        }
        let mut latest: Option<u64> = None;
        {
            let mut q = tx.prepare("SELECT body FROM scoped_memory_records WHERE target=?1")?;
            for row in q.query_map([&w.target], |row| row.get::<_, String>(0))? {
                let old: Record = decode(&row?)?;
                if old.id == r.id {
                    latest = Some(latest.map_or(old.revision, |l| l.max(old.revision)));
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
        let old = dependencies(&tx, &w.target)?;
        if !old.contains(&r.source) {
            require_one(tx.execute(
                "INSERT INTO scoped_memory_dependencies VALUES(?1,?2,?3)",
                params![w.target, r.source.source, source],
            )?)?;
        }
        require_one(tx.execute(
            "INSERT INTO scoped_memory_writes VALUES(?1,?2,?3)",
            params![w.target, write.id, body],
        )?)?;
        audit(
            &tx,
            json!({"method":"memory.write.admit","target":w.target,"operation_id":write.id,"outcome":"admitted"}),
        )?;
        tx.commit()?;
        Ok(o)
    }
    /// Immutable imported record metadata only; no text is stored or disclosed.
    /// Local writes use `memory_write_admit`.
    pub fn memory_retain_record(
        &mut self,
        w: &Witness,
        p: &Purpose,
        r: &Record,
        now: Option<u64>,
    ) -> Result<()> {
        if !opaque(&r.id) || r.revision == 0 || !valid("hub-hash", &r.text_digest) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let o = observe(&tx, w, p, now, &[])?;
        if !o.dependencies.contains(&r.source) {
            return Err(Error::Denied);
        }
        let key = encode(&json!([r.id, r.revision]))?;
        let original: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_record_bindings WHERE target=?1 AND key=?2",
                params![w.target, r.id],
                |row| row.get(0),
            )
            .optional()?;
        let source = encode(&r.source)?;
        match original {
            Some(original) if original != source => return Err(Error::Denied),
            None => {
                require_one(tx.execute(
                    "INSERT INTO scoped_memory_record_bindings VALUES(?1,?2,?3)",
                    params![w.target, r.id, source],
                )?)?;
            }
            _ => {}
        }
        let body = encode(r)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM scoped_memory_records WHERE target=?1 AND key=?2",
                params![w.target, key],
                |row| row.get(0),
            )
            .optional()?;
        match old {
            Some(old) if old != body => return Err(Error::Denied),
            None => {
                require_one(tx.execute(
                    "INSERT INTO scoped_memory_records VALUES(?1,?2,?3)",
                    params![w.target, key, body],
                )?)?;
            }
            _ => {}
        }
        audit(
            &tx,
            json!({"method":"memory.record.retain","target":w.target,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
}
