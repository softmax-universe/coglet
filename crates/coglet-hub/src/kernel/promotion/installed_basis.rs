//! Trusted embedding bridge. No new wire endpoint or installed-R3 qualification.
use super::{admission::PromotionCaller, registration};
use crate::{Error, Result, Store, build::StagedCodeSnapshot};
use coglet_proto::wire;
use coglet_runtime::InstalledPatchBasis;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

const MAX_SNAPSHOT: usize = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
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

/// Validate against current sole-Store authority and the exact original adopted
/// installation. Subsequent activations need their own provenance bridge and
/// deliberately refuse here. Called in BOTH reservation and admission writers.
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
    let (initial_generation, initial_tree, identity): (String, String, Vec<u8>) = tx
        .query_row(
            "SELECT generation,tree,identity FROM promotion_initial_installations_v1
         WHERE target=?1 AND length(identity)<=65536",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let identity = wire::decode(&identity).map_err(|_| Error::Invalid)?;
    require(
        initial_generation == generation
            && initial_tree == basis.tree()
            && identity["applied"] == *basis.applied(),
    )?;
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
        require(eligible)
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
