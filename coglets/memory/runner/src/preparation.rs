//! Integrity-only, bounded prepared-plan custody. This codec performs no Store
//! observation or I/O and grants no permission to read, execute, retry or export.
//! Load bytes only after a separate current full-union authorization fence.
use super::*;
use serde::{Deserialize, Serialize};

/// Same logical payload ceiling as ADR-0048 replay capsules (not an allocation
/// or physical SQLite size guarantee). Bytes use lowercase hex, never arrays.
pub const MAX_PREPARATION_BYTES: usize = 8 * 1024 * 1024;

/// Opaque integrity pins issued only by `Preparation::encode` of an already
/// valid actor QueryPlan. They are not effect or disclosure authority. There is
/// deliberately no serialized-pin restoration API yet: a future sole-Store
/// loader must establish trusted custody rather than accept caller hashes.
/// A pin cannot be reconstructed from caller-supplied serialized fields:
/// ```compile_fail
/// use coglet_memory_runner::preparation::PreparationPin;
/// let _pin: PreparationPin = serde_json::from_slice(b"{}").unwrap();
/// ```
/// Nor can its digest be replaced on a clone:
/// ```compile_fail
/// use coglet_memory_runner::preparation::PreparationPin;
/// fn forge(pin: &PreparationPin) { let mut p = pin.clone(); p.digest = "00".repeat(32); }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparationPin {
    digest: String,
    configuration: String,
    guest: String,
    target: String,
    epoch: u64,
    parent: Option<RuntimePin>,
    slot: String,
}
impl PreparationPin {
    /// Digest for comparison/storage, not a constructor or disclosure lease.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn configuration(&self) -> &str {
        &self.configuration
    }
    pub fn guest(&self) -> &str {
        &self.guest
    }
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn parent(&self) -> Option<&RuntimePin> {
        self.parent.as_ref()
    }
    /// Host-derived basename only; this API opens no directory or WAL.
    pub fn slot(&self) -> &str {
        &self.slot
    }
}

/// Private canonical bytes with deliberately redacted Debug, no Serialize and
/// no automatic persistence. The embedding must protect these like the Store.
pub struct Preparation {
    bytes: Vec<u8>,
    pin: PreparationPin,
}
impl std::fmt::Debug for Preparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Preparation(<private>)")
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteBody {
    id: String,
    record: IndexedRecord,
    expected_revision: Option<u64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    version: u64,
    slot: String,
    setup: Value,
    intent: Intent,
    records: Vec<IndexedRecord>,
    writes: Vec<WriteBody>,
    generations: Vec<u64>,
    dependencies: Vec<SourceBinding>,
    wasm: String,
    index: String,
    epoch: u64,
    parent: Option<RuntimePin>,
    inbox_base: u64,
    receipts: Vec<WriteReceipt>,
}

pub(crate) fn slot(target: &str, epoch: u64) -> String {
    format!("memory-{}-{epoch:04}.wal", digest(target.as_bytes()))
}
fn bounded(bytes: &[u8]) -> Result<()> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_PREPARATION_BYTES,
        "preparation bound"
    );
    Ok(())
}
#[cfg(test)]
mod payload_tests {
    use super::*;

    #[test]
    fn command_deduplicates_only_over_cap_and_keeps_complete_setup() {
        let small =
            json!({"version":1,"wasm":"00","setup":{"initial_files":{"/code/bin/step.wasm":"00"}}});
        assert_eq!(
            encode_command(small.clone()).unwrap(),
            serde_json::to_vec(&small).unwrap()
        );
        let wasm = "00".repeat(MAX_PREPARATION_BYTES / 3);
        let large =
            json!({"version":1,"wasm":wasm,"setup":{"initial_files":{"/code/bin/step.wasm":wasm}}});
        assert!(serde_json::to_vec(&large).unwrap().len() > MAX_PREPARATION_BYTES);
        let bytes = encode_command(large.clone()).unwrap();
        bounded(&bytes).unwrap();
        let compact: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(compact["version"], 2);
        assert!(compact.get("wasm").is_none());
        assert_eq!(compact["setup"], large["setup"]);
        let mut wrong = large;
        wrong["wasm"] = json!("ff".repeat(MAX_PREPARATION_BYTES / 3));
        assert!(encode_command(wrong).is_err());
        assert!(bounded(&vec![0; MAX_PREPARATION_BYTES + 1]).is_err());
    }
}

// Internal custody encoding only: keep legacy bytes for small payloads. For
// over-cap payloads retain Wasm once in setup, not twice. The stored-byte cap,
// complete runtime configuration and all integrity/authorization pins remain.
pub(crate) fn encode_command(mut body: Value) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&body)?;
    if bytes.len() <= MAX_PREPARATION_BYTES {
        return Ok(bytes);
    }
    ensure!(
        body["wasm"].is_string()
            && body["wasm"] == body["setup"]["initial_files"]["/code/bin/step.wasm"],
        "invalid command"
    );
    body["version"] = json!(2);
    body.as_object_mut()
        .ok_or_else(|| anyhow!("invalid command"))?
        .remove("wasm");
    Ok(serde_json::to_vec(&body)?)
}

impl Preparation {
    /// Encode an actor plan and the exact receipts returned by its atomic Store
    /// admission. This is integrity binding only: the codec cannot prove receipt
    /// custody, historical completeness, or compiled guest completion.
    pub fn encode(plan: &QueryPlan, receipts: &[WriteReceipt]) -> Result<Self> {
        let mut body = Body {
            version: 1,
            slot: slot(
                plan.setup["manifest"]["id"]
                    .as_str()
                    .ok_or_else(|| anyhow!("invalid preparation"))?,
                plan.epoch,
            ),
            setup: plan.setup.clone(),
            intent: plan.intent.clone(),
            records: plan.records.clone(),
            writes: plan
                .writes
                .iter()
                .map(|w| WriteBody {
                    id: w.id.clone(),
                    record: w.record.clone(),
                    expected_revision: w.expected_revision,
                })
                .collect(),
            generations: plan
                .actor_generations
                .clone()
                .ok_or_else(|| anyhow!("actor plan required"))?,
            dependencies: plan.dependencies.clone(),
            wasm: hex::encode(&plan.wasm),
            index: hex::encode(
                plan.index
                    .encode()
                    .map_err(|_| anyhow!("invalid preparation"))?,
            ),
            epoch: plan.epoch,
            parent: plan.parent.clone(),
            inbox_base: plan.inbox_base,
            receipts: receipts.to_vec(),
        };
        body.validate()?;
        let mut bytes = serde_json::to_vec(&body)?;
        if bytes.len() > MAX_PREPARATION_BYTES {
            body.version = 2;
            body.wasm.clear();
            bytes = serde_json::to_vec(&body)?;
        }
        bounded(&bytes)?;
        let pin = body.pin(&bytes)?;
        Ok(Self { bytes, pin })
    }
    pub fn pin(&self) -> &PreparationPin {
        &self.pin
    }
    /// Private payload, not a disclosure lease. No filesystem or network write
    /// is performed; only the trusted local embedding may retain these bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Decode against an independently retained exact pin. Hash/size/canonical
    /// validation precedes constructing any Runtime or opening any WAL. Returned
    /// plans can only use existing original-live Runner gates; this is NOT a
    /// historical recovery or expired-ID API.
    pub fn decode(
        bytes: &[u8],
        expected: &PreparationPin,
    ) -> Result<(QueryPlan, Vec<WriteReceipt>)> {
        bounded(bytes)?;
        ensure!(digest(bytes) == expected.digest, "preparation mismatch");
        let body: Body =
            serde_json::from_slice(bytes).map_err(|_| anyhow!("invalid preparation"))?;
        ensure!(
            serde_json::to_vec(&body)? == bytes,
            "noncanonical preparation"
        );
        ensure!(body.pin(bytes)? == *expected, "preparation mismatch");
        body.validate()?;
        let index = Index::decode(&hex::decode(&body.index)?)
            .map_err(|_| anyhow!("invalid preparation"))?;
        let wasm = hex::decode(body.wasm_hex()?)?;
        Ok((
            QueryPlan {
                setup: body.setup,
                intent: body.intent,
                records: body.records,
                writes: body
                    .writes
                    .into_iter()
                    .map(|w| LocalWriteInput {
                        id: w.id,
                        record: w.record,
                        expected_revision: w.expected_revision,
                    })
                    .collect(),
                actor_generations: Some(body.generations),
                dependencies: body.dependencies,
                wasm,
                index,
                epoch: body.epoch,
                parent: body.parent,
                inbox_base: body.inbox_base,
            },
            body.receipts,
        ))
    }
}
impl Body {
    fn wasm_hex(&self) -> Result<&str> {
        match self.version {
            1 => Ok(&self.wasm),
            2 if self.wasm.is_empty() => self.setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .ok_or_else(|| anyhow!("invalid preparation")),
            _ => Err(anyhow!("invalid preparation")),
        }
    }
    fn pin(&self, bytes: &[u8]) -> Result<PreparationPin> {
        Ok(PreparationPin {
            digest: digest(bytes),
            configuration: digest(&serde_json::to_vec(&self.setup)?),
            guest: digest(
                &hex::decode(self.wasm_hex()?).map_err(|_| anyhow!("invalid preparation"))?,
            ),
            target: self.setup["manifest"]["id"]
                .as_str()
                .ok_or_else(|| anyhow!("invalid preparation"))?
                .into(),
            epoch: self.epoch,
            parent: self.parent.clone(),
            slot: self.slot.clone(),
        })
    }
    fn validate(&self) -> Result<()> {
        let target = self.setup["manifest"]["id"]
            .as_str()
            .ok_or_else(|| anyhow!("invalid preparation"))?;
        ensure!(
            (self.version == 1 || self.version == 2)
                && self.epoch <= MAX_EPOCHS
                && (self.epoch == 0) == self.parent.is_none(),
            "invalid preparation"
        );
        ensure!(self.slot == slot(target, self.epoch), "invalid preparation");
        ensure!(
            self.intent.purpose == Purpose::Query
                && self.setup["inputs"]["trace_id"] == self.intent.id,
            "invalid preparation"
        );
        ensure!(
            self.writes.len() <= MAX_WRITES
                && self.generations.len() == self.writes.len()
                && self.receipts.len() == self.writes.len(),
            "invalid preparation"
        );
        let wasm = hex::decode(self.wasm_hex()?).map_err(|_| anyhow!("invalid preparation"))?;
        ensure!(
            hex::encode(&wasm) == self.wasm_hex()?
                && self.setup["initial_files"]["/code/bin/step.wasm"] == self.wasm_hex()?,
            "invalid preparation"
        );
        let index_bytes = hex::decode(&self.index).map_err(|_| anyhow!("invalid preparation"))?;
        let index = Index::decode(&index_bytes).map_err(|_| anyhow!("invalid preparation"))?;
        ensure!(
            hex::encode(&index_bytes) == self.index
                && index.encode().map_err(|_| anyhow!("invalid preparation"))? == index_bytes,
            "invalid preparation"
        );
        ensure!(
            self.dependencies.iter().all(|s| s.target == target),
            "invalid preparation"
        );
        for ((write, generation), receipt) in self
            .writes
            .iter()
            .zip(&self.generations)
            .zip(&self.receipts)
        {
            let mut copy = receipt.clone();
            copy.digest.clear();
            ensure!(
                digest(&serde_json::to_vec(&copy)?) == receipt.digest,
                "invalid preparation"
            );
            let record = Record {
                id: write.record.id.clone(),
                revision: write.record.revision,
                source: SourceBinding {
                    source: write.record.provenance.source_id.clone(),
                    target: target.into(),
                    owner: write.record.provenance.owner_principal.clone(),
                    scope: write.record.provenance.scope.clone(),
                    generation: write.record.provenance.source_generation,
                },
                text_digest: digest(write.record.text.as_bytes()),
            };
            ensure!(
                *generation > 0
                    && receipt.id == write.id
                    && receipt.target == target
                    && receipt.record == record
                    && receipt.grant_generation == *generation
                    && receipt.expected_revision == write.expected_revision,
                "invalid preparation"
            );
        }
        // Validate the actual compiled runtime setup, not only JSON shape. This
        // creates no Engine, executes no step and opens no private filesystem.
        Runtime::from_fixture(&self.setup).map_err(|_| anyhow!("invalid preparation"))?;
        Ok(())
    }
}
/// Sole-Store restoration only: no caller-provided digest can construct a pin.
pub(crate) fn decode_completed(
    epoch: &coglet_hub::memory_boundary::CompletedEpoch,
) -> Result<QueryPlan> {
    let bytes = epoch.prepared();
    bounded(bytes)?;
    ensure!(
        digest(bytes) == epoch.prepared_digest(),
        "historical preparation mismatch"
    );
    let body: Body =
        serde_json::from_slice(bytes).map_err(|_| anyhow!("invalid historical preparation"))?;
    let pin = body.pin(bytes)?;
    ensure!(
        pin.configuration == epoch.session().runtime.configuration
            && pin.guest == epoch.session().guest
            && pin.epoch == epoch.session().epoch
            && pin.parent == epoch.session().parent
            && body.intent == *epoch.intent()
            && body.receipts == epoch.receipts(),
        "historical preparation mismatch"
    );
    let (mut plan, _) = Preparation::decode(bytes, &pin)?;
    for record in &plan.records {
        let metadata = plan.metadata(record);
        ensure!(
            epoch.records().contains(&metadata) && plan.dependencies.contains(&metadata.source),
            "historical record mismatch"
        );
    }
    // Compare the complete retained command with the prepared plan. Only the
    // finite command digest differs to avoid the admission-envelope hash cycle.
    let command: Value = serde_json::from_slice(epoch.command())
        .map_err(|_| anyhow!("invalid historical command"))?;
    let finite: Intent = serde_json::from_value(command["original_finite_intent"].clone())
        .map_err(|_| anyhow!("invalid historical command"))?;
    let admitted = plan.intent.clone();
    plan.intent = finite;
    let mut expected = admitted.clone();
    expected.command_digest = plan.intent.command_digest.clone();
    ensure!(
        plan.intent == expected && plan.atomic_command()? == epoch.command(),
        "historical command mismatch"
    );
    plan.intent = admitted;
    let initial = Runtime::from_fixture(&plan.setup)
        .map_err(|_| anyhow!("invalid historical setup"))?
        .export_trace(&json!(plan.intent.id))
        .map_err(|_| anyhow!("invalid historical trace"))?;
    ensure!(
        plan.pin_trace(&initial)? == epoch.session().runtime,
        "historical reservation mismatch"
    );
    Ok(plan)
}
