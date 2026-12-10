//! Setup decoding, deadline checks, and wire error mapping.
use super::*;

pub(super) fn deadline_gate(
    context: &RequestContext,
    recheck: &dyn Fn() -> std::result::Result<u64, String>,
) -> Result<u64> {
    if tokio::time::Instant::now() >= context.deadline {
        return Err("unavailable".into());
    }
    recheck()
}

pub(super) fn create_private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Stamp only locally constructed setups; never relabel retained WAL state.
pub(super) fn stamp_setup_profile(mut setup: Value, profile: ContractProfile) -> Value {
    if profile == ContractProfile::Surface02 {
        setup["contract_profile"] = json!(profile);
    }
    setup
}

/// Setup from exact signed /code-relative bytes using the trusted target profile.
pub(super) fn setup_from_files(
    files: &BTreeMap<String, String>,
    coglet: &str,
    profile: ContractProfile,
) -> Result<Value> {
    let manifest: Value = serde_json::from_slice(
        &hex::decode(files.get("manifest.json").ok_or("permission_denied")?)
            .map_err(|_| "invalid_argument".to_owned())?,
    )
    .map_err(|_| "invalid_argument".to_owned())?;
    if manifest["id"] != coglet {
        return Err("permission_denied".into());
    }
    let mut total = 0usize;
    let mut initial_files = serde_json::Map::new();
    for (path, bytes) in files {
        total = total
            .checked_add(bytes.len() / 2)
            .filter(|n| *n <= MAX_CODE_BYTES)
            .ok_or("resource_exhausted")?;
        initial_files.insert(format!("/code/{path}"), json!(bytes));
    }
    if !initial_files.contains_key("/code/bin/step.wasm")
        || !initial_files.contains_key("/code/build/provenance.cbor")
    {
        return Err("permission_denied".into());
    }
    Ok(stamp_setup_profile(
        json!({
            "manifest": manifest,
            "initial_files": initial_files,
            "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
            "initial_llm_requests": [],
            "initial_inbox_wakes": [],
            "initial_timers": [],
            "initial_actions": []
        }),
        profile,
    ))
}

pub(super) fn setup_from_contents(
    contents: &VerifiedContents,
    coglet: &str,
    profile: ContractProfile,
) -> Result<Value> {
    let manifest: Value =
        serde_json::from_slice(contents.file("manifest.json").ok_or("permission_denied")?)
            .map_err(|_| "invalid_argument".to_owned())?;
    if manifest["id"] != coglet {
        return Err("permission_denied".into());
    }
    let mut initial_files = serde_json::Map::new();
    let mut total = 0usize;
    for (path, bytes) in contents.files() {
        if path.is_empty()
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err("permission_denied".into());
        }
        total = total
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_CODE_BYTES)
            .ok_or("resource_exhausted")?;
        initial_files.insert(format!("/code/{path}"), json!(hex::encode(bytes)));
    }
    if initial_files.get("/code/bin/step.wasm").is_none()
        || initial_files.get("/code/build/provenance.cbor").is_none()
    {
        return Err("permission_denied".into());
    }
    Ok(stamp_setup_profile(
        json!({
            "manifest": manifest,
            "initial_files": initial_files,
            "initial_effect_ids": {"actions":[],"timers":[],"llm_requests":[]},
            "initial_llm_requests": [],
            "initial_inbox_wakes": [],
            "initial_timers": [],
            "initial_actions": []
        }),
        profile,
    ))
}

pub(super) fn reply(request: &Value, result: Value) -> Value {
    json!({"type":"reply","correlation_id":request["correlation_id"],"result":result})
}
pub(super) fn fail(request: &Value, code: &str) -> Value {
    json!({"type":"error","correlation_id":request["correlation_id"],
        "error":{"code":code,"message":code,"retryable":matches!(code,"unavailable"|"resource_exhausted")}})
}
pub(super) fn transport(error: impl std::fmt::Display) -> TransportError {
    TransportError(error.to_string())
}
pub(super) fn store_text(error: StoreError) -> String {
    store_code(&error).into()
}
pub(super) fn store_code(error: &StoreError) -> &'static str {
    match error {
        StoreError::Conflict => "conflict",
        StoreError::Storage => "unavailable",
        StoreError::Authority(coglet_proto::authority::AuthorityError::PermissionDenied) => {
            "permission_denied"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::Unauthenticated) => {
            "unauthenticated"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::ResourceExhausted) => {
            "resource_exhausted"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::InvalidArgument) => {
            "invalid_argument"
        }
        StoreError::Authority(coglet_proto::authority::AuthorityError::Storage) => "unavailable",
    }
}
pub(super) fn validation_text(error: ValidationError) -> String {
    match error {
        ValidationError::Resource(_) => "resource_exhausted".into(),
        ValidationError::Unavailable(_) => "unavailable".into(),
        _ => "invalid_argument".into(),
    }
}
pub(super) fn wire(error: impl std::fmt::Display) -> &'static str {
    match error.to_string().as_str() {
        "permission_denied" => "permission_denied",
        "unauthenticated" => "unauthenticated",
        "invalid_argument" => "invalid_argument",
        "conflict" => "conflict",
        "not_found" => "not_found",
        "resource_exhausted" => "resource_exhausted",
        "unavailable" | "authority storage unavailable" => "unavailable",
        // Internal errors carry a `code: detail` text; only the code is sent.
        other => match other.split_once(": ").map(|(code, _)| code) {
            Some("conflict") => "conflict",
            Some("permission_denied") => "permission_denied",
            Some("resource_exhausted") => "resource_exhausted",
            Some("invalid_argument") => "invalid_argument",
            Some("unauthenticated") => "unauthenticated",
            _ => "unavailable",
        },
    }
}
