//! Signature primitives. The caller selects authority, never the untrusted signer field.
use ed25519_dalek::VerifyingKey;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
#[error("invalid signed statement")]
pub struct InvalidSignature;

pub fn preimage(purpose: &str, statement: &Value) -> Result<Vec<u8>, InvalidSignature> {
    if !matches!(
        purpose,
        "delegation" | "hub-ref" | "published-ref" | "logs-ref"
    ) || statement["purpose"] != purpose
    {
        return Err(InvalidSignature);
    }
    let mut bytes = format!("coglet/hub/0:{purpose}\n").into_bytes();
    bytes.extend(crate::wire::encode(statement).map_err(|_| InvalidSignature)?);
    Ok(bytes)
}

/// Verify the ORIGINAL signed bytes before projecting dated method aliases for
/// current-schema validation and authorization. Never persist the projection in
/// place of the original proof. Missing trusted time refuses aliases, not current
/// method names. Expiry and pinned device/hub remain the admission caller's job.
pub fn delegation_methods(
    signed: &Value,
    expected_signer: &str,
    trusted_unix: Option<u64>,
) -> Result<Vec<String>, InvalidSignature> {
    verify_original(signed, "delegation", expected_signer)?;
    let methods: Vec<String> = signed["statement"]["methods"]
        .as_array()
        .ok_or(InvalidSignature)?
        .iter()
        .map(|method| {
            crate::manage_names::canonical_method(
                method.as_str().ok_or(InvalidSignature)?,
                trusted_unix,
            )
            .map(str::to_owned)
            .map_err(|_| InvalidSignature)
        })
        .collect::<Result<_, _>>()?;
    if methods.iter().any(|m| m == crate::provision::METHOD) {
        return Err(InvalidSignature);
    }
    let mut projected = signed.clone();
    projected["statement"]["methods"] = serde_json::json!(methods);
    let value = crate::wire::profile(&projected).map_err(|_| InvalidSignature)?;
    coglet_types::validate("hub-signed-delegation", &value).map_err(|_| InvalidSignature)?;
    Ok(methods)
}

/// Validate the current install envelope using a verified projection of its
/// embedded delegation. The caller keeps and transmits the ORIGINAL request;
/// the projection is validation-only, not new signed or persisted custody.
/// This is not install authorization: peer/device pins, expiry, generation,
/// original scope and exact staged patch must still be checked at application.
pub fn validate_install_request(
    request: &Value,
    trusted_unix: Option<u64>,
) -> Result<(), InvalidSignature> {
    if request["method"] != "hub.install" {
        return Err(InvalidSignature);
    }
    let signer = request["target"]
        .as_str()
        .and_then(|target| target.strip_prefix("coglet:"))
        .ok_or(InvalidSignature)?;
    let methods = delegation_methods(&request["params"]["delegation"], signer, trusted_unix)?;
    let mut projected = request.clone();
    projected["params"]["delegation"]["statement"]["methods"] = serde_json::json!(methods);
    let value = crate::wire::profile(&projected).map_err(|_| InvalidSignature)?;
    coglet_types::validate("hub-request", &value).map_err(|_| InvalidSignature)
}

/// Checks closed signed shape, selected purpose, pinned signer and strict Ed25519.
/// Canonical delegations need no alias clock. Call `delegation_methods` with the
/// current trusted sample where dated input aliases are allowed. Historical ref
/// verification remains separate until its immutable recovery consumers retire.
pub fn verify(
    signed: &Value,
    purpose: &str,
    expected_signer: &str,
) -> Result<(), InvalidSignature> {
    if purpose == "delegation" {
        delegation_methods(signed, expected_signer, None)?;
        return Ok(());
    }
    let value = crate::wire::profile(signed).map_err(|_| InvalidSignature)?;
    crate::historical_artifact::validate("hub-signed-ref", &value).map_err(|_| InvalidSignature)?;
    verify_original(signed, purpose, expected_signer)
}

fn verify_original(
    signed: &Value,
    purpose: &str,
    expected_signer: &str,
) -> Result<(), InvalidSignature> {
    if signed["signer"] != expected_signer {
        return Err(InvalidSignature);
    }
    let key: [u8; 32] = hex::decode(expected_signer)
        .map_err(|_| InvalidSignature)?
        .try_into()
        .map_err(|_| InvalidSignature)?;
    let sig: [u8; 64] = hex::decode(signed["signature"].as_str().ok_or(InvalidSignature)?)
        .map_err(|_| InvalidSignature)?
        .try_into()
        .map_err(|_| InvalidSignature)?;
    coglet_common::signing::verify_domain_separated(
        &VerifyingKey::from_bytes(&key).map_err(|_| InvalidSignature)?,
        &preimage(purpose, &signed["statement"])?,
        &sig,
    )
    .map_err(|_| InvalidSignature)
}
