//! Device-side router session. Operator config only; never log private keys.
#[cfg(test)]
mod composition_factory_tests;
mod home;
mod identity;
mod local;
#[cfg(test)]
mod local_tests;
use crate::{AdapterConfig, DeviceConfig, DeviceHandler, ProducerProfile, TargetPin};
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

async fn run_async_bytes(
    bytes: &[u8],
    composition: Option<Arc<dyn Composition>>,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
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
            || config.profile.is_some())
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
    #[cfg(feature = "native-engine")]
    let handler = if let Some((binding, owner)) = browser_original.clone() {
        if config.home_peering.is_some() || device_config.profile.is_some() || !providers.is_empty()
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
        DeviceHandler::new_with_receiver_collaborators(
            device_config,
            authority,
            &config.validator_path,
            clock,
            config.adapters,
            providers,
            collaborators,
        )?
    };
    #[cfg(not(feature = "native-engine"))]
    let handler = {
        if !providers.is_empty() || factory.is_some() {
            return Err("installed Work requires native-engine".into());
        }
        DeviceHandler::new_with_adapters(
            device_config,
            authority,
            &config.validator_path,
            clock,
            config.adapters,
        )?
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
    handler.recover_running().await?;
    let _work_barrier = match config.work_barrier {
        Some(p) => Some(handler.start_work_barrier_endpoint(p).await?),
        None => None,
    };
    // Accept on the emergency revoke endpoint BEFORE contacting the hub: custody
    // must not depend on router connectivity.
    producers.start()?;
    let readiness_worker = readiness.map(|endpoint| endpoint.start()).transpose()?;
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
        if has_kill_switch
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
            match enroll(&session, None).await {
                Ok(()) => Ok(()),
                Err(err @ EnrollError::Transient { .. }) => Err(err),
                Err(EnrollError::Refused(_)) => {
                    ambiguous_invite_commit = false;
                    enroll(&session, pending_invite.as_deref()).await
                }
            }
        } else {
            enroll(&session, pending_invite.as_deref()).await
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

async fn enroll(session: &Session, invite: Option<&str>) -> Result<(), EnrollError> {
    if let Some(invite) = invite {
        crate::validate("hub-secret", &json!(invite)).map_err(EnrollError::Refused)?;
    }
    let id = hex::encode(&SecretKey::generate().to_bytes()[..16]);
    let reply = session
        .request(
            json!({"method":"hub.enroll","correlation_id":id,"target":Value::Null,"timeout_ms":5000,
            "params":{"offer":{"versions":["2.0"]},"invite":invite}}),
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
mod composition_tests {
    use super::*;
    #[test]
    fn installed_work_rejects_unjoined_producer_output_lease() {
        for profile in [json!({}), json!([]), json!("profile")] {
            assert!(!work_profile_shape(
                &json!({"work_executor":{},"profile":profile})
            ));
        }
        assert!(work_profile_shape(&json!({"profile":{}})));
        assert!(work_profile_shape(&json!({"work_executor":{}})));
    }

    #[test]
    fn reconnect_rejects_home_peering_and_invalid_backoff() {
        let base = json!({
            "hub": iroh::SecretKey::generate().public().to_string(),
            "device": iroh::SecretKey::generate().public().to_string(),
            "identity_stdin": true,
            "authority_path": "/tmp/a.sqlite",
            "validator_path": "/tmp/v",
            "wal_root": "/tmp/wal",
            "quarantine": "/tmp/q",
            "catalog": [],
            "grants": {},
            "hub_addr": "127.0.0.1:56873",
            "targets": {},
            "reconnect": {"initial_backoff_ms": 500, "max_backoff_ms": 100}
        });
        let err = run_with_composition_bytes(&serde_json::to_vec(&base).unwrap(), None).unwrap_err();
        assert!(err.contains("backoff"));
    }

    #[test]
    fn next_reconnect_delay_doubles_caps_and_stops_at_max_attempts() {
        let cfg = ReconnectConfig {
            initial_backoff_ms: 100,
            max_backoff_ms: 250,
            max_attempts: Some(4),
        };
        let mut attempts = 0;
        let mut backoff = cfg.initial_backoff_ms;
        assert_eq!(
            next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
            Some(Duration::from_millis(100))
        );
        assert_eq!(
            next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
            Some(Duration::from_millis(200))
        );
        assert_eq!(
            next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
            Some(Duration::from_millis(250))
        );
        assert_eq!(next_reconnect_delay(&cfg, &mut attempts, &mut backoff), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnect_retries_transient_enroll_and_disconnect_then_stops_on_refusal() {
        use coglet_proto::transport::{OperationHandler, RequestContext};
        use std::{
            pin::Pin,
            sync::atomic::{AtomicUsize, Ordering},
        };
        use tokio::sync::Notify;

        struct MockHub {
            seen_invites: Arc<std::sync::Mutex<Vec<Option<String>>>>,
            attempt: Arc<AtomicUsize>,
        }
        impl OperationHandler for MockHub {
            fn handle<'a>(
                &'a self,
                _context: RequestContext,
                request: Value,
            ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                Box::pin(async move {
                    let method = request["method"].as_str().unwrap_or_default();
                    let id = request["correlation_id"].clone();
                    if method == "hub.enroll" {
                        let invite = request["params"]["invite"].as_str().map(str::to_owned);
                        self.seen_invites.lock().unwrap().push(invite);
                        let _ = self.attempt.fetch_add(1, Ordering::SeqCst);
                        return json!({
                            "type": "error",
                            "correlation_id": id,
                            "error": {"code": "permission_denied", "message": "revoked", "retryable": false}
                        });
                    }
                    json!({
                        "type": "error",
                        "correlation_id": id,
                        "error": {"code": "permission_denied", "message": "unsupported", "retryable": false}
                    })
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let hub_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let hub_id = hub_ep.id();
        let dev_key = SecretKey::generate();
        let key_path = dir.path().join("id.key");
        std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let authority_path = dir.path().join("authority.sqlite");
        let _ = Authority::open(&authority_path).unwrap();
        let wal_root = dir.path().join("wal");
        let quarantine = dir.path().join("quarantine");
        std::fs::create_dir_all(&wal_root).unwrap();
        std::fs::create_dir_all(&quarantine).unwrap();

        let invite = "ab".repeat(32);
        let seen_invites = Arc::new(std::sync::Mutex::new(Vec::new()));
        let attempt = Arc::new(AtomicUsize::new(0));
        let got_enroll_0 = Arc::new(Notify::new());
        let got_enroll_1 = Arc::new(Notify::new());
        let hub_task = tokio::spawn({
            let hub_ep = hub_ep.clone();
            let invite = invite.clone();
            let seen_invites = seen_invites.clone();
            let attempt = attempt.clone();
            let got_enroll_0 = got_enroll_0.clone();
            let got_enroll_1 = got_enroll_1.clone();
            async move {
                // Attempt 0: close after receiving hub.enroll before replying -> ambiguous transport loss
                let conn0 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess0 = Session::new(conn0.clone(), hub_id, Role::Hub).unwrap();
                struct DropEarly {
                    seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                    notify: Arc<Notify>,
                }
                impl OperationHandler for DropEarly {
                    fn handle<'a>(
                        &'a self,
                        _context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            self.seen
                                .lock()
                                .unwrap()
                                .push(request["params"]["invite"].as_str().map(str::to_owned));
                            self.notify.notify_one();
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            json!({})
                        })
                    }
                }
                let t0 = tokio::spawn(sess0.serve(Arc::new(DropEarly {
                    seen: seen_invites.clone(),
                    notify: got_enroll_0.clone(),
                })));
                got_enroll_0.notified().await;
                conn0.close(1u32.into(), b"transient drop");
                t0.abort();
                attempt.store(1, Ordering::SeqCst);

                // Attempt 1: device probes invite=null first (refused because Attempt 0 didn't commit),
                // then immediately presents the unconsumed invite and enters serve.
                let conn1 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess1 = Session::new(conn1.clone(), hub_id, Role::Hub).unwrap();
                struct EnrollOk {
                    hub: String,
                    expected_invite: String,
                    seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                    notify: Arc<Notify>,
                }
                impl OperationHandler for EnrollOk {
                    fn handle<'a>(
                        &'a self,
                        context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            let inv = request["params"]["invite"].as_str().map(str::to_owned);
                            self.seen.lock().unwrap().push(inv.clone());
                            if inv.as_deref() != Some(self.expected_invite.as_str()) {
                                return json!({
                                    "type": "error",
                                    "correlation_id": request["correlation_id"],
                                    "error": {"code": "permission_denied", "message": "not enrolled", "retryable": false}
                                });
                            }
                            self.notify.notify_one();
                            json!({
                                "type": "reply",
                                "correlation_id": request["correlation_id"],
                                "result": {
                                    "selection": {"version": "2.0"},
                                    "device": context.peer.to_string(),
                                    "hub": self.hub
                                }
                            })
                        })
                    }
                }
                let t1 = tokio::spawn(sess1.clone().serve(Arc::new(EnrollOk {
                    hub: hub_id.to_string(),
                    expected_invite: invite.clone(),
                    seen: seen_invites.clone(),
                    notify: got_enroll_1.clone(),
                })));
                got_enroll_1.notified().await;
                let ping = sess1
                    .request(json!({
                        "method": "device.command",
                        "target": null,
                        "correlation_id": "cc".repeat(16),
                        "timeout_ms": 2000,
                        "params": {"command": "status", "args": {}}
                    }))
                    .await
                    .expect("device entered serve");
                assert_eq!(ping["type"], "error");
                conn1.close(1u32.into(), b"disconnect after enroll");
                let _ = t1.await;

                // Attempt 2: explicit enrollment refusal -> fail closed immediately (pending_invite was cleared to None)
                let conn2 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess2 = Session::new(conn2, hub_id, Role::Hub).unwrap();
                let _ = sess2
                    .serve(Arc::new(MockHub {
                        seen_invites,
                        attempt,
                    }))
                    .await;
            }
        });

        let cfg = json!({
            "hub": hub_id.to_string(),
            "device": dev_key.public().to_string(),
            "identity_path": key_path,
            "authority_path": authority_path,
            "validator_path": dir.path().join("unused-validator"),
            "wal_root": wal_root,
            "quarantine": quarantine,
            "catalog": [],
            "grants": {},
            "invite": invite,
            "hub_addr": hub_ep.bound_sockets()[0].to_string(),
            "targets": {},
            "reconnect": {"initial_backoff_ms": 20, "max_backoff_ms": 40, "max_attempts": 5}
        });
        let err = tokio::time::timeout(
            Duration::from_secs(15),
            run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
        )
        .await
        .expect("reconnect test timed out")
        .unwrap_err();
        assert!(err.contains("enrollment refused"), "unexpected err: {err}");
        let invites = seen_invites.lock().unwrap().clone();
        assert_eq!(invites.len(), 4, "invites seen: {invites:?}");
        assert_eq!(invites[0].as_deref(), Some(invite.as_str()));
        assert_eq!(invites[1], None);
        assert_eq!(invites[2].as_deref(), Some(invite.as_str()));
        assert_eq!(invites[3], None);
        hub_task.abort();
        hub_ep.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnect_stops_when_max_attempts_reached() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let dev_key = SecretKey::generate();
        let key_path = dir.path().join("id.key");
        std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let authority_path = dir.path().join("authority.sqlite");
        let _ = Authority::open(&authority_path).unwrap();
        let wal_root = dir.path().join("wal");
        let quarantine = dir.path().join("quarantine");
        std::fs::create_dir_all(&wal_root).unwrap();
        std::fs::create_dir_all(&quarantine).unwrap();

        let drop_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let addr = drop_ep.bound_sockets()[0].to_string();
        let hub_id = drop_ep.id().to_string();
        let seen = Arc::new(AtomicUsize::new(0));
        let drop_task = tokio::spawn({
            let drop_ep = drop_ep.clone();
            let seen = seen.clone();
            async move {
                while let Some(inc) = drop_ep.accept().await {
                    seen.fetch_add(1, Ordering::SeqCst);
                    if let Ok(conn) = inc.await {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        conn.close(1u32.into(), b"drop");
                    }
                }
            }
        });

        let cfg = json!({
            "hub": hub_id,
            "device": dev_key.public().to_string(),
            "identity_path": key_path,
            "authority_path": authority_path,
            "validator_path": dir.path().join("unused-validator"),
            "wal_root": wal_root,
            "quarantine": quarantine,
            "catalog": [],
            "grants": {},
            "hub_addr": addr,
            "targets": {},
            "reconnect": {"initial_backoff_ms": 10, "max_backoff_ms": 20, "max_attempts": 2}
        });
        let err = tokio::time::timeout(
            Duration::from_secs(10),
            run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
        )
        .await
        .expect("max_attempts test timed out")
        .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(seen.load(Ordering::SeqCst), 2);
        drop_task.abort();
        drop_ep.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnect_retries_retryable_error_and_recovers_lost_committed_invite() {
        use coglet_proto::transport::{OperationHandler, RequestContext};
        use std::{
            pin::Pin,
            sync::atomic::{AtomicBool, Ordering},
        };
        use tokio::sync::Notify;

        let dir = tempfile::tempdir().unwrap();
        let hub_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let hub_id = hub_ep.id();
        let dev_key = SecretKey::generate();
        let key_path = dir.path().join("id.key");
        std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let authority_path = dir.path().join("authority.sqlite");
        let _ = Authority::open(&authority_path).unwrap();
        let wal_root = dir.path().join("wal");
        let quarantine = dir.path().join("quarantine");
        std::fs::create_dir_all(&wal_root).unwrap();
        std::fs::create_dir_all(&quarantine).unwrap();

        let invite = "cd".repeat(32);
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let committed = Arc::new(AtomicBool::new(false));
        let got_committed_req = Arc::new(Notify::new());
        let hub_task = tokio::spawn({
            let hub_ep = hub_ep.clone();
            let invite = invite.clone();
            let seen = seen.clone();
            let committed = committed.clone();
            let got_committed_req = got_committed_req.clone();
            async move {
                // Attempt 0: retryable=true enrollment error triggers backoff retry.
                struct RetryableErr(Arc<std::sync::Mutex<Vec<Option<String>>>>);
                impl OperationHandler for RetryableErr {
                    fn handle<'a>(
                        &'a self,
                        _context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            self.0
                                .lock()
                                .unwrap()
                                .push(request["params"]["invite"].as_str().map(str::to_owned));
                            json!({
                                "type": "error",
                                "correlation_id": request["correlation_id"],
                                "error": {"code": "unavailable", "message": "busy", "retryable": true}
                            })
                        })
                    }
                }
                let conn0 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess0 = Session::new(conn0, hub_id, Role::Hub).unwrap();
                let _ = sess0.serve(Arc::new(RetryableErr(seen.clone()))).await;

                // Attempt 1: hub commits invite (marks committed=true) then closes connection BEFORE sending reply.
                struct CommitThenDrop {
                    expected_invite: String,
                    seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                    committed: Arc<AtomicBool>,
                    notify: Arc<Notify>,
                }
                impl OperationHandler for CommitThenDrop {
                    fn handle<'a>(
                        &'a self,
                        _context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            let inv = request["params"]["invite"].as_str().map(str::to_owned);
                            self.seen.lock().unwrap().push(inv.clone());
                            assert_eq!(inv.as_deref(), Some(self.expected_invite.as_str()));
                            self.committed.store(true, Ordering::SeqCst);
                            self.notify.notify_one();
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            json!({})
                        })
                    }
                }
                let conn1 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess1 = Session::new(conn1.clone(), hub_id, Role::Hub).unwrap();
                let t1 = tokio::spawn(sess1.serve(Arc::new(CommitThenDrop {
                    expected_invite: invite.clone(),
                    seen: seen.clone(),
                    committed: committed.clone(),
                    notify: got_committed_req.clone(),
                })));
                got_committed_req.notified().await;
                conn1.close(1u32.into(), b"lost committed reply");
                t1.abort();

                // Attempt 2: must recover with invite=null first (refuses consumed invite!).
                struct RecoverNullInvite {
                    hub: String,
                    seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                    committed: Arc<AtomicBool>,
                    notify: Arc<Notify>,
                }
                impl OperationHandler for RecoverNullInvite {
                    fn handle<'a>(
                        &'a self,
                        context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            let inv = request["params"]["invite"].as_str().map(str::to_owned);
                            self.seen.lock().unwrap().push(inv.clone());
                            if inv.is_none() && self.committed.load(Ordering::SeqCst) {
                                self.notify.notify_one();
                                return json!({
                                    "type": "reply",
                                    "correlation_id": request["correlation_id"],
                                    "result": {
                                        "selection": {"version": "2.0"},
                                        "device": context.peer.to_string(),
                                        "hub": self.hub
                                    }
                                });
                            }
                            json!({
                                "type": "error",
                                "correlation_id": request["correlation_id"],
                                "error": {"code": "permission_denied", "message": "consumed", "retryable": false}
                            })
                        })
                    }
                }
                let got_recover = Arc::new(Notify::new());
                let conn2 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess2 = Session::new(conn2.clone(), hub_id, Role::Hub).unwrap();
                let t2 = tokio::spawn(sess2.clone().serve(Arc::new(RecoverNullInvite {
                    hub: hub_id.to_string(),
                    seen: seen.clone(),
                    committed,
                    notify: got_recover.clone(),
                })));
                got_recover.notified().await;
                let ping = sess2
                    .request(json!({
                        "method": "device.command",
                        "target": null,
                        "correlation_id": "dd".repeat(16),
                        "timeout_ms": 2000,
                        "params": {"command": "status", "args": {}}
                    }))
                    .await
                    .expect("recovered into serve");
                assert_eq!(ping["type"], "error");
                conn2.close(1u32.into(), b"end session");
                let _ = t2.await;

                // Attempt 3: terminal non-retryable refusal stops cleanly.
                let conn3 = hub_ep.accept().await.unwrap().await.unwrap();
                let sess3 = Session::new(conn3, hub_id, Role::Hub).unwrap();
                struct TerminalRefuse(Arc<std::sync::Mutex<Vec<Option<String>>>>);
                impl OperationHandler for TerminalRefuse {
                    fn handle<'a>(
                        &'a self,
                        _context: RequestContext,
                        request: Value,
                    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                        Box::pin(async move {
                            self.0
                                .lock()
                                .unwrap()
                                .push(request["params"]["invite"].as_str().map(str::to_owned));
                            json!({
                                "type": "error",
                                "correlation_id": request["correlation_id"],
                                "error": {"code": "permission_denied", "message": "revoked", "retryable": false}
                            })
                        })
                    }
                }
                let _ = sess3.serve(Arc::new(TerminalRefuse(seen))).await;
            }
        });

        let cfg = json!({
            "hub": hub_id.to_string(),
            "device": dev_key.public().to_string(),
            "identity_path": key_path,
            "authority_path": authority_path,
            "validator_path": dir.path().join("unused-validator"),
            "wal_root": wal_root,
            "quarantine": quarantine,
            "catalog": [],
            "grants": {},
            "invite": invite,
            "hub_addr": hub_ep.bound_sockets()[0].to_string(),
            "targets": {},
            "reconnect": {"initial_backoff_ms": 10, "max_backoff_ms": 20, "max_attempts": 6}
        });
        let err = tokio::time::timeout(
            Duration::from_secs(15),
            run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
        )
        .await
        .expect("retryable/commit recovery timed out")
        .unwrap_err();
        assert!(err.contains("enrollment refused"), "unexpected err: {err}");
        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded.len(), 4, "recorded invites: {recorded:?}");
        assert_eq!(recorded[0].as_deref(), Some(invite.as_str()));
        assert_eq!(recorded[1].as_deref(), Some(invite.as_str()));
        assert_eq!(recorded[2], None);
        assert_eq!(recorded[3], None);
        hub_task.abort();
        hub_ep.close().await;
    }
}
