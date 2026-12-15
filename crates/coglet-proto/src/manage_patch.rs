//! Signed, bounded filesystem patch candidates (ADR-0031/0035).
//!
//! This module performs no I/O and grants no authority. A receiver must authorize
//! the original actor/ticket at admission and again under its durable boundary
//! lock, then commit the candidate, watermark, audit and original-ID receipt
//! atomically. `prepare` is not admission or completion. Its executable verifier
//! must implement the selected ABI/manifest/provenance policy; the primitive's
//! presence check alone does not qualify code for execution.
use ed25519_dalek::VerifyingKey;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MAX_PATCH: u64 = 67_108_864;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    #[error("invalid_argument: {0}")]
    Invalid(&'static str),
    #[error("permission_denied: {0}")]
    PermissionDenied(&'static str),
    #[error("conflict: {0}")]
    Conflict(&'static str),
    #[error("unauthenticated: signature")]
    Signature,
    #[error("resource_exhausted: patch_size")]
    Size,
}
impl PatchError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_argument",
            Self::PermissionDenied(_) => "permission_denied",
            Self::Conflict(_) => "conflict",
            Self::Signature => "unauthenticated",
            Self::Size => "resource_exhausted",
        }
    }
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Invalid(reason) | Self::Conflict(reason) | Self::PermissionDenied(reason) => {
                reason
            }
            Self::Signature => "signature",
            Self::Size => "patch_size",
        }
    }
}

/// Immutable canonical Patch. Fields cannot change after shape/encoding checks.
#[derive(Debug, Clone)]
pub struct Patch {
    value: Value,
}

#[derive(Debug)]
pub struct Candidate {
    files: BTreeMap<String, String>,
    revision: String,
    generation: u64,
}
impl Candidate {
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Patch {
    /// Check declared or actual encoded size before allocation/decoding.
    pub fn check_size(size: u64) -> Result<(), PatchError> {
        if (1..=MAX_PATCH).contains(&size) {
            Ok(())
        } else {
            Err(PatchError::Size)
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PatchError> {
        Self::check_size(bytes.len() as u64)?;
        let value = crate::wire::decode(bytes).map_err(|_| PatchError::Invalid("encoding"))?;
        // Also refuse trailing bytes and noncanonical maps/integers on any codec.
        if crate::wire::encode(&value).map_err(|_| PatchError::Invalid("encoding"))? != bytes {
            return Err(PatchError::Invalid("encoding"));
        }
        Self::from_value(value)
    }

    /// Shape/encoding only; path semantics and CAS follow signature validation.
    pub fn from_value(value: Value) -> Result<Self, PatchError> {
        let invalid = PatchError::Invalid("shape");
        let object = value.as_object().ok_or(invalid.clone())?;
        if !closed(
            object,
            &["base", "revision", "generation", "files", "signature"],
        ) || !is_hex(value.get("revision"), Some(64))
            || !is_hex(value.get("signature"), Some(128))
            || value
                .get("base")
                .is_some_and(|v| !is_hex(Some(v), Some(64)))
            || value["generation"].as_u64().is_none()
        {
            return Err(invalid);
        }
        let changes = value["files"].as_array().ok_or(invalid.clone())?;
        if !(1..=4096).contains(&changes.len()) {
            return Err(invalid);
        }
        for change in changes {
            let object = change.as_object().ok_or(invalid.clone())?;
            if !closed(object, &["path", "bytes"])
                || !change["path"].is_string()
                || change.get("bytes").is_some_and(|v| !is_hex(Some(v), None))
            {
                return Err(invalid);
            }
        }
        let encoded = crate::wire::encode(&value).map_err(|_| PatchError::Invalid("encoding"))?;
        Self::check_size(encoded.len() as u64)?;
        Ok(Self { value })
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn preimage(&self, hub: &str, coglet: &str) -> Result<Vec<u8>, PatchError> {
        if !lower_hex(hub, Some(64))
            || !coglet
                .strip_prefix("coglet:")
                .is_some_and(|s| lower_hex(s, Some(64)))
        {
            return Err(PatchError::Signature);
        }
        let mut statement = self.value.as_object().expect("checked shape").clone();
        statement.remove("signature");
        statement.insert("hub".into(), json!(hub));
        statement.insert("coglet".into(), json!(coglet));
        let mut bytes = b"coglet/hub/0:manage.patch\n".to_vec();
        bytes.extend(
            crate::wire::encode(&Value::Object(statement))
                .map_err(|_| PatchError::Invalid("encoding"))?,
        );
        Ok(bytes)
    }

    /// Pinned node key and request target, never caller-selected signer metadata.
    pub fn verify(&self, hub: &str, coglet: &str) -> Result<(), PatchError> {
        let preimage = self.preimage(hub, coglet)?;
        let key: [u8; 32] = hex::decode(hub)
            .map_err(|_| PatchError::Signature)?
            .try_into()
            .map_err(|_| PatchError::Signature)?;
        let signature: [u8; 64] =
            hex::decode(self.value["signature"].as_str().expect("checked shape"))
                .map_err(|_| PatchError::Signature)?
                .try_into()
                .map_err(|_| PatchError::Signature)?;
        coglet_common::signing::verify_domain_separated(
            &VerifyingKey::from_bytes(&key).map_err(|_| PatchError::Signature)?,
            &preimage,
            &signature,
        )
        .map_err(|_| PatchError::Signature)
    }

    /// Prepare against a boundary-owned snapshot. File keys are relative to
    /// /code; data/log snapshots must never be passed here. `live_tree=None`
    /// denotes pre-install staging (always starts from an empty code tree).
    /// Do not commit this result after releasing the caller's CAS lock.
    pub fn prepare(
        &self,
        hub: &str,
        coglet: &str,
        files: &BTreeMap<String, String>,
        live_tree: Option<&str>,
        watermark: u64,
        verify_executable: impl FnOnce(&BTreeMap<String, String>) -> Result<(), PatchError>,
    ) -> Result<Candidate, PatchError> {
        self.verify(hub, coglet)?;
        let changes = self.value["files"].as_array().expect("checked shape");
        let mut previous: Option<&str> = None;
        for change in changes {
            let path = change["path"].as_str().expect("checked shape");
            if !code_path(path) || previous.is_some_and(|old| old >= path) {
                return Err(PatchError::Invalid("path"));
            }
            previous = Some(path);
        }
        if self.value.get("base").and_then(Value::as_str) != live_tree {
            return Err(PatchError::Conflict("stale_base"));
        }
        if let Some(live) = live_tree
            && code_tree_hash(files)? != live
        {
            return Err(PatchError::Conflict("stale_base"));
        }
        let generation = self.value["generation"].as_u64().expect("checked shape");
        if generation <= watermark {
            return Err(PatchError::Conflict("generation"));
        }
        let mut candidate = if live_tree.is_some() {
            files.clone()
        } else {
            BTreeMap::new()
        };
        for change in changes {
            let path = change["path"].as_str().expect("checked shape");
            if let Some(bytes) = change.get("bytes") {
                candidate.insert(path.into(), bytes.as_str().expect("checked shape").into());
            } else {
                candidate.remove(path);
            }
        }
        for path in candidate.keys() {
            for (separator, _) in path.match_indices('/') {
                if candidate.contains_key(&path[..separator]) {
                    return Err(PatchError::Invalid("file_directory_collision"));
                }
            }
        }
        let revision = code_tree_hash(&candidate)?;
        if self.value["revision"] != revision {
            return Err(PatchError::Invalid("revision"));
        }
        if !candidate.contains_key("bin/step.wasm") {
            return Err(PatchError::Invalid("executable"));
        }
        verify_executable(&candidate)?;
        Ok(Candidate {
            files: candidate,
            revision,
            generation,
        })
    }
}

fn closed(object: &serde_json::Map<String, Value>, allowed: &[&str]) -> bool {
    object.keys().all(|key| allowed.contains(&key.as_str()))
}
fn lower_hex(value: &str, length: Option<usize>) -> bool {
    length.is_none_or(|length| value.len() == length)
        && value.len().is_multiple_of(2)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn is_hex(value: Option<&Value>, length: Option<usize>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| lower_hex(s, length))
}
pub(crate) fn code_path(path: &str) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    (1..=32).contains(&parts.len())
        && parts.iter().all(|part| {
            (1..=128).contains(&part.len())
                && !matches!(*part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

/// ADR-0035 identity includes the /code root entry, not merely its subtree.
/// This is a filesystem hash; it invokes no Git executable or repository.
pub fn code_tree_hash(files: &BTreeMap<String, String>) -> Result<String, PatchError> {
    let absolute = files
        .iter()
        .map(|(path, bytes)| (format!("/code/{path}"), bytes.clone()))
        .collect();
    coglet_fs::snapshot_tree_hash(&absolute).map_err(|_| PatchError::Invalid("code_tree"))
}
