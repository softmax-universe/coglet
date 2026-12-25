use coglet_runtime::{
    RuntimeService, SurfaceBinding, TrustedExtensionCatalog, socket::SurfaceListener,
};
use serde_json::Value;

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Arc, Mutex},
};

pub(super) struct AppService {
    pub service: Arc<Mutex<RuntimeService>>,
    pub catalog: Option<TrustedExtensionCatalog>,
    pub mcp_binding: Option<SurfaceBinding>,
    pub listeners: Vec<SurfaceListener>,
}

pub(super) fn installed_binding() -> Result<SurfaceBinding, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open("mcp-binding.json")
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::getuid() }
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || !(1..=4096).contains(&meta.len())
    {
        return Err("invalid installed MCP binding file".into());
    }
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 4096 {
        return Err("oversized installed MCP binding".into());
    }
    SurfaceBinding::from_config(&bytes)
}

pub(super) fn open(args: &[String]) -> Result<AppService, String> {
    if args
        .first()
        .is_none_or(|flag| flag != "--surface-service-socket")
    {
        return Err("expected app surface service arguments".into());
    }
    let [_, path, binding, uid, wal, setup_file, options @ ..] = args else {
        return Err("invalid surface service arguments".to_owned());
    };
    let mut reconcile_retention = false;
    let mut selected_profile = None;
    let mut catalog_configs = Vec::new();
    let mut additional_bindings = Vec::new();
    let mut remaining = options;
    while !remaining.is_empty() {
        remaining = match remaining {
            [option, rest @ ..] if option == "--reconcile-retained-dispatches" => {
                if reconcile_retention {
                    return Err("duplicate local retention restart selector".into());
                }
                reconcile_retention = true;
                rest
            }
            [option, value, rest @ ..] if option == "--contract-profile" => {
                if selected_profile.is_some() {
                    return Err("duplicate contract-profile selector".into());
                }
                selected_profile = Some(value.parse::<coglet_runtime::ContractProfile>()?);
                rest
            }
            [option, file, pin, rest @ ..] if option == "--trusted-extension-catalog" => {
                catalog_configs.push((file, pin));
                rest
            }
            [option, socket, binding, uid, rest @ ..]
                if option == "--additional-surface-binding" =>
            {
                // Finite supervisor-owned listeners, never hello-selected identities.
                if additional_bindings.len() >= 7 {
                    return Err("at most eight surface bindings are supported".into());
                }
                additional_bindings.push((socket, binding, uid));
                rest
            }
            _ => return Err("invalid surface service/profile/catalog arguments".into()),
        };
    }
    let profile = selected_profile.unwrap_or_default();
    let mut setup: Value =
        serde_json::from_slice(&std::fs::read(setup_file).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let setup_object = setup.as_object_mut().ok_or("setup must be an object")?;
    if let Some(saved) = setup_object.get("contract_profile") {
        let saved: coglet_runtime::ContractProfile =
            serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
        if saved != profile {
            return Err("conflicting setup and daemon contract_profile selectors".into());
        }
    }
    // Omission remains the exact legacy setup bytes; nondefault selection
    // becomes trusted setup before manifest/catalog admission or listening.
    if profile != coglet_runtime::ContractProfile::Surface01 {
        setup_object.insert(
            "contract_profile".into(),
            serde_json::to_value(profile).unwrap(),
        );
    }
    // Validate every trusted binding before opening WAL or exposing sockets.
    // Each identity has one serial listener: a second session cannot revoke
    // a live sibling under the same surface's epoch.
    let mut bindings = Vec::new();
    let mut sources = std::collections::BTreeSet::new();
    let mut paths = std::collections::BTreeSet::new();
    for (path, file, uid) in std::iter::once((path, binding, uid)).chain(additional_bindings) {
        let binding =
            SurfaceBinding::from_config(&std::fs::read(file).map_err(|e| e.to_string())?)?;
        if !sources.insert(binding.surface().to_owned()) || !paths.insert(path.clone()) {
            return Err("duplicate surface identity or socket path".into());
        }
        let uid = uid.parse::<u32>().map_err(|e| e.to_string())?;
        bindings.push((path, binding, uid));
    }
    if setup["manifest"]["version"] == "1.2" && setup.get("native_schedule").is_none() {
        return Err("guest-read-1.2 requires explicit native_schedule".into());
    }
    let catalog = if catalog_configs.is_empty() {
        None
    } else {
        let mut loaded = Vec::with_capacity(catalog_configs.len());
        for (file, pin) in catalog_configs {
            let raw = std::fs::read(file).map_err(|e| e.to_string())?;
            loaded.push(
                coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
                    &raw, pin, profile,
                )?,
            );
        }
        Some(TrustedExtensionCatalog::compose(loaded)?)
    };
    let mut service = match &catalog {
        Some(catalog) => {
            RuntimeService::open_with_catalog(Path::new(wal), &setup, 128, catalog.clone())?
        }
        None => RuntimeService::open(Path::new(wal), &setup, 128)?,
    };
    // Explicit supervisor startup request, under inherited supervision and exclusive WAL
    // custody, before listeners, work-router launch or native guest execution.
    if reconcile_retention {
        // ADR-0070: after a reboot, expire everything retained instead of
        // refusing forever. Existing history is only ever appended to.
        if service.fence_changed_boot_for_local_restart()? {
            eprintln!("local reboot recovery: retained deadlines expired; history retained");
        }
        let count = service.retire_expired_dispatches_for_local_restart()?;
        eprintln!("local retention restart: retired {count} expired dispatches; receipts retained");
    }
    if let Some(schedule) = setup.get("native_schedule") {
        #[cfg(feature = "native-engine")]
        {
            service.enable_native(
                serde_json::from_value(schedule.clone()).map_err(|e| e.to_string())?,
            )?;
            service.close_app_links_on_guest_trap();
        }
        #[cfg(not(feature = "native-engine"))]
        {
            let _ = schedule;
            return Err("native-engine feature unavailable".to_string());
        }
    }
    // Activate the coherent clock even without an attached scheduler.
    service.supervised_now()?;
    let service = std::sync::Arc::new(std::sync::Mutex::new(service));
    // Capture the installed binding before serving. It is identity input only.
    // Every attach also compares a fresh no-follow read with the reviewed binding.
    let mcp_binding = installed_binding()
        .ok()
        .filter(|binding| !sources.contains(binding.surface()));
    // Bind all endpoints first. Any bind failure drops earlier listeners;
    // no worker accepts with partially installed supervision.
    let servers = bindings
        .into_iter()
        .map(|(path, binding, uid)| {
            SurfaceListener::bind(std::path::Path::new(path), uid, binding)?
                .with_native_mcp_only()
                .with_service(service.clone())
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(AppService {
        service,
        catalog,
        mcp_binding,
        listeners: servers,
    })
}
