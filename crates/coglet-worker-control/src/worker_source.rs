//! Authenticated disclosure packet for the protected native source executor.
//! This verifies an embedding issuer's decision; it never admits a ticket or
//! signs, resolves repositories/context references, builds or promotes code.
use crate::{AdapterError, WorkerJob};
use ed25519_dalek::VerifyingKey;
use serde_json::Value;
use std::collections::BTreeMap;

const DOMAIN: &[u8] = b"hermes-factory-source-v1\0";

/// Retain the original job AND signed envelope before dispatch, then reconstruct
/// with the same operator-pinned public key after reopen. Neither source bytes
/// nor a key supplied by a ticket are disclosure authority. The issuer is trusted
/// to authenticate/admit the original ticket and authorize this exact packet.
#[derive(Clone, Debug)]
pub struct SignedSourceJob {
    job: WorkerJob,
    envelope: Value,
}
impl SignedSourceJob {
    /// Domain-separated canonical bytes for a grant (not its envelope), shared
    /// by embedding issuers and verification. This only constructs the bounded
    /// signing message; it does not validate, authorize or sign a disclosure.
    pub fn signing_message(grant: &Value) -> Result<Vec<u8>, AdapterError> {
        let mut message = DOMAIN.to_vec();
        canonical(grant, &mut message)?;
        if message.len() - DOMAIN.len() > 400_000 {
            return Err(bad());
        }
        Ok(message)
    }
    pub fn verify(
        job: WorkerJob,
        envelope: Value,
        issuer_public_key: &[u8; 32],
    ) -> Result<Self, AdapterError> {
        closed(&envelope, &["grant", "signature"])?;
        let grant = &envelope["grant"];
        closed(grant, &["version", "job", "source_files"])?;
        if grant["version"].as_u64() != Some(1) || grant["job"] != *job.value() {
            return Err(bad());
        }
        let files = grant["source_files"].as_object().ok_or_else(bad)?;
        if files.is_empty() || files.len() > 32 {
            return Err(bad());
        }
        let mut total = 0;
        for (name, content) in files {
            let relative = name.strip_prefix("/code/").ok_or_else(bad)?;
            super::worker_control::path(relative)?;
            if files.keys().any(|other| {
                other
                    .strip_prefix(name)
                    .is_some_and(|tail| tail.starts_with('/'))
            }) {
                return Err(bad());
            }
            let encoded = content.as_str().ok_or_else(bad)?;
            if encoded.len() > 262_144 || !encoded.len().is_multiple_of(2) {
                return Err(bad());
            }
            super::worker_control::hex(encoded, encoded.len())?;
            total += encoded.len() / 2;
            if total > 131_072 {
                return Err(bad());
            }
        }
        let signature = envelope["signature"].as_str().ok_or_else(bad)?;
        super::worker_control::hex(signature, 128)?;
        let mut bytes = [0u8; 64];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&signature[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
        }
        let message = Self::signing_message(grant)?;
        coglet_common::signing::verify_domain_separated(
            &VerifyingKey::from_bytes(issuer_public_key).map_err(|_| bad())?,
            &message,
            &bytes,
        )
        .map_err(|_| bad())?;
        Ok(Self { job, envelope })
    }
    pub fn job(&self) -> &WorkerJob {
        &self.job
    }
    pub fn envelope(&self) -> &Value {
        &self.envelope
    }
}
fn bad() -> AdapterError {
    AdapterError::Conflict("invalid signed source disclosure".into())
}
fn closed(value: &Value, keys: &[&str]) -> Result<(), AdapterError> {
    let object = value.as_object().ok_or_else(bad)?;
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        return Err(bad());
    }
    Ok(())
}
// Python sort_keys=True, ensure_ascii=False, separators=(',', ':') for this
// closed integer/string/map/array domain. Sort explicitly: serde_json's optional
// preserve_order feature must not change signature bytes under unification.
fn canonical(value: &Value, out: &mut Vec<u8>) -> Result<(), AdapterError> {
    match value {
        Value::Object(map) => {
            out.push(b'{');
            let sorted: BTreeMap<_, _> = map.iter().collect();
            for (i, (key, value)) in sorted.into_iter().enumerate() {
                if i != 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, key).map_err(|_| bad())?;
                out.push(b':');
                canonical(value, out)?;
            }
            out.push(b'}');
        }
        Value::Array(array) => {
            out.push(b'[');
            for (i, value) in array.iter().enumerate() {
                if i != 0 {
                    out.push(b',');
                }
                canonical(value, out)?;
            }
            out.push(b']');
        }
        _ => serde_json::to_writer(out, value).map_err(|_| bad())?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signing_message_pins_domain_recursive_order_utf8_and_escaping() {
        let grant = json!({"z":[{"β":"é\n\"","a":1}],"a":null});
        assert_eq!(
            SignedSourceJob::signing_message(&grant).unwrap(),
            "hermes-factory-source-v1\0{\"a\":null,\"z\":[{\"a\":1,\"β\":\"é\\n\\\"\"}]}"
                .as_bytes()
        );
    }

    #[test]
    fn signing_message_retains_exact_canonical_size_limit() {
        // The two JSON string quotes count toward the canonical body ceiling.
        let boundary = Value::String("x".repeat(400_000 - 2));
        assert_eq!(
            SignedSourceJob::signing_message(&boundary).unwrap().len(),
            DOMAIN.len() + 400_000
        );
        let oversized = Value::String("x".repeat(400_000 - 1));
        assert!(SignedSourceJob::signing_message(&oversized).is_err());
    }
}
