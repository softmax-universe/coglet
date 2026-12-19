//! Operator-only startup configuration is not a wire RPC or a guest input.
mod registration_cli;
mod work_recovery_cli;
use coglet_hub::{
    Kernel, Registration, Store,
    memory_boundary::Witness,
    operator::socket::StateLock,
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    work_router::{WitnessPin, WorkLink, WorkRole},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DiscoveryMode {
    #[default]
    Minimal,
    N0,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlpnProxyConfig {
    alpn: String,
    socket: PathBuf,
    allowed_roles: Vec<String>,
    #[serde(default)]
    require_browser_allowed: bool,
    #[serde(default = "default_preamble_type")]
    preamble_type: u8,
}

fn default_preamble_type() -> u8 {
    32
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivateRowConfig {
    name: String,
    db_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceMemberConfig {
    coglet: String,
    device: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceGrantConfig {
    actor: String,
    #[serde(default)]
    ticket: Option<String>,
    permission: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceScopeConfig {
    peer: String,
    actor: String,
    #[serde(default)]
    ticket: Option<String>,
    grant: Grant,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceStartupConfig {
    attention: String,
    owner_actor: String,
    #[serde(default)]
    members: Vec<PresenceMemberConfig>,
    #[serde(default)]
    grants: Vec<PresenceGrantConfig>,
    #[serde(default)]
    scopes: Vec<PresenceScopeConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// Explicit private Console metadata export; disabled by default.
    #[serde(default)]
    console: Option<coglet_hub::kernel::console::Settings>,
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
    #[serde(default)]
    browser_work: Option<coglet_hub::work_router::BrowserRemoteSettings>,
    /// Optional fixed IPv4 UDP port for `iroh::Endpoint`; absent = ephemeral `:0`.
    #[serde(default)]
    bind_port: Option<u16>,
        #[serde(default)]
    bind_loopback: bool,
    #[serde(default)]
    app_presence: Option<coglet_hub::app_presence::Settings>,
    #[serde(default)]
    discovery: DiscoveryMode,
    #[serde(default)]
    ticket_path: Option<PathBuf>,
    #[serde(default)]
    alpn_proxies: Vec<AlpnProxyConfig>,
    #[serde(default)]
    private_rows: Vec<PrivateRowConfig>,
    #[serde(default)]
    presence: Option<PresenceStartupConfig>,
    #[serde(default)]
    allow_dynamic_enrollment: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    device: String,
    grants: Vec<Grant>,
    #[serde(default)]
    pre_enroll: bool,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    browser_allowed: bool,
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinWorkConfig {
    role: WorkRole,
    household: String,
    local_router: String,
    remote_router: String,
    attending: String,
    origin: String,
    owner: String,
    executor: String,
    send_actor: String,
    recv_actor: String,
    coglet_key_path: PathBuf,
    #[serde(default)]
    clock_offset: i64,
}
fn read_private_bytes(
    path: &Path,
    service_uid: u32,
    limit: u64,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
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
        || meta.len() > limit
    {
        return Err("config must be a service-owned private regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("private file exceeds size limit".into());
    }
    Ok(bytes)
}
fn read_private_json<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
) -> Result<T, Box<dyn std::error::Error>> {
    read_private_json_limit(path, service_uid, 1_048_576)
}
fn read_work_recovery_json<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
) -> Result<T, Box<dyn std::error::Error>> {
    read_private_json_limit(
        path,
        service_uid,
        coglet_runtime::MAX_WORK_RECOVERY_BYTES as u64,
    )
}
fn read_private_json_limit<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
    limit: u64,
) -> Result<T, Box<dyn std::error::Error>> {
    let bytes = read_private_bytes(path, service_uid, limit)?;
    if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return Err("config must be a bounded JSON object".into());
    }
    // Direct typed decoding preserves duplicate-field rejection.
    Ok(serde_json::from_slice(&bytes)?)
}
fn load_coglet_key(path: &Path, service_uid: u32) -> Result<SecretKey, Box<dyn std::error::Error>> {
    let raw = read_private_bytes(path, service_uid, 256)?;
    let bytes: [u8; 32] = if raw.len() == 32 {
        raw.try_into().map_err(|_| "invalid coglet signing key")?
    } else {
        let text = String::from_utf8(raw).map_err(|_| "invalid coglet signing key")?;
        hex::decode(text.trim())?
            .try_into()
            .map_err(|_| "invalid coglet signing key")?
    };
    Ok(SecretKey::from_bytes(&bytes))
}
fn coglet_identity(path: &Path) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut created = false;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(mut file) => {
            let key = SecretKey::generate();
            file.write_all(hex::encode(key.to_bytes()).as_bytes())?;
            file.sync_all()?;
            created = true;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let key = load_coglet_key(path, unsafe { libc::geteuid() })?;
    Ok(json!({
        "coglet": format!("coglet:{}", key.public()),
        "path": path,
        "created": created,
    }))
}
fn pin_work(
    root: &Path,
    hub_key: &SecretKey,
    service_uid: u32,
    pin: PinWorkConfig,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let hub_id = hub_key.public();
    let expected_local = format!("hub:{hub_id}");
    if pin.local_router != expected_local || pin.remote_router == expected_local {
        return Err("local_router must match hub identity and differ from remote_router".into());
    }
    let coglet_key = load_coglet_key(&pin.coglet_key_path, service_uid)?;
    let local_coglet = match pin.role {
        WorkRole::Origin => pin.origin.clone(),
        WorkRole::Executor => pin.executor.clone(),
    };
    if format!("coglet:{}", coglet_key.public()) != local_coglet {
        return Err("coglet_key_path public key does not match local role coglet".into());
    }
    let db = root.join("kernel.db");
    let authority = Authority::open(&db)?;
    let mut store = Store::open(&db)?;
    let witness = match store.work_router_pinned_witness_for(
        pin.role,
        &local_coglet,
        (&pin.origin, &pin.local_router, &pin.remote_router),
    ) {
        Ok(existing) => existing,
        Err(_) => {
            let device = SecretKey::generate().public();
            let scope = Scope {
                actor: pin.local_router.clone(),
                ticket: None,
            };
            let grant = Grant {
                method: "hub.inbox".into(),
                target: Some(local_coglet.clone()),
                generation: 1,
                expires: u64::MAX,
            };
            authority.open_window(Duration::from_secs(60))?;
            let invite =
                authority.issue_invite(hub_id, Duration::from_secs(60), vec![grant.clone()])?;
            authority.enroll(hub_id, Some(&invite))?;
            authority.provision_scope(hub_id, &scope, &grant)?;
            let statement = json!({
                "purpose": "delegation",
                "coglet": local_coglet,
                "hub": hub_id.to_string(),
                "device": device.to_string(),
                "generation": 1,
                "expires": u64::MAX,
                "methods": ["hub.inbox"],
            });
            let sig = coglet_key.sign(&signing::preimage("delegation", &statement)?);
            authority.accept_delegation(
                hub_id,
                device,
                &local_coglet,
                &json!({
                    "statement": statement,
                    "signer": coglet_key.public().to_string(),
                    "signature": hex::encode(sig.to_bytes()),
                }),
                || Some(10),
            )?;
            Witness {
                hub: hub_id,
                device,
                target: local_coglet.clone(),
                scope,
                grant,
                delegation_generation: 1,
            }
        }
    };
    store.peering_pin_link(&PeerLinkPin {
        household: pin.household.clone(),
        local_router: pin.local_router.clone(),
        remote_router: pin.remote_router.clone(),
        attending: pin.attending.clone(),
    })?;
    let is_origin = matches!(pin.role, WorkRole::Origin);
    for cap in ["intent.request", "intent.cancel", "intent.report"] {
        let (sender, receiver, origin_id, target_id) = if cap == "intent.report" {
            if is_origin {
                (
                    &pin.remote_router,
                    &pin.local_router,
                    &pin.executor,
                    &pin.origin,
                )
            } else {
                (
                    &pin.local_router,
                    &pin.remote_router,
                    &pin.executor,
                    &pin.origin,
                )
            }
        } else if is_origin {
            (
                &pin.local_router,
                &pin.remote_router,
                &pin.origin,
                &pin.executor,
            )
        } else {
            (
                &pin.remote_router,
                &pin.local_router,
                &pin.origin,
                &pin.executor,
            )
        };
        store.peering_pin_route(&PeerRoutePin {
            household: pin.household.clone(),
            sender: sender.clone(),
            receiver: receiver.clone(),
            origin: origin_id.clone(),
            target: target_id.clone(),
            capability: cap.into(),
        })?;
        if (cap == "intent.report") == is_origin {
            store.peering_pin_origin_binding(&OriginBinding {
                sender: pin.remote_router.clone(),
                origin: if is_origin {
                    pin.executor.clone()
                } else {
                    pin.origin.clone()
                },
                actor: pin.recv_actor.clone(),
                ticket: None,
            })?;
        }
        for layer in AuthorityLayer::ALL {
            store.peering_set_layer_grant(layer, cap, true)?;
        }
    }
    let witness_pin = WitnessPin::of(&witness);
    store.work_router_pin_link(&WorkLink {
        role: pin.role,
        household: pin.household,
        local_router: pin.local_router,
        remote_router: pin.remote_router,
        origin: pin.origin,
        owner: pin.owner,
        executor: pin.executor,
        send_actor: pin.send_actor,
        send_ticket: None,
        recv_actor: pin.recv_actor,
        recv_ticket: None,
        private: None,
        clock_offset: pin.clock_offset,
        witness: witness_pin,
    })?;
    Ok(json!({
        "hub": hub_id.to_string(),
        "coglet": local_coglet,
        "device": witness.device.to_string(),
    }))
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if (args.get(1).is_some_and(|s| s == "serve")
        && !(args.len() == 4 || (args.len() == 6 && args[4] == "--secret-fd")))
        || args.len() < 3
        || !matches!(
            args[1].as_str(),
            "identity"
                | "prepare-compiled-pair"
                | "coglet-identity"
                | "register-coglet"
                | "preview-coglet-registration"
                | "rotate-coglet-delegation"
                | "serve"
                | "pin-work"
                | "pin-peer"
                | "retire-work"
                | "authorize-work-retirement"
        )
        || (matches!(args[1].as_str(), "identity" | "coglet-identity") && args.len() != 3)
        || (matches!(
            args[1].as_str(),
            "register-coglet"
                | "preview-coglet-registration"
                | "rotate-coglet-delegation"
                | "pin-work"
                | "pin-peer"
                | "retire-work"
                | "authorize-work-retirement"
        ) && args.len() != 4)
    {
        return Err(
            "usage: coglet-hub identity STATE_DIR | coglet-hub coglet-identity KEY_PATH | coglet-hub register-coglet STATE_DIR REGISTRATION.json | coglet-hub pin-work STATE_DIR PIN.json | coglet-hub serve STATE_DIR CONFIG.json | coglet-hub retire-work STATE_DIR RECOVERY.json | coglet-hub authorize-work-retirement STATE_DIR POLICY.json".into(),
        );
    }
    if args[1] == "coglet-identity" {
        println!("{}", coglet_identity(Path::new(&args[2]))?);
        return Ok(());
    }
    if args[1] == "prepare-compiled-pair" {
        if args.len() != 3 {
            return Err("usage: coglet-hub prepare-compiled-pair PLAN.json".into());
        }
        let plan = read_private_json(Path::new(&args[2]), unsafe { libc::geteuid() })?;
        println!("{}", coglet_hub::build::pair::prepare(plan)?);
        return Ok(());
    }
    let root = Path::new(&args[2]);
    let (key, _state_lock) = if matches!(
        args[1].as_str(),
        "register-coglet" | "preview-coglet-registration" | "rotate-coglet-delegation"
    ) {
        registration_cli::identity(root)?
    } else {
        identity(root)?
    };
    if args[1] == "identity" {
        println!("{}", json!({"hub":key.public().to_string()}));
        return Ok(());
    }
    use std::os::unix::fs::MetadataExt;
    let service_uid = fs::symlink_metadata(root)?.uid();
    if matches!(
        args[1].as_str(),
        "register-coglet" | "preview-coglet-registration" | "rotate-coglet-delegation"
    ) {
        if unsafe { libc::geteuid() } != service_uid {
            return Err("registration requires the state owner UID".into());
        }
        println!(
            "{}",
            registration_cli::run(root, &key, service_uid, Path::new(&args[3]), &args[1]).await?
        );
        return Ok(());
    }
    if matches!(
        args[1].as_str(),
        "retire-work" | "authorize-work-retirement"
    ) && unsafe { libc::geteuid() } != service_uid
    {
        return Err("Work administration requires the state owner UID".into());
    }
    if args[1] == "authorize-work-retirement" {
        let policy: coglet_hub::work_router::WorkRetirementPolicy =
            read_work_recovery_json(Path::new(&args[3]), service_uid)?;
        if policy.native_hub != key.public().to_string() {
            return Err("foreign administrative hub".into());
        }
        Store::open(root.join("kernel.db"))?.work_router_set_retirement_policy(
            service_uid,
            &policy,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs()),
        )?;
        println!("{}", json!({"administrative_policy":policy}));
        return Ok(());
    }
    if args[1] == "retire-work" {
        let recovery = read_work_recovery_json(Path::new(&args[3]), service_uid)?;
        println!(
            "{}",
            work_recovery_cli::run(root, &key, service_uid, recovery).await?
        );
        return Ok(());
    }
    if args[1] == "pin-work" {
        let pin: PinWorkConfig = read_private_json(Path::new(&args[3]), service_uid)?;
        println!("{}", pin_work(root, &key, service_uid, pin)?);
        return Ok(());
    }
    if args[1] == "pin-peer" {
        let pin: coglet_proto::authority::EnrollmentPin =
            read_private_json(Path::new(&args[3]), service_uid)?;
        if pin.local_router != format!("hub:{}", key.public()) {
            return Err("local peer pin must match retained router identity".into());
        }
        Store::open(root.join("kernel.db"))?.peering_pin_link(&PeerLinkPin {
            household: pin.household,
            local_router: pin.local_router,
            remote_router: pin.remote_router,
            attending: pin.attending,
        })?;
        println!(
            "{}",
            json!({"peering_pin":"installed","grants_installed":false})
        );
        return Ok(());
    }
    let state_lock = _state_lock;
    let config: Config = read_private_json(Path::new(&args[3]), service_uid)?;
    // One enrollment invitation must contain the entire reviewed grant set.
    // Otherwise the public invite map silently hides earlier same-device grants.
    let mut devices = std::collections::HashSet::new();
    for peer in &config.peers {
        let device: iroh::EndpointId = peer.device.parse()?;
        if !devices.insert(device) {
            return Err("combine peer grants into one entry per device before enrollment".into());
        }
    }
    if let Some(settings) = &config.gateway {
        settings.validate()?;
    }
    if let Some(policy) = &config.observation {
        policy.validate(service_uid)?;
    }
    if let Some(provisioning) = &config.operator {
        provisioning.validate(service_uid)?;
    }
    if let Some(settings) = &config.app_presence {
        settings.validate()?;
    }
    let secret_fd = if args.len() == 6 {
        Some(args[5].parse::<i32>()?)
    } else {
        None
    };
    if secret_fd.is_some() && config.app_presence.is_none() {
        return Err("--secret-fd requires app_presence".into());
    }
    let secret_fallback = if let Some(fd) = secret_fd {
        Some(
            tokio::task::spawn_blocking(move || coglet_hub::app_presence::secrets::read_fd(fd))
                .await?
                .map_err(|_| "secret descriptor unavailable")?,
        )
    } else {
        None
    };
    if let Some(ticket_path) = &config.ticket_path
        && !ticket_path.is_absolute()
    {
        return Err("ticket_path must be absolute".into());
    }
    let mut alpns = vec![ALPN.to_vec()];
    if config.app_presence.is_some() {
        alpns.push(coglet_proto::conversation::ALPN.to_vec());
    }
    if config.peering.is_some() {
        alpns.push(coglet_proto::peering::PEERING_ALPN.to_vec());
    }
    let mut proxy_alpns = std::collections::HashSet::new();
    for proxy in &config.alpn_proxies {
        let alpn_bytes = proxy.alpn.as_bytes();
        if alpn_bytes.is_empty()
            || alpn_bytes == ALPN
            || alpn_bytes == coglet_proto::peering::PEERING_ALPN
            || !proxy_alpns.insert(alpn_bytes.to_vec())
            || !proxy.socket.is_absolute()
            || proxy.allowed_roles.is_empty()
            || proxy
                .allowed_roles
                .iter()
                .any(|r| !matches!(r.as_str(), "pod" | "client" | "hub"))
        {
            return Err("invalid alpn_proxies entry".into());
        }
        alpns.push(alpn_bytes.to_vec());
    }
    let private_rows = if config.private_rows.is_empty() {
        None
    } else {
        Some(Arc::new(coglet_hub::private_rows::PrivateRows::open(
            config
                .private_rows
                .iter()
                .map(|r| (r.name.clone(), r.db_path.clone())),
        )?))
    };
    let mut builder = match config.discovery {
        DiscoveryMode::Minimal => Endpoint::builder(presets::Minimal),
        DiscoveryMode::N0 => Endpoint::builder(presets::N0),
    }
    .secret_key(key.clone())
    .alpns(alpns);
    if config.app_presence.is_some() {
        builder = builder.transport_config(
            coglet_proto::conversation::conversation_transport_config()
                .map_err(|e| e.to_string())?,
        );
    }
    if config.bind_loopback {
        builder = builder
            .clear_ip_transports()
            .bind_addr(std::net::SocketAddrV4::new(
                std::net::Ipv4Addr::LOCALHOST,
                config.bind_port.unwrap_or(0),
            ))?;
    } else if let Some(port) = config.bind_port {
        builder = builder.bind_addr(std::net::SocketAddrV4::new(
            std::net::Ipv4Addr::UNSPECIFIED,
            port,
        ))?;
    }
    let endpoint = builder.bind().await?;
    if config.discovery == DiscoveryMode::N0 {
        let _ = tokio::time::timeout(Duration::from_secs(15), endpoint.online()).await;
    }
    let ticket = iroh_tickets::endpoint::EndpointTicket::new(endpoint.addr()).to_string();
    if let Some(ticket_path) = &config.ticket_path {
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(parent) = ticket_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let pending = ticket_path.with_extension("ticket.pending");
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&pending)?;
        f.write_all(ticket.as_bytes())?;
        f.sync_all()?;
        fs::rename(pending, ticket_path)?;
    }
    let presence_clock = coglet_hub::app_presence::clock::resume(root)?;
    let kernel = Kernel::open_with_presence_clock(
        root,
        endpoint.id(),
        Arc::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs())
        }),
        presence_clock.clone(),
    )?;
    let kernel = match config.realtime {
        Some(settings) => kernel.with_realtime(Arc::new(settings.build()?)),
        None => kernel,
    };
    let kernel = match config.browser_work {
        Some(settings) => kernel.with_browser_work(settings)?,
        None => kernel,
    };
    let mut invites = BTreeMap::new();
    if let Some(settings) = &config.console {
        settings.validate()?;
    }
    let peering = config
        .peering
        .map(|settings| {
            coglet_hub::peering_service::Service::open(root, endpoint.id(), settings).map(Arc::new)
        })
        .transpose()?;
    if !config.peers.is_empty() {
        kernel.open_window(Duration::from_secs(60)).await?;
    }
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    for peer in config.peers {
        let id = peer.device.parse()?;
        if peer.role.is_some() || peer.node_id.is_some() || peer.browser_allowed {
            kernel
                .set_peer_policy(id, peer.role, peer.node_id, peer.browser_allowed)
                .await?;
        }
        let active_grants: Vec<_> = peer
            .grants
            .into_iter()
            .filter(|g| match (g.expires, now_s) {
                (0, _) => true,
                (exp, Some(now)) if exp <= now => {
                    eprintln!(
                        "ignoring expired startup grant method={} peer={}",
                        g.method, peer.device
                    );
                    false
                }
                _ => true,
            })
            .collect();
        if peer.pre_enroll {
            kernel.pre_enroll(id, active_grants).await?;
        } else if !kernel
            .sync_enrolled_peer_grants(id, active_grants.clone())
            .await?
        {
            let invite = kernel
                .invite(id, Duration::from_secs(60), active_grants)
                .await?;
            invites.insert(peer.device, invite);
        }
    }
    for coglet in config.coglets {
        kernel.register(coglet).await?;
    }
    if let Some(presence) = config.presence {
        let members = presence
            .members
            .into_iter()
            .map(|m| coglet_hub::presence::PresenceMember {
                coglet: m.coglet,
                device: m.device,
            })
            .collect();
        match kernel
            .presence_init_cogent(
                presence.attention,
                presence.owner_actor,
                members,
                coglet_hub::presence::PresenceConfig::default(),
            )
            .await
        {
            Ok(_) | Err(coglet_hub::Error::Conflict(_)) => {}
            Err(e) => return Err(e.into()),
        }
        for g in presence.grants {
            kernel
                .presence_grant(g.actor, g.ticket, g.permission)
                .await?;
        }
        for s in presence.scopes {
            let peer = s.peer.parse()?;
            let scope = coglet_proto::authority::Scope {
                actor: s.actor,
                ticket: s.ticket,
            };
            kernel.provision_presence_scope(peer, scope, s.grant).await?;
        }
    }
    let mut service = match config.operator {
        Some(p) => coglet_hub::operator::service::Service::new(kernel.clone(), service_uid, p)?
            .with_executor(coglet_hub::kernel::saga::Executor {
                key,
                recipes: config.recipes,
            }),
        None => coglet_hub::operator::service::Service::unprovisioned(kernel.clone()),
    };
    if let Some(rows) = private_rows {
        service = service.with_private_rows(rows);
    }
    if config.allow_dynamic_enrollment {
        service = service.with_dynamic_enrollment(true);
    }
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
    let app_runtime = if let Some(settings) = config.app_presence {
        Some(
            coglet_hub::app_presence::runtime::Runtime::start(
                root,
                &state_lock,
                kernel.clone(),
                &endpoint,
                settings,
                presence_clock,
                secret_fallback,
            )
            .await?,
        )
    } else {
        None
    };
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
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    // Explicit local operator bootstrap output, not a log: redirect stdout to a
    // private file. Invite values never enter tracing, errors or the audit store.
    println!(
        "{}",
        json!({
            "hub": endpoint.id().to_string(),
            "address": format!("{:?}", endpoint.addr()),
            "direct_addresses": endpoint.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>(),
            "ticket": ticket,
            "invites": invites
        })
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
    let alpn_proxies = Arc::new(config.alpn_proxies);
    let mut tasks = tokio::task::JoinSet::new();
    let console_path = root.join("console.json");
    // Retire an earlier export even when this startup disables the exporter.
    match fs::remove_file(&console_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let console_task = config.console.map(|settings| {
        tokio::spawn(coglet_hub::kernel::console::run(
            kernel.clone(),
            settings,
            root.to_path_buf(),
        ))
    });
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
            _=sigint.recv()=>break,
            _=sigterm.recv()=>break,
            Some(_)=tasks.join_next(), if !tasks.is_empty()=>{},
            incoming=endpoint.accept()=> {
                let Some(incoming)=incoming else {break};
                let Ok(permit)=limit.clone().try_acquire_owned() else {drop(incoming);continue};
                let kernel=kernel.clone(); let local=endpoint.id(); let service=service.clone(); let peering=peering.clone(); let face=app_runtime.as_ref().map(|r| r.face.clone());
                let alpn_proxies = alpn_proxies.clone();
                tasks.spawn(async move {
                    let _permit=permit;
                    if let Ok(Ok(connection))=tokio::time::timeout(Duration::from_secs(10),incoming).await {
                        if connection.alpn() == coglet_proto::peering::PEERING_ALPN {
                            if let Some(peering) = peering { peering.serve(connection).await; }
                            return;
                        }
                        if connection.alpn() == coglet_proto::conversation::ALPN {
                            if let Some(face) = face { face.serve_connection(connection).await; }
                            return;
                        }
                        if let Some(proxy) = alpn_proxies.iter().find(|p| p.alpn.as_bytes() == connection.alpn()) {
                            proxy_alpn_connection(connection, &kernel, proxy).await;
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
    let _ = operator_stop.send(());
    operator_task.await??;
    tasks.shutdown().await;
    if let Some(runtime) = app_runtime {
        runtime.shutdown().await;
    }
    if let Some(task) = console_task {
        task.abort();
        let _ = task.await;
    }
    let _ = fs::remove_file(console_path);
    drop(peering);
    let _ = tokio::time::timeout(Duration::from_secs(2), endpoint.close()).await;
    if gateway_failed {
        return Err("gateway worker stopped; operator reconciliation required".into());
    }
    Ok(())
}

async fn proxy_alpn_connection(
    connection: iroh::endpoint::Connection,
    kernel: &Kernel,
    proxy: &AlpnProxyConfig,
) {
    use tokio::io::AsyncWriteExt;
    let peer = connection.remote_id();
    let Ok(authorized) = kernel
        .authorize_alpn_proxy(peer, &proxy.allowed_roles, proxy.require_browser_allowed)
        .await
    else {
        connection.close(2u32.into(), b"unauthorized");
        return;
    };
    connection.set_max_concurrent_bi_streams(1u32.into());
    connection.set_max_concurrent_uni_streams(0u32.into());
    let Ok(Ok((mut q_send, mut q_recv))) =
        tokio::time::timeout(Duration::from_secs(15), connection.accept_bi()).await
    else {
        connection.close(2u32.into(), b"stream timeout");
        return;
    };
    let Ok(Ok(mut unix)) =
        tokio::time::timeout(Duration::from_secs(3), tokio::net::UnixStream::connect(&proxy.socket)).await
    else {
        connection.close(4u32.into(), b"upstream unavailable");
        return;
    };
    let Ok(meta) = serde_json::to_vec(&json!({
        "node": authorized.node_id,
        "role": authorized.role,
        "name": authorized.name,
    })) else {
        connection.close(2u32.into(), b"internal error");
        return;
    };
    let Ok(frame_len) = u32::try_from(1 + meta.len()) else {
        connection.close(2u32.into(), b"internal error");
        return;
    };
    let mut preamble = Vec::with_capacity(5 + meta.len());
    preamble.extend_from_slice(&frame_len.to_be_bytes());
    preamble.push(proxy.preamble_type);
    preamble.extend_from_slice(&meta);
    if unix.write_all(&preamble).await.is_err() || unix.flush().await.is_err() {
        connection.close(4u32.into(), b"upstream unavailable");
        return;
    }
    let (mut u_read, mut u_write) = unix.into_split();
    let up = async {
        let _ = tokio::io::copy(&mut q_recv, &mut u_write).await;
        let _ = u_write.shutdown().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut u_read, &mut q_send).await;
        let _ = q_send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(2), q_send.stopped()).await;
    };
    let pipe = async {
        tokio::join!(up, down);
    };
    let mut changes = kernel.subscribe_changes();
    tokio::select! {
        _ = pipe => {}
        _ = connection.closed() => {}
        _ = async {
            loop {
                tokio::select! {
                    res = changes.changed() => {
                        if res.is_err() || kernel.is_peer_revoked(peer) {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if kernel.is_peer_revoked(peer) || !kernel.is_peer_enrolled(peer).await.unwrap_or(false) {
                            break;
                        }
                    }
                }
            }
            connection.close(2u32.into(), b"peer revoked");
        } => {}
    }
}

#[cfg(test)]
mod recovery_file_tests;
