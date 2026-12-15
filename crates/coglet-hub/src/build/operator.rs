//! Optimizer's privileged trusted-local host adapter, not Router policy ownership.
//! Provision keys, epoch, clock, corpus and compatibility scope out of band. Actor
//! and ticket strings are labels; existing OS peer credentials authenticate the
//! operator. Native replay runs outside Store writers and cannot reach a live
//! adapter. No socket method, capability grant or permissive default is added.
use super::{Candidate, hash};
use crate::gate::{Gate, GateVerdict, prediction::TryPrediction, rehearsal::Episode};
use crate::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateBinding, GateKind, GateReport, GateRequirement,
    PromotionAuthority, PromotionCaller, TicketLink, TicketRules,
};
use crate::{Error, Result, Store};
use coglet_common::signing::verify_domain_separated;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

mod approval;
mod clock;
use approval::ApprovalState;
pub use approval::{ApprovalDecision, ApprovalPin, sign_approval};
pub use clock::OriginalClockSource;
mod factory;
pub use factory::*;
mod restore;
pub use restore::{RetainedRestoreAuthority, RetainedRestorePin};
mod state_preservation;
use state_preservation::check_review;
pub use state_preservation::{PrivateStateDecision, PrivateStateReview};
mod world;
pub use world::{NativeWorldSuite, WorldCase, WorldDeployment};
enum FactoryStage<'a> {
    Completed(Option<&'a [u8]>),
    Pending,
}

const FACTORY_DOMAIN: &str = "coglet/optimizer/factory-result/v1";
const MAX_CERTIFICATE: usize = 64 * 1024;

/// Revocation identity retained in the sole router Store. Every observation reads
/// the committed row; independently reopened services cannot retain a stale cache.
/// Only Kernel's existing boundary fence may advance it.
pub struct AuthorityEpoch {
    path: std::path::PathBuf,
    id: String,
}
impl AuthorityEpoch {
    pub fn open(store: &mut Store, id: &str) -> Result<Self> {
        if id.is_empty() || id.len() > 128 || !id.is_ascii() {
            return Err(Error::Invalid);
        }
        let path = std::path::PathBuf::from(store.db.path().ok_or(Error::Denied)?);
        if !path.is_absolute() {
            return Err(Error::Denied);
        }
        store.db.execute_batch("CREATE TABLE IF NOT EXISTS optimizer_authority_epochs_v1(id TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL);
            CREATE TRIGGER IF NOT EXISTS optimizer_authority_epochs_no_delete BEFORE DELETE ON optimizer_authority_epochs_v1 BEGIN SELECT RAISE(ABORT,'retained authority epoch'); END;
            CREATE TRIGGER IF NOT EXISTS optimizer_authority_epochs_no_replace BEFORE INSERT ON optimizer_authority_epochs_v1 WHEN EXISTS(SELECT 1 FROM optimizer_authority_epochs_v1 WHERE id=NEW.id) BEGIN SELECT RAISE(ABORT,'retained authority epoch'); END;")?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM optimizer_authority_epochs_v1 WHERE id=?1)",
            [id],
            |r| r.get(0),
        )?;
        if !exists {
            tx.execute(
                "INSERT INTO optimizer_authority_epochs_v1 VALUES(?1,'1')",
                [id],
            )?;
            crate::audit(
                &tx,
                serde_json::json!({"method":"local.optimizer.authority.bind","authority":id}),
            )?;
        }
        tx.commit()?;
        let epoch = Self {
            path,
            id: id.into(),
        };
        epoch.current()?;
        Ok(epoch)
    }
    pub fn current(&self) -> Result<u64> {
        let db = rusqlite::Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let raw: String = db.query_row(
            "SELECT generation FROM optimizer_authority_epochs_v1 WHERE id=?1",
            [&self.id],
            |r| r.get(0),
        )?;
        let value: u64 = raw.parse().map_err(|_| Error::Denied)?;
        if value == 0 || value == u64::MAX {
            return Err(Error::Denied);
        }
        Ok(value)
    }
    pub(crate) fn revoke_in(&self, tx: &rusqlite::Transaction<'_>) -> Result<u64> {
        if tx.path() != self.path.to_str() {
            return Err(Error::Denied);
        }
        let raw: String = tx.query_row(
            "SELECT generation FROM optimizer_authority_epochs_v1 WHERE id=?1",
            [&self.id],
            |r| r.get(0),
        )?;
        let next = raw
            .parse::<u64>()
            .map_err(|_| Error::Denied)?
            .checked_add(1)
            .ok_or(Error::Denied)?;
        if tx.execute(
            "UPDATE optimizer_authority_epochs_v1 SET generation=?1 WHERE id=?2 AND generation=?3",
            params![next.to_string(), self.id, raw],
        )? != 1
        {
            return Err(Error::Denied);
        }
        crate::audit(
            tx,
            serde_json::json!({"method":"local.optimizer.authority.revoke","authority":self.id,"generation":next}),
        )?;
        Ok(next)
    }
    fn same_store(&self, store: &Store) -> bool {
        store.db.path() == self.path.to_str()
    }
}
struct ObservationClock {
    observation: std::sync::Mutex<()>,
    source: Arc<dyn Fn() -> Result<u64> + Send + Sync>,
    high: AtomicU64,
    uncertain: AtomicBool,
}
impl ObservationClock {
    fn now(&self) -> Result<u64> {
        let _observation = self.observation.lock().map_err(|_| Error::Denied)?;
        if self.uncertain.load(Ordering::SeqCst) {
            return Err(Error::Denied);
        }
        let now = match (self.source)() {
            Ok(now) => now,
            Err(_) => {
                self.uncertain.store(true, Ordering::SeqCst);
                return Err(Error::Denied);
            }
        };
        if now < self.high.fetch_max(now, Ordering::SeqCst) {
            self.uncertain.store(true, Ordering::SeqCst);
        }
        if self.uncertain.load(Ordering::SeqCst) {
            return Err(Error::Denied);
        }
        Ok(now)
    }
}

/// Exact build identity, not semantic state review or live guest admission.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BuildScope {
    pub coglet: String,
    pub repo: String,
    pub candidate: String,
    pub base: Option<String>,
    pub policy_revision: String,
    pub wasm_sha256: String,
    pub manifest_sha256: String,
    pub r3_evidence_sha256: String,
}
/// Protected local configuration, NEVER deserialized from an operator request.
#[derive(Clone, Debug)]
pub struct OperatorPin {
    pub uid: u32,
    pub actor: String,
    pub scope: BuildScope,
    pub state_preservation: Option<PrivateStateReview>,
    pub replay: ReplayPin,
    pub ticket: Option<TicketLink>,
    /// Protected authority epoch, advanced on revoke/repin, never reused.
    pub epoch: u64,
    /// Trusted supervisor observation milliseconds, NOT caller wall time.
    pub expires_at_ms: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactoryResult {
    pub ticket: TicketLink,
    pub scope: BuildScope,
    pub proposal_sha256: String,
    pub epoch: u64,
    pub status: String,
    pub required: Vec<GateRequirement>,
    pub human_approval: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed<T> {
    statement: T,
    signature: String,
}
fn preimage<T: Serialize>(domain: &str, statement: &T) -> Result<Vec<u8>> {
    let bytes = coglet_proto::wire::encode(&serde_json::to_value(statement)?)
        .map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_CERTIFICATE {
        return Err(Error::Full);
    }
    Ok([domain.as_bytes(), b"\0", &bytes].concat())
}
/// Called only by the protected Factory issuer, never by a guest.
pub fn sign_factory_result(key: &SigningKey, result: FactoryResult) -> Result<Vec<u8>> {
    let signature = hex::encode(key.sign(&preimage(FACTORY_DOMAIN, &result)?).to_bytes());
    Ok(serde_json::to_vec(&Signed {
        statement: result,
        signature,
    })?)
}
fn authenticate<T: for<'a> Deserialize<'a> + Serialize>(
    bytes: &[u8],
    key: &VerifyingKey,
    domain: &str,
) -> Result<T> {
    if bytes.len() > MAX_CERTIFICATE {
        return Err(Error::Full);
    }
    let signed: Signed<T> = serde_json::from_slice(bytes)?;
    let signature =
        Signature::from_slice(&hex::decode(&signed.signature).map_err(|_| Error::Denied)?)
            .map_err(|_| Error::Denied)?;
    let message = preimage(domain, &signed.statement)?;
    verify_domain_separated(key, &message, &signature.to_bytes()).map_err(|_| Error::Denied)?;
    Ok(signed.statement)
}
/// Non-deserializable authenticated build. Only a real R3 Candidate can produce
/// it; neither integer fixtures nor serialized build records can be imported.
pub struct QualifiedBuild {
    scope: BuildScope,
    files: BTreeMap<String, String>,
    wasm: Vec<u8>,
}
impl QualifiedBuild {
    pub fn scope(&self) -> &BuildScope {
        &self.scope
    }
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }
}
impl Candidate {
    /// repo/base/revision are protected embedding pins, not request-selected trust.
    pub fn optimizer_build(
        &self,
        repo: &str,
        base: Option<String>,
        revision: &str,
    ) -> Result<QualifiedBuild> {
        let r3 = self.r3.as_ref().ok_or(Error::Denied)?;
        super::checked("correlation-id", &serde_json::json!(revision))?;
        if let Some(base) = &base {
            super::checked("hub-hash", &serde_json::json!(base))?;
        }
        if repo.is_empty() || repo.len() > 256 || !repo.is_ascii() {
            return Err(Error::Invalid);
        }
        r3.evidence.verify().map_err(|_| Error::Denied)?;
        let files = self.tree(coglet_transform::profile_bytes())?;
        // Structural validation belongs to this immutable, non-deserializable
        // build. Revalidating the same Wasm at every authority check can consume
        // the original native health window before probation sees its sample.
        coglet_proto::manage_code::validate_code(&files, 64 * 1024 * 1024)
            .map_err(|_| Error::Denied)?;
        Ok(QualifiedBuild {
            scope: BuildScope {
                coglet: self.target.coglet.clone(),
                repo: repo.into(),
                candidate: self.code_revision()?,
                base,
                policy_revision: revision.into(),
                wasm_sha256: hash(&self.wasm),
                manifest_sha256: hash(&self.manifest),
                r3_evidence_sha256: r3.evidence.digest(),
            },
            files,
            wasm: self.wasm.clone(),
        })
    }
}
/// Operator-pinned native journal suite. Headless-game reports and human approval
/// are deliberately unsupported and refuse, rather than borrowing smoke evidence.
pub struct NativeReplaySuite {
    id: String,
    gate: Gate,
    prediction: TryPrediction,
    corpus: Vec<Episode>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayPin {
    pub suite: String,
    pub corpus_sha256: String,
    pub prediction_sha256: String,
}
fn validate_archive_build(build: &QualifiedBuild, archive: &Value) -> Result<()> {
    validate_archive_code(&build.files, archive)
}
fn validate_archive_code(expected: &BTreeMap<String, String>, archive: &Value) -> Result<()> {
    let files = archive["initial_files"].as_object().ok_or(Error::Denied)?;
    let code: BTreeMap<String, String> = files
        .iter()
        .filter_map(|(path, value)| path.strip_prefix("/code/").map(|path| (path, value)))
        .map(|(path, value)| Ok((path.into(), value.as_str().ok_or(Error::Denied)?.into())))
        .collect::<Result<_>>()?;
    // This adapter qualifies independent reexecution of an exact isolated
    // candidate recording. It must not borrow a baseline manifest,
    // budgets or guest-visible code tree to qualify a different bundle.
    if &code != expected {
        return Err(Error::Denied);
    }
    let key = archive["manifest_hash"].as_str().ok_or(Error::Denied)?;
    let raw = hex::decode(archive["blobs"][key].as_str().ok_or(Error::Denied)?)
        .map_err(|_| Error::Denied)?;
    if hash(&raw) != key {
        return Err(Error::Denied);
    }
    let manifest = coglet_proto::wire::decode(&raw).map_err(|_| Error::Denied)?;
    let built_manifest: Value = serde_json::from_slice(
        &hex::decode(expected.get("manifest.json").ok_or(Error::Denied)?)
            .map_err(|_| Error::Denied)?,
    )?;
    if manifest != built_manifest {
        return Err(Error::Denied);
    }
    Ok(())
}
impl NativeReplaySuite {
    fn validate_build(&self, build: &QualifiedBuild) -> Result<()> {
        if self.corpus.is_empty() {
            return Err(Error::Denied);
        }
        for episode in &self.corpus {
            validate_archive_build(build, &episode.archive)?;
        }
        Ok(())
    }
    pub fn pin(&self) -> Result<ReplayPin> {
        Ok(ReplayPin {
            suite: self.id.clone(),
            corpus_sha256: self.gate.corpus_hash().into(),
            prediction_sha256: hash(
                &coglet_proto::wire::encode(&serde_json::to_value(&self.prediction)?)
                    .map_err(|_| Error::Invalid)?,
            ),
        })
    }
    pub fn new(id: String, corpus: Vec<Episode>, prediction: TryPrediction) -> Result<Self> {
        if id.is_empty() || id.len() > 128 || corpus.is_empty() || corpus.len() > 16 {
            return Err(Error::Invalid);
        }
        if corpus.iter().any(|e| {
            e.archive["records"]
                .as_array()
                .is_none_or(|r| r.is_empty() || r.len() > 10_000)
        }) || serde_json::to_vec(&corpus)?.len() > 16 * 1024 * 1024
        {
            return Err(Error::Full);
        }
        prediction.validate().map_err(|_| Error::Invalid)?;
        let gate = Gate::new(corpus.clone()).map_err(|_| Error::Invalid)?;
        Ok(Self {
            id,
            gate,
            prediction,
            corpus,
        })
    }
}
/// The embedding retains the sole-Store epoch identity and advances it under
/// Kernel’s boundary fence whenever any scoped authority, compatibility pin or
/// Factory result is revoked. Never replace its stable ID to bypass revocation.
pub struct Operator {
    pin: OperatorPin,
    factory: VerifyingKey,
    approval_issuer: Option<VerifyingKey>,
    epoch: Arc<AuthorityEpoch>,
    clock: Arc<ObservationClock>,
}
impl Operator {
    /// Production original-source custody. The source is bound to this exact
    /// sole-Store epoch; every derived authority retains the same callback owner.
    pub fn with_supervisor_clock(
        pin: OperatorPin,
        factory: VerifyingKey,
        epoch: Arc<AuthorityEpoch>,
        source: &OriginalClockSource,
    ) -> Result<Self> {
        Self::new(pin, factory, epoch.clone(), source.callback(&epoch)?)
    }
    /// Authenticate existing local operator credentials before receiver disclosure.
    /// The scope is protected configuration, never actor/ticket request strings.
    pub async fn installed_basis(
        &self,
        peer: &tokio::net::UnixStream,
        handler: &coglet_runtime::DeviceHandler,
    ) -> Result<coglet_runtime::InstalledPatchBasis> {
        if peer.peer_cred().map_err(|_| Error::Denied)?.uid() != self.pin.uid
            || self.epoch.current()? != self.pin.epoch
            || self.clock.now()? >= self.pin.expires_at_ms
        {
            return Err(Error::Denied);
        }
        let scope = coglet_proto::authority::Scope {
            actor: self.pin.actor.clone(),
            ticket: self.pin.ticket.as_ref().map(|t| t.ticket_id.clone()),
        };
        let basis = handler
            .installed_patch_basis(&self.pin.scope.coglet, &scope)
            .await
            .map_err(|_| Error::Denied)?;
        if self.epoch.current()? != self.pin.epoch
            || self.clock.now()? >= self.pin.expires_at_ms
            || self.pin.scope.base.as_deref() != Some(basis.tree())
        {
            return Err(Error::Denied);
        }
        Ok(basis)
    }
    pub fn new(
        pin: OperatorPin,
        factory: VerifyingKey,
        epoch: Arc<AuthorityEpoch>,
        clock: Arc<dyn Fn() -> Result<u64> + Send + Sync>,
    ) -> Result<Self> {
        if pin.epoch == 0 || pin.epoch == u64::MAX || epoch.current()? != pin.epoch {
            return Err(Error::Denied);
        }
        let actor_key = pin
            .actor
            .strip_prefix("hub:")
            .or_else(|| pin.actor.strip_prefix("coglet:"))
            .ok_or(Error::Invalid)?;
        super::checked("node-id", &serde_json::json!(actor_key))?;
        let clock = Arc::new(ObservationClock {
            observation: std::sync::Mutex::new(()),
            source: clock,
            high: AtomicU64::new(0),
            uncertain: AtomicBool::new(false),
        });
        Ok(Self {
            pin,
            factory,
            approval_issuer: None,
            epoch,
            clock,
        })
    }
    /// Protected embedding configuration, distinct from Factory authentication.
    /// Configure before evaluation; no request or report may choose the issuer.
    pub fn with_approval_issuer(mut self, pin: ApprovalPin) -> Result<Self> {
        if self.approval_issuer.is_some() || pin.issuer == self.factory {
            return Err(Error::Denied);
        }
        self.approval_issuer = Some(pin.issuer);
        Ok(self)
    }
    /// One durable attempt per exact candidate/executable. A crash or
    /// failed native run remains terminal/pending; there is no retry-to-green.
    /// Invoke on the bounded blocking executor, never under a Kernel/Store lock.
    pub fn evaluate(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeReplaySuite,
        factory_result: Option<&[u8]>,
    ) -> Result<OperatorAuthority> {
        self.evaluate_with_factory(
            store,
            peer,
            build,
            suite,
            FactoryStage::Completed(factory_result),
        )
    }

    fn evaluate_with_factory(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: QualifiedBuild,
        suite: NativeReplaySuite,
        factory_stage: FactoryStage<'_>,
    ) -> Result<OperatorAuthority> {
        suite.validate_build(&build)?;
        let (pin, ticket, key, now) =
            self.begin_evaluation(store, peer, &build, &suite.pin()?, factory_stage)?;
        let evidence = suite
            .gate
            .rehearse(&build.wasm, &suite.prediction)
            .map_err(|_| Error::Denied)?;
        let passed = matches!(
            suite.gate.admit_candidate(crate::gate::Candidate {
                wasm: &build.wasm,
                prediction: Some(&suite.prediction),
                rehearsal: Some(&evidence),
            }),
            GateVerdict::Approved(_)
        );
        self.finish_evaluation(
            store,
            build,
            pin,
            ticket,
            key,
            now,
            GateKind::JournalReplay,
            suite.id,
            passed,
            serde_json::to_value(evidence.scorecard())?,
            &[],
        )
    }

    fn evaluation_clock(&self, pin: &OperatorPin, minimum: u64) -> Result<u64> {
        let now = self.clock.now()?;
        if now < minimum || now >= pin.expires_at_ms || self.epoch.current()? != pin.epoch {
            return Err(Error::Denied);
        }
        Ok(now)
    }

    fn begin_evaluation(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        build: &QualifiedBuild,
        suite_pin: &ReplayPin,
        factory_stage: FactoryStage<'_>,
    ) -> Result<(OperatorPin, Option<FactoryResult>, String, u64)> {
        // Read from the accepted stream itself, never from JSON or PeerIdentity
        // fields synthesized by the requester. This reuses local operator UID trust.
        if peer.peer_cred().map_err(|_| Error::Denied)?.uid() != self.pin.uid {
            return Err(Error::Denied);
        }
        if !self.epoch.same_store(store) {
            return Err(Error::Denied);
        }
        let pin = self.pin.clone();
        let now = self.clock.now()?;
        if pin.scope != build.scope
            || pin.replay != *suite_pin
            || pin.epoch != self.epoch.current()?
            || now >= pin.expires_at_ms
        {
            return Err(Error::Denied);
        }

        let ticket: Option<FactoryResult> = match factory_stage {
            FactoryStage::Completed(raw) => {
                let ticket: Option<FactoryResult> = raw
                    .map(|raw| authenticate(raw, &self.factory, FACTORY_DOMAIN))
                    .transpose()?;
                if ticket.as_ref().map(|t| &t.ticket) != pin.ticket.as_ref()
                    || ticket.as_ref().is_some_and(|t| {
                        t.scope != build.scope || t.epoch != pin.epoch || t.status != "done"
                    })
                {
                    return Err(Error::Denied);
                }
                ticket
            }
            // The only callers immediately seal the resulting authority inside
            // PendingFactoryEvaluation. That type exposes no promotion/signing API.
            FactoryStage::Pending if pin.ticket.is_some() => None,
            FactoryStage::Pending => return Err(Error::Denied),
        };
        // Burn the candidate, not its labels or test configuration. Neither a new
        // policy/prediction/corpus nor actor/epoch rotation rearms failed work.
        let key = hash(
            &coglet_proto::wire::encode(&serde_json::json!({
                "candidate":build.scope.candidate,"wasm":build.scope.wasm_sha256,
            }))
            .map_err(|_| Error::Invalid)?,
        );
        initialize(&store.db)?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.evaluation_clock(&pin, now)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM optimizer_native_evaluations_v1 WHERE id=?1)",
            [&key],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO optimizer_native_evaluations_v1(id,report) VALUES(?1,NULL)",
            [&key],
        )?;
        crate::audit(
            &tx,
            serde_json::json!({"method":"local.optimizer.evaluate.begin","evidence_ref":key}),
        )?;
        self.evaluation_clock(&pin, now)?;
        tx.commit()?;
        Ok((pin, ticket, key, now))
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_evaluation(
        &self,
        store: &mut Store,
        build: QualifiedBuild,
        pin: OperatorPin,
        ticket: Option<FactoryResult>,
        key: String,
        now: u64,
        kind: GateKind,
        suite: String,
        passed: bool,
        acquisition: Value,
        blobs: &[Vec<u8>],
    ) -> Result<OperatorAuthority> {
        let observed = self.evaluation_clock(&pin, now)?;
        let field = if kind == GateKind::JournalReplay {
            "scorecard"
        } else {
            "acquisition"
        };
        let report = GateReport {
            kind,
            suite,
            candidate: build.scope.candidate.clone(),
            base: build.scope.base.clone(),
            policy_revision: build.scope.policy_revision.clone(),
            checked_at_ms: observed,
            status: if passed { "passed" } else { "rejected" }.into(),
            evidence_ref: format!("optimizer-native:{key}"),
        };
        // A world run includes actual independent native journal reexecution.
        // Retain both distinct facts from that one burned attempt: behavioral
        // rejection does not pretend journal replay failed, or permit a rerun.
        let replay_report = if kind == GateKind::HeadlessGame {
            if acquisition["result"]["independent_guest_reexecution"] != true {
                return Err(Error::Denied);
            }
            Some(GateReport {
                kind: GateKind::JournalReplay,
                status: "passed".into(),
                ..report.clone()
            })
        } else {
            None
        };
        let mut record =
            serde_json::json!({"report":report,"scope":build.scope,(field):acquisition});
        record["private_state_review"] = serde_json::to_value(&pin.state_preservation)?;
        if let Some(replay) = &replay_report {
            record["reports"] = serde_json::json!([report, replay]);
        }
        let bytes = coglet_proto::wire::encode(&record).map_err(|_| Error::Invalid)?;
        if bytes.len() > 1024 * 1024 {
            return Err(Error::Full);
        }
        super::evidence::initialize(&store.db)?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        super::evidence::retain(&tx, blobs)?;
        if tx.execute(
            "UPDATE optimizer_native_evaluations_v1 SET report=?1 WHERE id=?2 AND report IS NULL",
            params![bytes, key],
        )? != 1
        {
            return Err(Error::Denied);
        }
        crate::audit(
            &tx,
            serde_json::json!({"method":"local.optimizer.evaluate.complete","evidence_ref":key,"sha256":hash(&bytes),"passed":passed}),
        )?;
        // Recheck after writer acquisition, retention and audit. Waiting for a
        // writer must not publish late authority or extend the original deadline.
        self.evaluation_clock(&pin, observed)?;
        tx.commit()?;
        Ok(OperatorAuthority {
            approval: Arc::new(ApprovalState::new(self.approval_issuer, pin.expires_at_ms)),
            manifest_admission: None,
            pin,
            build,
            report,
            replay_report,
            ticket,
            epoch: self.epoch.clone(),
            clock: self.clock.clone(),
        })
    }
}
fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS optimizer_native_evaluations_v1(id TEXT PRIMARY KEY NOT NULL,report BLOB);
        CREATE TRIGGER IF NOT EXISTS optimizer_native_evaluations_no_replace BEFORE INSERT ON optimizer_native_evaluations_v1 WHEN EXISTS(SELECT 1 FROM optimizer_native_evaluations_v1 WHERE id=NEW.id) BEGIN SELECT RAISE(ABORT,'retained evaluation'); END;
        CREATE TRIGGER IF NOT EXISTS optimizer_native_evaluations_no_update BEFORE UPDATE ON optimizer_native_evaluations_v1 WHEN OLD.report IS NOT NULL OR NEW.id!=OLD.id OR NEW.report IS NULL BEGIN SELECT RAISE(ABORT,'immutable evaluation'); END;
        CREATE TRIGGER IF NOT EXISTS optimizer_native_evaluations_no_delete BEFORE DELETE ON optimizer_native_evaluations_v1 BEGIN SELECT RAISE(ABORT,'retained evaluation'); END;")?;
    Ok(())
}
/// Only evaluate constructs this service; it is neither Clone nor Deserialize.
/// Repeated verification reads immutable native evidence, never consumes/rearms it.
pub struct OperatorAuthority {
    approval: Arc<ApprovalState>,
    manifest_admission: Option<Arc<coglet_runtime::InstalledManifestAdmission>>,
    pin: OperatorPin,
    build: QualifiedBuild,
    report: GateReport,
    replay_report: Option<GateReport>,
    ticket: Option<FactoryResult>,
    epoch: Arc<AuthorityEpoch>,
    clock: Arc<ObservationClock>,
}
impl OperatorAuthority {
    /// One-time attachment to the ORIGINAL evaluated authority. No clock/epoch
    /// replacement or refresh; fresh receiver checks precede NEW publication.
    pub fn attach_installed_manifest(
        &mut self,
        admission: Arc<coglet_runtime::InstalledManifestAdmission>,
    ) -> Result<()> {
        self.current()?;
        self.check_manifest(&admission)?;
        if self.manifest_admission.is_some() {
            return Err(Error::Denied);
        }
        self.manifest_admission = Some(admission);
        Ok(())
    }
    fn check_manifest(&self, admission: &coglet_runtime::InstalledManifestAdmission) -> Result<()> {
        restore::check_manifest_scope(
            admission,
            &self.build,
            &self.pin.actor,
            self.pin.ticket.as_ref(),
        )
    }
    pub fn report(&self) -> &GateReport {
        &self.report
    }
    /// Both facts belong to the same burned attempt; behavioral rejection does
    /// not erase a successful independent native journal replay.
    pub fn reports(&self) -> impl Iterator<Item = &GateReport> {
        std::iter::once(&self.report).chain(self.replay_report.as_ref())
    }
    fn current(&self) -> Result<u64> {
        let now = self.clock.now()?;
        if self.epoch.current()? != self.pin.epoch
            || now < self.report.checked_at_ms
            || now >= self.approval.deadline()
        {
            return Err(Error::Denied);
        }
        Ok(now)
    }
    fn binding(&self, b: &GateBinding, allow_empty_wasm: bool) -> Result<()> {
        self.current()?;
        let s = &self.build.scope;
        if b.coglet != s.coglet
            || b.repo != s.repo
            || b.candidate != s.candidate
            || b.base != s.base
            || b.policy_revision != s.policy_revision
            || !(b.wasm_sha256 == s.wasm_sha256 || allow_empty_wasm && b.wasm_sha256.is_empty())
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Attach the non-forgeable native qualification to an exact recompilation.
    /// Only the reservation/one-shot-dispatch bridge may use it for installed R3.
    pub fn qualify_installed(&self, mut candidate: Candidate) -> Result<Candidate> {
        self.current()?;
        // A rejected behavioral assertion still has a successful independent
        // replay. Require BOTH facts, then the separate exact receiver/state
        // admission below. Replay alone must never qualify a failed world.
        let reports = match (&self.report.kind, &self.replay_report) {
            (GateKind::JournalReplay, None) => true,
            (GateKind::HeadlessGame, Some(replay)) => {
                replay.kind == GateKind::JournalReplay && replay.status == "passed"
            }
            _ => false,
        };
        if !reports || self.report.status != "passed" || self.build.scope.base.is_none() {
            return Err(Error::Denied);
        }
        let rebuilt = candidate.optimizer_build(
            &self.build.scope.repo,
            self.build.scope.base.clone(),
            &self.build.scope.policy_revision,
        )?;
        if rebuilt.scope != self.build.scope || rebuilt.files != self.build.files {
            return Err(Error::Denied);
        }
        check_review(self.pin.state_preservation.as_ref(), &self.build.scope)?;
        let admission = self.manifest_admission.as_ref().ok_or(Error::Denied)?;
        self.check_manifest(admission)?;
        candidate.installed_r3 = Some(InstalledQualification {
            manifest_admission: admission.clone(),
            state_review: self.pin.state_preservation.clone().ok_or(Error::Denied)?,
            scope: self.build.scope.clone(),
            base: self.build.scope.base.clone().ok_or(Error::Denied)?,
            candidate: self.build.scope.candidate.clone(),
            evidence_ref: self.report.evidence_ref.clone(),
            epoch: self.epoch.clone(),
            expected_epoch: self.pin.epoch,
            approval: self.approval.clone(),
            clock: self.clock.clone(),
        });
        Ok(candidate)
    }
}
pub(super) struct InstalledQualification {
    manifest_admission: Arc<coglet_runtime::InstalledManifestAdmission>,
    state_review: PrivateStateReview,
    scope: BuildScope,
    base: String,
    candidate: String,
    pub(super) evidence_ref: String,
    epoch: Arc<AuthorityEpoch>,
    expected_epoch: u64,
    approval: Arc<ApprovalState>,
    clock: Arc<ObservationClock>,
}
impl InstalledQualification {
    /// Blocking API, outside the builder's writer. Currentness is never invoked
    /// for historical receipt reconciliation. Cancellation cannot free a worker's
    /// capacity early; the original authority still must pass after this wait.
    pub(super) fn check_new_publication(&self, files: &BTreeMap<String, String>) -> Result<()> {
        self.check(
            self.scope.base.as_deref().ok_or(Error::Denied)?,
            &self.scope.candidate,
        )?;
        let admission = &self.manifest_admission;
        if admission.files() != files || admission.tree() != self.scope.candidate {
            return Err(Error::Denied);
        }
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| Error::Unavailable)?
                        .block_on(admission.check_current_for_new_effect())
                        .map_err(|_| Error::Denied)
                })
                .join()
                .map_err(|_| Error::Unavailable)?
        })?;
        self.check(
            self.scope.base.as_deref().ok_or(Error::Denied)?,
            &self.scope.candidate,
        )
    }
    pub(super) fn check_reservation(
        &self,
        db: &rusqlite::Connection,
        reserved: &crate::kernel::promotion::InstalledPromotionSnapshot,
    ) -> Result<()> {
        reserved.check_manifest_binding(db, &self.manifest_admission)?;
        let bytes: Vec<u8> = db.query_row(
            "SELECT intent FROM promotion_unsigned_intents_v1 WHERE operation_id=?1 AND length(intent)<=65536",
            [reserved.operation_id()], |r| r.get(0),
        )?;
        let intent = coglet_proto::wire::decode(&bytes).map_err(|_| Error::Invalid)?;
        if let Some(decision) = self.approval.decision()
            && hash(
                &coglet_proto::wire::encode(&intent["proposal_request"])
                    .map_err(|_| Error::Denied)?,
            ) != decision.proposal_sha256
        {
            return Err(Error::Denied);
        }
        let scope = &self.scope;
        if intent["binding"]
            != serde_json::json!({"coglet":scope.coglet,"repo":scope.repo,
            "candidate":scope.candidate,"base":scope.base,"policy_revision":scope.policy_revision,"wasm_sha256":scope.wasm_sha256})
            || !intent["proposal_request"]["gates"]
                .as_array()
                .is_some_and(|reports| {
                    reports
                        .iter()
                        .any(|r| r["evidence_ref"].as_str() == Some(self.evidence_ref.as_str()))
                })
        {
            return Err(Error::Denied);
        }
        self.check(&reserved.snapshot.tree, &scope.candidate)
    }
    pub(super) fn check(&self, base: &str, revision: &str) -> Result<()> {
        self.state_review.check(&self.scope)?;
        if self.base != base
            || self.candidate != revision
            || self.expected_epoch != self.epoch.current()?
            || self.clock.now()? >= self.approval.deadline()
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl GateAuthority for OperatorAuthority {
    fn verify(&self, report: &GateReport, binding: &GateBinding) -> Result<()> {
        self.binding(binding, false)?;
        let expected = self
            .reports()
            .find(|r| r.kind == report.kind)
            .ok_or(Error::Denied)?;
        if serde_json::to_value(report)? != serde_json::to_value(expected)? {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl PromotionAuthority for OperatorAuthority {
    fn installed_manifest(
        &self,
        binding: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        self.binding(binding, false)?;
        let admission = self.manifest_admission.as_ref().ok_or(Error::Denied)?;
        self.check_manifest(admission)?;
        Ok(admission.clone())
    }
    fn now_ms(&self) -> Result<u64> {
        self.current()
    }
    fn authorize(&self, caller: &PromotionCaller, target: &str, operation: &str) -> Result<String> {
        self.current()?;
        if caller.actor != self.pin.actor
            || caller.ticket != self.pin.ticket
            || target != self.pin.scope.coglet
            || !matches!(operation, "propose" | "promote")
        {
            return Err(Error::Denied);
        }
        Ok(format!("operator:{}", self.pin.epoch))
    }
    fn built_candidate(&self, binding: &GateBinding) -> Result<BuiltCandidate> {
        self.binding(binding, true)?;
        Ok(BuiltCandidate {
            wasm_sha256: self.build.scope.wasm_sha256.clone(),
            signature_ref: format!("r3:{}", self.build.scope.r3_evidence_sha256),
        })
    }
    fn approval(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        request_id: &str,
        approval_ref: &str,
    ) -> Result<()> {
        self.binding(binding, false)?;
        let decision = self.approval.decision().ok_or(Error::Denied)?;
        if caller != &decision.caller
            || request_id != decision.proposal_request_id
            || approval_ref != decision.approval_ref
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn approval_proposal(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        proposal: &Value,
    ) -> Result<()> {
        self.approval(
            caller,
            binding,
            proposal["correlation_id"].as_str().ok_or(Error::Denied)?,
            proposal["approval_ref"].as_str().ok_or(Error::Denied)?,
        )?;
        self.check_proposal(proposal)
    }
    fn compatibility(&self, binding: &GateBinding, built: &BuiltCandidate) -> Result<()> {
        self.binding(binding, false)?;
        check_review(self.pin.state_preservation.as_ref(), &self.build.scope)?;
        if self.built_candidate(binding)? != *built {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn executable_policy(
        &self,
        binding: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.compatibility(binding, built)?;
        if files != &self.build.files {
            return Err(Error::Denied);
        }
        // Exact equality ties these bytes to optimizer_build's structural
        // validation. Current authority, compatibility and scope still recheck
        // above on every call; no mutable or caller-provided cache is trusted.
        Ok(())
    }
    fn ticket(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        link: &TicketLink,
        proposal: &Value,
        built: &BuiltCandidate,
    ) -> Result<TicketRules> {
        self.authorize(caller, &binding.coglet, "propose")?;
        self.compatibility(binding, built)?;
        let t = self.ticket.as_ref().ok_or(Error::Denied)?;
        let bytes = coglet_proto::wire::encode(proposal).map_err(|_| Error::Invalid)?;
        if &t.ticket != link || t.proposal_sha256 != hash(&bytes) {
            return Err(Error::Denied);
        }
        Ok(TicketRules {
            required: t.required.clone(),
            human_approval: t.human_approval,
        })
    }
}
