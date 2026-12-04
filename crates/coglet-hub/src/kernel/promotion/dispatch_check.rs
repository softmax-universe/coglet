//! Observational revalidation of an already admitted manage.patch command.
use super::admission::{check_artifacts, response, text, validate};
use super::{BuiltCandidate, Policy, PromotionAuthority, PromotionCaller};
use crate::{Error, Kernel, Registration, Result};
use coglet_proto::{
    authority::Authority,
    manage_patch::{MAX_PATCH, Patch, PatchError},
    wire,
};
use iroh::EndpointId;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

const MAX_BASE_JSON: usize = 64 * 1024 * 1024;
const MAX_POLICY_CBOR: i64 = 65_536;
pub(super) const MAX_INTENT: usize = wire::MAX_FRAME;
// Each text byte in the retained CBOR context can use up to six bytes after
// JSON escaping in the duplicate SQL context column.
const MAX_CONTEXT_JSON: usize = 6 * MAX_INTENT;

const MAX_BASE_FILES: usize = 4096;
// Registry JSON includes delegation, event and action lists. Allow JSON
// escaping overhead relative to a full wire frame before loading it into Rust.
const MAX_REGISTRY_JSON: i64 = 6 * wire::MAX_FRAME as i64;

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

struct Retained {
    proposal: String,
    generation: String,
    actor: String,
    context: String,
    intent: Vec<u8>,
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
                    proposal: r.get(0)?,
                    generation: r.get(1)?,
                    actor: r.get(2)?,
                    context: r.get(3)?,
                    intent: r.get(4)?,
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
        if !super::super::valid("coglet-id", &json!(target))
            || !super::super::valid("correlation-id", &json!(operation_id))
        {
            return Err(Error::Invalid);
        }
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
            )
            // The read-only transaction rolls back before the boundary unlocks.
        })
        .await
    }
}

fn check(
    tx: &Transaction<'_>,
    target: &str,
    operation_id: &str,
    expected_device: EndpointId,
    authority: &dyn PromotionAuthority,
    hub: EndpointId,
    clock: &dyn Fn() -> Option<u64>,
) -> Result<()> {
    let row = Retained::load(tx, target, operation_id)?;
    tx.query_row(
        "SELECT 1 FROM promotion_outbox_commitments WHERE operation_id=?1 AND intent_sha256=?2",
        params![operation_id, &Sha256::digest(&row.intent)[..]],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)?;
    let intent = wire::decode(&row.intent).map_err(|_| Error::Invalid)?;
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
        signature_ref: text(&intent, "signature_ref")?.into(),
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

    let config: String = tx
        .query_row(
            "SELECT config FROM registry WHERE target=?1 AND length(CAST(config AS BLOB))<=?2",
            params![target, MAX_REGISTRY_JSON],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let registration: Registration = serde_json::from_str(&config)?;
    if registration.coglet != target
        || registration.device != expected_device.to_string()
        || intent["device"] != registration.device
    {
        return Err(Error::Denied);
    }
    let device = expected_device.to_string();
    let recheck_device = |now| -> Result<()> {
        // Mirror the fixed manage.patch enrollment intersection using the
        // existing writer snapshot, without entering the shared Authority.
        let expiry: String = tx
            .query_row(
                "SELECT g.expires FROM proto_grants g JOIN proto_peers p ON p.peer=g.peer
                 WHERE g.peer=?1 AND g.method='manage.patch' AND g.target=?2
                 AND g.generation=?3 AND length(CAST(g.expires AS BLOB)) BETWEEN 1 AND 20",
                params![device, target, registration.grant_generation.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if now >= canonical_u64(&expiry)? {
            return Err(Error::Denied);
        }
        // Bound the signed text before the proto helper loads it.
        tx.query_row(
            "SELECT 1 FROM proto_delegations WHERE hub=?1 AND coglet=?2
             AND purpose='delegation' AND device=?3 AND active=1
             AND length(CAST(signed AS BLOB))<=?4",
            params![hub.to_string(), target, device, MAX_REGISTRY_JSON],
            |_| Ok(()),
        )
        .optional()?
        .ok_or(Error::Denied)?;
        Authority::authorize_publication_in(
            tx,
            hub,
            expected_device,
            target,
            &registration.delegation,
            || Some(now),
        )?;
        Ok(())
    };
    unended(tx, &proposer)?;
    unended(tx, &promoter)?;
    let initial_now = clock().ok_or(Error::Denied)?;
    recheck_device(initial_now)?;
    let propose_revision = authority.authorize(&proposer, target, "propose")?;
    let promote_revision = authority.authorize(&promoter, target, "promote")?;
    if propose_revision.is_empty() || promote_revision.is_empty() {
        return Err(Error::Denied);
    }

    let (binding, built) = check_artifacts(&policy, proposal, &proposer, &repo, authority)?;
    if built != expected_build {
        return Err(Error::Denied);
    }
    if intent["intent"]
        != json!({"method":"manage.patch","size":row.bundle.len() as u64,
        "sha256":hex::encode(Sha256::digest(&row.bundle))})
    {
        return Err(Error::Denied);
    }
    let patch = Patch::decode(&row.bundle).map_err(|_| Error::Invalid)?;
    if patch.value()["revision"] != binding.candidate
        || patch.value()["generation"].as_u64() != Some(admitted_generation)
        || patch.value().get("base").and_then(Value::as_str) != live.as_deref()
    {
        return Err(Error::Denied);
    }
    let base_files = decode_base(&row.base)?;
    if live.is_none() && !base_files.is_empty() {
        return Err(Error::Denied);
    }
    // The signed command advances from the pre-admission generation. The
    // current admission state and allocator watermark are independent checks.
    let candidate = patch
        .prepare(
            &hub.to_string(),
            target,
            &base_files,
            live.as_deref(),
            prior,
            |files| {
                let wasm = files
                    .get("bin/step.wasm")
                    .and_then(|v| hex::decode(v).ok())
                    .ok_or(PatchError::Invalid("executable"))?;
                if hex::encode(Sha256::digest(&wasm)) != built.wasm_sha256 {
                    return Err(PatchError::Invalid("executable"));
                }
                Ok(())
            },
        )
        .map_err(|_| Error::Denied)?;
    authority.executable_policy(&binding, &built, candidate.files())?;

    let (_, fresh_build) = check_artifacts(&policy, proposal, &proposer, &repo, authority)?;
    if fresh_build != built {
        return Err(Error::Denied);
    }
    authority.executable_policy(&binding, &fresh_build, candidate.files())?;
    if authority.authorize(&proposer, target, "propose")? != propose_revision
        || authority.authorize(&promoter, target, "promote")? != promote_revision
    {
        return Err(Error::Denied);
    }
    let final_now = clock()
        .filter(|now| *now >= initial_now)
        .ok_or(Error::Denied)?;
    recheck_device(final_now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_commands_and_base_commitments_cannot_be_replaced() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA recursive_triggers=OFF").unwrap();
        super::super::admission::initialize(&db).unwrap();
        for (table, columns, values, replacement) in [
            (
                "promotion_outbox_bases",
                "operation_id,files",
                "'op',x'00'",
                "'op',x'01'",
            ),
            (
                "promotion_outbox_commitments",
                "operation_id,intent_sha256",
                "'op',x'00'",
                "'op',x'01'",
            ),
            (
                "promotion_outbox",
                "operation_id,target,proposal,generation,actor,context,intent,bundle",
                "'op','target','proposal','1','actor','{}',x'00',x'00'",
                "'op','target','proposal','2','actor','{}',x'01',x'01'",
            ),
        ] {
            db.execute(
                &format!("INSERT INTO {table}({columns}) VALUES({values})"),
                [],
            )
            .unwrap();
            assert!(
                db.execute(
                    &format!("INSERT OR REPLACE INTO {table}({columns}) VALUES({replacement})"),
                    []
                )
                .is_err(),
                "{table}"
            );
        }
    }

    #[test]
    fn retained_base_caps_entries_and_rejects_duplicate_keys_before_reading_values() {
        let files: BTreeMap<_, _> = (0..MAX_BASE_FILES)
            .map(|i| (format!("file{i}"), String::new()))
            .collect();
        let mut at_limit = encode_base(&files).unwrap();
        assert_eq!(decode_base(&at_limit).unwrap(), files);
        assert_eq!(at_limit.pop(), Some(b'}'));
        at_limit.extend_from_slice(br#","overflow":null}"#);
        for (encoded, expected) in [
            (at_limit.as_slice(), "too many base files"),
            (br#"{"a":"00","a":null}"#.as_slice(), "duplicate base path"),
        ] {
            let Err(Error::Encoding(error)) = decode_base(encoded) else {
                panic!("expected parser rejection for {expected}");
            };
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn retained_base_enforces_encoded_byte_limit() {
        // Two braces, two quoted strings and a colon, plus the one-byte key.
        let mut files = BTreeMap::from([("a".into(), "00".repeat((MAX_BASE_JSON - 8) / 2))]);
        let encoded = encode_base(&files).unwrap();
        assert_eq!(encoded.len(), MAX_BASE_JSON);
        drop(encoded);
        files.get_mut("a").unwrap().push_str("00");
        assert!(matches!(encode_base(&files), Err(Error::Full)));
        drop(files);
        assert!(matches!(
            decode_base(&vec![b' '; MAX_BASE_JSON + 1]),
            Err(Error::Full)
        ));
    }

    #[test]
    fn retained_base_enforces_path_hex_and_file_directory_boundaries() {
        let path = vec!["a".repeat(128); 32].join("/");
        let files = BTreeMap::from([(path.clone(), "ab00".into())]);
        assert_eq!(decode_base(&encode_base(&files).unwrap()).unwrap(), files);
        for (path, bytes) in [
            (format!("{path}/a"), "00"),
            ("a".repeat(129), "00"),
            ("a/.GiT/b".into(), "00"),
            ("a//b".into(), "00"),
            ("a/../b".into(), "00"),
            ("a".into(), "0"),
            ("a".into(), "AF"),
        ] {
            let files = BTreeMap::from([(path, bytes.into())]);
            assert!(encode_base(&files).is_err());
            assert!(decode_base(&serde_json::to_vec(&files).unwrap()).is_err());
        }
        let files = BTreeMap::from([("a".into(), String::new()), ("a/b".into(), String::new())]);
        assert!(encode_base(&files).is_err());
        assert!(decode_base(br#"{"a":"","a/b":""}"#).is_err());
    }
}
