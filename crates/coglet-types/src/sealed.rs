//! In-process control envelopes; **not** frozen wire messages or signatures.
//!
//! `coglet-gate` alone acquires [`GateSealer`] and seals accepted patches and
//! attestations. The experimental optimizer crate is retired; [`OptimizerSealer`]
//! remains reserved to this crate's contract tests, with no live sealing owner.
//! Rollback/set-aside envelope data remains available to existing readers.
//! `scripts/check_structure.py` enforces those source-level rights: Rust cannot
//! grant a constructor to a different crate. Never export tokens or sealing
//! wrappers from an authority crate. This is a drift guard, not a hostile-code
//! security boundary, and does not replace gate validation or runtime grants.
//!
//! Consumers use `open()` for a read-only trusted body; inspection via `body()`
//! is allowed everywhere but conveys **no authority**. Intended consumers are the
//! fast-loop/installer for patch/rollback/set-aside and the router for attestation.
//! Opening is deliberately not exclusive: no runtime mutation is implemented here.
//!
//! Content-binding choice: `canonical_bytes()` exposes a deterministic,
//! length-delimited v1 type domain plus every body field. Authorities/consumers
//! hash these bytes in their own crates (e.g. SHA-256); coglet-types adds no crypto
//! dependency or downstream lockfile churn. No digest is computed or verified
//! here. Existing `[u8; 32]` evidence/link fields are opaque fixed-size inputs,
//! whose semantic correctness remains the gate's responsibility.
//!
//! Deserialization validates bounds but ALWAYS loses in-process authority:
//! `open()` returns [`SealError::Untrusted`], even if the bytes were once sealed.
//! A persisted artifact must be re-admitted and freshly sealed by its owner before
//! execution. Consumers must check target, version, sequence/freshness, evidence
//! hashes and patch-to-attestation links. Canonical bytes are neither a signature
//! nor approval and do not prevent replay.
//!
//! ```compile_fail
//! use coglet_types::sealed::GateSealer;
//! let forged = GateSealer { _private: () };
//! ```
//! ```compile_fail
//! use coglet_types::sealed::{AcceptedPolicyPatch, AcceptedPolicyPatchBody};
//! fn forge(body: AcceptedPolicyPatchBody) -> AcceptedPolicyPatch {
//!     AcceptedPolicyPatch { body, trusted: true }
//! }
//! ```

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::fmt;

pub const MAX_SET_ASIDE_RULES: usize = 4;
pub const MAX_ID_BYTES: usize = 256;
pub const MAX_REASON_BYTES: usize = 4096;
pub const MAX_PATCH_BYTES: usize = 1024 * 1024;

/// Authority marker; acquisition is restricted by the source guard, not Rust.
/// Intentionally neither Default, Clone, Serialize, nor Deserialize.
pub struct GateSealer {
    _private: (),
}

impl GateSealer {
    /// Only `crates/coglet-gate` may reference/acquire this capability.
    pub fn acquire() -> Self {
        Self { _private: () }
    }
}

/// Optimizer's request authority, not permission to install an accepted policy.
pub struct OptimizerSealer {
    _private: (),
}

impl OptimizerSealer {
    /// Reserved to Types contract tests since retirement of the experimental optimizer.
    pub fn acquire() -> Self {
        Self { _private: () }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    Invalid(&'static str),
    Untrusted,
    Encoding(String),
}

impl fmt::Display for SealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => write!(f, "invalid control envelope: {message}"),
            Self::Untrusted => {
                f.write_str("deserialized control envelope requires authority re-admission")
            }
            Self::Encoding(message) => write!(f, "control envelope encoding: {message}"),
        }
    }
}

impl std::error::Error for SealError {}

/// Plain data is freely constructible but is not an installation authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedPolicyPatchBody {
    pub coglet_id: String,
    pub policy_version: u64,
    /// Opaque in-process policy bytes; the gate validates their actual format.
    pub patch: Vec<u8>,
    /// Authority-computed SHA-256 of GateAttestation::canonical_bytes().
    pub attestation_digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateAttestationBody {
    pub coglet_id: String,
    pub policy_version: u64,
    pub candidate_digest: [u8; 32],
    pub prediction_digest: [u8; 32],
    pub rehearsal_digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollbackRequestBody {
    pub coglet_id: String,
    /// Installed version to undo, not the version to replace it with.
    pub policy_version: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAsideStatementsBody {
    pub coglet_id: String,
    pub policy_version: u64,
    /// Consumer rejects stale/out-of-order requests for this target/version.
    pub sequence: u64,
    pub rule_ids: Vec<String>,
    pub reason: String,
}

trait Validate {
    fn validate(&self) -> Result<(), SealError>;
}

fn bounded_text(value: &str, max: usize) -> Result<(), SealError> {
    if value.trim().is_empty() || value.len() > max {
        Err(SealError::Invalid("text is empty or exceeds byte bound"))
    } else {
        Ok(())
    }
}

impl Validate for AcceptedPolicyPatchBody {
    fn validate(&self) -> Result<(), SealError> {
        bounded_text(&self.coglet_id, MAX_ID_BYTES)?;
        if self.patch.is_empty() || self.patch.len() > MAX_PATCH_BYTES {
            return Err(SealError::Invalid(
                "patch must contain 1..=MAX_PATCH_BYTES bytes",
            ));
        }
        Ok(())
    }
}

impl Validate for GateAttestationBody {
    fn validate(&self) -> Result<(), SealError> {
        bounded_text(&self.coglet_id, MAX_ID_BYTES)
    }
}

impl Validate for RollbackRequestBody {
    fn validate(&self) -> Result<(), SealError> {
        bounded_text(&self.coglet_id, MAX_ID_BYTES)?;
        bounded_text(&self.reason, MAX_REASON_BYTES)
    }
}

impl Validate for SetAsideStatementsBody {
    fn validate(&self) -> Result<(), SealError> {
        bounded_text(&self.coglet_id, MAX_ID_BYTES)?;
        bounded_text(&self.reason, MAX_REASON_BYTES)?;
        if self.rule_ids.is_empty() || self.rule_ids.len() > MAX_SET_ASIDE_RULES {
            return Err(SealError::Invalid("set-aside must name 1..=4 rules"));
        }
        let mut seen = BTreeSet::new();
        for id in &self.rule_ids {
            bounded_text(id, MAX_ID_BYTES)?;
            if !seen.insert(id) {
                return Err(SealError::Invalid("duplicate set-aside rule id"));
            }
        }
        Ok(())
    }
}

// Stable, float-free struct bodies: deterministic JSON field order, independent
// of the transport's JSON/CBOR representation. Length prefixes and a v1 type
// domain prevent ambiguous concatenations/cross-type substitution. This is an
// in-process persistence detail, not an addition to the frozen CBOR wire schema.
fn canonical_content(domain: &str, body: &impl Serialize) -> Result<Vec<u8>, SealError> {
    let bytes = serde_json::to_vec(body).map_err(|e| SealError::Encoding(e.to_string()))?;
    let mut canonical = b"coglet-control-envelope-v1\0".to_vec();
    canonical.extend_from_slice(&(domain.len() as u64).to_be_bytes());
    canonical.extend_from_slice(domain.as_bytes());
    canonical.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    canonical.extend_from_slice(&bytes);
    Ok(canonical)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Persisted<B> {
    body: B,
}

macro_rules! envelope {
    ($name:ident, $body:ty, $authority:ty) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        pub struct $name {
            body: $body,
            #[serde(skip)]
            trusted: bool,
        }

        impl $name {
            /// Seal only after the designated authority's semantic admission.
            pub fn seal(_authority: &$authority, body: $body) -> Result<Self, SealError> {
                body.validate()?;
                Ok(Self {
                    body,
                    trusted: true,
                })
            }

            /// Read-only inspection; this alone does NOT authorize execution.
            pub fn body(&self) -> &$body {
                &self.body
            }

            /// Deterministic complete content for caller-owned hashing.
            /// This does not confer authority or verify evidence/link digests.
            pub fn canonical_bytes(&self) -> Result<Vec<u8>, SealError> {
                canonical_content(stringify!($name), &self.body)
            }

            /// Read a trusted in-process command. Deserialized values fail closed.
            pub fn open(&self) -> Result<&$body, SealError> {
                if !self.trusted {
                    return Err(SealError::Untrusted);
                }
                Ok(&self.body)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let persisted = Persisted::<$body>::deserialize(deserializer)?;
                persisted
                    .body
                    .validate()
                    .map_err(serde::de::Error::custom)?;
                Ok(Self {
                    body: persisted.body,
                    trusted: false,
                })
            }
        }
    };
}

envelope!(AcceptedPolicyPatch, AcceptedPolicyPatchBody, GateSealer);
envelope!(GateAttestation, GateAttestationBody, GateSealer);
envelope!(RollbackRequest, RollbackRequestBody, OptimizerSealer);
envelope!(SetAsideStatements, SetAsideStatementsBody, OptimizerSealer);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn aside(ids: Vec<String>) -> SetAsideStatementsBody {
        SetAsideStatementsBody {
            coglet_id: "fast-loop".into(),
            policy_version: 7,
            sequence: 1,
            rule_ids: ids,
            reason: "plain-code progress is flat".into(),
        }
    }

    #[test]
    fn sealed_controls_open_only_in_process() {
        let gate = GateSealer::acquire();
        let optimizer = OptimizerSealer::acquire();
        let attestation = GateAttestation::seal(
            &gate,
            GateAttestationBody {
                coglet_id: "fast-loop".into(),
                policy_version: 7,
                candidate_digest: [1; 32],
                prediction_digest: [2; 32],
                rehearsal_digest: [3; 32],
            },
        )
        .unwrap();
        let patch = AcceptedPolicyPatch::seal(
            &gate,
            AcceptedPolicyPatchBody {
                coglet_id: "fast-loop".into(),
                policy_version: 7,
                // The gate computes a real attestation hash in integration; these
                // unit tests exercise envelope shape/trust, not gate semantics.
                patch: vec![1, 2, 3],
                attestation_digest: [4; 32],
            },
        )
        .unwrap();
        let rollback = RollbackRequest::seal(
            &optimizer,
            RollbackRequestBody {
                coglet_id: "fast-loop".into(),
                policy_version: 7,
                reason: "prediction failed".into(),
            },
        )
        .unwrap();
        let aside = SetAsideStatements::seal(&optimizer, aside(vec!["rule-1".into()])).unwrap();
        assert_eq!(attestation.open().unwrap().candidate_digest, [1; 32]);
        assert_eq!(patch.open().unwrap().patch, [1, 2, 3]);
        assert_eq!(rollback.open().unwrap().policy_version, 7);
        assert_eq!(aside.open().unwrap().rule_ids, ["rule-1"]);
        macro_rules! untrusted_roundtrip {
            ($value:expr, $ty:ty) => {{
                let bytes = serde_json::to_vec(&$value).unwrap();
                let decoded: $ty = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(decoded.body(), $value.body());
                assert_eq!(decoded.canonical_bytes(), $value.canonical_bytes());
                assert_eq!(decoded.open(), Err(SealError::Untrusted));
                assert_eq!(decoded.clone().open(), Err(SealError::Untrusted));
                let mut cbor = Vec::new();
                ciborium::into_writer(&$value, &mut cbor).unwrap();
                let decoded: $ty = ciborium::from_reader(cbor.as_slice()).unwrap();
                assert_eq!(decoded.canonical_bytes(), $value.canonical_bytes());
                assert_eq!(decoded.open(), Err(SealError::Untrusted));
            }};
        }
        untrusted_roundtrip!(attestation, GateAttestation);
        untrusted_roundtrip!(patch, AcceptedPolicyPatch);
        untrusted_roundtrip!(rollback, RollbackRequest);
        untrusted_roundtrip!(aside, SetAsideStatements);
    }

    #[test]
    fn set_aside_is_bounded_unique_and_nonempty() {
        let token = OptimizerSealer::acquire();
        for ids in [
            vec![],
            vec!["".into()],
            vec!["a".into(), "a".into()],
            (0..5).map(|n| format!("rule-{n}")).collect(),
        ] {
            let invalid = json!({"body": aside(ids.clone())});
            assert!(SetAsideStatements::seal(&token, aside(ids)).is_err());
            assert!(serde_json::from_value::<SetAsideStatements>(invalid).is_err());
        }
        assert!(
            SetAsideStatements::seal(&token, aside((0..4).map(|n| format!("rule-{n}")).collect()))
                .is_ok()
        );
    }

    #[test]
    fn deserialize_revalidates_bounds_unknown_fields_and_digest_shape() {
        let original =
            SetAsideStatements::seal(&OptimizerSealer::acquire(), aside(vec!["a".into()])).unwrap();
        let value = serde_json::to_value(&original).unwrap();
        for (field, replacement) in [
            ("coglet_id", json!("")),
            ("reason", json!("x".repeat(MAX_REASON_BYTES + 1))),
            ("rule_ids", json!(["a", "a"])),
            ("rule_ids", json!(["a", "b", "c", "d", "e"])),
        ] {
            let mut invalid = value.clone();
            invalid["body"][field] = replacement;
            assert!(serde_json::from_value::<SetAsideStatements>(invalid).is_err());
        }
        let mut forged = value.clone();
        forged["trusted"] = json!(true);
        assert!(serde_json::from_value::<SetAsideStatements>(forged).is_err());
        let mut forged = value.clone();
        forged["body"]["extra"] = json!(true);
        assert!(serde_json::from_value::<SetAsideStatements>(forged).is_err());
        let forged = json!({"body": aside(vec!["attacker-rule".into()])});
        let decoded: SetAsideStatements = serde_json::from_value(forged).unwrap();
        assert_eq!(decoded.open(), Err(SealError::Untrusted));
        let admitted =
            SetAsideStatements::seal(&OptimizerSealer::acquire(), decoded.body().clone()).unwrap();
        assert!(admitted.open().is_ok());
        for len in [0, 31, 33] {
            let invalid = json!({"body": {"coglet_id": "c", "policy_version": 1,
                "candidate_digest": vec![0; len], "prediction_digest": vec![0; 32], "rehearsal_digest": vec![0; 32]}});
            assert!(serde_json::from_value::<GateAttestation>(invalid).is_err());
        }
    }

    #[test]
    fn canonical_bytes_cover_every_body_field_and_type_domain() {
        let gate = GateSealer::acquire();
        let optimizer = OptimizerSealer::acquire();
        let a = GateAttestation::seal(
            &gate,
            GateAttestationBody {
                coglet_id: "c".into(),
                policy_version: 1,
                candidate_digest: [1; 32],
                prediction_digest: [2; 32],
                rehearsal_digest: [3; 32],
            },
        )
        .unwrap();
        let p = AcceptedPolicyPatch::seal(
            &gate,
            AcceptedPolicyPatchBody {
                coglet_id: "c".into(),
                policy_version: 1,
                patch: vec![1],
                attestation_digest: [4; 32],
            },
        )
        .unwrap();
        let r = RollbackRequest::seal(
            &optimizer,
            RollbackRequestBody {
                coglet_id: "c".into(),
                policy_version: 1,
                reason: "rollback".into(),
            },
        )
        .unwrap();
        let s = SetAsideStatements::seal(&optimizer, aside(vec!["rule".into()])).unwrap();
        macro_rules! check_fields {
            ($value:expr, $ty:ty) => {{
                let value = serde_json::to_value(&$value).unwrap();
                // Iterate the actual serialized fields, so adding a field also
                // adds a required canonical-content mutation check.
                for (field, original) in value["body"].as_object().unwrap() {
                    let mut changed = value.clone();
                    changed["body"][field] = if original.is_string() {
                        json!("changed")
                    } else if original.is_number() {
                        json!(99)
                    } else if field == "rule_ids" {
                        json!(["changed-rule"])
                    } else if field == "patch" {
                        json!([9])
                    } else {
                        json!(vec![9; 32])
                    };
                    let decoded: $ty = serde_json::from_value(changed).unwrap();
                    assert_ne!(
                        $value.canonical_bytes(),
                        decoded.canonical_bytes(),
                        "{field}"
                    );
                    assert_eq!(decoded.open(), Err(SealError::Untrusted));
                }
            }};
        }
        check_fields!(a, GateAttestation);
        check_fields!(p, AcceptedPolicyPatch);
        check_fields!(r, RollbackRequest);
        check_fields!(s, SetAsideStatements);
        assert_ne!(
            canonical_content("GateAttestation", a.body()).unwrap(),
            canonical_content("AcceptedPolicyPatch", a.body()).unwrap()
        );
        let bytes = r.canonical_bytes().unwrap();
        let mut expected = b"coglet-control-envelope-v1\0".to_vec();
        expected.extend_from_slice(&15_u64.to_be_bytes());
        expected.extend_from_slice(b"RollbackRequest");
        let body = br#"{"coglet_id":"c","policy_version":1,"reason":"rollback"}"#;
        expected.extend_from_slice(&(body.len() as u64).to_be_bytes());
        expected.extend_from_slice(body);
        assert_eq!(bytes, expected);
    }

    #[test]
    fn invalid_patch_and_identifiers_cannot_be_sealed() {
        let gate = GateSealer::acquire();
        for patch in [vec![], vec![0; MAX_PATCH_BYTES + 1]] {
            assert!(
                AcceptedPolicyPatch::seal(
                    &gate,
                    AcceptedPolicyPatchBody {
                        coglet_id: "c".into(),
                        policy_version: 1,
                        patch,
                        attestation_digest: [0; 32],
                    }
                )
                .is_err()
            );
        }
        for id in ["".to_owned(), "x".repeat(MAX_ID_BYTES + 1)] {
            let mut body = aside(vec!["rule".into()]);
            body.coglet_id = id;
            assert!(SetAsideStatements::seal(&OptimizerSealer::acquire(), body).is_err());
        }
    }
}
