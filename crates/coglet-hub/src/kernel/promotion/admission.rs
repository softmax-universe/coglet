//! Trusted-local admission of unsigned promotion intents.
use super::{GateAuthority, GateBinding, Policy, registration};
use crate::{Error, Result, audit, kernel::Kernel};
use coglet_proto::wire;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Immutable factory result identity; the authority must resolve a current done
/// result and verify its complete candidate/base/repository/evidence bindings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TicketLink {
    pub ticket_id: String,
    pub revision: u64,
    pub evidence_ref: String,
}
/// Supplied by the operator's authenticated local adapter, never guest authority.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromotionCaller {
    pub actor: String,
    pub ticket: Option<TicketLink>,
}
#[derive(Clone, Debug)]
pub struct TicketRules {
    pub required: Vec<super::GateRequirement>,
    pub human_approval: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltCandidate {
    pub wasm_sha256: String,
    pub signature_ref: String,
}
/// Operator-pinned services, not an implementation chosen by a factory. Calls
/// are bounded/local and must avoid shared Authority locks, Store writers,
/// Kernel reentry and network I/O while a Store writer is held. There
/// is no permissive default. The returned authorization revision is rechecked
/// as a CAS witness; it must change on revoke/regrant, including A→B→A.
/// Gate/build/approval/ticket methods authenticate their own immutable artifacts.
/// now_ms is the trusted supervisor observation clock, not caller timestamps.
pub trait PromotionAuthority: GateAuthority + Send + Sync {
    fn now_ms(&self) -> Result<u64>;
    /// Check the actor and any caller ticket for this operation. For promote,
    /// this owns the promoter's ticket restrictions. The artifact ticket check
    /// below binds the factory result to the original proposal.
    fn authorize(&self, caller: &PromotionCaller, target: &str, operation: &str) -> Result<String>;
    fn built_candidate(&self, binding: &GateBinding) -> Result<BuiltCandidate>;
    /// Bind approval to the ORIGINAL propose correlation ID, including at promote.
    fn approval(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        proposal_request_id: &str,
        approval_ref: &str,
    ) -> Result<()>;
    /// Full original proposal binding. Legacy authorities retain their existing
    /// correlation-ID check; production Operator additionally authenticates bytes.
    fn approval_proposal(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        proposal: &Value,
    ) -> Result<()> {
        self.approval(
            caller,
            binding,
            text(proposal, "correlation_id")?,
            text(proposal, "approval_ref").map_err(|_| Error::Denied)?,
        )
    }
    /// Receiver-created NEW-effect witness. Check currentness outside all Store/Kernel locks.
    fn installed_manifest(
        &self,
        _binding: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        Err(Error::Denied)
    }
    /// Verify immutable code/state bindings without receiver I/O. Historical receipt
    /// checks do not require the old receiver to remain live. Data undo is not implemented.
    fn compatibility(&self, binding: &GateBinding, built: &BuiltCandidate) -> Result<()>;
    /// Verify the resulting tree's ABI, manifest and exact authenticated build
    /// provenance against the selected executable policy. No permissive default.
    /// Called only after signature/path/CAS/tree/digest checks. This is not
    /// runtime qualification or permission to dispatch an admitted patch.
    fn executable_policy(
        &self,
        binding: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()>;
    /// Resolve authenticated current done result; compare full request gate
    /// reports, candidate signature, revision, base and repo. Failed/cancelled
    /// tickets never become done. Return immutable extra gate/approval ceilings.
    fn ticket(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        ticket: &TicketLink,
        proposal: &Value,
        built: &BuiltCandidate,
    ) -> Result<TicketRules>;
}
/// Operator-pinned signer for a fresh dispatch. Preparation runs after the
/// Store commits its signing claim and releases the writer and Kernel locks.
/// Return the exact signed patch without transmitting or applying it. The
/// callback must be bounded. A failed or abandoned call is never retried.
pub trait PromotionBoundary: Send + Sync {
    /// Invoke the consumed Kernel callback only after preparation; no key use before it.
    /// The callback performs receiver I/O before acquiring the sole Store writer,
    /// then checks complete restore eligibility at the actual key invocation.
    /// Unsupported signers refuse; prepare() is never a restore fallback.
    /// ```compile_fail
    /// fn retry(sign: coglet_hub::kernel::promotion::RestoreSignOnce<'_>, key: &coglet_hub::kernel::promotion::RestoreSigningKey) {
    ///     let _ = sign(key);
    ///     let _ = sign(key); // FnOnce: even a failed key invocation is consumed
    /// }
    /// ```
    fn prepare_restore(
        &self,
        _binding: &GateBinding,
        _generation: u64,
        _sign: super::RestoreSignOnce<'_>,
    ) -> Result<()> {
        Err(Error::Denied)
    }
    fn prepare(&self, binding: &GateBinding, generation: u64) -> Result<BoundaryIntent>;
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoundaryIntent {
    pub patch: Vec<u8>,
    pub sha256: String,
    /// Relative /code snapshot, hash-bound to the proposal base. Initial staging
    /// has no base and requires an empty map; private namespaces never enter it.
    pub base_files: BTreeMap<String, String>,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    // Keep existing Store layout/transactions. Historical SQL column names
    // live_commit and bundle now carry /code tree identity and exact signed
    // Patch bytes respectively; they do not reintroduce Git publication.
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_receipts(actor TEXT NOT NULL,target TEXT NOT NULL,id TEXT NOT NULL,input BLOB NOT NULL,context TEXT NOT NULL,response BLOB NOT NULL,PRIMARY KEY(actor,target,id));
      CREATE TABLE IF NOT EXISTS promotion_proposals(id TEXT PRIMARY KEY,target TEXT NOT NULL,actor TEXT NOT NULL,context TEXT NOT NULL,input BLOB NOT NULL,wasm TEXT NOT NULL,signature_ref TEXT NOT NULL,state TEXT NOT NULL);
      CREATE UNIQUE INDEX IF NOT EXISTS promotion_one_pending ON promotion_proposals(target) WHERE state IN ('proposed','activating');
      CREATE TABLE IF NOT EXISTS promotion_state(target TEXT PRIMARY KEY,generation TEXT NOT NULL,live_commit TEXT,proposal TEXT,state TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS promotion_outbox(operation_id TEXT PRIMARY KEY,target TEXT NOT NULL,proposal TEXT NOT NULL,generation TEXT NOT NULL,actor TEXT NOT NULL,context TEXT NOT NULL,intent BLOB NOT NULL,bundle BLOB NOT NULL);
      CREATE TABLE IF NOT EXISTS promotion_outbox_bases(operation_id TEXT PRIMARY KEY,files BLOB NOT NULL);
      CREATE TABLE IF NOT EXISTS promotion_outbox_commitments(operation_id TEXT PRIMARY KEY,intent_sha256 BLOB NOT NULL);
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_commitments_no_replace BEFORE INSERT ON promotion_outbox_commitments WHEN EXISTS(SELECT 1 FROM promotion_outbox_commitments WHERE operation_id=NEW.operation_id) BEGIN SELECT RAISE(ABORT,'retained command commitment'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_no_replace BEFORE INSERT ON promotion_outbox WHEN EXISTS(SELECT 1 FROM promotion_outbox WHERE operation_id=NEW.operation_id) BEGIN SELECT RAISE(ABORT,'retained command'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_bases_no_replace BEFORE INSERT ON promotion_outbox_bases WHEN EXISTS(SELECT 1 FROM promotion_outbox_bases WHERE operation_id=NEW.operation_id) BEGIN SELECT RAISE(ABORT,'retained command base'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_commitments_no_update BEFORE UPDATE ON promotion_outbox_commitments BEGIN SELECT RAISE(ABORT,'immutable command commitment'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_commitments_no_delete BEFORE DELETE ON promotion_outbox_commitments BEGIN SELECT RAISE(ABORT,'retained command commitment'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_no_update BEFORE UPDATE ON promotion_outbox BEGIN SELECT RAISE(ABORT,'immutable command'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_no_delete BEFORE DELETE ON promotion_outbox BEGIN SELECT RAISE(ABORT,'retained command'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_bases_no_update BEFORE UPDATE ON promotion_outbox_bases BEGIN SELECT RAISE(ABORT,'immutable command base'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_outbox_bases_no_delete BEFORE DELETE ON promotion_outbox_bases BEGIN SELECT RAISE(ABORT,'retained command base'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_proposals_immutable_input BEFORE UPDATE OF id,target,actor,context,input,wasm,signature_ref ON promotion_proposals BEGIN SELECT RAISE(ABORT,'immutable proposal'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_receipts_no_update BEFORE UPDATE ON promotion_receipts BEGIN SELECT RAISE(ABORT,'immutable receipt'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_receipts_no_delete BEFORE DELETE ON promotion_receipts BEGIN SELECT RAISE(ABORT,'retained receipt'); END;")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_unsigned_intents_v1(
        operation_id TEXT PRIMARY KEY NOT NULL,target TEXT NOT NULL,proposal TEXT NOT NULL,
        generation TEXT NOT NULL,actor TEXT NOT NULL,context TEXT NOT NULL,
        intent BLOB NOT NULL,intent_sha256 BLOB NOT NULL) WITHOUT ROWID;
      CREATE TRIGGER IF NOT EXISTS promotion_unsigned_intent_no_replace BEFORE INSERT ON promotion_unsigned_intents_v1
        WHEN EXISTS(SELECT 1 FROM promotion_unsigned_intents_v1 WHERE operation_id=NEW.operation_id)
        BEGIN SELECT RAISE(ABORT,'retained unsigned promotion'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_unsigned_intent_no_update BEFORE UPDATE ON promotion_unsigned_intents_v1
        BEGIN SELECT RAISE(ABORT,'immutable unsigned promotion'); END;
      CREATE TRIGGER IF NOT EXISTS promotion_unsigned_intent_no_delete BEFORE DELETE ON promotion_unsigned_intents_v1
        BEGIN SELECT RAISE(ABORT,'retained unsigned promotion'); END;")?;
    db.prepare("SELECT operation_id,target,proposal,generation,actor,context,intent,intent_sha256 FROM promotion_unsigned_intents_v1 LIMIT 0")?;
    db.prepare("SELECT operation_id,target,proposal,generation,actor,context,intent,bundle FROM promotion_outbox LIMIT 0")?;
    db.prepare("SELECT operation_id,files FROM promotion_outbox_bases LIMIT 0")?;
    db.prepare("SELECT operation_id,intent_sha256 FROM promotion_outbox_commitments LIMIT 0")?;
    Ok(())
}
pub(super) fn id() -> String {
    // OS-random key material used only as a common-grammar random opaque ID.
    hex::encode(&iroh::SecretKey::generate().to_bytes()[..16])
}
pub(super) fn text<'a>(v: &'a Value, field: &str) -> Result<&'a str> {
    v[field].as_str().ok_or(Error::Invalid)
}
pub(super) fn response(v: &Value, result: std::result::Result<Value, &'static str>) -> Value {
    let mut out = json!({"version":"0.1","correlation_id":v["correlation_id"],"op":v["op"],"ok":result.is_ok()});
    match result {
        Ok(value) => out["result"] = value,
        Err(code) => out["error"] = json!({"code":code,"message":code}),
    }
    out
}
fn reason(error: &Error) -> &'static str {
    match error {
        Error::Conflict(_) => "conflict",
        Error::Invalid => "invalid_argument",
        Error::Denied => "permission_denied",
        Error::Authority(e) => match e {
            coglet_proto::authority::AuthorityError::Unauthenticated => "unauthenticated",
            coglet_proto::authority::AuthorityError::PermissionDenied => "permission_denied",
            coglet_proto::authority::AuthorityError::ResourceExhausted => "resource_exhausted",
            coglet_proto::authority::AuthorityError::InvalidArgument => "invalid_argument",
            coglet_proto::authority::AuthorityError::Storage => "unavailable",
        },
        _ => "unavailable",
    }
}
pub(super) fn validate(v: &Value) -> Result<()> {
    let op = text(v, "op")?;
    let fields: &[&str] = match op {
        "propose" => &[
            "version",
            "correlation_id",
            "op",
            "coglet",
            "candidate",
            "base",
            "expected_generation",
            "policy_revision",
            "gates",
            "approval_ref",
        ],
        "promote" => &[
            "version",
            "correlation_id",
            "op",
            "coglet",
            "proposal_id",
            "expected_generation",
        ],
        _ => return Err(Error::Invalid),
    };
    if v["version"] != "0.1"
        || v.as_object()
            .ok_or(Error::Invalid)?
            .keys()
            .any(|k| !fields.contains(&k.as_str()))
        || v["expected_generation"].as_u64().is_none()
        || (op == "propose"
            && (!v.as_object().unwrap().contains_key("base")
                || !super::lower_hex(text(v, "candidate")?, &[64])
                || (!v["base"].is_null()
                    && !super::lower_hex(text(v, "base")?, &[text(v, "candidate")?.len()]))
                || !super::super::valid("correlation-id", &v["policy_revision"])
                || v.get("approval_ref")
                    .is_some_and(|r| r.as_str().is_none_or(str::is_empty))))
        || (op == "promote" && !super::super::valid("correlation-id", &v["proposal_id"]))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
pub(super) fn check_artifacts(
    policy: &Policy,
    v: &Value,
    caller: &PromotionCaller,
    repo: &str,
    authority: &dyn PromotionAuthority,
) -> Result<(GateBinding, BuiltCandidate)> {
    let mut binding = GateBinding {
        coglet: text(v, "coglet")?.into(),
        repo: repo.into(),
        candidate: text(v, "candidate")?.into(),
        base: v["base"].as_str().map(str::to_owned),
        policy_revision: text(v, "policy_revision")?.into(),
        wasm_sha256: String::new(),
    };
    let built = authority.built_candidate(&binding)?;
    if !super::lower_hex(&built.wasm_sha256, &[64]) || built.signature_ref.is_empty() {
        return Err(Error::Denied);
    }
    binding.wasm_sha256 = built.wasm_sha256.clone();
    authority.compatibility(&binding, &built)?;
    let mut effective = policy.clone();
    if let Some(ticket) = &caller.ticket {
        let rules = authority.ticket(caller, &binding, ticket, v, &built)?;
        if rules.required.len() > 2 {
            return Err(Error::Invalid);
        }
        let mut seen = std::collections::BTreeSet::new();
        for requirement in rules.required {
            if requirement.suite.is_empty()
                || requirement.max_age_ms == 0
                || !seen.insert(requirement.kind)
            {
                return Err(Error::Invalid);
            }
            if let Some(old) = effective
                .0
                .gates
                .iter_mut()
                .find(|g| g.kind == requirement.kind)
            {
                if old.suite != requirement.suite {
                    return Err(Error::Denied);
                }
                old.max_age_ms = old.max_age_ms.min(requirement.max_age_ms);
            } else {
                effective.0.gates.push(requirement);
            }
        }
        effective.0.human_approval |= rules.human_approval;
    }
    effective.verify_reports(&v["gates"], &binding, authority.now_ms()?, authority)?;
    if effective.0.human_approval || v.get("approval_ref").is_some() {
        authority.approval_proposal(caller, &binding, v)?;
    }
    Ok((binding, built))
}
fn artifact_refs(v: &Value, built: &BuiltCandidate, caller: &PromotionCaller) -> Vec<String> {
    let mut refs = vec![built.signature_ref.clone()];
    refs.extend(
        v["gates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["evidence_ref"].as_str().map(str::to_owned)),
    );
    if let Some(approval) = v["approval_ref"].as_str() {
        refs.push(approval.into());
    }
    if let Some(ticket) = &caller.ticket {
        refs.push(ticket.evidence_ref.clone());
    }
    refs
}
fn receipt(
    tx: &Transaction<'_>,
    caller: &PromotionCaller,
    v: &Value,
    bytes: &[u8],
    context: &str,
    reply: &Value,
) -> Result<Vec<u8>> {
    let encoded = wire::encode(reply).map_err(|_| Error::Invalid)?;
    if tx.execute(
        "INSERT INTO promotion_receipts VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            caller.actor,
            text(v, "coglet")?,
            text(v, "correlation_id")?,
            bytes,
            context,
            encoded
        ],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(encoded)
}
impl Kernel {
    /// Local-only proposal/promote admission. Adapter selection and caller
    /// authentication belong to the trusted operator, never an incoming request.
    /// Returns exact retained deterministic-CBOR receipts. Invalid envelopes with
    /// no safe dedupe scope are refused before receipt allocation. No live code
    /// moves here; even an activating receipt is only durable unsigned intent admission.
    pub async fn promotion_request(
        &self,
        caller: PromotionCaller,
        bytes: Vec<u8>,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<Vec<u8>> {
        self.promotion_request_inner(caller, bytes, authority, None)
            .await
    }
    /// Trusted-local embedding only: sample the opaque basis outside the Store
    /// writer. Exact adopted initial or retained stable provenance must match;
    /// a subsequent applied receipt alone is insufficient.
    /// This is unsigned admission, not a signing claim or runtime acceptance.
    pub async fn promotion_request_installed(
        &self,
        caller: PromotionCaller,
        bytes: Vec<u8>,
        basis: coglet_runtime::InstalledPatchBasis,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<Vec<u8>> {
        self.promotion_request_inner(caller, bytes, authority, Some(basis))
            .await
    }
    async fn promotion_request_inner(
        &self,
        caller: PromotionCaller,
        bytes: Vec<u8>,
        authority: Arc<dyn PromotionAuthority>,
        basis: Option<coglet_runtime::InstalledPatchBasis>,
    ) -> Result<Vec<u8>> {
        if bytes.len() > 65536 {
            return Err(Error::Full);
        }
        let v = wire::decode(&bytes).map_err(|_| Error::Invalid)?;
        if !super::super::valid("source-id", &json!(caller.actor))
            || !super::super::valid("coglet-id", &v["coglet"])
            || !super::super::valid("correlation-id", &v["correlation_id"])
            || !["propose", "promote"].contains(&text(&v, "op")?)
            || caller.ticket.as_ref().is_some_and(|t| {
                t.revision == 0
                    || t.evidence_ref.is_empty()
                    || !super::super::valid("correlation-id", &json!(t.ticket_id))
            })
        {
            return Err(Error::Invalid);
        }
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_|Error::Denied)?;
            let target = text(&v,"coglet")?;
            let op = text(&v,"op")?;
            let context = serde_json::to_string(&caller)?;
            let tx = s.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Retry returns the original receipt, not a fresh authority decision.
            // It grants no new effect; dispatch independently reauthorizes.
            let saved: Option<(Vec<u8>,String,Vec<u8>)> = tx.query_row(
                "SELECT input,context,response FROM promotion_receipts WHERE actor=?1 AND target=?2 AND id=?3",
                params![caller.actor,target,text(&v,"correlation_id")?],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            if let Some((old, old_context, reply)) = saved {
                return if old==bytes && old_context==context { Ok(reply) }
                    else { wire::encode(&response(&v,Err("conflict"))).map_err(|_|Error::Invalid) };
            }
            // A signing reservation owns this dedupe scope even when a later
            // conflicting request is malformed or switches operation kind. Do
            // not let such a request allocate a replacement rejection receipt.
            let reserved: Option<(Vec<u8>,String)> = tx.query_row(
                "SELECT input,context FROM promotion_signing_reservations WHERE actor=?1 AND target=?2 AND request_id=?3",
                params![caller.actor,target,text(&v,"correlation_id")?],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((old,old_context)) = reserved {
                return if old==bytes && old_context==context { Err(Error::Full) }
                    else { wire::encode(&response(&v,Err("conflict"))).map_err(|_|Error::Invalid) };
            }
            // Reserve the operation and burn its generation before admission.
            // Refusals can leave gaps, and abandoned IDs remain reserved.
            let (tx, reservation) = if op == "promote" && validate(&v).is_ok() {
                drop(tx);
                let reservation = match super::reservation::reserve(&mut s.store.db, &caller.actor, target,
                    text(&v,"correlation_id")?, &bytes, &context,
                    basis.as_ref().map(|basis| super::reservation::InstalledReservation {
                        hub:s.hub, caller:&caller, request:&v, basis, clock:&*s.clock,
                    })) {
                    Ok(super::reservation::Outcome::Reserved(r)) => Some(r),
                    Ok(super::reservation::Outcome::Replay(reply)) => return Ok(reply),
                    Ok(super::reservation::Outcome::Conflict) => return wire::encode(&response(&v,Err("conflict"))).map_err(|_|Error::Invalid),
                    Ok(super::reservation::Outcome::Exhausted) => None, // retain an overflow refusal, never sign
                    Err(e) => return Err(e),
                };
                (s.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?, reservation)
            } else { (tx, None) };
            let snapshot: Option<(String,Option<String>,Option<String>)> = tx.query_row("SELECT generation,live_commit,proposal FROM promotion_state WHERE target=?1",[target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let mut audit_generation = snapshot.as_ref().map_or(Ok(0),|s|s.0.parse::<u64>().map_err(|_|Error::Invalid))?;
            let before_commit = snapshot.as_ref().and_then(|s|s.1.clone());
            let mut audit_proposal = snapshot.and_then(|s|s.2);
            let mut audit_revision: Option<String> = tx.query_row("SELECT revision FROM policy_current WHERE target=?1",[target],|r|r.get(0)).optional()?;
            let mut evidence_refs: Vec<String> = Vec::new();
            tx.execute_batch("SAVEPOINT promotion_admission")?;
            let admission = (|| -> Result<_> {
                validate(&v)?;
                let r = registration::load(&tx,target)?;
                let initial_now = (s.clock)().ok_or(Error::Denied)?;
                registration::check(&tx,s.hub,&r,initial_now)?;
                if let Some(basis) = &basis {
                    super::installed_basis::check(&tx,s.hub,&caller,&v,basis,initial_now)?;
                }
                let witness = authority.authorize(&caller,target,op)?;
                if witness.is_empty() { return Err(Error::Denied); }
                if let Some(t) = &caller.ticket {
                    let ended: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",params![caller.actor,t.ticket_id],|r|r.get(0))?;
                    if ended { return Err(Error::Denied); }
                }
                let (role, repo, revision, document): (String,String,String,Vec<u8>) = tx.query_row(
                    "SELECT b.role,b.repo,c.revision,p.document FROM policy_registry b JOIN policy_current c ON c.target=b.target JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision WHERE b.target=?1",[target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(Error::Denied)?;
                let policy = Policy::parse(&wire::decode(&document).map_err(|_|Error::Invalid)?,&role)?;
                if policy.coglet()!=target || policy.revision()!=revision { return Err(Error::Denied); }
                tx.execute("INSERT OR IGNORE INTO promotion_state VALUES(?1,'0',NULL,NULL,'empty')",[target])?;
                let (generation, live, pending, state): (String,Option<String>,Option<String>,String) = tx.query_row(
                    "SELECT generation,live_commit,proposal,state FROM promotion_state WHERE target=?1",[target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
                let generation: u64 = generation.parse().map_err(|_|Error::Invalid)?;
                if v["expected_generation"].as_u64()!=Some(generation) { return Err(Error::Conflict(generation)); }
                let result = if op=="propose" {
                    if !["empty","baseline","stable"].contains(&state.as_str()) || pending.is_some() || v["base"]!=json!(live) || v["policy_revision"]!=revision { return Err(Error::Conflict(generation)); }
                    let (_,built) = check_artifacts(&policy,&v,&caller,&repo,authority.as_ref())?;
                    let proposal = id();
                    tx.execute("INSERT INTO promotion_proposals VALUES(?1,?2,?3,?4,?5,?6,?7,'proposed')",params![proposal,target,caller.actor,context,bytes,built.wasm_sha256,built.signature_ref])?;
                    let changed = tx.execute("UPDATE promotion_state SET proposal=?1,state='proposed' WHERE target=?2 AND generation=?3 AND state=?4 AND proposal IS NULL",params![proposal,target,generation.to_string(),state])?;
                    if changed!=1 { return Err(Error::Conflict(generation)); }
                    evidence_refs=artifact_refs(&v,&built,&caller);
                    audit_proposal=Some(proposal.clone());
                    json!({"proposal_id":proposal,"state":"proposed"})
                } else {
                    if state!="proposed" || pending.as_deref()!=v["proposal_id"].as_str() { return Err(Error::Conflict(generation)); }
                    let proposal = text(&v,"proposal_id")?;
                    let (original, original_context, wasm, signature): (Vec<u8>,String,String,String) = tx.query_row(
                        "SELECT input,context,wasm,signature_ref FROM promotion_proposals WHERE id=?1 AND target=?2 AND state='proposed'",
                        params![proposal,target],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(Error::Conflict(generation))?;
                    let original = wire::decode(&original).map_err(|_|Error::Invalid)?;
                    let origin: PromotionCaller = serde_json::from_str(&original_context)?;
                    if original["policy_revision"]!=revision || original["base"]!=json!(live) { return Err(Error::Conflict(generation)); }
                    let origin_witness = authority.authorize(&origin,target,"propose")?;
                    if origin_witness.is_empty() { return Err(Error::Denied); }
                    if let Some(t) = &origin.ticket {
                        let ended: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",params![origin.actor,t.ticket_id],|r|r.get(0))?;
                        if ended { return Err(Error::Denied); }
                    }
                    let (binding,built) = check_artifacts(&policy,&original,&origin,&repo,authority.as_ref())?;
                    if built.wasm_sha256!=wasm || built.signature_ref!=signature { return Err(Error::Denied); }
                    let reserved = reservation.as_ref().ok_or(Error::Full)?;
                    let next = reserved.generation;
                    if next <= generation { return Err(Error::Conflict(generation)); }
                    let operation_id = &reserved.operation_id;
                    let retained = wire::encode(&json!({"domain":super::dispatch_check::UNSIGNED_DOMAIN,"operation_id":operation_id,"binding":{
                        "coglet":binding.coglet,"repo":binding.repo,"candidate":binding.candidate,"base":binding.base,
                        "policy_revision":binding.policy_revision,"wasm_sha256":binding.wasm_sha256},
                        "proposal_request":original,"proposal_context":origin,"promote_request":v,"promote_context":caller,
                        "signature_ref":signature,"device":r.device,"role":role,"policy_sha256":hex::encode(Sha256::digest(&document))})).map_err(|_|Error::Full)?;
                    if retained.len() > super::dispatch_check::MAX_INTENT { return Err(Error::Full); }
                    let rows = tx.execute("INSERT INTO promotion_unsigned_intents_v1 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![operation_id,target,proposal,next.to_string(),caller.actor,context,retained,&Sha256::digest(&retained)[..]])?;
                    if rows != 1 { return Err(Error::Storage(rusqlite::Error::StatementChangedRows(rows))); }
                    if tx.execute("UPDATE promotion_state SET generation=?1,state='activating' WHERE target=?2 AND generation=?3 AND state='proposed' AND proposal=?4",params![next.to_string(),target,generation.to_string(),proposal])?!=1 { return Err(Error::Conflict(generation)); }
                    if tx.execute("UPDATE promotion_proposals SET state='activating' WHERE id=?1 AND state='proposed'",[proposal])? != 1 {
                        return Err(Error::Conflict(generation));
                    }
                    if authority.authorize(&origin,target,"propose")? != origin_witness { return Err(Error::Conflict(generation)); }
                    evidence_refs=artifact_refs(&original,&built,&origin);
                    audit_generation=next;
                    json!({"proposal_id":proposal,"state":"activating"})
                };
                if authority.authorize(&caller,target,op)? != witness { return Err(Error::Conflict(generation)); }
                Ok((result,r,initial_now,revision))
            })();
            // Sample after the last callback, including audit time observation.
            // An audit clock error aborts the outer transaction as before.
            let (admission, observed_at) = match admission {
                Ok((result,r,initial_now,revision)) => {
                    let observed_at = authority.now_ms()?;
                    let eligibility = (s.clock)().filter(|now| *now >= initial_now).ok_or(Error::Denied)
                        .and_then(|now| registration::check(&tx,s.hub,&r,now));
                    if eligibility.is_ok() { audit_revision=Some(revision); }
                    (eligibility.map(|()| result), Some(observed_at))
                },
                Err(e) => (Err(e), None),
            };
            // Semantic refusals retain an audited receipt but no partial state.
            if admission.is_err() { tx.execute_batch("ROLLBACK TO promotion_admission")?; }
            tx.execute_batch("RELEASE promotion_admission")?;
            let (reply, phase) = match admission {
                Ok(result) => (response(&v,Ok(result)),"admitted"),
                Err(Error::Storage(e)) => return Err(Error::Storage(e)),
                Err(e @ Error::Authority(coglet_proto::authority::AuthorityError::Storage)) => return Err(e),
                Err(e) => {
                    evidence_refs.clear();
                    let snapshot: Option<(String,Option<String>)> = tx.query_row("SELECT generation,proposal FROM promotion_state WHERE target=?1",[target],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                    audit_generation=snapshot.as_ref().map_or(Ok(0),|s|s.0.parse::<u64>().map_err(|_|Error::Invalid))?;
                    audit_proposal=snapshot.and_then(|s|s.1);
                    (response(&v,Err(reason(&e))),"rejected")
                },
            };
            let observed_at = match observed_at {
                Some(now) => now,
                None => authority.now_ms()?,
            };
            audit(&tx,json!({"version":"0.1","audit_id":id(),"correlation_id":v["correlation_id"],"coglet":target,
                "actor":caller.actor,"operation":op,"phase":phase,"generation":audit_generation,
                "observed_at_ms":observed_at,"proposal_id":audit_proposal,"before_commit":before_commit,"after_commit":before_commit,
                "policy_revision":audit_revision,"reason":if phase=="admitted" {"admitted"} else {reply["error"]["code"].as_str().unwrap_or("unavailable")},
                "evidence_refs":evidence_refs}))?;
            let encoded = receipt(&tx,&caller,&v,&bytes,&context,&reply)?;
            tx.commit()?;
            Ok(encoded)
        }).await
    }
}
