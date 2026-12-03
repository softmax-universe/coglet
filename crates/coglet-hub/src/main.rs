//! Operator-only startup configuration is not a wire RPC or a guest input.
use coglet_hub::{Kernel, Registration, operator::socket::StateLock};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    peering: Option<coglet_hub::peering_service::Settings>,
    #[serde(default)]
    operator: Option<coglet_hub::operator::service::Provisioning>,
    #[serde(default)]
    observation: Option<coglet_hub::operator::service::ObservationPolicy>,
    #[serde(default)]
    recipes: Vec<coglet_hub::kernel::saga::Recipe>,
    #[serde(default)]
    peers: Vec<Peer>,
    #[serde(default)]
    coglets: Vec<Registration>,
    /// Trusted-local fixed-origin LLM worker; absent = disabled.
    #[serde(default)]
    gateway: Option<coglet_hub::gateway_worker::Settings>,
    /// Trusted host policy for `hub.realtime_token` (ADR-0050); absent = disabled.
    #[serde(default)]
    realtime: Option<coglet_hub::realtime::RealtimeSettings>,
    /// Opt-in trusted supervised WorkRouter surface adapter (one role, one
    /// pinned private runtime socket); absent = disabled. See `work_service`.
    #[serde(default)]
    work_adapter: Option<coglet_hub::work_service::Settings>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    device: String,
    grants: Vec<Grant>,
}
fn identity(root: &Path) -> Result<(SecretKey, StateLock), Box<dyn std::error::Error>> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    fs::create_dir_all(root)?;
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err("state directory must not be a symlink".into());
    }
    // The containing directory protects SQLite, journals and local provisioning.
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    let lock = StateLock::acquire(root)?;
    let path = root.join("hub.key");
    let missing = match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
                return Err("hub.key must be a private regular file".into());
            }
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => return Err(error.into()),
    };
    if missing {
        let key = SecretKey::generate();
        let staging = root.join(format!(".hub.key.{}.pending", key.public()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staging)?;
        file.write_all(hex::encode(key.to_bytes()).as_bytes())?;
        file.sync_all()?;
        fs::rename(staging, &path)?;
        fs::File::open(root)?.sync_all()?;
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err("hub.key must be a private regular file".into());
    }
    let bytes: [u8; 32] = hex::decode(fs::read_to_string(path)?)?
        .try_into()
        .map_err(|_| "invalid identity key")?;
    Ok((SecretKey::from_bytes(&bytes), lock))
}
fn read_config(path: &Path, service_uid: u32) -> Result<Config, Box<dyn std::error::Error>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    const LIMIT: u64 = 1_048_576;
    // Inspect the opened inode, not a check-then-read pathname. NONBLOCK avoids
    // hanging on a FIFO; NOFOLLOW refuses a substituted final symlink.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != service_uid
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > LIMIT
    {
        return Err("config must be a service-owned private regular file (at most 1 MiB)".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT
        || bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{')
    {
        return Err("config must be a bounded JSON object".into());
    }
    // Direct typed decoding preserves duplicate-field rejection.
    Ok(serde_json::from_slice(&bytes)?)
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3
        || !matches!(args[1].as_str(), "identity" | "serve")
        || (args[1] == "identity" && args.len() != 3)
        || (args[1] == "serve" && args.len() != 4)
    {
        return Err(
            "usage: coglet-hub identity STATE_DIR | coglet-hub serve STATE_DIR CONFIG.json".into(),
        );
    }
    let root = Path::new(&args[2]);
    let (key, state_lock) = identity(root)?;
    if args[1] == "identity" {
        println!("{}", json!({"hub":key.public().to_string()}));
        return Ok(());
    }
    use std::os::unix::fs::MetadataExt;
    let service_uid = fs::symlink_metadata(root)?.uid();
    let config = read_config(Path::new(&args[3]), service_uid)?;
    if let Some(settings) = &config.gateway {
        settings.validate()?;
    }
    if let Some(policy) = &config.observation {
        policy.validate(service_uid)?;
    }
    if let Some(provisioning) = &config.operator {
        provisioning.validate(service_uid)?;
    }
    let mut alpns = vec![ALPN.to_vec()];
    if config.peering.is_some() {
        alpns.push(coglet_proto::peering::PEERING_ALPN.to_vec());
    }
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(key.clone())
        .alpns(alpns)
        .bind()
        .await?;
    let kernel = Kernel::open(
        root,
        endpoint.id(),
        Arc::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs())
        }),
    )?;
    let kernel = match config.realtime {
        Some(settings) => kernel.with_realtime(Arc::new(settings.build()?)),
        None => kernel,
    };
    let mut invites = BTreeMap::new();
    let peering = config
        .peering
        .map(|settings| {
            coglet_hub::peering_service::Service::open(root, endpoint.id(), settings).map(Arc::new)
        })
        .transpose()?;
    if !config.peers.is_empty() {
        kernel.open_window(Duration::from_secs(60)).await?;
    }
    for peer in config.peers {
        let id = peer.device.parse()?;
        let invite = kernel
            .invite(id, Duration::from_secs(60), peer.grants)
            .await?;
        invites.insert(peer.device, invite);
    }
    for coglet in config.coglets {
        kernel.register(coglet).await?;
    }
    let service = match config.operator {
        Some(p) => coglet_hub::operator::service::Service::new(kernel.clone(), service_uid, p)?
            .with_executor(coglet_hub::kernel::saga::Executor {
                key,
                recipes: config.recipes,
            }),
        None => coglet_hub::operator::service::Service::unprovisioned(kernel.clone()),
    };
    // Registrations must exist before exact scope provisioning. Complete policy
    // replacement/retirement BEFORE exposing the socket. Service admission
    // terminalizes unfinished prior-epoch observations before any dispatch.
    let service = Arc::new(match config.observation {
        Some(policy) => {
            let service = service.with_observation(service_uid, policy)?;
            service.provision_observation().await?;
            service
        }
        None => {
            kernel.retire_observation_policy(service_uid).await?;
            service
        }
    });
    let socket = coglet_hub::operator::socket::OperatorSocket::bind_locked(&state_lock).await?;
    // Connect + negotiate BEFORE readiness; any failure refuses startup. The
    // supervised loop is dropped (never restarted) when its task ends.
    let mut work = match config.work_adapter {
        Some(settings) => {
            Some(coglet_hub::work_service::Running::start(root.to_path_buf(), settings).await?)
        }
        None => None,
    };
    let (operator_stop, stopped) = tokio::sync::oneshot::channel();
    let saga_task = tokio::spawn(service.clone().run());
    let mut operator_task = tokio::spawn(coglet_hub::operator::server::serve(
        socket,
        service.clone(),
        128,
        async {
            let _ = stopped.await;
        },
    ));
    // Explicit local operator bootstrap output, not a log: redirect stdout to a
    // private file. Invite values never enter tracing, errors or the audit store.
    println!(
        "{}",
        json!({"hub":endpoint.id().to_string(),"address":format!("{:?}",endpoint.addr()),"direct_addresses":endpoint.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>(),"invites":invites})
    );
    std::io::stdout().flush()?;
    let gateway_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut gateway_task = config.gateway.map(|settings| {
        let root = root.to_path_buf();
        let hub = endpoint.id();
        let service = service.clone();
        let stop = gateway_stop.clone();
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            coglet_hub::gateway_worker::run(settings, &root, hub, service, stop, handle)
        })
    });
    let limit = Arc::new(tokio::sync::Semaphore::new(128));
    let mut tasks = tokio::task::JoinSet::new();
    let mut gateway_failed = false;
    if let Some(peering) = peering.clone() {
        let endpoint = endpoint.clone();
        tasks.spawn(async move {
            peering.dial(endpoint).await;
        });
    }
    loop {
        tokio::select! {
            result=&mut operator_task=> {
                gateway_stop.store(true, std::sync::atomic::Ordering::SeqCst);
                if let Some(task) = gateway_task { let _ = task.await?; }
                result??; return Err("operator listener ended unexpectedly".into());
            },
            result = async { gateway_task.as_mut().expect("enabled gateway task").await }, if gateway_task.is_some() => {
                // Do not keep advertising a healthy host after its configured
                // worker has stopped or panicked. Emit only a closed static code.
                let code = match result {
                    Ok(Err(error)) => coglet_hub::gateway_worker::failure_code(&error),
                    Ok(Ok(())) => "worker_stopped",
                    Err(_) => "worker_panicked",
                };
                eprintln!("gateway worker stopped: {code}");
                gateway_task = None;
                gateway_failed = true;
                break;
            },
            _=tokio::signal::ctrl_c()=>break,
            Some(_)=tasks.join_next(), if !tasks.is_empty()=>{},
            incoming=endpoint.accept()=> {
                let Some(incoming)=incoming else {break};
                let Ok(permit)=limit.clone().try_acquire_owned() else {drop(incoming);continue};
                let kernel=kernel.clone(); let local=endpoint.id(); let service=service.clone(); let peering=peering.clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    if let Ok(Ok(connection))=tokio::time::timeout(Duration::from_secs(10),incoming).await {
                        if connection.alpn() == coglet_proto::peering::PEERING_ALPN {
                            if let Some(peering) = peering { peering.serve(connection).await; }
                            return;
                        }
                        if let Ok(session)=Session::new(connection,local,Role::Hub) {
                            let peer=session.peer();
                            if let Ok(token)=kernel.transport_connected(peer).await {
                                let _=session.clone().serve(service.connection(session,token)).await;
                                service.detach(peer,token);
                                let _=kernel.transport_disconnected(peer,token).await;
                            }
                        }
                    }
                });
            }
        }
    }
    gateway_stop.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(task) = gateway_task
        && !matches!(task.await, Ok(Ok(())))
    {
        gateway_failed = true;
    }
    if let Some(running) = work.take() {
        running.shutdown().await;
    }
    saga_task.abort();
    let _ = saga_task.await;
    endpoint.close().await;
    let _ = operator_stop.send(());
    operator_task.await??;
    tasks.shutdown().await;
    if gateway_failed {
        return Err("gateway worker stopped; operator reconciliation required".into());
    }
    Ok(())
}
