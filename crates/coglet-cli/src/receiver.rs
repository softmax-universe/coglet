//! Initial-only, trusted-local receiver provisioning. No keys are read or minted.
use crate::{checked, private_file, read, read_private};
use anyhow::{Context, Result, ensure};
use coglet_proto::authority::{Authority, Grant, Scope};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    hub: String,
    device: String,
    actor: String,
    grant_generation: u64,
    expires: u64,
    targets: Vec<Target>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    coglet: String,
    methods: Vec<String>,
    delegation: Value,
}
fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}

/// Publish a complete NEW database only. Existing databases (including empty,
/// revoked or conflicting state) are never opened, repaired, merged or replaced.
/// The operator explicitly selects this path in receiver startup configuration.
#[cfg(unix)]
pub fn provision(plan: &Path, output: &Path) -> Result<Value> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let raw = read_private(plan, 1024 * 1024)?;
    let shape: Value = serde_json::from_slice(&raw)?;
    ensure!(
        shape.is_object()
            && shape["targets"]
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_object)),
        "plan and targets must be objects"
    );
    // Parse original bytes, not Value: duplicate configuration fields must fail.
    let plan: Plan = serde_json::from_slice(&raw)?;
    checked("node-id", &json!(plan.hub))?;
    checked("node-id", &json!(plan.device))?;
    checked("hub-context", &json!({"actor":plan.actor}))?;
    let hub = plan.hub.parse()?;
    let device = plan.device.parse()?;
    let scope = Scope {
        actor: plan.actor.clone(),
        ticket: None,
    };
    let sample = now().context("trusted system clock unavailable")?;
    ensure!(
        plan.grant_generation > 0 && plan.expires > sample,
        "positive grant generation and future expiry required"
    );
    ensure!(
        !plan.targets.is_empty() && plan.targets.len() <= 64,
        "expected 1..64 targets"
    );
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let meta = std::fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "output parent must be a private directory owned by this user"
    );
    // Reject sidecars as well as existing files/symlinks; never attach old WAL.
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = output.as_os_str().to_os_string();
        path.push(suffix);
        match std::fs::symlink_metadata(Path::new(&path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!("authority output or sidecar already exists"),
        }
    }
    // All writes remain in a private staging directory. Failure never exposes a
    // partial Authority at the configured output; no serving process is touched.
    let staging = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let db = staging.path().join("authority.db");
    let authority = Authority::open(&db)?;
    let mut targets = BTreeSet::new();
    let mut grants = Vec::new();
    for target in &plan.targets {
        checked("coglet-id", &json!(target.coglet))?;
        ensure!(targets.insert(&target.coglet), "duplicate target");
        ensure!(
            !target.methods.is_empty() && target.methods.len() <= 64,
            "expected 1..64 exact methods"
        );
        authority.accept_delegation(hub, device, &target.coglet, &target.delegation, now)?;
        ensure!(
            target.delegation["statement"]["generation"]
                .as_u64()
                .is_some_and(|g| g > 0),
            "positive delegation generation required"
        );
        ensure!(
            target.delegation["statement"]["expires"]
                .as_u64()
                .is_some_and(|e| plan.expires <= e),
            "grant expiry exceeds delegation"
        );
        let mut methods = BTreeSet::new();
        for method in &target.methods {
            checked("hub-method", &json!(method))?;
            ensure!(methods.insert(method), "duplicate method");
            authority.authorize_delegation(
                hub,
                device,
                &target.coglet,
                method,
                now,
                target.delegation["statement"]["generation"]
                    .as_u64()
                    .unwrap(),
            )?;
            grants.push(Grant {
                method: method.clone(),
                target: Some(target.coglet.clone()),
                expires: plan.expires,
                generation: plan.grant_generation,
            });
        }
    }
    authority.open_window(Duration::from_secs(30))?;
    let invite = authority.issue_invite(hub, Duration::from_secs(30), grants.clone())?;
    authority.enroll(hub, Some(&invite))?;
    authority.close_window()?;
    for grant in &grants {
        authority.provision_scope(hub, &scope, grant)?;
        authority.authorize_scope(hub, &scope, grant, now())?;
    }
    // Closing the last SQLite connection checkpoints WAL before copying. Do not
    // copy a live database or use a caller-supplied SQL writer.
    drop(authority);
    ensure!(
        !db.with_file_name("authority.db-wal").exists(),
        "staging WAL did not close"
    );
    private_file(output, &read(&db, 16 * 1024 * 1024)?)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(
        json!({"authority_path":output,"hub":plan.hub,"device":plan.device,
        "actor":plan.actor,"ticket":null,"targets":targets,"grants":grants,
        "runtime_authority_installed":true,"receiver_started":false}),
    )
}

#[cfg(not(unix))]
pub fn provision(_plan: &Path, _output: &Path) -> Result<Value> {
    anyhow::bail!("receiver provisioning requires Unix private-file custody")
}
