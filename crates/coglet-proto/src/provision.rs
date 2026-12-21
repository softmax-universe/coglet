//! Router 2.3 `hub.provision` wire validation and approval proofs (ADR-0054).
use crate::signing::{InvalidSignature, delegation_methods};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const METHOD: &str = "hub.provision";
pub const VERSION: &str = "2.3";
pub const APPROVAL_DOMAIN: &str = "coglet/hub/0:provision-approval\n";

/// Methods that may never appear inside a coglet's delegation statement when
/// provisioning a dynamic target (connection-scoped or self-provisioning).
pub fn forbidden_delegation_method(method: &str) -> bool {
    matches!(
        method,
        "hub.enroll" | "hub.provision" | "hub.realtime_token" | "hub.health"
    )
}

/// True iff `hex_key` is a canonical 64-lowercase-hex Ed25519 public key.
pub fn valid_approval_signer(hex_key: &str) -> bool {
    let Ok(bytes) = hex::decode(hex_key) else {
        return false;
    };
    let Ok(bytes): Result<[u8; 32], _> = bytes.try_into() else {
        return false;
    };
    hex_key.len() == 64
        && hex_key
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && VerifyingKey::from_bytes(&bytes).is_ok()
}

#[allow(clippy::too_many_arguments)]
pub fn approval_statement(
    hub: &str,
    device: &str,
    coglet: &str,
    grant_generation: u64,
    delegation_generation: u64,
    operations: &[String],
    resources: &[String],
    expires: u64,
) -> Value {
    json!({
        "hub": hub,
        "device": device,
        "coglet": coglet,
        "grant_generation": grant_generation,
        "delegation_generation": delegation_generation,
        "operations": operations,
        "resources": resources,
        "expires": expires,
    })
}

pub fn approval_digest(statement: &Value) -> Result<String, InvalidSignature> {
    let encoded = crate::wire::encode(statement).map_err(|_| InvalidSignature)?;
    Ok(hex::encode(Sha256::digest(&encoded)))
}

pub fn approval_preimage(statement: &Value) -> Result<Vec<u8>, InvalidSignature> {
    let mut bytes = APPROVAL_DOMAIN.as_bytes().to_vec();
    bytes.extend(crate::wire::encode(statement).map_err(|_| InvalidSignature)?);
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
pub fn sign_approval(
    key: &SigningKey,
    hub: &str,
    device: &str,
    coglet: &str,
    grant_generation: u64,
    delegation_generation: u64,
    operations: &[String],
    resources: &[String],
    expires: u64,
) -> Result<Value, InvalidSignature> {
    let statement = approval_statement(
        hub,
        device,
        coglet,
        grant_generation,
        delegation_generation,
        operations,
        resources,
        expires,
    );
    let digest = approval_digest(&statement)?;
    let preimage = approval_preimage(&statement)?;
    let signature = key.sign(&preimage);
    Ok(json!({
        "signer": hex::encode(key.verifying_key().as_bytes()),
        "expires": expires,
        "digest": digest,
        "signature": hex::encode(signature.to_bytes()),
    }))
}

/// Verify the signature, signer, and exact digest of a `hub-provision-approval`
/// proof and return its `expires` timestamp. When `trusted_unix` is `Some(now)`,
/// also enforces `now < expires`. Passing `None` checks cryptographic binding
/// only so callers can enforce expiry inside an atomic SQLite transaction
/// (distinguishing fresh admission from authorized idempotent retry).
#[allow(clippy::too_many_arguments)]
pub fn verify_approval_binding(
    approval: &Value,
    expected_signer: &str,
    hub: &str,
    device: &str,
    coglet: &str,
    grant_generation: u64,
    delegation_generation: u64,
    operations: &[String],
    resources: &[String],
    trusted_unix: Option<u64>,
) -> Result<u64, InvalidSignature> {
    let value = crate::wire::profile(approval).map_err(|_| InvalidSignature)?;
    coglet_types::validate("hub-provision-approval", &value).map_err(|_| InvalidSignature)?;
    if approval["signer"].as_str() != Some(expected_signer) {
        return Err(InvalidSignature);
    }
    let expires = approval["expires"].as_u64().ok_or(InvalidSignature)?;
    if let Some(now) = trusted_unix
        && now >= expires
    {
        return Err(InvalidSignature);
    }
    let statement = approval_statement(
        hub,
        device,
        coglet,
        grant_generation,
        delegation_generation,
        operations,
        resources,
        expires,
    );
    if approval["digest"].as_str() != Some(approval_digest(&statement)?.as_str()) {
        return Err(InvalidSignature);
    }
    let key_bytes: [u8; 32] = hex::decode(expected_signer)
        .map_err(|_| InvalidSignature)?
        .try_into()
        .map_err(|_| InvalidSignature)?;
    let sig_bytes: [u8; 64] = hex::decode(approval["signature"].as_str().ok_or(InvalidSignature)?)
        .map_err(|_| InvalidSignature)?
        .try_into()
        .map_err(|_| InvalidSignature)?;
    let verifying = VerifyingKey::from_bytes(&key_bytes).map_err(|_| InvalidSignature)?;
    coglet_common::signing::verify_domain_separated(
        &verifying,
        &approval_preimage(&statement)?,
        &sig_bytes,
    )
    .map_err(|_| InvalidSignature)?;
    Ok(expires)
}

#[allow(clippy::too_many_arguments)]
pub fn verify_approval(
    approval: &Value,
    expected_signer: &str,
    hub: &str,
    device: &str,
    coglet: &str,
    grant_generation: u64,
    delegation_generation: u64,
    operations: &[String],
    resources: &[String],
    trusted_unix: Option<u64>,
) -> Result<(), InvalidSignature> {
    let now = trusted_unix.ok_or(InvalidSignature)?;
    verify_approval_binding(
        approval,
        expected_signer,
        hub,
        device,
        coglet,
        grant_generation,
        delegation_generation,
        operations,
        resources,
        Some(now),
    )
    .map(|_| ())
}

/// Validate a `hub.provision` wire request including its embedded delegation
/// signature and forbidden-method rules. Does not authorize peer grants or
/// device ceilings.
pub fn validate_provision_request(
    request: &Value,
    trusted_unix: Option<u64>,
) -> Result<(), InvalidSignature> {
    if request["method"] != METHOD {
        return Err(InvalidSignature);
    }
    let signer = request["target"]
        .as_str()
        .and_then(|target| target.strip_prefix("coglet:"))
        .ok_or(InvalidSignature)?;
    let grant_generation = request["params"]["grant_generation"]
        .as_u64()
        .ok_or(InvalidSignature)?;
    if grant_generation == 0 {
        return Err(InvalidSignature);
    }
    let methods = delegation_methods(&request["params"]["delegation"], signer, trusted_unix)?;
    let mut seen = std::collections::BTreeSet::new();
    if methods.is_empty()
        || methods
            .iter()
            .any(|m| forbidden_delegation_method(m) || !seen.insert(m.as_str()))
    {
        return Err(InvalidSignature);
    }
    if request["params"]["delegation"]["statement"]["generation"]
        .as_u64()
        .is_none_or(|g| g == 0)
    {
        return Err(InvalidSignature);
    }
    let mut projected = request.clone();
    projected["params"]["delegation"]["statement"]["methods"] = json!(methods);
    let value = crate::wire::profile(&projected).map_err(|_| InvalidSignature)?;
    coglet_types::validate("hub-request", &value).map_err(|_| InvalidSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_round_trip_and_tamper_refusal() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let signer = hex::encode(key.verifying_key().as_bytes());
        let hub = "a".repeat(64);
        let device = "b".repeat(64);
        let coglet = format!("coglet:{}", "c".repeat(64));
        let ops = vec!["test.echo".to_owned()];
        let res = vec!["display.face".to_owned()];
        let proof = sign_approval(&key, &hub, &device, &coglet, 1, 2, &ops, &res, 500).unwrap();
        assert!(
            verify_approval(
                &proof,
                &signer,
                &hub,
                &device,
                &coglet,
                1,
                2,
                &ops,
                &res,
                Some(100)
            )
            .is_ok()
        );
        // Expired or missing clock fails closed.
        assert!(
            verify_approval(
                &proof,
                &signer,
                &hub,
                &device,
                &coglet,
                1,
                2,
                &ops,
                &res,
                Some(500)
            )
            .is_err()
        );
        assert!(
            verify_approval(
                &proof, &signer, &hub, &device, &coglet, 1, 2, &ops, &res, None
            )
            .is_err()
        );
        // Changing requested operations invalidates the digest.
        let wider = vec!["test.echo".to_owned(), "speech.speak_chunk".to_owned()];
        assert!(
            verify_approval(
                &proof,
                &signer,
                &hub,
                &device,
                &coglet,
                1,
                2,
                &wider,
                &res,
                Some(100)
            )
            .is_err()
        );
    }
}
