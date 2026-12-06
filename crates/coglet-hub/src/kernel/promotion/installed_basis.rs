//! Trusted embedding bridge. No new wire endpoint or installed-R3 qualification.
use super::{admission::PromotionCaller, registration};
use crate::{Error, Result, Store, build::StagedCodeSnapshot};
use coglet_proto::wire;
use coglet_runtime::InstalledPatchBasis;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

const MAX_SNAPSHOT: usize = 1024 * 1024;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_installed_bases_v1(
        operation_id TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL, device TEXT NOT NULL,
        generation TEXT NOT NULL, floor TEXT NOT NULL,
        metadata BLOB NOT NULL CHECK(length(metadata) BETWEEN 1 AND 65536),
        snapshot BLOB NOT NULL CHECK(length(snapshot) BETWEEN 1 AND 1048576)
    ) WITHOUT ROWID;
    CREATE TRIGGER IF NOT EXISTS promotion_installed_bases_no_replace BEFORE INSERT ON promotion_installed_bases_v1
        WHEN EXISTS(SELECT 1 FROM promotion_installed_bases_v1 WHERE operation_id=NEW.operation_id)
        BEGIN SELECT RAISE(ABORT,'retained installed basis'); END;
    CREATE TRIGGER IF NOT EXISTS promotion_installed_bases_no_update BEFORE UPDATE ON promotion_installed_bases_v1
        BEGIN SELECT RAISE(ABORT,'immutable installed basis'); END;
    CREATE TRIGGER IF NOT EXISTS promotion_installed_bases_no_delete BEFORE DELETE ON promotion_installed_bases_v1
        BEGIN SELECT RAISE(ABORT,'retained installed basis'); END;")?;
    Ok(())
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Denied) }
}

/// Validate current sole-Store authority and either the exact adopted initial
/// installation or complete stable activation custody. Applied-but-not-stable
/// subsequent activations refuse. Called in BOTH reservation and admission writers.
pub(super) fn check(
    tx: &Transaction<'_>,
    hub: iroh::EndpointId,
    caller: &PromotionCaller,
    request: &Value,
    basis: &InstalledPatchBasis,
    now: u64,
) -> Result<()> {
    let target = request["coglet"].as_str().ok_or(Error::Invalid)?;
    let r = registration::load(tx, target)?;
    registration::check(tx, hub, &r, now)?;
    require(
        request["op"] == "promote"
            && basis.router() == hub.to_string()
            && basis.device() == r.device
            && basis.target() == target
            && basis.applied()["target"] == target
            && basis.applied()["router"] == hub.to_string()
            && basis.applied()["generation"].as_u64() == Some(basis.applied_generation())
            && basis.applied()["commit"] == basis.tree()
            && basis.grant_generation() == r.grant_generation
            && Some(basis.delegation_generation())
                == r.delegation["statement"]["generation"].as_u64()
            && basis.reader().actor == caller.actor
            && basis.reader().ticket.as_deref()
                == caller.ticket.as_ref().map(|t| t.ticket_id.as_str()),
    )?;
    let (generation, tree, proposal, state): (String, Option<String>, Option<String>, String) = tx
        .query_row(
            "SELECT generation,live_commit,proposal,state FROM promotion_state WHERE target=?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    require(
        generation == basis.applied_generation().to_string()
            && request["expected_generation"].as_u64() == Some(basis.applied_generation())
            && tree.as_deref() == Some(basis.tree())
            && state == "proposed"
            && proposal.as_deref() == request["proposal_id"].as_str(),
    )?;
    let initial: Option<(String, String, Vec<u8>)> = tx
        .query_row(
            "SELECT generation,tree,identity FROM promotion_initial_installations_v1
         WHERE target=?1 AND length(identity)<=65536",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let initial_matches = match initial {
        Some((g, tree, identity)) if g == generation && tree == basis.tree() => {
            wire::decode(&identity).map_err(|_| Error::Invalid)?["applied"] == *basis.applied()
        }
        _ => false,
    };
    if !initial_matches {
        #[cfg(unix)]
        stable_provenance(tx, basis.device(), basis.applied(), basis.files())?;
        #[cfg(not(unix))]
        return Err(Error::Denied);
    }
    let original: Vec<u8> = tx.query_row(
        "SELECT input FROM promotion_proposals WHERE id=?1 AND target=?2 AND state='proposed' AND length(input)<=65536",
        params![proposal,target], |r|r.get(0),
    ).optional()?.ok_or(Error::Denied)?;
    let original = wire::decode(&original).map_err(|_| Error::Invalid)?;
    require(
        original["base"] == basis.tree()
            && original["expected_generation"].as_u64() == Some(basis.applied_generation()),
    )
}

/// Bind the authority's ORIGINAL receiver witness to the actual opaque basis
/// supplied at reservation. All operations here are immutable and receiver-I/O-free.
pub(super) fn check_manifest(
    tx: &Transaction<'_>,
    authority: &dyn super::PromotionAuthority,
    request: &Value,
    basis: &InstalledPatchBasis,
) -> Result<()> {
    let (bytes, wasm, repo): (Vec<u8>, String, String) = tx.query_row(
        "SELECT p.input,p.wasm,r.repo FROM promotion_proposals p JOIN policy_registry r ON r.target=p.target
         WHERE p.id=?1 AND p.target=?2 AND p.state='proposed' AND length(p.input)<=65536",
        params![request["proposal_id"].as_str().ok_or(Error::Invalid)?, basis.target()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?.ok_or(Error::Denied)?;
    let original = wire::decode(&bytes).map_err(|_| Error::Invalid)?;
    let text = |key: &str| {
        original[key]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Invalid)
    };
    let binding = super::GateBinding {
        coglet: text("coglet")?,
        repo,
        candidate: text("candidate")?,
        base: Some(text("base")?),
        policy_revision: text("policy_revision")?,
        wasm_sha256: wasm,
    };
    let admission = authority.installed_manifest(&binding)?;
    require(
        admission.tree() == binding.candidate
            && admission.basis().target() == binding.coglet
            && binding.base.as_deref() == Some(admission.basis().tree())
            && admission.matches_observation(basis, admission.files()),
    )
}

/// Historical stable custody, not authority to dispatch the old operation. The
/// caller supplies only producer-owned applied evidence; the current reader is
/// checked separately and never substituted for the original actor/ticket.
#[cfg(unix)]
pub(super) fn stable_provenance(
    tx: &Transaction<'_>,
    device: &str,
    applied: &Value,
    files: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    stable_provenance_at(tx, device, applied, files, true)
}

/// Receipt reconciliation authenticates retained history, not the mutable latest
/// pointer. This does not grant permission for another code effect.
#[cfg(unix)]
pub(super) fn stable_provenance_at(
    tx: &Transaction<'_>,
    device: &str,
    applied: &Value,
    files: &std::collections::BTreeMap<String, String>,
    current: bool,
) -> Result<()> {
    use super::{dispatch::custody, dispatch_check};
    use coglet_proto::authority::patches::PatchOperation;
    use sha2::{Digest, Sha256};

    bounded_applied(applied)?;
    let text = |field: &str| applied[field].as_str().ok_or(Error::Denied);
    let target = text("target")?;
    let generation = applied["generation"].as_u64().ok_or(Error::Denied)?;
    let operation = applied["code"]["operation_id"]
        .as_str()
        .ok_or(Error::Denied)?;
    let scope = &applied["code"]["scope"];
    let binding = dispatch_check::CodeBinding {
        target,
        actor: scope["actor"].as_str().ok_or(Error::Denied)?,
        ticket: match scope.get("ticket") {
            None => None,
            Some(value) => Some(value.as_str().ok_or(Error::Denied)?),
        },
        commit: text("commit")?,
        executable_sha256: text("executable_sha256")?,
        router: text("router")?,
        generation,
    };
    // The latest pointer alone is mutable. Intersect immutable stable history,
    // original applied pins, original stable proposal and unpoisoned check guard.
    let (proposal, saved_files, pinned, bundle): (String, Vec<u8>, Vec<u8>, Vec<u8>) = tx.query_row(
        "SELECT s.proposal,s.files,p.applied,o.bundle
         FROM promotion_lkg_snapshots s
         JOIN promotion_probation_history h ON h.operation=s.operation AND h.token=s.health_token AND h.decision='stable'
         JOIN promotion_probation_pins p ON p.operation=s.operation
         JOIN promotion_probation_checks k ON k.operation=s.operation AND k.pending IS NULL AND k.poisoned=0
         JOIN promotion_proposals q ON q.id=s.proposal AND q.target=s.target AND q.state='stable'
         JOIN promotion_outbox o ON o.operation_id=s.operation AND o.proposal=s.proposal AND o.target=s.target AND o.generation=s.generation
         WHERE s.target=?1 AND s.generation=?2 AND s.commit_hash=?3 AND s.operation=?4
           AND length(s.files) BETWEEN 2 AND ?5 AND length(p.applied) BETWEEN 1 AND 65536
           AND length(o.bundle) BETWEEN 1 AND ?6
           AND (?7=0 OR EXISTS(SELECT 1 FROM promotion_lkg_current c WHERE c.target=s.target AND c.generation=s.generation))",
        params![target, generation.to_string(), binding.commit, operation,
            dispatch_check::MAX_BASE_JSON as i64, wire::MAX_FRAME as i64, current],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).optional()?.ok_or(Error::Denied)?;
    let pinned: Value = serde_json::from_slice(&pinned)?;
    require(pinned["result"] == *applied)?;
    let identity = dispatch_check::historical_binding(
        tx,
        operation,
        &binding,
        device.parse().map_err(|_| Error::Invalid)?,
    )?;
    require(identity.proposal == proposal)?;
    let full = dispatch_check::encode_base(files)?;
    require(
        saved_files == full && dispatch_check::historical_code(tx, operation, &binding)? == full,
    )?;

    // Independently match original signed bytes, dispatch request and terminal
    // receipt. An accepted or merely applied patch without stable health cannot
    // enter through this branch. No current eligibility of the old ticket is used.
    require(wire::encode(&applied["code"]["patch"]).map_err(|_| Error::Invalid)? == bundle)?;
    let attempt = custody::attempt(tx, operation)?.ok_or(Error::Denied)?;
    let request = attempt.request()?;
    let digest = hex::encode(Sha256::digest(&bundle));
    attempt.matches(&request, &digest)?;
    let mut original_scope = request["context"].clone();
    original_scope["method"] = json!("manage.patch");
    let original = PatchOperation::new(
        binding.router.parse().map_err(|_| Error::Invalid)?,
        &request,
    )
    .map_err(|_| Error::Denied)?;
    let terminal = custody::terminal(tx, operation)?.ok_or(Error::Denied)?;
    require(
        request["method"] == "manage.patch"
            && request["target"] == target
            && request["correlation_id"] == operation
            && request["params"]["size"].as_u64() == Some(bundle.len() as u64)
            && request["params"]["sha256"] == digest
            && original_scope == *scope
            && applied["code"]["intent"] == original.intent()
            && applied["boundary"]["kind"] == "code"
            && applied["boundary"]["operation_id"] == operation
            && terminal["result"]["state"] == "applied"
            && terminal["result"] == applied["receipt"],
    )
}

/// Bound before cloning/encoding. A receiver snapshot can be much larger than a
/// local policy frame; this bridge refuses instead of enlarging that contract.
pub(super) fn encode(basis: &InstalledPatchBasis) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut size = 0usize;
    if basis.files().len() > 4096 {
        return Err(Error::Full);
    }
    for (path, bytes) in basis.files() {
        size = size
            .checked_add(path.len())
            .and_then(|n| n.checked_add(bytes.len()))
            .ok_or(Error::Full)?;
        if size > MAX_SNAPSHOT {
            return Err(Error::Full);
        }
    }
    let snapshot = StagedCodeSnapshot {
        files: basis.files().clone(),
        tree: basis.tree().into(),
        generation_high_water: basis.generation_floor(),
    };
    snapshot.validate()?;
    let snapshot = serde_json::to_vec(&snapshot)?;
    // Historical initial provenance may be much larger than the current code.
    // Bound traversal before json! can clone it or CBOR can allocate its output.
    bounded_applied(basis.applied())?;
    let metadata = wire::encode(&json!({"domain":"coglet/installed-promotion-basis/v1",
        "router":basis.router(),"reader":{"actor":basis.reader().actor,"ticket":basis.reader().ticket},"grant_generation":basis.grant_generation(),
        "delegation_generation":basis.delegation_generation(),"applied":basis.applied()}))
    .map_err(|_| Error::Full)?;
    if metadata.len() > 65536 || snapshot.len() > MAX_SNAPSHOT {
        return Err(Error::Full);
    }
    Ok((metadata, snapshot))
}

fn bounded_applied(applied: &Value) -> Result<()> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= 65536)
                .ok_or_else(|| std::io::Error::other("installed provenance too large"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counter(0), applied).map_err(|_| Error::Full)
}

pub(super) fn retain(
    tx: &Transaction<'_>,
    operation: &str,
    generation: u64,
    basis: &InstalledPatchBasis,
) -> Result<()> {
    let (metadata, snapshot) = encode(basis)?;
    if tx.execute(
        "INSERT INTO promotion_installed_bases_v1 VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            operation,
            basis.target(),
            basis.device(),
            generation.to_string(),
            basis.generation_floor().to_string(),
            metadata,
            snapshot
        ],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn check_ticket_contexts(db: &Connection, intent: &Value) -> Result<()> {
    for field in ["proposal_context", "promote_context"] {
        let caller: PromotionCaller = serde_json::from_value(intent[field].clone())?;
        if let Some(ticket) = caller.ticket {
            let ended: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",
                params![caller.actor, ticket.ticket_id],
                |r| r.get(0),
            )?;
            require(!ended)?;
        }
    }
    Ok(())
}

/// Immutable retained builder input. Historical custody only: not a lease,
/// signing claim, applied acceptance, or permission to reuse an operation ID.
#[derive(Debug)]
pub struct InstalledPromotionSnapshot {
    pub(crate) target: String,
    pub(crate) device: String,
    pub(crate) operation_id: String,
    pub(crate) generation: u64,
    pub(crate) router: String,
    pub(crate) delegation_generation: u64,
    pub(crate) grant_generation: u64,
    pub(crate) snapshot: StagedCodeSnapshot,
}
impl InstalledPromotionSnapshot {
    /// Exact immutable receiver metadata retained at reservation, not a fresh
    /// receiver read or a lease. Safe inside the builder's Store transaction.
    #[cfg(feature = "optimizer-operator")]
    pub(crate) fn check_manifest_binding(
        &self,
        db: &Connection,
        admission: &coglet_runtime::InstalledManifestAdmission,
    ) -> Result<()> {
        let basis = admission.basis();
        let (metadata, snapshot) = encode(basis)?;
        let same: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM promotion_installed_bases_v1 WHERE operation_id=?1
                AND target=?2 AND device=?3 AND generation=?4 AND floor=?5 AND metadata=?6 AND snapshot=?7)",
            params![self.operation_id,basis.target(),basis.device(),self.generation.to_string(),
                basis.generation_floor().to_string(),metadata,snapshot], |r| r.get(0),
        )?;
        require(same)
    }
    pub(crate) fn check_builder(
        &self,
        tx: &Transaction<'_>,
        hub: iroh::EndpointId,
        now: u64,
    ) -> Result<()> {
        let r = registration::load(tx, &self.target)?;
        registration::check(tx, hub, &r, now)?;
        require(
            self.router == hub.to_string()
                && self.device == r.device
                && self.grant_generation == r.grant_generation
                && Some(self.delegation_generation)
                    == r.delegation["statement"]["generation"].as_u64(),
        )?;
        let eligible: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM promotion_state s
             JOIN promotion_unsigned_intents_v1 i ON i.target=s.target AND i.generation=s.generation AND i.proposal=s.proposal
             JOIN promotion_dispatch_signing_v1 c ON c.operation_id=i.operation_id
             WHERE s.target=?1 AND s.state='activating' AND i.operation_id=?2 AND i.generation=?3)",
            params![self.target,self.operation_id,self.generation.to_string()],|r|r.get(0),
        )?;
        require(eligible)?;
        let bytes: Vec<u8> = tx.query_row(
            "SELECT intent FROM promotion_unsigned_intents_v1 WHERE operation_id=?1 AND length(intent)<=65536",
            [&self.operation_id], |r| r.get(0),
        )?;
        let intent = wire::decode(&bytes).map_err(|_| Error::Invalid)?;
        check_ticket_contexts(tx, &intent)?;
        let (role,repo,revision,document): (String,String,String,Vec<u8>) = tx.query_row(
            "SELECT r.role,r.repo,c.revision,p.document FROM policy_registry r
             JOIN policy_current c ON c.target=r.target JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision
             WHERE r.target=?1 AND length(p.document)<=65536", [&self.target],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        )?;
        use sha2::{Digest, Sha256};
        require(
            intent["role"] == role
                && intent["binding"]["repo"] == repo
                && intent["binding"]["policy_revision"] == revision
                && intent["policy_sha256"] == hex::encode(Sha256::digest(&document)),
        )
    }

    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn snapshot(&self) -> &StagedCodeSnapshot {
        &self.snapshot
    }
}

impl Store {
    /// Load the exact bounded basis retained in the generation-burn transaction.
    /// Missing rows refuse: never reconstruct from staging or caller JSON.
    pub fn installed_promotion_snapshot(
        &self,
        operation: &str,
    ) -> Result<InstalledPromotionSnapshot> {
        let (target,device,generation,floor,metadata,snapshot): (String,String,String,String,Vec<u8>,Vec<u8>) = self.db.query_row(
            "SELECT b.target,b.device,b.generation,b.floor,b.metadata,b.snapshot
             FROM promotion_installed_bases_v1 b JOIN promotion_signing_reservations r ON r.operation_id=b.operation_id
             WHERE b.operation_id=?1 AND b.target=r.target AND b.generation=r.generation
             AND length(b.metadata)<=65536 AND length(b.snapshot)<=1048576", [operation],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
        ).optional()?.ok_or(Error::Denied)?;
        let metadata = wire::decode(&metadata).map_err(|_| Error::Invalid)?;
        require(metadata["domain"] == "coglet/installed-promotion-basis/v1")?;
        let snapshot: StagedCodeSnapshot = serde_json::from_slice(&snapshot)?;
        snapshot.validate()?;
        let generation: u64 = generation.parse().map_err(|_| Error::Invalid)?;
        require(
            floor == snapshot.generation_high_water.to_string()
                && generation > snapshot.generation_high_water,
        )?;
        Ok(InstalledPromotionSnapshot {
            target,
            device,
            operation_id: operation.into(),
            generation,
            router: metadata["router"].as_str().ok_or(Error::Invalid)?.into(),
            grant_generation: metadata["grant_generation"]
                .as_u64()
                .ok_or(Error::Invalid)?,
            delegation_generation: metadata["delegation_generation"]
                .as_u64()
                .ok_or(Error::Invalid)?,
            snapshot,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builder_checks_both_original_ticket_tombstones_in_the_current_writer() {
        // Selected-scope SQL component control, not a held-native-receiver race.
        for field in ["proposal_context", "promote_context"] {
            let mut db = Connection::open_in_memory().unwrap();
            db.execute_batch(
                "CREATE TABLE ended_tickets(actor TEXT,ticket TEXT,PRIMARY KEY(actor,ticket))",
            )
            .unwrap();
            let intent = json!({
                "proposal_context":{"actor":"hub:proposal","ticket":{"ticket_id":"p","revision":1,"evidence_ref":"fixture:p"}},
                "promote_context":{"actor":"hub:promoter","ticket":{"ticket_id":"q","revision":1,"evidence_ref":"fixture:q"}}
            });
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            check_ticket_contexts(&tx, &intent).unwrap();
            tx.execute(
                "INSERT INTO ended_tickets VALUES('foreign',?1)",
                [intent[field]["ticket"]["ticket_id"].as_str().unwrap()],
            )
            .unwrap();
            check_ticket_contexts(&tx, &intent).unwrap();
            tx.execute(
                "INSERT INTO ended_tickets VALUES(?1,?2)",
                params![
                    intent[field]["actor"].as_str().unwrap(),
                    intent[field]["ticket"]["ticket_id"].as_str().unwrap()
                ],
            )
            .unwrap();
            assert!(matches!(
                check_ticket_contexts(&tx, &intent),
                Err(Error::Denied)
            ));
        }
    }

    #[test]
    fn installed_historical_provenance_has_a_preclone_serialization_bound() {
        assert!(bounded_applied(&json!("x".repeat(65534))).is_ok());
        assert!(matches!(
            bounded_applied(&json!("x".repeat(65535))),
            Err(Error::Full)
        ));
        assert!(matches!(
            bounded_applied(&json!("\\".repeat(32768))),
            Err(Error::Full)
        ));
    }
}
