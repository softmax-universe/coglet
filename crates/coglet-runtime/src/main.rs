//! Daemon packaging entry point. --mock-stdio is a data-only test adapter, not
//! an authenticated surface transport or a Wasm budget qualification claim.
use coglet_runtime::{MockEngine, Runtime, cbor};
use serde_json::Value;
use std::io::{self, Read, Write};

fn mock_stdio(trace_state: bool) -> Result<(), String> {
    let mut runtime: Option<Runtime> = None;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut header = [0; 4];
        match input.read(&mut header[..1]) {
            Ok(0) => return Ok(()),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        }
        input
            .read_exact(&mut header[1..])
            .map_err(|e| e.to_string())?;
        let n = u32::from_be_bytes(header) as usize;
        if n == 0 || n > 1_048_576 {
            return Err("invalid mock frame length".into());
        }
        let mut raw = vec![0; n];
        input.read_exact(&mut raw).map_err(|e| e.to_string())?;
        let request: Value = coglet_types::decode_profile(&raw)?
            .deserialized()
            .map_err(|e| e.to_string())?;
        let responses = match request["operation"].as_str() {
            Some("abi.step") => {
                if runtime.is_none() {
                    runtime = Some(Runtime::from_fixture(&request)?);
                }
                let result = runtime.as_mut().unwrap().step(
                    &request["inputs"],
                    &mut MockEngine::new(request["guest_script"].clone()),
                )?;
                vec![
                    result.clone(),
                    serde_json::json!({"record_hash":result["record_hash"],"state_hash":result["state_hash"]}),
                ]
            }
            Some("abi.admit") => {
                // ABI 0.2 DB guests stay closed here: this adapter has no
                // authenticated Database/Catalog manage port.
                let response = coglet_runtime::admit_module(&request)?;
                vec![
                    response.clone(),
                    serde_json::json!({"state_hash":response["state_hash"]}),
                ]
            }
            Some("abi.manifest_admit") => {
                let result = coglet_runtime::admit_manifest(
                    &request["manifest"],
                    &request["catalog"],
                    &request["grant"],
                );
                vec![
                    serde_json::json!({"admitted":result.is_ok(),"reason":result.err(),"instantiated":false}),
                ]
            }
            Some("abi.validate_trace") => {
                let result = Runtime::import_trace(&request["trace"]);
                let mut response = serde_json::json!({"valid":result.is_ok(),"dispatched":false});
                if trace_state {
                    response["engine_invocations"] = serde_json::json!(0);
                    if let Ok(runtime) = result {
                        response["state"] = runtime.archive_state()?;
                    }
                }
                vec![response]
            }
            _ => return Err("unsupported mock adapter operation".into()),
        };
        for response in responses {
            let bytes = cbor(&response)?;
            let len = u32::try_from(bytes.len()).map_err(|_| "response exceeds frame bound")?;
            output
                .write_all(&len.to_be_bytes())
                .and_then(|_| output.write_all(&bytes))
                .and_then(|_| output.flush())
                .map_err(|e| e.to_string())?;
        }
    }
}

use coglet_runtime::router_service;
#[cfg(feature = "native-engine")]
mod sandbox;

fn main() {
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        args if matches!(args, [flag] if flag == "--mock-stdio")
            || matches!(args, [flag, option, view] if flag == "--mock-stdio" && option == "--trace-view" && matches!(view.as_str(), "state" | "validity")) =>
        {
            let trace_state = !matches!(args, [_, _, view] if view == "validity");
            if let Err(error) = mock_stdio(trace_state) {
                eprintln!("cogletd mock adapter: {error}");
                std::process::exit(1);
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
        args if args
            .first()
            .is_some_and(|flag| flag == "--surface-service-socket") =>
        {
            let result = (|| {
                let [_, path, binding, uid, wal, setup_file, options @ ..] = args else {
                    return Err("invalid surface service arguments".to_owned());
                };
                let mut selected_profile = None;
                let mut catalog_configs = Vec::new();
                let mut additional_bindings = Vec::new();
                let mut remaining = options;
                while !remaining.is_empty() {
                    remaining = match remaining {
                        [option, value, rest @ ..] if option == "--contract-profile" => {
                            if selected_profile.is_some() {
                                return Err("duplicate contract-profile selector".into());
                            }
                            selected_profile =
                                Some(value.parse::<coglet_runtime::ContractProfile>()?);
                            rest
                        }
                        [option, file, pin, rest @ ..]
                            if option == "--trusted-extension-catalog" =>
                        {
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
                        return Err(
                            "conflicting setup and daemon contract_profile selectors".into()
                        );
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
                for (path, file, uid) in
                    std::iter::once((path, binding, uid)).chain(additional_bindings)
                {
                    let binding = coglet_runtime::SurfaceBinding::from_config(
                        &std::fs::read(file).map_err(|e| e.to_string())?,
                    )?;
                    if !sources.insert(binding.surface().to_owned()) || !paths.insert(path.clone())
                    {
                        return Err("duplicate surface identity or socket path".into());
                    }
                    let uid = uid.parse::<u32>().map_err(|e| e.to_string())?;
                    bindings.push((path, binding, uid));
                }
                if setup["manifest"]["version"] == "1.2" && setup.get("native_schedule").is_none() {
                    return Err("guest-read-1.2 requires explicit native_schedule".into());
                }
                let mut service = if catalog_configs.is_empty() {
                    coglet_runtime::RuntimeService::open(std::path::Path::new(wal), &setup, 128)?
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
                    let catalog = coglet_runtime::TrustedExtensionCatalog::compose(loaded)?;
                    coglet_runtime::RuntimeService::open_with_catalog(
                        std::path::Path::new(wal),
                        &setup,
                        128,
                        catalog,
                    )?
                };
                if let Some(schedule) = setup.get("native_schedule") {
                    #[cfg(feature = "native-engine")]
                    service.enable_native(
                        serde_json::from_value(schedule.clone()).map_err(|e| e.to_string())?,
                    )?;
                    #[cfg(not(feature = "native-engine"))]
                    {
                        let _ = schedule;
                        return Err("native-engine feature unavailable".to_string());
                    }
                }
                // Activate the coherent clock even without an attached scheduler.
                service.supervised_now()?;
                let service = std::sync::Arc::new(std::sync::Mutex::new(service));
                // Bind all endpoints first. Any bind failure drops earlier listeners;
                // no worker accepts with partially installed supervision.
                let servers = bindings
                    .into_iter()
                    .map(|(path, binding, uid)| {
                        coglet_runtime::socket::SurfaceListener::bind(
                            std::path::Path::new(path),
                            uid,
                            binding,
                        )?
                        .with_service(service.clone())
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                std::thread::scope(|scope| {
                    for server in servers {
                        scope.spawn(move || {
                            loop {
                                if let Err(error) = server.serve_one() {
                                    eprintln!("surface connection: {error}");
                                }
                            }
                        });
                    }
                });
                #[allow(unreachable_code)]
                Ok::<(), String>(())
            })();
            if let Err(error) = result {
                eprintln!("cogletd surface service: {error}");
                std::process::exit(1);
            }
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
        [flag, path, binding, uid] if flag == "--surface-probe-socket" => {
            let result = (|| {
                let binding = coglet_runtime::SurfaceBinding::from_config(
                    &std::fs::read(binding).map_err(|e| e.to_string())?,
                )?;
                let uid = uid.parse::<u32>().map_err(|e| e.to_string())?;
                let server = coglet_runtime::socket::SurfaceListener::bind(
                    std::path::Path::new(path),
                    uid,
                    binding,
                )?;
                loop {
                    if let Err(error) = server.serve_one() {
                        eprintln!("surface connection: {error}");
                    }
                }
                #[allow(unreachable_code)]
                Ok::<(), String>(())
            })();
            if let Err(error) = result {
                eprintln!("cogletd surface probe: {error}");
                std::process::exit(1);
            }
        }
        [flag] if flag == "--sandbox-stdio" => {
            #[cfg(feature = "native-engine")]
            let result = sandbox::run();
            #[cfg(not(feature = "native-engine"))]
            let result: Result<(), String> =
                Err("sandbox requires native-engine; no mock fallback".into());
            if let Err(error) = result {
                eprintln!("cogletd sandbox: {error}");
                std::process::exit(1);
            }
        }
        [flag, path] if flag == "--pin-home-peer" || flag == "--revoke-home-peer" => {
            if let Err(error) = router_service::pin_home(path, flag == "--revoke-home-peer") {
                eprintln!("cogletd Home provisioning: {error}");
                std::process::exit(1);
            }
        }
        [flag, path] if flag == "--router-service" => {
            if let Err(error) = router_service::run(path) {
                eprintln!("cogletd router service: {error}");
                std::process::exit(1);
            }
        }
        // Preserve the workspace packaging smoke contract; this exits immediately
        // and never claims to have started a production daemon.
        [] => println!("cogletd {}", env!("CARGO_PKG_VERSION")),
        [flag] if flag == "--version" => println!("cogletd {}", env!("CARGO_PKG_VERSION")),
        [flag] if flag == "--features" => println!(
            "engine={} device={} validator=coglet-runtime-git-validator",
            if cfg!(feature = "native-engine") {
                "wamr"
            } else {
                "reference"
            },
            cfg!(feature = "device")
        ),
        _ => {
            eprintln!(
                "usage: cogletd --version | --mock-stdio | --router-service CONFIG.json | --surface-service-socket SOCKET BINDING_JSON UID WAL SETUP_JSON [--contract-profile surface-0.1|surface-0.2] [--trusted-extension-catalog CATALOG_JSON SHA256] [--additional-surface-binding SOCKET BINDING_JSON UID]...\nService mode hosts committed outbox/receipts; native scheduling requires the native-engine feature and explicit supervisor configuration. --router-service enrolls as Role::Device then serves manage.patch/tail_log/read/write/pause/step and hub.install/start/stop/status/receipt/inbox/cancel/actions. It does not execute Wasm without a connected adapter session. An optional config `profile` (ADR-0033) enables the private local producer socket and boot-closed output custody; without it neither exists."
            );
            std::process::exit(2);
        }
    }
}
