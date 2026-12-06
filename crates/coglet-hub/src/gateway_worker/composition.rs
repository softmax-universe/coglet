//! Additive Work gateway selection; never rebind the historical gateway ledger.
//!
//! This checks trusted deployment compatibility, NOT consumer authorization.
//! The normal live readiness, original-origin, RuntimeAuthority and disclosure
//! gates still run in `run_at`. In particular an equal principal does not qualify
//! a memory socket, private seed, Session, or provider return path.
use super::*;
use crate::{work_router::WorkRole, work_service};

/// Drain ALL blocking owners after their common stop flag is set. A panic/error
/// is retained but never short-circuits ownership of a still-running sibling.
/// Caller must retain StateLock until this returns; dropping JoinSet alone cannot
/// abort a blocking worker that has already started.
pub async fn drain_workers(tasks: &mut tokio::task::JoinSet<Result<()>>) -> bool {
    let mut failed = false;
    while let Some(result) = tasks.join_next().await {
        failed |= !matches!(result, Ok(Ok(())));
    }
    failed
}

/// Validate before startup mutates Work adapter epochs or exposes listeners.
/// Absence preserves the original standalone gateway deployment unchanged.
pub fn validate_work_gateway(
    original: Option<&Settings>,
    work: Option<&work_service::Settings>,
    additional: Option<&Settings>,
) -> Result<()> {
    if let Some(original) = original {
        original.validate()?;
    }
    let Some(additional) = additional else {
        return Ok(());
    };
    additional.validate()?;
    let work = work.ok_or("Work gateway requires an executor adapter")?;
    if work.role != WorkRole::Executor || work.coglet != additional.origin.coglet {
        return Err("Work executor and gateway origin mismatch".into());
    }
    if original.is_some_and(|original| {
        original.origin.coglet == additional.origin.coglet || original.actor == additional.actor
    }) {
        return Err("Work gateway collides with original gateway custody".into());
    }
    if original.is_none() {
        return Err("Work gateway requires retained original gateway".into());
    }
    Ok(())
}

fn retained_original(root: &Path, hub: iroh::EndpointId) -> Result<(Vec<u8>, Settings)> {
    // An omitted or edited startup `gateway` must not let the additive ledger
    // resurrect an original origin/sender whose uncertain IDs live elsewhere.
    // Read only: never create, normalize or repair an absent legacy policy.
    let db = rusqlite::Connection::open_with_flags(
        root.join("llm-gateway.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| "Work gateway original custody unavailable")?;
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT policy FROM gateway_host_policy WHERE singleton=1 AND length(policy)<=1048576",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "Work gateway original custody unavailable")?;
    let policy: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Work gateway original custody invalid")?;
    if policy["version"] != 1 || policy["hub"] != hub.to_string() {
        return Err("Work gateway original custody invalid".into());
    }
    let original: Settings = serde_json::from_value(policy["settings"].clone())
        .map_err(|_| "Work gateway original custody invalid")?;
    original.validate()?;
    Ok((bytes, original))
}

fn check_retained_original(root: &Path, work: &Settings, hub: iroh::EndpointId) -> Result<()> {
    let (_, original) = retained_original(root, hub)?;
    if original.origin.coglet == work.origin.coglet || original.actor == work.actor {
        return Err("Work gateway collides with original gateway custody".into());
    }
    Ok(())
}

/// Check the retained ORIGINAL policy before either worker or Work adapter can
/// start. Otherwise the additive worker can dispatch while the legacy worker is
/// still discovering an invalid edited configuration on another blocking task.
/// Read-only: this never bootstraps a ledger or replaces retained policy bytes.
pub fn preflight_work_gateway(
    root: &Path,
    hub: iroh::EndpointId,
    original: Option<&Settings>,
    work: Option<&work_service::Settings>,
    additional: Option<&Settings>,
) -> Result<()> {
    validate_work_gateway(original, work, additional)?;
    if let Some(additional) = additional {
        let (retained, _) = retained_original(root, hub)?;
        let expected = serde_json::to_vec(&json!({
            "version":1,"hub":hub.to_string(),"settings":original
        }))
        .map_err(|_| "gateway policy encoding")?;
        if retained != expected {
            return Err("gateway retained host policy mismatch".into());
        }
        check_retained_original(root, additional, hub)?;
        if additional.actor == format!("hub:{hub}") {
            return Err("gateway requires a dedicated non-router sender".into());
        }
        // Existing additive custody is immutable too. Refuse deterministic policy
        // errors before any adapter admission, without creating a missing ledger.
        let path = ledger_path(root, &additional.origin)?;
        if path
            .try_exists()
            .map_err(|_| "gateway Work policy storage")?
        {
            let db = rusqlite::Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|_| "gateway Work policy storage")?;
            let retained: Vec<u8> = db.query_row(
                "SELECT policy FROM gateway_host_policy WHERE singleton=1 AND length(policy)<=1048576",
                [], |row| row.get(0),
            ).map_err(|_| "gateway Work policy unavailable")?;
            let expected = serde_json::to_vec(&json!({
                "version":1,"hub":hub.to_string(),"settings":additional
            }))
            .map_err(|_| "gateway policy encoding")?;
            if retained != expected {
                return Err("gateway retained Work host policy mismatch".into());
            }
        }
    }
    Ok(())
}

fn ledger_path(root: &Path, origin: &GatewayOriginPin) -> Result<PathBuf> {
    // Validate the complete principal before using its suffix as a filename.
    // No caller-supplied path, alias, mutable ordinal or shortened digest.
    coglet_types_current::encode_typed("coglet-id", &origin.coglet)?;
    let suffix = origin
        .coglet
        .strip_prefix("coglet:")
        .ok_or("invalid Work gateway origin")?;
    Ok(root.join(format!("llm-work-gateway-{suffix}.db")))
}

/// A second independently pinned worker for the exact Work executor. It keeps
/// the original worker and its original `llm-gateway.db` byte identity separate.
/// Caller retains the same exclusive hub StateLock as for `run`.
pub fn run_work_gateway(
    settings: Settings,
    root: &Path,
    hub: iroh::EndpointId,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
) -> Result<()> {
    settings.validate()?;
    check_retained_original(root, &settings, hub)?;
    let path = ledger_path(root, &settings.origin)?;
    super::run_at(settings, &path, hub, service, stop, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worker_panic_cannot_release_state_lock_before_sibling_retires() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lock = crate::operator::socket::StateLock::acquire(root.path()).unwrap();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async { panic!("synthetic worker panic") });
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        tasks.spawn_blocking(move || {
            started.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        });
        ready.await.unwrap();
        let mut owner = tokio::spawn(async move {
            let _lock = lock;
            drain_workers(&mut tasks).await
        });
        // The panicking task is complete. Its error must not short-circuit the
        // still-running blocking sibling and release the sole writer lease.
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut owner)
                .await
                .is_err()
        );
        assert!(crate::operator::socket::StateLock::acquire(root.path()).is_err());
        release.send(()).unwrap();
        assert!(owner.await.unwrap());
        crate::operator::socket::StateLock::acquire(root.path()).unwrap();
    }

    fn adapter(coglet: &str) -> work_service::Settings {
        serde_json::from_value(json!({
            "role":"Executor", "surface":format!("surface:{}", "c".repeat(64)),
            "coglet":coglet, "socket":"/synthetic/work.sock", "runtime_uid":1000,
            "adapter_clock_at_start_us":1, "runtime_epoch_at_start_us":1,
            "grant_expires_us":1_000_001, "lifetime_s":1
        }))
        .unwrap()
    }
    fn pair() -> (Settings, Settings) {
        let original = super::super::tests::settings();
        let mut work = original.clone();
        work.origin.coglet = format!("coglet:{}", "3".repeat(64));
        work.actor = format!("hub:{}", "4".repeat(64));
        (original, work)
    }

    #[test]
    fn work_gateway_exact_origin_is_nested_not_top_level_or_device() {
        let (original, work) = pair();
        let mut adapter = adapter(&work.origin.coglet);
        validate_work_gateway(Some(&original), Some(&adapter), Some(&work)).unwrap();
        assert!(validate_work_gateway(None, Some(&adapter), Some(&work)).is_err());
        // Same runtime device and valid origin pins cannot mask a foreign coglet.
        adapter.coglet = original.origin.coglet.clone();
        assert_eq!(
            validate_work_gateway(Some(&original), Some(&adapter), Some(&work)),
            Err("Work executor and gateway origin mismatch".into())
        );
        adapter.coglet = work.origin.coglet.clone();
        adapter.role = WorkRole::Origin;
        assert!(validate_work_gateway(Some(&original), Some(&adapter), Some(&work)).is_err());
        assert!(validate_work_gateway(Some(&original), None, Some(&work)).is_err());
    }

    #[test]
    fn work_gateway_cannot_alias_original_origin_or_sender() {
        let (original, mut work) = pair();
        let adapter = adapter(&work.origin.coglet);
        work.actor = original.actor.clone();
        assert_eq!(
            validate_work_gateway(Some(&original), Some(&adapter), Some(&work)),
            Err("Work gateway collides with original gateway custody".into())
        );
        work = original.clone();
        let adapter = self::adapter(&work.origin.coglet);
        assert!(validate_work_gateway(Some(&original), Some(&adapter), Some(&work)).is_err());
    }

    #[test]
    fn work_gateway_is_opt_in_and_ledger_paths_never_reuse_original() {
        let (original, work) = pair();
        validate_work_gateway(Some(&original), None, None).unwrap();
        validate_work_gateway(None, None, None).unwrap();
        let root = Path::new("/synthetic");
        let a = ledger_path(root, &original.origin).unwrap();
        let b = ledger_path(root, &work.origin).unwrap();
        assert_ne!(a, b);
        assert_ne!(a, root.join("llm-gateway.db"));
        assert_ne!(b, root.join("llm-gateway.db"));
        assert_eq!(
            b.file_name().unwrap().to_str().unwrap(),
            format!("llm-work-gateway-{}.db", "3".repeat(64))
        );
        let mut origin = work.origin;
        for invalid in ["coglet:../llm-gateway", "coglet:ABC", "coglet:"] {
            origin.coglet = invalid.into();
            assert!(ledger_path(root, &origin).is_err());
        }
    }

    #[test]
    fn work_gateway_independent_immutable_policy_survives_reopen() {
        let (original, work) = pair();
        let root = tempfile::tempdir().unwrap();
        let hub = iroh::SecretKey::generate().public();
        let legacy = root.path().join("llm-gateway.db");
        assert!(check_retained_original(root.path(), &work, hub).is_err());
        assert!(!legacy.exists());
        pin_policy(&legacy, &original, hub).unwrap();
        let path = ledger_path(root.path(), &work.origin).unwrap();
        check_retained_original(root.path(), &work, hub).unwrap();
        assert!(check_retained_original(root.path(), &original, hub).is_err());
        pin_policy(&path, &work, hub).unwrap();
        pin_policy(&path, &work, hub).unwrap();
        pin_policy(&legacy, &original, hub).unwrap();
        assert!(pin_policy(&legacy, &work, hub).is_err());
        assert!(pin_policy(&path, &original, hub).is_err());
        // Wrong-policy attempts do not rewrite either original policy.
        pin_policy(&legacy, &original, hub).unwrap();
        pin_policy(&path, &work, hub).unwrap();
    }

    #[test]
    fn preflight_requires_exact_retained_original_before_any_worker_starts() {
        let (original, work) = pair();
        let adapter = adapter(&work.origin.coglet);
        let root = tempfile::tempdir().unwrap();
        let hub = iroh::SecretKey::generate().public();
        let check = |original: &Settings| {
            preflight_work_gateway(
                root.path(),
                hub,
                Some(original),
                Some(&adapter),
                Some(&work),
            )
        };
        assert!(check(&original).is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let legacy = root.path().join("llm-gateway.db");
        pin_policy(&legacy, &original, hub).unwrap();
        let before = std::fs::read(&legacy).unwrap();
        check(&original).unwrap();
        let mut edited = original.clone();
        edited.route = "changed-but-individually-valid".into();
        assert_eq!(
            check(&edited),
            Err("gateway retained host policy mismatch".into())
        );
        edited.origin.coglet = format!("coglet:{}", "5".repeat(64));
        edited.actor = format!("hub:{}", "6".repeat(64));
        assert!(check(&edited).is_err());
        assert!(
            preflight_work_gateway(
                root.path(),
                iroh::SecretKey::generate().public(),
                Some(&original),
                Some(&adapter),
                Some(&work)
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&legacy).unwrap(), before);
        assert!(!ledger_path(root.path(), &work.origin).unwrap().exists());
        check(&original).unwrap();
        let additive = ledger_path(root.path(), &work.origin).unwrap();
        pin_policy(&additive, &work, hub).unwrap();
        let additive_before = std::fs::read(&additive).unwrap();
        check(&original).unwrap();
        let mut changed = work.clone();
        changed.route = "edited-route".into();
        assert_eq!(
            preflight_work_gateway(
                root.path(),
                hub,
                Some(&original),
                Some(&adapter),
                Some(&changed)
            ),
            Err("gateway retained Work host policy mismatch".into())
        );
        assert_eq!(std::fs::read(&additive).unwrap(), additive_before);
        check(&original).unwrap();
        std::fs::write(&additive, b"invalid retained additive custody").unwrap();
        assert!(check(&original).is_err());
        assert_eq!(
            std::fs::read(&additive).unwrap(),
            b"invalid retained additive custody"
        );
    }
}
