//! Durable inherited ORIGINAL source union; never a result or native receipt.
//! No readable bytes, guest/provider call or parent success is produced here.
use super::*;
use memory::{Observation, Purpose, RuntimePin};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    parent: WitnessPin,
    source: WitnessPin,
    destination: WitnessPin,
    request: Value,
    intent: Intent,
    operation: String,
    pin: RuntimePin,
    inherited: Observation,
    destination_query: Observation,
    destination_provider: Observation,
}

/// Move-only retained ORIGINAL memory runtime plus durable receiver provenance.
/// This is NOT a native fast-loop command/runtime/provider-result receipt. There
/// is no byte getter, execution API, loader or reconstruction from saved metadata.
/// The future native input owner must retain this custody, durably bind its own
/// exact original command and check it in the SAME writer at every real read,
/// preparation, poll and result publication. Raw/public entry points refuse the
/// destination until that separate composition exists.
/// ```compile_fail
/// use coglet_hub::work_router::MemoryChildDisclosure;
/// fn forge() { let _ = MemoryChildDisclosure::<()> {}; }
/// ```
pub struct MemoryChildDisclosure<K> {
    // Source service is destroyed before its continuous root custody internally.
    source: MemoryChildRuntime<K>,
    body: String,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_memory_child_disclosures_v1(
        request TEXT PRIMARY KEY NOT NULL REFERENCES work_memory_children_v1(request),
        target TEXT NOT NULL,operation TEXT NOT NULL,
        body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 1048576),
        UNIQUE(target,operation)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_disclosures_u BEFORE UPDATE ON work_memory_child_disclosures_v1 BEGIN SELECT RAISE(ABORT,'immutable inherited union'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_disclosures_d BEFORE DELETE ON work_memory_child_disclosures_v1 BEGIN SELECT RAISE(ABORT,'immutable inherited union'); END;
        CREATE TRIGGER IF NOT EXISTS work_memory_child_disclosures_i BEFORE INSERT ON work_memory_child_disclosures_v1 WHEN EXISTS(SELECT 1 FROM work_memory_child_disclosures_v1 WHERE request=NEW.request OR (target=NEW.target AND operation=NEW.operation)) BEGIN SELECT RAISE(ABORT,'immutable inherited union'); END;")?;
    Ok(())
}

fn shape(
    parent: &Witness,
    source: &Witness,
    dest: &Witness,
    request: &Value,
    intent: &Intent,
) -> Result<()> {
    identities(parent, source)?;
    identities(parent, dest)?;
    if source.target == dest.target
        || request["kind"] != "ask"
        || request["request"] == intent.id
        || !matches!(intent.purpose, Purpose::ProviderDisclosure { .. })
    {
        return Err(Error::Denied);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn observations(
    tx: &Transaction<'_>,
    source: &Witness,
    dest: &Witness,
    intent: &Intent,
    now: Option<u64>,
) -> Result<(Observation, Observation, Observation)> {
    if now.ok_or(Error::Denied)? >= intent.deadline_unix_s {
        return Err(Error::Denied);
    }
    // Keep ORIGINAL source target/scope/owner/generation byte-for-byte. Source
    // ProviderDisclosure is independent of its Query grant; destination gets NO
    // transitive grant and independently authorizes its own full union twice.
    let inherited = memory::observe(tx, source, &intent.purpose, now, &[])?;
    let query = memory::observe(tx, dest, &Purpose::Query, now, &[])?;
    let provider = memory::observe(tx, dest, &intent.purpose, now, &[])?;
    memory::intent_body(dest, intent, &provider)?; // exact shape, not admission
    Ok((inherited, query, provider))
}

pub(super) fn refuse_destination(tx: &Transaction<'_>, target: &str) -> Result<()> {
    let owned: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_memory_child_disclosures_v1 WHERE target=?1)",
        [target],
        |r| r.get(0),
    )?;
    if owned { Err(Error::Denied) } else { Ok(()) }
}

impl<K> MemoryChildDisclosure<K> {
    /// Original source metadata only, not fresh authority or destination evidence.
    pub fn original_operation(&self) -> &str {
        self.source.original_operation()
    }
    pub fn original_pin(&self) -> &RuntimePin {
        self.source.original_pin()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn authorize_in(
        &mut self,
        tx: &Transaction<'_>,
        parent: &Witness,
        source: &Witness,
        dest: &Witness,
        request: &Value,
        intent: &Intent,
        authority: bool,
        clock: &dyn Fn() -> MemoryChildClock,
    ) -> Result<()> {
        shape(parent, source, dest, request, intent)?;
        let latest = std::cell::Cell::new(MemoryChildClock::default());
        let sample = || {
            let now = clock();
            latest.set(now);
            now
        };
        self.source
            .authorize_in(tx, parent, source, request, authority, &sample)?;
        let stored: Option<String> = tx.query_row(
            "SELECT body FROM work_memory_child_disclosures_v1 WHERE request=?1 AND target=?2 AND operation=?3 AND length(CAST(body AS BLOB))<=?4",
            params![field(request,"request")?,dest.target,intent.id,MAX_BINDING_BYTES as i64], |r| r.get(0),
        ).optional()?;
        if stored.as_deref() != Some(&self.body) {
            return Err(Error::Denied);
        }
        let b: Binding = serde_json::from_str(&self.body)?;
        let (inherited, query, provider) = observations(tx, source, dest, intent, sample().unix_s)?;
        if b.parent != WitnessPin::of(parent)
            || b.source != WitnessPin::of(source)
            || b.destination != WitnessPin::of(dest)
            || b.request != *request
            || b.intent != *intent
            || b.operation != self.source.original_operation()
            || b.pin != *self.source.original_pin()
            || b.inherited != inherited
            || b.destination_query != query
            || b.destination_provider != provider
        {
            return Err(Error::Denied);
        }
        // No returned check is a lease. Reobserve the actual held source service
        // and reauthorize both original authorities/clocks AFTER union checks.
        self.source
            .authorize_in(tx, parent, source, request, authority, &sample)?;
        // This is the exact final FULL sample already checked by the source
        // receipt after actual trace observation. Never take another sample and
        // silently discard its parent/source logical deadline components.
        let (inherited, query, provider) =
            observations(tx, source, dest, intent, latest.get().unix_s)?;
        if b.inherited != inherited
            || b.destination_query != query
            || b.destination_provider != provider
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

impl Store {
    /// Retain full unchanged source provenance BEFORE any future readable sibling
    /// input. No result bytes are selected, copied to the receiver, exposed or
    /// made guest-readable; original source trace observation stays inside its
    /// current-authority check. No native intent is admitted. Grant provisioning
    /// is separate and must already exist. Failure consumes/destroys the supplied
    /// live source owner,
    /// never grants retry/adoption of either original operation.
    #[allow(clippy::too_many_arguments)]
    pub fn work_child_memory_disclosure<K>(
        &mut self,
        mut owner: MemoryChildRuntime<K>,
        parent: &Witness,
        source: &Witness,
        dest: &Witness,
        request: &Value,
        intent: &Intent,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<MemoryChildDisclosure<K>> {
        shape(parent, source, dest, request, intent)?;
        if intent.id == owner.original_operation() {
            return Err(Error::Denied);
        }
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner.authorize_in(&tx, parent, source, request, authority, &clock)?;
        // Never adopt an existing destination operation or a memory-role target.
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_memory_intents WHERE target=?1 AND key=?2) OR EXISTS(SELECT 1 FROM work_memory_children_v1 WHERE target=?1)",
            params![dest.target,intent.id], |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Denied);
        }
        let (inherited, destination_query, destination_provider) =
            observations(&tx, source, dest, intent, clock().unix_s)?;
        let body = serde_json::to_string(&Binding {
            parent: WitnessPin::of(parent),
            source: WitnessPin::of(source),
            destination: WitnessPin::of(dest),
            request: request.clone(),
            intent: intent.clone(),
            operation: owner.original_operation().into(),
            pin: owner.original_pin().clone(),
            inherited,
            destination_query,
            destination_provider,
        })?;
        if body.len() > MAX_BINDING_BYTES {
            return Err(Error::Full);
        }
        let (count,bytes): (i64,i64) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(length(CAST(body AS BLOB))),0) FROM work_memory_child_disclosures_v1", [], |r| Ok((r.get(0)?,r.get(1)?)),
        )?;
        if count >= MAX_ITEMS || bytes < 0 || bytes > MAX_METADATA_BYTES - body.len() as i64 {
            return Err(Error::Full);
        }
        one(tx.execute(
            "INSERT INTO work_memory_child_disclosures_v1 VALUES(?1,?2,?3,?4)",
            params![field(request, "request")?, dest.target, intent.id, body],
        )?)?;
        audit(
            &tx,
            json!({"method":"work.child.memory.disclosure","request":field(request,"request")?,"target":dest.target,"operation_id":intent.id,"outcome":"provenance-only"}),
        )?;
        let mut custody = MemoryChildDisclosure {
            source: owner,
            body,
        };
        custody.authorize_in(
            &tx, parent, source, dest, request, intent, authority, &clock,
        )?;
        tx.commit()?;
        Ok(custody)
    }

    /// No-output trusted-local custody check; future combined provider/native
    /// owners must instead use authorize_in under their SAME supplied writer.
    #[allow(clippy::too_many_arguments)]
    pub fn work_child_memory_disclosure_check<K>(
        &mut self,
        custody: &mut MemoryChildDisclosure<K>,
        parent: &Witness,
        source: &Witness,
        dest: &Witness,
        request: &Value,
        intent: &Intent,
        authority: bool,
        clock: impl Fn() -> MemoryChildClock,
    ) -> Result<()> {
        let clock = monotonic(clock);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        custody.authorize_in(
            &tx, parent, source, dest, request, intent, authority, &clock,
        )?;
        tx.commit()?;
        Ok(())
    }
}
