//! Device-side router session. Operator config only; never log private keys.
#[cfg(test)]
mod composition_factory_tests;
mod home;
mod identity;
mod local;
#[cfg(test)]
mod local_tests;
use crate::{
    AdapterConfig, DeviceConfig, DeviceHandler, DynamicTargetPolicy, ProducerProfile, TargetPin,
};
use coglet_proto::{
    authority::Authority,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
pub use local::{LocalCollaboratorFactory, ReceiverCollaborators, run_with_local_factory};
#[cfg(all(feature = "native-engine", feature = "private-ownership-foundation"))]
pub use local::{OriginalDatabase, OriginalDatabaseFactory};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconnectConfig {
    #[serde(default = "default_initial_backoff_ms")]
    initial_backoff_ms: u64,
    #[serde(default = "default_max_backoff_ms")]
    max_backoff_ms: u64,
    #[serde(default)]
    max_attempts: Option<u32>,
}

fn default_initial_backoff_ms() -> u64 {
    250
}

fn default_max_backoff_ms() -> u64 {
    10_000
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    home_peering: Option<home::Settings>,
    #[serde(default)]
    transcript_export: Option<crate::TranscriptExportPin>,
    hub: String,
    device: String,
    identity_path: Option<PathBuf>,
    #[serde(default)]
    identity_stdin: bool,
    authority_path: PathBuf,
    validator_path: PathBuf,
    wal_root: PathBuf,
    quarantine: PathBuf,
    catalog: Value,
    grants: Value,
    #[serde(default)]
    kill_switch: Option<PathBuf>,
    #[serde(default)]
    invite: Option<String>,
    hub_addr: SocketAddr,
    targets: BTreeMap<String, TargetPin>,
    #[serde(default)]
    adapter: Option<AdapterConfig>,
    #[serde(default)]
    adapters: Vec<AdapterConfig>,
    /// ADR-0033 opt-in local producer interface; absent = legacy behavior.
    #[serde(default)]
    profile: Option<ProducerProfile>,
    /// Trusted-local live gateway-origin readiness seam (separate from the
    /// ADR-0033 producer interface); absent = no socket.
    #[serde(default)]
    readiness: Option<crate::ReadinessProfile>,
    #[serde(default)]
    work_barrier: Option<crate::WorkBarrierProfile>,
    #[serde(default)]
    work_executor: Option<Value>,
    #[serde(default)]
    reconnect: Option<ReconnectConfig>,
    /// ADR-0054 opt-in dynamic coglet target provisioning policy; absent = disabled.
    #[serde(default)]
    dynamic_targets: Option<DynamicTargetPolicy>,
    /// Operator's cogent namespace file (`spec/cogent-namespace.md`); absent = none.
    #[serde(default)]
    cogent_namespace: Option<PathBuf>,
}

/// Upper-layer owner of Store/peer composition; runtime never depends on Hub.
pub trait Composition: Send + Sync {
    /// Called after Store preparation, before any receiver recovery or listener.
    /// This trusted-local hook cannot be selected by serialized configuration.
    fn local_collaborator_factory(
        &self,
    ) -> Result<Option<Arc<dyn LocalCollaboratorFactory>>, String> {
        Ok(None)
    }
    /// Select original owners before receiver recovery opens any adapter listener.
    fn browser_original(&self) -> Option<(crate::browser_work::BrowserBinding, String)> {
        None
    }
    /// The `(target, source, holder)` whose queued private ingress recovery keeps.
    /// Every other retained grant is discarded before its target can run.
    fn retained_ingress(&self) -> Option<(String, String, String)> {
        None
    }
    fn run_connected(
        &self,
        handler: DeviceHandler,
        _session: Session,
        stop: tokio::sync::oneshot::Receiver<()>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>> {
        self.run(handler, stop)
    }
    fn entry_authorities(
        &self,
        settings: &Value,
    ) -> Result<BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>, String>;
    fn run(
        &self,
        handler: DeviceHandler,
        stop: tokio::sync::oneshot::Receiver<()>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>>;
}
pub fn run(path: &str) -> Result<(), String> {
    run_with_composition(path, None)
}
pub fn run_with_composition(
    path: &str,
    composition: Option<Arc<dyn Composition>>,
) -> Result<(), String> {
    run_configured(path, composition, None)
}

fn run_configured(
    path: &str,
    composition: Option<Arc<dyn Composition>>,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
) -> Result<(), String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(run_async(Path::new(path), composition, factory))
}

async fn run_async(
    path: &Path,
    composition: Option<Arc<dyn Composition>>,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    run_async_bytes(&bytes, composition, factory).await
}

/// Use the exact configuration bytes read from a caller-validated descriptor.
/// Parsing and all receiver authority checks are shared with ordinary startup.
pub fn run_with_composition_bytes(
    bytes: &[u8],
    composition: Option<Arc<dyn Composition>>,
) -> Result<(), String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(run_async_bytes(bytes, composition, None))
}

/// Opens the durable record of the message router at a path the runtime picks.
pub type OpenMessageStore = fn(&Path) -> Result<Arc<dyn crate::MessageStore>, String>;

/// Ordinary startup, plus local delivery of the cogent file's messages. This is
/// its own hook: it needs neither installed Work nor a reachable router hub.
pub fn run_with_message_router(path: &str, open: OpenMessageStore) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(run_hosted(&bytes, None, None, Some(open)))
}

async fn run_async_bytes(
    bytes: &[u8],
    composition: Option<Arc<dyn Composition>>,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
) -> Result<(), String> {
    run_hosted(bytes, composition, factory, None).await
}

async fn run_hosted(
    bytes: &[u8],
    composition: Option<Arc<dyn Composition>>,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
    message_store: Option<OpenMessageStore>,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    // Serde's struct deserializer also accepts sequences. Trusted-local closed
    // configuration is JSON objects, not positional arrays.
    if !home_config_shape(&value)
        || value
            .get("adapter")
            .is_some_and(|a| !a.is_null() && !a.is_object())
        || value.get("adapters").is_some_and(|a| {
            !a.as_array()
                .is_some_and(|entries| entries.iter().all(Value::is_object))
        })
    {
        return Err("router config and adapter bindings must be objects".into());
    }
    if !work_profile_shape(&value) {
        return Err("installed Work cannot bypass a producer output lease".into());
    }
    // Keep the original parser stream: Value would erase duplicate pin fields.
    let config: FileConfig = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    // An invalid namespace file stops startup before any state is opened.
    let mut namespace = None;
    if let Some(path) = &config.cogent_namespace {
        let names = crate::cogent_namespace::CogentNamespace::load(path, |coglet| {
            config.targets.contains_key(coglet)
        })?;
        // A message name may not be an operation of any configured extension
        // catalog, including the one dynamic targets would receive.
        let dynamic = config.dynamic_targets.as_ref();
        let dynamic = dynamic.map(|policy| policy.synthesize_pin("coglet:probe", 1, 1));
        for pin in config.targets.values().chain(&dynamic) {
            let catalog = pin.extension_catalog()?;
            if let Some(name) = names
                .messages()
                .iter()
                .find(|name| catalog.is_extension_operation(name))
            {
                let error = crate::cogent_namespace::adapter_operation(name);
                return Err(format!("cogent namespace: {error}"));
            }
        }
        namespace = Some(names);
    }
    let browser_original = composition
        .as_ref()
        .and_then(|owner| owner.browser_original());
    if browser_original.is_some()
        && (!config.identity_stdin || config.identity_path.is_some() || config.invite.is_some())
    {
        return Err(
            "original browser receiver requires retained stdin identity without enrollment".into(),
        );
    }
    if config.home_peering.is_some() && config.reconnect.is_some() {
        return Err("reconnect cannot be combined with home_peering".into());
    }
    if let Some(reconnect) = &config.reconnect
        && (reconnect.initial_backoff_ms == 0
            || reconnect.max_backoff_ms < reconnect.initial_backoff_ms
            || reconnect.max_backoff_ms > 300_000)
    {
        return Err("invalid reconnect backoff bounds".into());
    }
    let hub = config.hub.parse().map_err(|e| format!("{e}"))?;
    let device = config.device.parse().map_err(|e| format!("{e}"))?;
    let key = identity::load(config.identity_path.as_deref(), config.identity_stdin)?;
    if key.public() != device {
        return Err("identity does not match pinned device".into());
    }
    if config.home_peering.is_some()
        && (!config.targets.is_empty()
            || config.adapter.is_some()
            || !config.adapters.is_empty()
            || config.profile.is_some()
            || config.dynamic_targets.is_some())
    {
        return Err("Home peering composition is enrollment-only".into());
    }
    let providers = match (&config.work_executor, &composition) {
        (None, None) => BTreeMap::new(),
        (None, Some(owner)) if owner.browser_original().is_some() => BTreeMap::new(),
        (Some(settings), Some(owner)) if settings.is_object() => {
            owner.entry_authorities(settings)?
        }
        _ => return Err("installed Work requires its explicit composition owner".into()),
    };
    let factory = local::select_factory(composition.as_deref(), factory)?;
    let home_storage = config
        .home_peering
        .as_ref()
        .map(|_| storage_available(&config.wal_root))
        .transpose()?;
    let authority = Authority::open(&config.authority_path).map_err(|e| e.to_string())?;
    if let Some(settings) = &config.home_peering {
        settings.verify(&authority, device)?;
    }
    let home_authority = authority.clone();
    let has_kill_switch = config.kill_switch.is_some();
    let device_config = DeviceConfig {
        hub,
        device,
        wal_root: config.wal_root,
        quarantine: config.quarantine,
        catalog: config.catalog,
        grants: config.grants,
        kill_switch: config.kill_switch,
        targets: config.targets,
        adapter: config.adapter,
        profile: config.profile,
    };
    let clock = Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    });
    #[cfg(feature = "native-engine")]
    let collaborators = match factory {
        Some(factory) => factory.prepare(&device_config, &authority)?,
        None => ReceiverCollaborators::default(),
    };
    let has_dynamic_targets = config.dynamic_targets.is_some();
    #[cfg(feature = "native-engine")]
    let handler = if let Some((binding, owner)) = browser_original.clone() {
        if config.home_peering.is_some()
            || device_config.profile.is_some()
            || !providers.is_empty()
            || config.dynamic_targets.is_some()
        {
            return Err("browser receiver requires original adapter ownership".into());
        }
        DeviceHandler::new_with_browser_original_adapters(
            device_config,
            authority,
            &config.validator_path,
            clock,
            config.adapters,
            binding,
            owner,
        )?
    } else {
        DeviceHandler::new_with_receiver_collaborators_and_dynamic_targets(
            device_config,
            authority,
            &config.validator_path,
            clock,
            config.adapters,
            providers,
            collaborators,
            config.dynamic_targets,
        )?
    };
    #[cfg(not(feature = "native-engine"))]
    let handler = {
        if !providers.is_empty() || factory.is_some() {
            return Err("installed Work requires native-engine".into());
        }
        DeviceHandler::new_with_adapters_and_dynamic_targets(
            device_config,
            authority,
            &config.validator_path,
            clock,
            config.adapters,
            config.dynamic_targets,
        )?
    };
    let routes_messages = match (message_store, namespace) {
        (Some(open), Some(names)) => {
            let store = open(&config.authority_path.with_file_name("cogent-router.db"))?;
            handler.bind_messages(Arc::new(crate::CogentMessages::new(names, store)?))?;
            true
        }
        _ => false,
    };
    // ADR-0043: validate and bind BOTH producer sockets before recovery can
    // expose an adapter listener; all output gates are already closed.
    let producers = handler.bind_producer_endpoint(tokio::runtime::Handle::current())?;
    // Narrow live-readiness seam: bind before recovery (startup fails closed on
    // a bad profile), accept only after recovery opened the target service.
    let readiness = config
        .readiness
        .as_ref()
        .map(|profile| handler.bind_readiness_endpoint(profile))
        .transpose()?;
    let retained = composition.as_ref().and_then(|c| c.retained_ingress());
    handler.recover_running_retaining(retained).await?;
    let _work_barrier = match config.work_barrier {
        Some(p) => Some(handler.start_work_barrier_endpoint(p).await?),
        None => None,
    };
    // Accept on the emergency revoke endpoint BEFORE contacting the hub: custody
    // must not depend on router connectivity.
    producers.start()?;
    let readiness_worker = readiness.map(|endpoint| endpoint.start()).transpose()?;
    // Local coglets have recovered; the router hub need not be reachable.
    let message_router = routes_messages.then(|| {
        let handler = handler.clone();
        tokio::spawn(async move {
            loop {
                let pass = handler.clone();
                let _ = tokio::task::spawn_blocking(move || pass.deliver_messages()).await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    });
    let mut alpns = vec![ALPN.to_vec()];
    if config.home_peering.is_some() {
        alpns.push(coglet_proto::peering::PEERING_ALPN.to_vec());
    }
    let reconnect = config.reconnect.clone();
    let mut home_peering = config.home_peering;
    let mut pending_invite = config.invite.clone();
    let mut ambiguous_invite_commit = false;
    let mut backoff_ms = reconnect
        .as_ref()
        .map(|r| r.initial_backoff_ms)
        .unwrap_or(0);
    let mut attempts: u32 = 0;

    let final_result = loop {
        // Enrollment-only Home (validated above) without a composition owner has
        // nothing to execute, so a latched device still enrolls and reports health.
        if has_kill_switch
            && (home_storage.is_none() || composition.is_some())
            && handler.require_kill_clear().err().as_deref() == Some("permission_denied")
        {
            break Err("kill switch latched".into());
        }
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(key.clone())
            .alpns(alpns.clone())
            .bind()
            .await
            .map_err(|e| e.to_string())?;
        if endpoint.id() != device {
            endpoint.close().await;
            break Err("bound endpoint does not match pinned device".into());
        }
        let connect_result = tokio::time::timeout(
            Duration::from_secs(15),
            endpoint.connect(EndpointAddr::new(hub).with_ip_addr(config.hub_addr), ALPN),
        )
        .await;
        let connection = match connect_result {
            Ok(Ok(conn)) => conn,
            Ok(Err(e)) => {
                endpoint.close().await;
                let err = e.to_string();
                let Some(cfg) = &reconnect else {
                    break Err(err);
                };
                let Some(delay) = next_reconnect_delay(cfg, &mut attempts, &mut backoff_ms) else {
                    break Err(err);
                };
                tokio::time::sleep(delay).await;
                continue;
            }
            Err(_) => {
                endpoint.close().await;
                let err = "hub connect timed out".to_owned();
                let Some(cfg) = &reconnect else {
                    break Err(err);
                };
                let Some(delay) = next_reconnect_delay(cfg, &mut attempts, &mut backoff_ms) else {
                    break Err(err);
                };
                tokio::time::sleep(delay).await;
                continue;
            }
        };
        let session =
            Session::new(connection, endpoint.id(), Role::Device).map_err(|e| e.to_string())?;
        let enroll_result = if ambiguous_invite_commit && pending_invite.is_some() {
            match enroll(&session, None, has_dynamic_targets).await {
                Ok(()) => Ok(()),
                Err(err @ EnrollError::Transient { .. }) => Err(err),
                Err(EnrollError::Refused(_)) => {
                    ambiguous_invite_commit = false;
                    enroll(&session, pending_invite.as_deref(), has_dynamic_targets).await
                }
            }
        } else {
            enroll(&session, pending_invite.as_deref(), has_dynamic_targets).await
        };
        if let Err(err) = enroll_result {
            endpoint.close().await;
            match err {
                EnrollError::Transient {
                    message,
                    ambiguous_commit,
                } => {
                    if ambiguous_commit && pending_invite.is_some() {
                        ambiguous_invite_commit = true;
                    }
                    let Some(cfg) = &reconnect else {
                        break Err(message);
                    };
                    let Some(delay) = next_reconnect_delay(cfg, &mut attempts, &mut backoff_ms)
                    else {
                        break Err(message);
                    };
                    tokio::time::sleep(delay).await;
                    continue;
                }
                EnrollError::Refused(msg) => break Err(msg),
            }
        }
        pending_invite = None;
        ambiguous_invite_commit = false;
        if let Some(cfg) = &reconnect {
            backoff_ms = cfg.initial_backoff_ms;
            attempts = 0;
        }
        let _transcript_export =
            handler.bind_transcript_export(&session, config.transcript_export.clone())?;
        if let Some(available_bytes) = home_storage {
            let uptime =
                u64::try_from(started.elapsed().as_millis()).map_err(|_| "uptime overflow")?;
            let reply = session
                .request(json!({"method":"hub.health","target":null,
                "correlation_id":hex::encode(&SecretKey::generate().to_bytes()[..16]),"timeout_ms":5000,
                "params":{"device":device.to_string(),"uptime_ms":uptime,"queue_depth":0,
                    "available_bytes":available_bytes,"coglets":[]}}))
                .await
                .map_err(|_| "Home health transport failed")?;
            if reply["type"] != "reply" || !reply["result"].is_object() {
                endpoint.close().await;
                break Err("Home health refused".into());
            }
            println!(
                "{}",
                json!({"home_health":"ok","device":device.to_string()})
            );
        }
        // Readiness is `unavailable` until this point and again once serve ends.
        let _serving = handler.begin_serving(&session)?;
        println!(
            "{}",
            json!({"device":device.to_string(),"hub":hub.to_string()})
        );
        let relay_handler = handler.clone();
        let relay_session = session.clone();
        let relay = async move {
            loop {
                if let Err(error) = relay_handler
                    .relay_action_outcomes_once(&relay_session)
                    .await
                {
                    eprintln!(
                        "incoming action outcome relay: {}",
                        error.split(':').next().unwrap_or("unavailable")
                    );
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let composed_handler = handler.clone();
        let (stop_composition, stopped) = tokio::sync::oneshot::channel();
        let composed = async {
            match &composition {
                Some(owner) => {
                    owner
                        .run_connected(composed_handler, session.clone(), stopped)
                        .await
                }
                None => std::future::pending().await,
            }
        };
        let serve = session.clone().serve(Arc::new(handler.clone()));
        let peering = async {
            match home_peering.take() {
                Some(settings) => settings.run(endpoint.clone(), home_authority.clone()).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(composed);
        let (result, composition_ended) = tokio::select! {
            result = serve => (result.map_err(|e| e.to_string()), false),
            result = &mut composed => (result.and(Err("installed Work owner ended".into())), true),
            () = relay => unreachable!(),
            result = peering => (result.and(Err("Home peering ended".into())), false),
        };
        // Serving ended: invalidate the sample BEFORE any potentially slow drain.
        drop(_serving);
        drop(_transcript_export);
        let _ = stop_composition.send(());
        if composition.is_some() && !composition_ended {
            let _ = composed.await;
        }
        endpoint.close().await;
        let Some(cfg) = &reconnect else {
            break result;
        };
        if composition_ended {
            break result;
        }
        let Some(delay) = next_reconnect_delay(cfg, &mut attempts, &mut backoff_ms) else {
            break result;
        };
        tokio::time::sleep(delay).await;
    };
    if let Some(router) = message_router {
        router.abort();
    }
    drop(readiness_worker);
    final_result
}

/// Explicit operator provisioning, never performed by ordinary service startup.
pub fn pin_home(path: &str, revoke: bool) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if !home_config_shape(&serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string())?) {
        return Err("router configuration must be an object".into());
    }
    let config: FileConfig = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let key = identity::load(config.identity_path.as_deref(), config.identity_stdin)?;
    if key.public().to_string() != config.device {
        return Err("identity mismatch".into());
    }
    let settings = config
        .home_peering
        .ok_or("Home peering settings required")?;
    if settings.pin.local_router != format!("hub:{}", key.public()) {
        return Err("local pin mismatch".into());
    }
    let authority = Authority::open(config.authority_path).map_err(|e| e.to_string())?;
    if revoke {
        authority.revoke_enrollment_pin(&settings.pin)
    } else {
        authority.pin_enrollment(&settings.pin)
    }
    .map_err(|e| e.to_string())
}

#[derive(Debug)]
enum EnrollError {
    Transient {
        message: String,
        ambiguous_commit: bool,
    },
    Refused(String),
}

fn next_reconnect_delay(
    cfg: &ReconnectConfig,
    attempts: &mut u32,
    backoff_ms: &mut u64,
) -> Option<Duration> {
    *attempts = attempts.saturating_add(1);
    if cfg.max_attempts.is_some_and(|max| *attempts >= max) {
        return None;
    }
    let delay = Duration::from_millis(*backoff_ms);
    *backoff_ms = backoff_ms.saturating_mul(2).min(cfg.max_backoff_ms);
    Some(delay)
}

async fn enroll(
    session: &Session,
    invite: Option<&str>,
    offer_dynamic: bool,
) -> Result<(), EnrollError> {
    if let Some(invite) = invite {
        crate::validate("hub-secret", &json!(invite)).map_err(EnrollError::Refused)?;
    }
    let versions: &[&str] = if offer_dynamic {
        &["2.3", "2.2", "2.1", "2.0"]
    } else {
        &["2.0"]
    };
    let id = hex::encode(&SecretKey::generate().to_bytes()[..16]);
    let reply = session
        .request(
            json!({"method":"hub.enroll","correlation_id":id,"target":Value::Null,"timeout_ms":5000,
            "params":{"offer":{"versions":versions},"invite":invite}}),
        )
        .await
        .map_err(|_| EnrollError::Transient {
            message: "enrollment transport failed (details redacted)".to_owned(),
            ambiguous_commit: true,
        })?;
    if reply["type"] != "reply" {
        let message = "enrollment refused (use null invite to recover a lost committed success)";
        if reply["error"]["retryable"].as_bool() == Some(true) {
            return Err(EnrollError::Transient {
                message: message.into(),
                ambiguous_commit: false,
            });
        }
        return Err(EnrollError::Refused(message.into()));
    }
    if reply["result"]["hub"] != session.peer().to_string() {
        return Err(EnrollError::Refused(
            "enrollment hub binding mismatch".into(),
        ));
    }
    Ok(())
}

fn work_profile_shape(value: &Value) -> bool {
    value["work_executor"].is_null() || value["profile"].is_null()
}

fn home_config_shape(value: &Value) -> bool {
    value.is_object()
        && value
            .get("home_peering")
            .is_none_or(|home| home.is_object() && home.get("pin").is_some_and(Value::is_object))
}

fn storage_available(path: &Path) -> Result<u64, String> {
    use std::os::unix::ffi::OsStrExt;
    let path =
        std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| "storage path invalid")?;
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: valid terminated path and writable statvfs output; read only on success.
    if unsafe { libc::statvfs(path.as_ptr(), value.as_mut_ptr()) } != 0 {
        return Err("storage observation unavailable".into());
    }
    let value = unsafe { value.assume_init() };
    u64::try_from(u128::from(value.f_bavail) * u128::from(value.f_frsize))
        .map_err(|_| "storage overflow".into())
}

#[cfg(test)]
mod composition_tests;
