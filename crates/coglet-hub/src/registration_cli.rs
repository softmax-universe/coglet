//! Explicit stopped-router registration from retained keys. This is not an
//! enrollment, provider-consent, browser-containment or local action grant.
use super::{load_coglet_key, read_private_bytes, read_private_json};
use coglet_hub::{
    Kernel, Registration,
    kernel::{ActionGrant, EventGrant},
};
use coglet_proto::{
    authority::{Authority, Grant},
    signing,
};
use iroh::SecretKey;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Unlike `identity`, this path cannot generate a replacement principal, even
/// if a key disappears between pathname checks. The normal state lock excludes
/// a serving router throughout registration.
pub(super) fn identity(
    root: &Path,
) -> Result<(SecretKey, coglet_hub::operator::socket::StateLock)> {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    let meta = std::fs::symlink_metadata(root)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(
            "registration requires a private state directory owned by the current UID".into(),
        );
    }
    let lock = coglet_hub::operator::socket::StateLock::acquire(root)?;
    let raw = read_private_bytes(&root.join("hub.key"), uid, 64)?;
    let bytes: [u8; 32] = hex::decode(raw)?
        .try_into()
        .map_err(|_| "invalid retained hub key")?;
    Ok((SecretKey::from_bytes(&bytes), lock))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// Every public pin is explicit, and checked against the retained key or
    /// (for a non-exportable device identity) existing enrollment.
    hub: String,
    device: String,
    coglet: String,
    device_key_path: Option<PathBuf>,
    coglet_key_path: PathBuf,
    grant_generation: u64,
    delegation_generation: u64,
    /// Absolute Unix seconds: identical retries sign identical bytes.
    expires: u64,
    methods: Vec<String>,
    events: Vec<EventGrant>,
    actions: Vec<ActionGrant>,
}

fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotation {
    expected: Registration,
    replacement: Config,
}

pub(super) async fn run(
    root: &Path,
    key: &SecretKey,
    uid: u32,
    path: &Path,
    mode: &str,
) -> Result<Value> {
    let (config, expected) = if mode == "rotate-coglet-delegation" {
        let rotation: Rotation = read_private_json(path, uid)?;
        (rotation.replacement, Some(rotation.expected))
    } else {
        (read_private_json::<Config>(path, uid)?, None)
    };
    let device = match &config.device_key_path {
        Some(path) => {
            // The device CLI's identity file is raw, not the hub's hex encoding.
            let bytes: [u8; 32] = read_private_bytes(path, uid, 32)?
                .try_into()
                .map_err(|_| "device identity must contain exactly 32 raw bytes")?;
            SecretKey::from_bytes(&bytes).public()
        }
        None => config.device.parse::<iroh::EndpointId>()?,
    };
    let coglet_key = load_coglet_key(&config.coglet_key_path, uid)?;
    if config.hub != key.public().to_string()
        || config.device != device.to_string()
        || config.coglet != format!("coglet:{}", coglet_key.public())
    {
        return Err("public pins must match retained hub, device and coglet keys".into());
    }
    if config.grant_generation == 0
        || config.delegation_generation == 0
        || config.methods.is_empty()
        || config.methods.len() > 64
        || !now().is_some_and(|now| now < config.expires)
    {
        return Err(
            "registration requires finite methods, positive generations and future expiry".into(),
        );
    }
    let statement = json!({
        "purpose":"delegation", "hub":config.hub, "device":config.device,
        "coglet":config.coglet, "generation":config.delegation_generation,
        "expires":config.expires, "methods":config.methods,
    });
    let signature = coglet_key.sign(&signing::preimage("delegation", &statement)?);
    let proof = json!({"statement":statement, "signer":coglet_key.public().to_string(),
        "signature":hex::encode(signature.to_bytes())});
    // Shared verifier rejects malformed/duplicate/unsupported methods before
    // opening the Store; Kernel retains ownership, exclusivity and retry checks.
    signing::delegation_methods(&proof, &config.coglet[7..], now())?;
    let registration = Registration {
        coglet: config.coglet.clone(),
        device: config.device.clone(),
        grant_generation: config.grant_generation,
        delegation: proof,
        events: config.events,
        actions: config.actions,
    };
    if mode != "preview-coglet-registration" {
        let kernel = Kernel::open(root, key.public(), Arc::new(now))?;
        if config.device_key_path.is_none() {
            // Existing enrollment only; never export a retained device secret.
            Authority::open(root.join("kernel.db"))?.enroll(device, None)?;
        }
        if let Some(expected) = expected {
            kernel
                .rotate_registration_delegation(expected, registration.clone())
                .await?;
        } else {
            kernel.register(registration.clone()).await?;
        }
    }
    let grants: Vec<Grant> = config
        .methods
        .into_iter()
        .map(|method| Grant {
            method,
            target: Some(config.coglet.clone()),
            expires: config.expires,
            generation: config.grant_generation,
        })
        .collect();
    // Public output can be reused in protected router startup configuration and
    // its signed build recipe. No keys or invitation secrets leave this command.
    Ok(json!({"registration":registration,
        "peer":{"device":config.device,"grants":grants},
        "enrollment_grants_installed":false,"runtime_authority_installed":false}))
}
