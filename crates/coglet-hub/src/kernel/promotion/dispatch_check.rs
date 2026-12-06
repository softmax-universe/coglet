//! Shared revalidation of unsigned promotion intents and exact signed commands.
use super::admission::{check_artifacts, response, text, validate};
use super::{
    BoundaryIntent, BuiltCandidate, GateBinding, Policy, PromotionAuthority, PromotionCaller,
    registration,
};
use crate::{Error, Kernel, Registration, Result};
use coglet_proto::{
    manage_patch::{Candidate, MAX_PATCH, Patch, PatchError},
    wire,
};
use iroh::EndpointId;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

pub(super) const MAX_BASE_JSON: usize = 64 * 1024 * 1024;
const MAX_POLICY_CBOR: i64 = 65_536;
pub(super) const MAX_INTENT: usize = wire::MAX_FRAME;
pub(super) const UNSIGNED_DOMAIN: &str = "coglet.promotion.unsigned/v1";
const SIGNED_DOMAIN: &str = "coglet.promotion.dispatch-signed/v1";
// Each text byte in the retained CBOR context can use up to six bytes after
// JSON escaping in the duplicate SQL context column.
const MAX_CONTEXT_JSON: usize = 6 * MAX_INTENT;

const MAX_BASE_FILES: usize = 4096;

fn valid_base_entry(path: &str, bytes: &str) -> bool {
    path.len() < 32 * 129
        && path.split('/').count() <= 32
        && path.split('/').all(|part| {
            (1..=128).contains(&part.len())
                && !matches!(part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
        && bytes.len() <= MAX_BASE_JSON
        && bytes.len().is_multiple_of(2)
        && bytes
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_base_paths(files: &BTreeMap<String, String>) -> Result<()> {
    for path in files.keys() {
        if path
            .match_indices('/')
            .any(|(i, _)| files.contains_key(&path[..i]))
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

pub(super) fn encode_base(files: &BTreeMap<String, String>) -> Result<Vec<u8>> {
    if files.len() > MAX_BASE_FILES {
        return Err(Error::Full);
    }
    // Valid paths and lowercase hex require no JSON escaping.
    let mut size = 2usize + files.len().saturating_sub(1);
    for (path, bytes) in files {
        if !valid_base_entry(path, bytes) {
            return Err(Error::Invalid);
        }
        size = size
            .checked_add(path.len() + bytes.len() + 5)
            .filter(|size| *size <= MAX_BASE_JSON)
            .ok_or(Error::Full)?;
    }
    check_base_paths(files)?;
    Ok(serde_json::to_vec(files)?)
}

fn decode_base(encoded: &[u8]) -> Result<BTreeMap<String, String>> {
    struct BaseVisitor;
    impl<'de> Visitor<'de> for BaseVisitor {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded map of code paths to lowercase hex")
        }

        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut files = BTreeMap::new();
            while let Some(path) = map.next_key::<String>()? {
                if files.len() == MAX_BASE_FILES {
                    return Err(A::Error::custom("too many base files"));
                }
                if files.contains_key(&path) {
                    return Err(A::Error::custom("duplicate base path"));
                }
                let bytes = map.next_value::<String>()?;
                if !valid_base_entry(&path, &bytes) {
                    return Err(A::Error::custom("invalid base entry"));
                }
                files.insert(path, bytes);
            }
            Ok(files)
        }
    }

    if encoded.len() > MAX_BASE_JSON {
        return Err(Error::Full);
    }
    let mut decoder = serde_json::Deserializer::from_slice(encoded);
    let files = decoder.deserialize_map(BaseVisitor)?;
    decoder.end()?;
    if encode_base(&files)? != encoded {
        return Err(Error::Invalid);
    }
    Ok(files)
}

#[derive(PartialEq, Eq)]
struct Metadata {
    proposal: String,
    generation: String,
    actor: String,
    context: String,
    intent: Vec<u8>,
}

struct Retained {
    metadata: Metadata,
    bundle: Vec<u8>,
    base: Vec<u8>,
}

impl Retained {
    fn load(tx: &Transaction<'_>, target: &str, operation_id: &str) -> Result<Self> {
        tx.query_row(
            "SELECT o.proposal,o.generation,o.actor,o.context,o.intent,o.bundle,b.files
             FROM promotion_outbox o JOIN promotion_outbox_bases b USING(operation_id)
             WHERE o.target=?1 AND o.operation_id=?2
               AND length(o.intent)<=?3 AND length(o.bundle) BETWEEN 1 AND ?4
               AND length(b.files) BETWEEN 2 AND ?5
               AND length(CAST(o.context AS BLOB))<=?6
               AND length(CAST(o.proposal AS BLOB))=32
               AND length(CAST(o.actor AS BLOB)) BETWEEN 68 AND 72
               AND length(CAST(o.generation AS BLOB)) BETWEEN 1 AND 20",
            params![
                target,
                operation_id,
                MAX_INTENT as i64,
                MAX_PATCH as i64,
                MAX_BASE_JSON as i64,
                MAX_CONTEXT_JSON as i64
            ],
            |r| {
                Ok(Self {
                    metadata: Metadata {
                        proposal: r.get(0)?,
                        generation: r.get(1)?,
                        actor: r.get(2)?,
                        context: r.get(3)?,
                        intent: r.get(4)?,
                    },
                    bundle: r.get(5)?,
                    base: r.get(6)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::Denied)
    }
}

fn exact_receipt(
    tx: &Transaction<'_>,
    request: &Value,
    caller: &PromotionCaller,
    proposal: &str,
    state: &str,
) -> Result<()> {
    let input = wire::encode(request).map_err(|_| Error::Invalid)?;
    let context = serde_json::to_string(caller)?;
    let reply = wire::encode(&response(
        request,
        Ok(json!({"proposal_id":proposal,"state":state})),
    ))
    .map_err(|_| Error::Invalid)?;
    tx.query_row(
        "SELECT 1 FROM promotion_receipts
         WHERE actor=?1 AND target=?2 AND id=?3 AND input=?4 AND context=?5 AND response=?6",
        params![
            caller.actor,
            text(request, "coglet")?,
            text(request, "correlation_id")?,
            input,
            context,
            reply
        ],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)
}

fn original_request(
    request: &Value,
    caller: &PromotionCaller,
    target: &str,
    op: &str,
) -> Result<()> {
    validate(request)?;
    if request["op"] != op
        || request["coglet"] != target
        || !super::super::valid("correlation-id", &request["correlation_id"])
        || !super::super::valid("source-id", &json!(caller.actor))
        || caller.ticket.as_ref().is_some_and(|t| {
            t.revision == 0
                || t.evidence_ref.is_empty()
                || !super::super::valid("correlation-id", &json!(t.ticket_id))
        })
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn unended(tx: &Transaction<'_>, caller: &PromotionCaller) -> Result<()> {
    if let Some(ticket) = &caller.ticket {
        let ended: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",
            params![caller.actor, ticket.ticket_id],
            |r| r.get(0),
        )?;
        if ended {
            return Err(Error::Denied);
        }
    }
    Ok(())
}

fn canonical_u64(value: &str) -> Result<u64> {
    let parsed: u64 = value.parse().map_err(|_| Error::Invalid)?;
    if parsed.to_string() != value {
        return Err(Error::Invalid);
    }
    Ok(parsed)
}

impl Kernel {
    /// Revalidate a retained command under the State and boundary locks and the
    /// sole Store's IMMEDIATE transaction. No bytes or send/sign/activation
    /// capability leave this check. Enrollment and exact signed delegation
    /// share the Store snapshot. External artifact and actor authority calls
    /// are fresh observations. Callbacks must avoid shared Authority locks,
    /// Store writes and reentry into the Kernel while the writer is held.
    pub async fn check_promotion_dispatch(
        &self,
        target: &str,
        operation_id: &str,
        expected_device: EndpointId,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<()> {
        validate_ids(target, operation_id)?;
        let (target, operation_id) = (target.to_owned(), operation_id.to_owned());
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let tx = s
                .store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            check(
                &tx,
                &target,
                &operation_id,
                expected_device,
                authority.as_ref(),
                s.hub,
                s.clock.as_ref(),
                false,
            )
            .map(drop)
            // The read-only transaction rolls back before the boundary unlocks.
        })
        .await
    }
}

pub(super) fn validate_ids(target: &str, operation_id: &str) -> Result<()> {
    if !super::super::valid("coglet-id", &json!(target))
        || !super::super::valid("correlation-id", &json!(operation_id))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[cfg(unix)]
pub(super) struct ProbationIdentity {
    pub(super) proposal: String,
    pub(super) base: Option<String>,
}

/// Historical code identity only. No socket, local principal, lease or current
/// dispatch authority is manufactured when checking retained stable provenance.
#[cfg(unix)]
pub(super) struct CodeBinding<'a> {
    pub target: &'a str,
    pub actor: &'a str,
    pub ticket: Option<&'a str>,
    pub commit: &'a str,
    pub executable_sha256: &'a str,
    pub generation: u64,
    pub router: &'a str,
}

#[cfg(unix)]
impl<'a> From<&'a super::local_applied::AppliedBinding> for CodeBinding<'a> {
    fn from(b: &'a super::local_applied::AppliedBinding) -> Self {
        Self {
            target: &b.target,
            actor: &b.actor,
            ticket: b.ticket.as_deref(),
            commit: &b.commit,
            executable_sha256: &b.executable_sha256,
            generation: b.generation,
            router: &b.router,
        }
    }
}

#[cfg(unix)]
pub(super) fn probation_binding(
    tx: &Transaction<'_>,
    operation: &str,
    binding: &super::local_applied::AppliedBinding,
    device: EndpointId,
) -> Result<ProbationIdentity> {
    historical_binding(tx, operation, &binding.into(), device)
}

#[cfg(unix)]
pub(super) fn historical_binding(
    tx: &Transaction<'_>,
    operation: &str,
    binding: &CodeBinding<'_>,
    device: EndpointId,
) -> Result<ProbationIdentity> {
    let (bytes, generation, proposal): (Vec<u8>, String, String) = tx
        .query_row(
            "SELECT o.intent,o.generation,o.proposal FROM promotion_outbox o
         JOIN promotion_outbox_commitments c USING(operation_id)
         WHERE o.operation_id=?1 AND o.target=?2 AND o.actor=?3
           AND length(o.intent) BETWEEN 1 AND ?4 AND length(o.generation) BETWEEN 1 AND 20
           AND length(o.proposal)=32",
            params![operation, binding.target, binding.actor, MAX_INTENT as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let intent = wire::decode(&bytes).map_err(|_| Error::Invalid)?;
    let caller: PromotionCaller = serde_json::from_value(intent["promote_context"].clone())?;
    let commitment = Sha256::digest(&bytes);
    tx.query_row(
        "SELECT 1 FROM promotion_outbox_commitments WHERE operation_id=?1 AND intent_sha256=?2",
        params![operation, &commitment[..]],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)?;
    if (intent.get("domain").is_some() && intent["domain"] != SIGNED_DOMAIN)
        || intent["operation_id"] != operation
        || intent["promote_request"]["proposal_id"] != proposal
        || intent["device"] != device.to_string()
        || intent["binding"]["coglet"] != binding.target
        || intent["binding"]["candidate"] != binding.commit
        || intent["binding"]["wasm_sha256"] != binding.executable_sha256
        || caller.actor != binding.actor
        || caller.ticket.as_ref().map(|t| t.ticket_id.as_str()) != binding.ticket
        || canonical_u64(&generation)? != binding.generation
    {
        return Err(Error::Denied);
    }
    let base = serde_json::from_value::<Option<String>>(intent["binding"]["base"].clone())?;
    Ok(ProbationIdentity { proposal, base })
}

/// Rebuild code for historical custody from the exact immutable command and
/// base authenticated at begin. This grants no fresh dispatch eligibility.
#[cfg(unix)]
pub(super) fn probation_code(
    tx: &Transaction<'_>,
    operation: &str,
    binding: &super::local_applied::AppliedBinding,
) -> Result<Vec<u8>> {
    historical_code(tx, operation, &binding.into())
}

#[cfg(unix)]
pub(super) fn historical_code(
    tx: &Transaction<'_>,
    operation: &str,
    binding: &CodeBinding<'_>,
) -> Result<Vec<u8>> {
    let row = Retained::load(tx, binding.target, operation)?;
    let intent = wire::decode(&row.metadata.intent).map_err(|_| Error::Invalid)?;
    if intent.get("domain").is_some() && intent["domain"] != SIGNED_DOMAIN {
        return Err(Error::Denied);
    }
    let prior = intent["promote_request"]["expected_generation"]
        .as_u64()
        .ok_or(Error::Invalid)?;
    let patch = Patch::decode(&row.bundle).map_err(|_| Error::Invalid)?;
    if patch.value()["revision"] != binding.commit
        || patch.value()["generation"].as_u64() != Some(binding.generation)
    {
        return Err(Error::Denied);
    }
    let base = intent["binding"]["base"].as_str();
    let candidate = prepare_code(
        &patch,
        binding.router,
        binding.target,
        &row.base,
        base,
        prior,
        binding.executable_sha256,
    )?;
    encode_base(candidate.files())
}

pub(super) fn prepare_code(
    patch: &Patch,
    hub: &str,
    target: &str,
    encoded_base: &[u8],
    live: Option<&str>,
    prior: u64,
    wasm_sha256: &str,
) -> Result<Candidate> {
    let base_files = decode_base(encoded_base)?;
    if live.is_none() && !base_files.is_empty() {
        return Err(Error::Denied);
    }
    patch
        .prepare(hub, target, &base_files, live, prior, |files| {
            let wasm = files
                .get("bin/step.wasm")
                .and_then(|v| hex::decode(v).ok())
                .ok_or(PatchError::Invalid("executable"))?;
            if hex::encode(Sha256::digest(&wasm)) != wasm_sha256 {
                return Err(PatchError::Invalid("executable"));
            }
            Ok(())
        })
        .map_err(|_| Error::Denied)
}

pub(super) struct CheckedCommand {
    pub(super) context: Value,
    pub(super) bundle: Vec<u8>,
    pub(super) sha256: String,
    #[cfg(unix)]
    pub(super) policy_document: Vec<u8>,
    #[cfg(unix)]
    pub(super) policy: Policy,
}

pub(super) struct Eligibility<'a> {
    pub(super) target: &'a str,
    pub(super) operation: &'a str,
    pub(super) device: EndpointId,
    pub(super) authority: &'a dyn PromotionAuthority,
    pub(super) hub: EndpointId,
    pub(super) clock: &'a dyn Fn() -> Option<u64>,
}

struct AuthorityPins {
    registration: Registration,
    propose_revision: String,
    promote_revision: String,
    now: u64,
}

pub(super) struct SigningInput {
    row: Metadata,
    pub(super) binding: GateBinding,
    pub(super) generation: u64,
    pins: AuthorityPins,
}

impl Eligibility<'_> {
    fn unsigned(&self, tx: &Transaction<'_>) -> Result<Metadata> {
        let (row, commitment): (Metadata, Vec<u8>) = tx
            .query_row(
                "SELECT proposal,generation,actor,context,intent,intent_sha256
             FROM promotion_unsigned_intents_v1 WHERE operation_id=?1 AND target=?2
               AND length(intent) BETWEEN 1 AND ?3 AND length(intent_sha256)=32
               AND length(CAST(context AS BLOB))<=?4
               AND length(CAST(proposal AS BLOB))=32
               AND length(CAST(actor AS BLOB)) BETWEEN 68 AND 72
               AND length(CAST(generation AS BLOB)) BETWEEN 1 AND 20",
                params![
                    self.operation,
                    self.target,
                    MAX_INTENT as i64,
                    MAX_CONTEXT_JSON as i64
                ],
                |r| {
                    Ok((
                        Metadata {
                            proposal: r.get(0)?,
                            generation: r.get(1)?,
                            actor: r.get(2)?,
                            context: r.get(3)?,
                            intent: r.get(4)?,
                        },
                        r.get(5)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::Unavailable)?;
        if commitment != Sha256::digest(&row.intent)[..] {
            return Err(Error::Denied);
        }
        Ok(row)
    }

    /// Called in the same writer that claims the one-shot signing attempt.
    pub(super) fn signing_input(&self, tx: &Transaction<'_>) -> Result<SigningInput> {
        let row = self.unsigned(tx)?;
        let intent = wire::decode(&row.intent).map_err(|_| Error::Invalid)?;
        if intent["domain"] != UNSIGNED_DOMAIN || intent.get("intent").is_some() {
            return Err(Error::Denied);
        }
        let (binding, generation, pins, _) =
            validate_eligibility(self, tx, &row, &intent, None, false, 0)?;
        Ok(SigningInput {
            row,
            binding,
            generation,
            pins,
        })
    }

    /// Refresh the original decision after unlocked receiver I/O without
    /// reacquiring/rearming its one-shot signing claim.
    pub(super) fn recheck_signing_input(
        &self,
        tx: &Transaction<'_>,
        input: &SigningInput,
    ) -> Result<()> {
        super::dispatch::custody::require_signing_claim(tx, self.operation)?;
        let row = self.unsigned(tx)?;
        if row != input.row {
            return Err(Error::Denied);
        }
        let intent = wire::decode(&row.intent).map_err(|_| Error::Invalid)?;
        let (_, _, fresh, _) =
            validate_eligibility(self, tx, &row, &intent, None, false, input.pins.now)?;
        if fresh.registration != input.pins.registration
            || fresh.propose_revision != input.pins.propose_revision
            || fresh.promote_revision != input.pins.promote_revision
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Revalidate after signing and retain exact custody in the same writer.
    /// The caller must append the transport attempt and audit before commit.
    pub(super) fn retain(
        &self,
        tx: &Transaction<'_>,
        input: &SigningInput,
        signed: BoundaryIntent,
    ) -> Result<CheckedCommand> {
        super::dispatch::custody::require_signing_claim(tx, self.operation)?;
        let row = self.unsigned(tx)?;
        if row != input.row {
            return Err(Error::Denied);
        }
        if signed.patch.is_empty()
            || signed.patch.len() as u64 > MAX_PATCH
            || signed.sha256 != hex::encode(Sha256::digest(&signed.patch))
        {
            return Err(Error::Invalid);
        }
        let base = encode_base(&signed.base_files)?;
        let mut intent = wire::decode(&row.intent).map_err(|_| Error::Invalid)?;
        intent["domain"] = json!(SIGNED_DOMAIN);
        intent["intent"] =
            json!({"method":"manage.patch","sha256":signed.sha256,"size":signed.patch.len()});
        let bytes = wire::encode(&intent).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_INTENT {
            return Err(Error::Full);
        }
        let (_, _, fresh, command) = validate_eligibility(
            self,
            tx,
            &row,
            &intent,
            Some((signed.patch, &base)),
            false,
            input.pins.now,
        )?;
        let command = command.ok_or(Error::Denied)?;
        if fresh.registration != input.pins.registration
            || fresh.propose_revision != input.pins.propose_revision
            || fresh.promote_revision != input.pins.promote_revision
        {
            return Err(Error::Denied);
        }
        if tx.execute(
            "INSERT INTO promotion_outbox(operation_id,target,proposal,generation,actor,context,intent,bundle)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![self.operation,self.target,row.proposal,row.generation,row.actor,row.context,bytes,command.bundle],
        )? != 1
            || tx.execute("INSERT INTO promotion_outbox_bases VALUES(?1,?2)", params![self.operation, base])? != 1
            || tx.execute(
                "INSERT INTO promotion_outbox_commitments VALUES(?1,?2)",
                params![self.operation, &Sha256::digest(&bytes)[..]],
            )? != 1
        {
            return Err(Error::Unavailable);
        }
        Ok(command)
    }

    pub(super) fn check(&self, tx: &Transaction<'_>, receipt: bool) -> Result<CheckedCommand> {
        #[cfg(unix)]
        if super::restore::exists(tx, self.operation)? {
            return super::restore::check(self, tx, receipt);
        }
        let row = match Retained::load(tx, self.target, self.operation) {
            Ok(row) => row,
            Err(Error::Denied) if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM promotion_unsigned_intents_v1 WHERE operation_id=?1 AND target=?2)
                  AND NOT EXISTS(SELECT 1 FROM promotion_outbox WHERE operation_id=?1)",
                params![self.operation, self.target], |r| r.get::<_, bool>(0),
            )? => return Err(Error::Unavailable),
            Err(err) => return Err(err),
        };
        tx.query_row(
            "SELECT 1 FROM promotion_outbox_commitments WHERE operation_id=?1 AND intent_sha256=?2",
            params![self.operation, &Sha256::digest(&row.metadata.intent)[..]],
            |_| Ok(()),
        )
        .optional()?
        .ok_or(Error::Denied)?;
        let intent = wire::decode(&row.metadata.intent).map_err(|_| Error::Invalid)?;
        if intent["domain"] == SIGNED_DOMAIN {
            let unsigned = self.unsigned(tx)?;
            let mut reconstructed = intent.clone();
            reconstructed["domain"] = json!(UNSIGNED_DOMAIN);
            reconstructed
                .as_object_mut()
                .ok_or(Error::Invalid)?
                .remove("intent");
            if wire::encode(&reconstructed).map_err(|_| Error::Invalid)? != unsigned.intent
                || row.metadata.proposal != unsigned.proposal
                || row.metadata.generation != unsigned.generation
                || row.metadata.actor != unsigned.actor
                || row.metadata.context != unsigned.context
            {
                return Err(Error::Denied);
            }
            super::dispatch::custody::require_signing_claim(tx, self.operation)?;
        } else if intent.get("domain").is_some()
            || super::dispatch::custody::attempt(tx, self.operation)?.is_none()
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM promotion_unsigned_intents_v1 WHERE operation_id=?1)
                     OR EXISTS(SELECT 1 FROM promotion_dispatch_signing_v1 WHERE operation_id=?1)",
                [self.operation],
                |r| r.get::<_, bool>(0),
            )?
        {
            // Historical metadata is usable only for an already attempted
            // command. It is never upgraded or treated as a signing input.
            return Err(Error::Denied);
        }
        let (_, _, _, command) = validate_eligibility(
            self,
            tx,
            &row.metadata,
            &intent,
            Some((row.bundle, &row.base)),
            receipt,
            0,
        )?;
        let command = command.ok_or(Error::Denied)?;
        super::dispatch::custody::attempt(tx, self.operation)?
            .ok_or(Error::Denied)?
            .matches(
                &super::dispatch::patch_request(self.target, self.operation, &command),
                &command.sha256,
            )?;
        Ok(command)
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_eligibility(
    eligibility: &Eligibility<'_>,
    tx: &Transaction<'_>,
    row: &Metadata,
    intent: &Value,
    signed: Option<(Vec<u8>, &[u8])>,
    receipt: bool,
    minimum_now: u64,
) -> Result<(GateBinding, u64, AuthorityPins, Option<CheckedCommand>)> {
    let Eligibility {
        target,
        operation: operation_id,
        device: expected_device,
        authority,
        hub,
        clock,
    } = *eligibility;
    let proposal = &intent["proposal_request"];
    let promote = &intent["promote_request"];
    let proposer: PromotionCaller = serde_json::from_value(intent["proposal_context"].clone())?;
    let promoter: PromotionCaller = serde_json::from_value(intent["promote_context"].clone())?;
    original_request(proposal, &proposer, target, "propose")?;
    original_request(promote, &promoter, target, "promote")?;
    let admitted_generation = canonical_u64(&row.generation)?;
    let prior = promote["expected_generation"]
        .as_u64()
        .ok_or(Error::Invalid)?;
    if intent["operation_id"] != operation_id
        || promote["proposal_id"] != row.proposal
        || promoter.actor != row.actor
        || serde_json::to_string(&promoter)? != row.context
        || intent["proposal_context"] != serde_json::to_value(&proposer)?
        || intent["promote_context"] != serde_json::to_value(&promoter)?
        || proposal["expected_generation"].as_u64() != Some(prior)
        || admitted_generation <= prior
    {
        return Err(Error::Denied);
    }

    exact_receipt(tx, proposal, &proposer, &row.proposal, "proposed")?;
    exact_receipt(tx, promote, &promoter, &row.proposal, "activating")?;
    let expected_build = BuiltCandidate {
        wasm_sha256: text(&intent["binding"], "wasm_sha256")?.into(),
        signature_ref: text(intent, "signature_ref")?.into(),
    };
    tx.query_row(
        "SELECT 1 FROM promotion_proposals WHERE id=?1 AND target=?2 AND actor=?3
     AND context=?4 AND input=?5 AND wasm=?6 AND signature_ref=?7 AND state='activating'",
        params![
            row.proposal,
            target,
            proposer.actor,
            serde_json::to_string(&proposer)?,
            wire::encode(proposal).map_err(|_| Error::Invalid)?,
            expected_build.wasm_sha256,
            expected_build.signature_ref
        ],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)?;
    let high_water: String = tx
        .query_row(
            "SELECT w.generation FROM promotion_signing_reservations r
     JOIN promotion_signing_watermarks w ON w.target=r.target
     WHERE r.actor=?1 AND r.target=?2 AND r.request_id=?3 AND r.context=?4
     AND r.input=?5 AND r.operation_id=?6 AND r.generation=?7
     AND length(CAST(w.generation AS BLOB)) BETWEEN 1 AND 20",
            params![
                row.actor,
                target,
                text(promote, "correlation_id")?,
                row.context,
                wire::encode(promote).map_err(|_| Error::Invalid)?,
                operation_id,
                row.generation
            ],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    if admitted_generation > canonical_u64(&high_water)? {
        return Err(Error::Denied);
    }

    let live: Option<String> = tx
        .query_row(
            "SELECT live_commit FROM promotion_state WHERE target=?1 AND generation=?2
     AND proposal=?3 AND state='activating'
     AND (live_commit IS NULL OR length(CAST(live_commit AS BLOB))=64)",
            params![target, row.generation, row.proposal],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let (role, repo, revision, document): (String, String, String, Vec<u8>) = tx
        .query_row(
            "SELECT b.role,b.repo,c.revision,p.document FROM policy_registry b
     JOIN policy_current c ON c.target=b.target
     JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision
     WHERE b.target=?1 AND length(p.document)<=?2
       AND length(CAST(b.role AS BLOB))<=32
       AND length(CAST(b.repo AS BLOB)) BETWEEN 1 AND 4096
       AND length(CAST(c.revision AS BLOB))=32",
            params![target, MAX_POLICY_CBOR],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let policy = Policy::parse(&wire::decode(&document).map_err(|_| Error::Invalid)?, &role)?;
    if proposal["base"] != json!(live)
        || proposal["policy_revision"] != revision
        || policy.coglet() != target
        || policy.revision() != revision
        || intent["role"] != role
        || intent["policy_sha256"] != hex::encode(Sha256::digest(&document))
        || intent["binding"]
            != json!({"coglet":target,"repo":repo,
        "candidate":proposal["candidate"],"base":live,"policy_revision":revision,
        "wasm_sha256":expected_build.wasm_sha256})
    {
        return Err(Error::Denied);
    }

    let registration = registration::load(tx, target)?;
    if registration.device != expected_device.to_string() || intent["device"] != registration.device
    {
        return Err(Error::Denied);
    }
    unended(tx, &proposer)?;
    unended(tx, &promoter)?;
    let initial_now = clock()
        .filter(|now| *now >= minimum_now)
        .ok_or(Error::Denied)?;
    registration::check(tx, hub, &registration, initial_now)?;
    let propose_revision = authority.authorize(&proposer, target, "propose")?;
    let promote_revision = authority.authorize(&promoter, target, "promote")?;
    if propose_revision.is_empty() || promote_revision.is_empty() {
        return Err(Error::Denied);
    }

    let (binding, built) = check_artifacts(&policy, proposal, &proposer, &repo, authority)?;
    if built != expected_build {
        return Err(Error::Denied);
    }
    let verified = if let Some((bundle, base)) = signed {
        let sha256 = hex::encode(Sha256::digest(&bundle));
        if intent["intent"] != json!({"method":"manage.patch","size":bundle.len(),"sha256":sha256})
        {
            return Err(Error::Denied);
        }
        let patch = Patch::decode(&bundle).map_err(|_| Error::Invalid)?;
        if patch.value()["revision"] != binding.candidate
            || patch.value()["generation"].as_u64() != Some(admitted_generation)
            || patch.value().get("base").and_then(Value::as_str) != live.as_deref()
        {
            return Err(Error::Denied);
        }
        let candidate = prepare_code(
            &patch,
            &hub.to_string(),
            target,
            base,
            live.as_deref(),
            prior,
            &built.wasm_sha256,
        )?;
        authority.executable_policy(&binding, &built, candidate.files())?;
        Some((candidate, bundle, sha256))
    } else {
        None
    };
    let (_, fresh_build) = check_artifacts(&policy, proposal, &proposer, &repo, authority)?;
    if fresh_build != built {
        return Err(Error::Denied);
    }
    if let Some((candidate, _, _)) = &verified {
        authority.executable_policy(&binding, &fresh_build, candidate.files())?;
    }
    if authority.authorize(&proposer, target, "propose")? != propose_revision
        || authority.authorize(&promoter, target, "promote")? != promote_revision
    {
        return Err(Error::Denied);
    }
    let final_now = clock()
        .filter(|now| *now >= initial_now)
        .ok_or(Error::Denied)?;
    registration::check(tx, hub, &registration, final_now)?;
    if receipt {
        registration::check_receipt(tx, &registration, final_now)?;
    }
    let command = verified.map(|(_, bundle, sha256)| {
        let mut context = json!({"actor":promoter.actor});
        if let Some(ticket) = &promoter.ticket {
            context["ticket"] = json!(ticket.ticket_id);
        }
        CheckedCommand {
            context,
            bundle,
            sha256,
            #[cfg(unix)]
            policy_document: document,
            #[cfg(unix)]
            policy,
        }
    });
    Ok((
        binding,
        admitted_generation,
        AuthorityPins {
            registration,
            propose_revision,
            promote_revision,
            now: final_now,
        },
        command,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    tx: &Transaction<'_>,
    target: &str,
    operation: &str,
    device: EndpointId,
    authority: &dyn PromotionAuthority,
    hub: EndpointId,
    clock: &dyn Fn() -> Option<u64>,
    receipt: bool,
) -> Result<CheckedCommand> {
    Eligibility {
        target,
        operation,
        device,
        authority,
        hub,
        clock,
    }
    .check(tx, receipt)
}

#[cfg(test)]
#[path = "dispatch_check_tests.rs"]
mod tests;
