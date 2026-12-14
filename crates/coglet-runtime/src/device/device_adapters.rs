//! Finite, operator-local adapter admission. No listeners or workers here.
use super::{AdapterConfig, DeviceConfig};
use crate::{Result, SurfaceBinding};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn validate_adapters(
    config: &DeviceConfig,
    adapters: Vec<AdapterConfig>,
) -> Result<BTreeMap<String, (AdapterConfig, SurfaceBinding)>> {
    if !adapters.is_empty()
        && !cfg!(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios"
        ))
    {
        return Err("adapter listener requires a Unix socket transport".into());
    }
    if adapters.len() > 8 || (!adapters.is_empty() && config.adapter.is_some()) {
        return Err("at most eight adapters, mutually exclusive with adapter".into());
    }
    let mut result = BTreeMap::new();
    let mut sockets = BTreeSet::new();
    let mut surfaces = BTreeSet::new();
    for adapter in adapters {
        if !config.targets.contains_key(&adapter.coglet) || result.contains_key(&adapter.coglet) {
            return Err("adapter target is unpinned or duplicate".into());
        }
        let grants = adapter.grants.as_ref().unwrap_or(&config.grants);
        if !grants.is_object() || grants["coglet"] != adapter.coglet {
            return Err("adapter grants owner mismatch".into());
        }
        let raw = std::fs::read(&adapter.binding).map_err(|e| e.to_string())?;
        if !serde_json::from_slice::<serde_json::Value>(&raw)
            .map_err(|e| e.to_string())?
            .is_object()
        {
            return Err("adapter binding must be an object".into());
        }
        let binding = SurfaceBinding::from_config(&raw)?;
        if binding != SurfaceBinding::new(binding.surface().into(), vec![adapter.coglet.clone()])? {
            return Err("adapter binding must permit exactly its target".into());
        }
        if !surfaces.insert(binding.surface().to_owned()) {
            return Err("duplicate adapter surface".into());
        }
        // Reject aliases rather than allowing two target listeners to race for
        // the same pathname. The native listener separately checks UID and
        // private-parent ownership at bind/accept; never infer a UID from JSON.
        if !adapter.socket.is_absolute()
            || adapter.socket.components().any(|c| {
                !matches!(
                    c,
                    std::path::Component::RootDir | std::path::Component::Normal(_)
                )
            })
        {
            return Err("adapter socket must be an absolute normalized path".into());
        }
        #[cfg(unix)]
        std::os::unix::net::SocketAddr::from_pathname(&adapter.socket)
            .map_err(|e| e.to_string())?;
        let parent = adapter.socket.parent().ok_or("adapter socket parent")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, MetadataExt};
            match std::fs::DirBuilder::new().mode(0o700).create(parent) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.to_string()),
            }
            let meta = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
            // Match SurfaceListener admission without changing an existing
            // directory's permissions or following an immediate-parent symlink.
            if !meta.is_dir()
                || meta.uid() != unsafe { libc::geteuid() }
                || meta.mode() & 0o7777 != 0o700
            {
                return Err("socket parent must be owned directory mode 0700".into());
            }
        }
        let socket = std::fs::canonicalize(parent)
            .map_err(|e| e.to_string())?
            .join(adapter.socket.file_name().ok_or("adapter socket name")?);
        if !sockets.insert(socket) {
            return Err("duplicate adapter socket".into());
        }
        match adapter.socket.symlink_metadata() {
            Ok(_) => return Err("occupied adapter socket".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
        result.insert(adapter.coglet.clone(), (adapter, binding));
    }
    Ok(result)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn eight_local_bindings_admit_without_listeners_and_ninth_refuses() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new().prefix("ma").tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = DeviceConfig {
            hub: iroh::SecretKey::from_bytes(&[1; 32]).public(),
            device: iroh::SecretKey::from_bytes(&[2; 32]).public(),
            wal_root: root.path().join("wal"),
            quarantine: root.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        };
        let mut adapters = Vec::new();
        for i in 0..9 {
            let coglet = format!(
                "coglet:{}",
                iroh::SecretKey::from_bytes(&[10 + i; 32]).public()
            );
            let surface = format!(
                "surface:{}",
                iroh::SecretKey::from_bytes(&[30 + i; 32]).public()
            );
            let binding = root.path().join(format!("b{i}"));
            std::fs::write(
                &binding,
                serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[coglet]}))
                    .unwrap(),
            )
            .unwrap();
            config.targets.insert(
                coglet.clone(),
                serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1}))
                    .unwrap(),
            );
            adapters.push(AdapterConfig {
                socket: root.path().join(format!("s{i}")),
                binding,
                uid: unsafe { libc::geteuid() },
                coglet: coglet.clone(),
                grants: Some(json!({"coglet":coglet,"operations":[],"resources":[]})),
            });
        }
        assert_eq!(
            validate_adapters(&config, adapters[..8].to_vec())
                .unwrap()
                .len(),
            8
        );
        assert!(
            validate_adapters(&config, adapters.clone())
                .unwrap_err()
                .contains("at most eight")
        );
        assert!(adapters.iter().all(|a| !a.socket.exists()));
        // Singleton fallback is permitted only for its original owner.
        config.grants = adapters[0].grants.clone().unwrap();
        adapters[0].grants = None;
        assert_eq!(
            validate_adapters(&config, vec![adapters[0].clone()])
                .unwrap()
                .len(),
            1
        );
        adapters[1].grants = None;
        assert!(
            validate_adapters(&config, adapters[..2].to_vec())
                .unwrap_err()
                .contains("owner mismatch")
        );
        // Empty composition preserves the legacy optional listener untouched.
        config.adapter = Some(adapters[0].clone());
        assert!(validate_adapters(&config, Vec::new()).unwrap().is_empty());
        assert!(validate_adapters(&config, vec![adapters[0].clone()]).is_err());
    }
}
