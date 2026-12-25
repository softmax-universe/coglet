//! Opt-in single fixed-origin local runtime gateway. No daemon is launched.
//! One blocking task owns its database, provider and dedicated sender sequence.
use crate::{operator::service::Service, session_inbox::SessionInbox};
use coglet_llm::{
    Call, Completion, Gateway, Provider, Route,
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    driver::{Receiver, StepTarget},
    http::{Api, ChatPricing, HttpConfig, SecretStore},
    inference_lease::{
        Attribution, DEFAULT_DECLINE_DEBOUNCE, HttpInferenceTransport, LeaseManager,
        MonotonicClock, SecretLeaseController,
    },
    runtime_authority::{AuthorizedLeasedPool, RuntimeAuthority, RuntimePins},
};
use coglet_proto::{
    authority::{Authority, Scope},
    transport::Session,
};
use coglet_runtime::ContractProfileExt;
use coglet_runtime::{GatewayOriginPin, GatewayReadiness};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, String>;
mod intercept;
mod journal;
pub use intercept::Settings as InterceptSettings;

// Only read-only acquisition may convert this explicit cancellation into a
// clean stop. Never convert errors from bind_step, accept or pump: their durable
// admission/provider outcomes can still require reconciliation.
const ACQUISITION_CANCELLED: &str = "gateway acquisition cancelled";
fn acquisition_or_shutdown<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error) if error == ACQUISITION_CANCELLED => Ok(None),
        other => other.map(Some),
    }
}
fn acquisition_error(error: coglet_llm::pool_http::Error) -> String {
    match error {
        coglet_llm::pool_http::Error::Cancelled => ACQUISITION_CANCELLED.into(),
        coglet_llm::pool_http::Error::Deadline => "gateway read deadline".into(),
        _ => "gateway connection lost or replaced".into(),
    }
}

/// Closed operator diagnostic vocabulary. Never return caller, provider, secret,
/// record, path or transport error bytes to daemon logs.
pub fn failure_code(error: &str) -> &'static str {
    match error {
        "readiness refused: unavailable" => "readiness_unavailable",
        "readiness refused: conflict" => "readiness_conflict",
        "readiness session binding mismatch" => "readiness_session_mismatch",
        "gateway connection lost or replaced" => "session_lost",
        "gateway read deadline" => "read_deadline",
        "permission_denied" => "authority_denied",
        "gateway authority must be private existing receiver file" => "authority_file_refused",
        "gateway authority missing" | "gateway authority unavailable" => {
            "authority_file_unavailable"
        }
        "gateway fixed-origin record mismatch" => "record_origin_mismatch",
        "gateway record hash mismatch" => "record_hash_mismatch",
        "gateway record read refused" => "record_read_refused",
        "gateway requires operator reconciliation" => "reconciliation_required",
        _ => "worker_refused",
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub device: String,
    /// Dedicated actor: no other producer may allocate its source sequence.
    pub actor: String,
    pub origin: GatewayOriginPin,
    pub authority_file: PathBuf,
    pub readiness_socket: PathBuf,
    pub runtime_uid: u32,
    pub grant_generation: u64,
    pub delegation_generation: u64,
    pub budget: i64,
    pub route: String,
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub secret_name: String,
    /// `token-broker` scope vending the pool token (e.g. `user/coglet-pool-llm-token`).
    pub broker_scope: String,
    /// Environment variable the broker injects for that scope (e.g. `COGLET_POOL_LLM_TOKEN`).
    pub broker_env: String,
    pub ceiling: i64,
    pub max_output_tokens: u32,
    pub max_prompt_bytes: u32,
    pub input_micro_per_token: i64,
    pub output_micro_per_token: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_micro_per_token: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_micro_per_token: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_overhead_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_media_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_media_tokens: Option<u32>,
    /// Opt-in refusal pipeline ahead of provider dispatch; absent = disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intercept: Option<InterceptSettings>,
}
impl Settings {
    pub fn resolved_capabilities(&self) -> Result<Vec<String>> {
        match &self.capabilities {
            None => Ok(vec!["llm.complete".into()]),
            Some(ops) => {
                if ops.is_empty()
                    || !ops
                        .iter()
                        .all(|op| coglet_llm::is_llm_capability(op.as_str()))
                {
                    return Err("invalid gateway policy".into());
                }
                Ok(ops.clone())
            }
        }
    }
    pub fn validate(&self) -> Result<()> {
        self.device
            .parse::<iroh::EndpointId>()
            .map_err(|_| "invalid gateway device")?;
        for (rule, value) in [
            ("source-id", &self.actor),
            ("coglet-id", &self.origin.coglet),
            ("correlation-id", &self.origin.trace_id),
        ] {
            coglet_types::encode_typed(rule, value)?;
        }
        if self.budget < 0
            || self.ceiling <= 0
            || self.route.is_empty()
            || self.provider.is_empty()
            || !self.authority_file.is_absolute()
            || !self.readiness_socket.is_absolute()
            || self.grant_generation == 0
            || self.delegation_generation == 0
        {
            return Err("invalid gateway policy".into());
        }
        self.resolved_capabilities()?;
        for (hash, len) in [
            (&self.origin.code_hash, 64),
            (&self.origin.manifest_hash, 64),
            (&self.origin.code_tree_hash, 64),
        ] {
            if hash.len() != len
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid gateway origin hash".into());
            }
        }
        if self.ceiling < self.http()?.validate_loopback()? {
            return Err("gateway ceiling below configured pricing".into());
        }
        // Constructor only: checks the exact broker scope policy without lookup.
        self.secrets()?;
        Ok(())
    }
    fn secrets(&self) -> Result<TokenBrokerStore> {
        TokenBrokerStore::new(
            BTreeMap::from([(
                self.secret_name.clone(),
                BrokerSecret::new(self.broker_scope.clone(), self.broker_env.clone()),
            )]),
            Duration::from_secs(10),
        )
    }
    fn http(&self) -> Result<HttpConfig> {
        let api = match self.api.as_deref() {
            None => Api::OpenAi,
            Some(name) => Api::parse(name)?,
        };
        Ok(HttpConfig {
            api,
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            secret_name: self.secret_name.clone(),
            max_output_tokens: self.max_output_tokens,
            max_prompt_bytes: self.max_prompt_bytes,
            input_micro_per_token: self.input_micro_per_token,
            output_micro_per_token: self.output_micro_per_token,
            timeout: Duration::from_secs(15),
            chat: ChatPricing {
                cache_write_micro_per_token: self.cache_write_micro_per_token,
                cache_read_micro_per_token: self.cache_read_micro_per_token,
                max_tool_overhead_tokens: self.max_tool_overhead_tokens.unwrap_or(0),
                max_media_bytes: self.max_media_bytes.unwrap_or(0),
                max_media_tokens: self.max_media_tokens.unwrap_or(0),
            },
        })
    }
}
fn now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}

struct Boundary {
    settings: Settings,
    service: Arc<Service>,
    session: Session,
    token: u64,
    stop: Arc<AtomicBool>,
    instance: Option<String>,
}
impl Boundary {
    fn check(&mut self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(ACQUISITION_CANCELLED.into());
        }
        if self
            .service
            .gateway_session(&self.settings.device)
            .is_none_or(|(token, session)| {
                token != self.token
                    || session.channel_binding().ok() != self.session.channel_binding().ok()
            })
        {
            return Err("gateway connection lost or replaced".into());
        }
        let ready = GatewayReadiness::query(
            &self.settings.readiness_socket,
            self.settings.runtime_uid,
            &self.settings.origin.coglet,
            &GatewayReadiness::fresh_challenge()?,
            self.instance.as_deref(),
            &self.session,
        );
        // A readiness query is read-only. Provider dispatch still has its own
        // current fence and never receives the clean-stop conversion.
        if self.stop.load(Ordering::SeqCst) {
            return Err(ACQUISITION_CANCELLED.into());
        }
        let ready = ready?;
        ready.require_origin(&self.settings.origin)?;
        self.instance = Some(ready.daemon_instance);
        Ok(())
    }
}
struct Transport {
    boundary: Arc<std::sync::Mutex<Boundary>>,
    inbox: SessionInbox,
    handle: tokio::runtime::Handle,
}
/// Bounded in-memory life of a broker-vended key before it is re-read.
const LEASE_TTL: Duration = Duration::from_secs(300);
/// Run the live Session/process fence inside the post-secret callback too.
struct Pool<'a, S> {
    inner: AuthorizedLeasedPool<
        'a,
        SecretLeaseController<Arc<MonotonicClock>>,
        S,
        Arc<MonotonicClock>,
        HttpInferenceTransport,
    >,
    kernel: crate::kernel::Kernel,
    boundary: Arc<std::sync::Mutex<Boundary>>,
    intercept: Option<intercept::Gate>,
}
impl<S: SecretStore + Send> Provider for Pool<'_, S> {
    fn complete(&mut self, call: &Call) -> Result<Completion> {
        self.complete_scoped(call, &mut || Ok(()))
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Completion> {
        // Before the lease: a refused call reads no secret and sends nothing.
        if let Some(gate) = &mut self.intercept
            && let Some(refused) = gate.refusal(call)?
        {
            return Ok(refused);
        }
        let result = self.inner.complete_checked(call, || {
            check()?;
            self.boundary.lock().map_err(|_| "gateway lock")?.check()?;
            check()
        });
        if let (Some(turn), Some(t)) = (
            call.request["correlation_id"].as_str(),
            self.inner.take_timings(),
        ) {
            // No text, credentials or billing state crosses into telemetry.
            let _ = self.kernel.turn_stages(
                &call.coglet,
                turn,
                coglet_runtime::trace::latency::Measurements {
                    preflight_ms: Some(t.preflight_ms),
                    llm_total_ms: Some(t.total_ms),
                    prompt_tokens: t.prompt_tokens,
                    cached_tokens: t.cached_tokens,
                    ..Default::default()
                },
            );
        }
        result
    }
}
impl Receiver for Transport {
    fn authorize(&mut self, _: &str) -> Result<()> {
        self.boundary.lock().map_err(|_| "gateway lock")?.check()
    }
    fn authorize_capability(&mut self, _: &str, capability: &str) -> Result<()> {
        let mut boundary = self.boundary.lock().map_err(|_| "gateway lock")?;
        if !boundary
            .settings
            .resolved_capabilities()?
            .iter()
            .any(|op| op == capability)
        {
            return Err("permission_denied".into());
        }
        boundary.check()
    }
    fn deliver(&mut self, message: &Value) -> Result<()> {
        self.authorize("")?;
        self.handle
            .block_on(self.inbox.deliver(message))
            .map_err(|_| "gateway delivery unavailable".into())
    }
    fn inbox_line(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        self.authorize("")?;
        self.handle
            .block_on(self.inbox.inbox_line(id))
            .map_err(|_| "gateway confirmation unavailable".into())
    }
}
fn validate_record(s: &Settings, record: &Value, step: u64, previous: &Value) -> Result<()> {
    // Database/native and boundary records are deliberately unsupported here.
    if record["version"] != "1.0"
        || record["trace_id"] != s.origin.trace_id
        || record["coglet"] != s.origin.coglet
        || record["step"].as_u64() != Some(step)
        || record["previous"] != *previous
        || record["code_hash"] != s.origin.code_hash
        || record["manifest_hash"] != s.origin.manifest_hash
    {
        return Err("gateway fixed-origin record mismatch".into());
    }
    s.origin.contract_profile.validate("step-record", record)?;
    let mut unhashed = record.clone();
    unhashed
        .as_object_mut()
        .ok_or("record object")?
        .remove("record_hash");
    if record["record_hash"] != coglet_runtime::digest(&coglet_runtime::cbor(&unhashed)?) {
        return Err("gateway record hash mismatch".into());
    }
    Ok(())
}
/// Recover the dedicated sender's already committed source watermark before
/// allocating its first gateway sequence. Startup may adopt a pre-existing inbox
/// after its former producer has stopped; concurrent producers remain forbidden.
fn committed_seq_floor(record: &Value, actor: &str) -> Result<u64> {
    let Some(encoded) = record["input_files"].get("/data/inbox.jsonl") else {
        return Ok(0);
    };
    let bytes = hex::decode(encoded.as_str().ok_or("gateway inbox encoding")?)
        .map_err(|_| "gateway inbox encoding")?;
    if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        return Err("gateway incomplete committed inbox".into());
    }
    let mut floor = 0;
    for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let row: Value =
            serde_json::from_slice(line).map_err(|_| "gateway invalid committed inbox")?;
        if row["sender"] == actor {
            if row["event"]["source"] != actor {
                return Err("gateway committed inbox source mismatch".into());
            }
            floor = floor.max(
                row["event"]["seq"]
                    .as_u64()
                    .ok_or("gateway committed inbox sequence")?,
            );
        }
    }
    Ok(floor)
}

/// An existing gateway ledger cannot silently acquire different host authority,
/// origin, sender, routes or pricing after restart. Opaque secret references only;
/// no fetched SecretStore value enters this policy. Caller holds StateLock.
fn pin_policy(path: &Path, s: &Settings, hub: iroh::EndpointId) -> Result<()> {
    if s.actor == format!("hub:{hub}") {
        return Err("gateway requires a dedicated non-router sender".into());
    }
    // The intercept only refuses within this pinned policy, so an operator can
    // add it to an existing ledger and move it from observe to enforce.
    let mut pinned_settings = s.clone();
    pinned_settings.intercept = None;
    let policy =
        serde_json::to_vec(&json!({"version":1,"hub":hub.to_string(),"settings":pinned_settings}))
            .map_err(|_| "gateway policy encoding")?;
    let existed = path.try_exists().map_err(|_| "gateway policy storage")?;
    let mut sql = rusqlite::Connection::open(path).map_err(|_| "gateway policy storage")?;
    sql.pragma_update(None, "synchronous", "FULL")
        .map_err(|_| "gateway policy storage")?;
    let tx = sql
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| "gateway policy storage")?;
    let pinned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='gateway_host_policy')", [], |r| r.get(0))
        .map_err(|_| "gateway policy storage")?;
    if existed && !pinned {
        return Err("gateway ledger has no retained host policy".into());
    }
    tx.execute_batch("CREATE TABLE IF NOT EXISTS gateway_host_policy (singleton INTEGER PRIMARY KEY CHECK(singleton=1), policy BLOB NOT NULL);
        CREATE TRIGGER IF NOT EXISTS gateway_policy_no_replace BEFORE INSERT ON gateway_host_policy
        WHEN EXISTS(SELECT 1 FROM gateway_host_policy WHERE singleton=NEW.singleton)
        BEGIN SELECT RAISE(ABORT,'immutable gateway host policy'); END;
        CREATE TRIGGER IF NOT EXISTS gateway_policy_no_update BEFORE UPDATE ON gateway_host_policy BEGIN SELECT RAISE(ABORT,'immutable gateway host policy'); END;
        CREATE TRIGGER IF NOT EXISTS gateway_policy_no_delete BEFORE DELETE ON gateway_host_policy BEGIN SELECT RAISE(ABORT,'immutable gateway host policy'); END;")
        .map_err(|_| "gateway policy storage")?;
    if !pinned {
        tx.execute(
            "INSERT INTO gateway_host_policy(singleton,policy) VALUES(1,?1)",
            [&policy],
        )
        .map_err(|_| "gateway policy storage")?;
    }
    let retained: Vec<u8> = tx
        .query_row(
            "SELECT policy FROM gateway_host_policy WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| "gateway policy storage")?;
    if retained != policy {
        return Err("gateway retained host policy mismatch".into());
    }
    tx.commit().map_err(|_| "gateway policy storage".to_owned())
}
/// Run on ONE owned spawn_blocking task. Reconnection requires an operator restart;
/// no detached threads, automatic resend, provider fallback or child daemon.
pub fn run(
    s: Settings,
    root: &Path,
    hub: iroh::EndpointId,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
) -> Result<()> {
    s.validate()?;
    let ledger_path = root.join("llm-gateway.db");
    pin_policy(&ledger_path, &s, hub)?;
    let (token, session) = loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if let Some(pair) = service.gateway_session(&s.device) {
            break pair;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if session.local() != hub || session.peer().to_string() != s.device {
        return Err("gateway session identity mismatch".into());
    }
    let Some(mut journal) = acquisition_or_shutdown(journal::Journal::new(
        &service,
        session.clone(),
        s.origin.clone(),
        stop.clone(),
    ))?
    else {
        return Ok(());
    };
    let boundary = Arc::new(std::sync::Mutex::new(Boundary {
        settings: s.clone(),
        service: service.clone(),
        session: session.clone(),
        token,
        stop: stop.clone(),
        instance: None,
    }));
    if acquisition_or_shutdown(boundary.lock().map_err(|_| "gateway lock")?.check())?.is_none() {
        return Ok(());
    }
    use std::os::unix::fs::MetadataExt;
    let meta =
        std::fs::symlink_metadata(&s.authority_file).map_err(|_| "gateway authority missing")?;
    if !meta.is_file()
        || meta.uid() != s.runtime_uid
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err("gateway authority must be private existing receiver file".into());
    }
    let operations = s.resolved_capabilities()?;
    let authority = RuntimeAuthority::new(
        Authority::open(&s.authority_file).map_err(|_| "gateway authority unavailable")?,
        RuntimePins {
            hub: hub.to_string(),
            device: s.device.clone(),
            coglet: s.origin.coglet.clone(),
            scope: Scope {
                actor: s.actor.clone(),
                ticket: None,
            },
            grant_generation: s.grant_generation,
            delegation_generation: s.delegation_generation,
        },
        json!({"coglet":s.origin.coglet,"operations":operations}),
        Arc::new(now),
    )?
    .requiring_confirmation();
    // One memory-only lease for this worker: the broker key is held in memory only,
    // re-read on expiry or a debounced 401/402, and every dispatch carries the
    // four-label attribution derived from authenticated host context (never guest
    // input): cogent = dedicated sender actor, coglet/session = pinned origin,
    // world = this hub.
    let clock = Arc::new(MonotonicClock::default());
    let leases = LeaseManager::with_clock(
        SecretLeaseController::new(s.secret_name.clone(), LEASE_TTL, clock.clone()),
        s.secrets()?,
        clock,
        DEFAULT_DECLINE_DEBOUNCE,
    );
    let attribution = Attribution::new(
        &s.actor,
        &s.origin.coglet,
        &s.origin.trace_id,
        &hub.to_string(),
    )?;
    let http = s.http()?;
    let pool = authority.leased_pool(
        &http,
        &leases,
        attribution,
        HttpInferenceTransport::new(http.clone())?,
        s.provider.clone(),
    )?;
    if s.ceiling < pool.required_ceiling() {
        return Err("gateway ceiling below configured pricing".into());
    }
    let mut pool = Pool {
        inner: pool,
        kernel: service.turn_kernel(),
        boundary: boundary.clone(),
        intercept: None,
    };
    let mut gateway = Gateway::open(
        &ledger_path,
        BTreeMap::from([(
            s.route.clone(),
            Route {
                provider: s.provider.clone(),
                ceiling: s.ceiling,
            },
        )]),
    )?;
    gateway.set_budget(&s.origin.coglet, s.budget)?;
    if let Some(settings) = s.intercept {
        pool.intercept = Some(intercept::Gate::open(
            &ledger_path,
            &s.origin.coglet,
            settings,
            &gateway.ledger(&s.origin.coglet)?,
        )?);
    }
    let inbox = SessionInbox::new(
        session.clone(),
        session.peer(),
        s.origin.coglet.clone(),
        Scope {
            actor: s.actor.clone(),
            ticket: None,
        },
        Duration::from_secs(5),
        16_777_216,
    )
    .map_err(|_| "gateway inbox config")?;
    let mut receiver = authority.receiver(Transport {
        boundary: boundary.clone(),
        inbox,
        handle: handle.clone(),
    });
    // Acquisition owns the selected authenticated source and complete origin
    // chain. A cursor advances only after bind_step's durable transaction.
    while !stop.load(Ordering::SeqCst) {
        if acquisition_or_shutdown(boundary.lock().map_err(|_| "gateway lock")?.check())?.is_none()
        {
            return Ok(());
        }
        authority.authorize_worker(&s.origin.coglet)?;
        let Some(next) = acquisition_or_shutdown(journal.read_next(&handle, &boundary, &s))? else {
            return Ok(());
        };
        if let Some(acquired) = next {
            let step = acquired.step();
            let record = acquired.record();
            // Calibrated Work owns its claim in kernel.db. This worker must
            // refuse before bind_step can reserve money in llm-gateway.db.
            if record["input_files"]
                .get("/code/fast-loop/work.json")
                .is_some()
                || record["events"]
                    .as_array()
                    .is_some_and(|es| es.iter().any(|e| e["kind"] == "intent.assign"))
                || record["boundary"].as_array().is_some_and(|bs| {
                    bs.iter()
                        .any(|b| b["path"] == coglet_types::work_clock::PROJECTION_PATH)
                })
            {
                return Err("Work records require their sole Store provider owner".into());
            }
            gateway.bind_step(
                &StepTarget {
                    coglet: &s.origin.coglet,
                    router: &s.actor,
                    target: &s.device,
                    trace: &s.origin.trace_id,
                    step,
                    seq_floor: committed_seq_floor(record, &s.actor)?,
                },
                record,
                &mut receiver,
            )?;
            journal.accept(acquired)?;
            if step == 0 {
                // Content-free recovery milestone, never a provider permission.
                eprintln!("gateway committed origin bound");
            }
        }
        // Readiness is checked again by the receiver at every dispatch boundary.
        let report = gateway.pump(
            now()
                .ok_or("clock unavailable")?
                .checked_mul(1000)
                .ok_or("clock overflow")?,
            &mut receiver,
            &mut pool,
        )?;
        if !report.uncertain.is_empty()
            || !report.conflicts.is_empty()
            || !report.rejected.is_empty()
            || !report.denied.is_empty()
        {
            return Err("gateway requires operator reconciliation".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/support/gateway_boundary.rs"]
mod boundary_tests;

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn settings() -> Settings {
        serde_json::from_value(json!({
            "device":iroh::SecretKey::generate().public().to_string(),"actor":format!("hub:{}","1".repeat(64)),
            "origin":{"trace_id":"ab".repeat(16),"coglet":format!("coglet:{}","2".repeat(64)),"code_hash":"a".repeat(64),"manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(64)},
            "authority_file":"/synthetic/authority.db","readiness_socket":"/synthetic/ready.sock","runtime_uid":1000,
            "grant_generation":1,"delegation_generation":1,"budget":2000,"route":"fixture","provider":"pool",
            "endpoint":"http://127.0.0.1:1/v1/chat/completions","model":"fixture","secret_name":"fixture","broker_scope":"user/synthetic","broker_env":"SYNTHETIC_SECRET",
            "ceiling":1026,"max_output_tokens":1,"max_prompt_bytes":1,"input_micro_per_token":1,"output_micro_per_token":1
        })).unwrap()
    }
    #[test]
    fn dedicated_sender_adopts_only_committed_own_sequence_watermark() {
        let record = |rows: &[Value]| {
            let bytes = rows
                .iter()
                .map(|row| format!("{}\n", serde_json::to_string(row).unwrap()))
                .collect::<String>();
            json!({"input_files":{"/data/inbox.jsonl":hex::encode(bytes)}})
        };
        let own = |seq: u64| json!({"sender":"dedicated","event":{"source":"dedicated","seq":seq}});
        let other = json!({"sender":"other","event":{"source":"other","seq":u64::MAX}});
        assert_eq!(
            committed_seq_floor(&json!({"input_files":{}}), "dedicated").unwrap(),
            0
        );
        assert_eq!(
            committed_seq_floor(&record(&[own(1), other, own(3), own(2)]), "dedicated").unwrap(),
            3
        );
        assert_eq!(
            committed_seq_floor(&record(&[own(u64::MAX)]), "dedicated").unwrap(),
            u64::MAX
        );
        let bad = json!({"sender":"dedicated","event":{"source":"other","seq":9}});
        assert!(committed_seq_floor(&record(&[bad]), "dedicated").is_err());
        let bad = json!({"sender":"dedicated","event":{"source":"dedicated","seq":-1}});
        assert!(committed_seq_floor(&record(&[bad]), "dedicated").is_err());
        for bytes in [b"{".as_slice(), b"{}", b"{\n"] {
            assert!(
                committed_seq_floor(
                    &json!({"input_files":{"/data/inbox.jsonl":hex::encode(bytes)}}),
                    "dedicated"
                )
                .is_err()
            );
        }
    }
    #[test]
    fn failure_diagnostics_never_echo_unrecognized_bytes() {
        for error in [
            "synthetic-secret-canary",
            "readiness refused: synthetic-secret-canary",
            "permission_denied synthetic-secret-canary",
        ] {
            assert_eq!(failure_code(error), "worker_refused");
        }
        assert_eq!(
            failure_code("readiness refused: unavailable"),
            "readiness_unavailable"
        );
        assert_eq!(failure_code("permission_denied"), "authority_denied");
        for (error, code) in [
            (coglet_llm::pool_http::Error::Denied, "session_lost"),
            (coglet_llm::pool_http::Error::Deadline, "read_deadline"),
        ] {
            assert_eq!(failure_code(&acquisition_error(error)), code);
        }
    }
    #[test]
    fn only_read_only_acquisition_cancellation_is_clean_shutdown() {
        assert_eq!(acquisition_or_shutdown(Ok(7)).unwrap(), Some(7));
        assert_eq!(
            acquisition_or_shutdown::<()>(Err(ACQUISITION_CANCELLED.into())).unwrap(),
            None
        );
        assert_eq!(
            acquisition_error(coglet_llm::pool_http::Error::Cancelled),
            ACQUISITION_CANCELLED
        );
        for error in [
            "gateway connection lost or replaced",
            "readiness refused: unavailable",
            "gateway record hash mismatch",
            "permission_denied",
            "gateway requires operator reconciliation",
            "gateway lock",
        ] {
            assert_eq!(
                acquisition_or_shutdown::<()>(Err(error.into()))
                    .err()
                    .unwrap(),
                error
            );
        }
        for error in [
            coglet_llm::pool_http::Error::Denied,
            coglet_llm::pool_http::Error::Deadline,
        ] {
            assert_ne!(acquisition_error(error), ACQUISITION_CANCELLED);
        }
    }
    #[test]
    fn startup_settings_reject_unsafe_pool_and_pricing_without_io() {
        let s = settings();
        s.validate().unwrap();
        let value = serde_json::to_value(&s).unwrap();
        for (field, wrong) in [
            ("endpoint", json!("https://example.invalid/complete")),
            ("endpoint", json!("http://localhost:1/complete")),
            ("endpoint", json!("http://user@127.0.0.1:1/complete")),
            (
                "endpoint",
                json!("http://127.0.0.1:1/complete?key=synthetic"),
            ),
            ("max_output_tokens", json!(0)),
            ("max_prompt_bytes", json!(0)),
            ("input_micro_per_token", json!(-1)),
            ("output_micro_per_token", json!(i64::MAX)),
            ("ceiling", json!(1025)),
            ("model", json!("")),
            ("broker_scope", json!("-unsafe")),
            ("broker_env", json!("lower-case")),
            ("secret_name", json!("")),
        ] {
            let mut invalid = value.clone();
            invalid[field] = wrong;
            let invalid: Settings = serde_json::from_value(invalid).unwrap();
            assert!(invalid.validate().is_err(), "{field}");
        }
    }
    #[test]
    fn retained_host_policy_reopens_and_refuses_rebinding_or_sql_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gateway.db");
        let hub = iroh::SecretKey::generate().public();
        let s = settings();
        pin_policy(&path, &s, hub).unwrap();
        // The actual Gateway schema coexists; close/reopen cannot rebind policy.
        drop(Gateway::open(&path, BTreeMap::new()).unwrap());
        pin_policy(&path, &s, hub).unwrap();
        let value = serde_json::to_value(&s).unwrap();
        for field in [
            "actor",
            "device",
            "route",
            "provider",
            "model",
            "secret_name",
            "broker_scope",
            "broker_env",
        ] {
            let mut invalid = value.clone();
            invalid[field] = json!("different");
            let changed: Settings = serde_json::from_value(invalid).unwrap();
            assert!(pin_policy(&path, &changed, hub).is_err(), "{field}");
        }
        let mut opted_in = s.clone();
        opted_in.intercept = Some(InterceptSettings {
            budget: 1,
            observe: true,
        });
        pin_policy(&path, &opted_in, hub).unwrap();
        let mut changed = s.clone();
        changed.origin.contract_profile = coglet_runtime::ContractProfile::Surface02;
        assert!(pin_policy(&path, &changed, hub).is_err());
        changed = s.clone();
        changed.origin.trace_id = "cd".repeat(16);
        assert!(pin_policy(&path, &changed, hub).is_err());
        assert!(pin_policy(&path, &s, iroh::SecretKey::generate().public()).is_err());
        let sql = rusqlite::Connection::open(&path).unwrap();
        for statement in [
            "UPDATE gateway_host_policy SET policy=x'00'",
            "DELETE FROM gateway_host_policy",
            "INSERT OR REPLACE INTO gateway_host_policy VALUES(1,x'00')",
        ] {
            assert!(sql.execute(statement, []).is_err(), "{statement}");
        }
        drop(sql);
        pin_policy(&path, &s, hub).unwrap();
    }
    #[test]
    fn legacy_unpinned_host_ledger_and_shared_router_sender_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        drop(rusqlite::Connection::open(&path).unwrap());
        let hub = iroh::SecretKey::generate().public();
        let mut s = settings();
        assert!(pin_policy(&path, &s, hub).is_err());
        s.actor = format!("hub:{hub}");
        let fresh = dir.path().join("fresh.db");
        assert!(pin_policy(&fresh, &s, hub).is_err());
        assert!(!fresh.exists(), "refusal precedes ledger creation");
    }
    #[test]
    fn fixed_origin_committed_record_chain_and_tamper_controls() {
        fixed_origin_record_controls(coglet_runtime::ContractProfile::Surface01);
    }
    #[test]
    fn surface02_origin_committed_record_chain_and_tamper_controls() {
        fixed_origin_record_controls(coglet_runtime::ContractProfile::Surface02);
    }
    fn fixed_origin_record_controls(profile: coglet_runtime::ContractProfile) {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["version"] = json!("1.0");
        setup["contract_profile"] = serde_json::to_value(profile).unwrap();
        if profile == coglet_runtime::ContractProfile::Surface02 {
            setup["inputs"]["events"][0]["kind"] = json!("softmax.app.focus_changed");
        }
        let pin = GatewayOriginPin::from_setup(
            &setup,
            setup["inputs"]["trace_id"].as_str().unwrap().into(),
        )
        .unwrap();
        let s: Settings = serde_json::from_value(json!({
            "device":iroh::SecretKey::generate().public().to_string(),"actor":format!("hub:{}","1".repeat(64)),"origin":pin,
            "authority_file":"/synthetic/authority.db","readiness_socket":"/synthetic/ready.sock","runtime_uid":1000,
            "grant_generation":1,"delegation_generation":1,"budget":100,"route":"fixture","provider":"pool",
            "endpoint":"http://127.0.0.1:1/v1/chat/completions","model":"fixture","secret_name":"fixture","broker_scope":"user/synthetic","broker_env":"SYNTHETIC_SECRET",
            "ceiling":1026,"max_output_tokens":1,"max_prompt_bytes":1,"input_micro_per_token":1,"output_micro_per_token":1
        })).unwrap();
        s.validate().unwrap();
        let mut runtime = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
        let result = runtime
            .step(
                &setup["inputs"],
                &mut coglet_runtime::MockEngine::new(setup["guest_script"].clone()),
            )
            .unwrap();
        let record = &result["journal"];
        validate_record(&s, record, 0, &Value::Null).unwrap();
        if profile == coglet_runtime::ContractProfile::Surface02 {
            let mut frozen = s.clone();
            frozen.origin.contract_profile = coglet_runtime::ContractProfile::Surface01;
            assert!(validate_record(&frozen, record, 0, &Value::Null).is_err());
        }
        assert!(validate_record(&s, record, 1, &Value::Null).is_err());
        assert!(validate_record(&s, record, 0, &json!("a".repeat(64))).is_err());
        for key in [
            "trace_id",
            "coglet",
            "code_hash",
            "manifest_hash",
            "record_hash",
        ] {
            let mut wrong = record.clone();
            wrong[key] = json!("f".repeat(64));
            assert!(
                validate_record(&s, &wrong, 0, &Value::Null).is_err(),
                "{key}"
            );
        }
        let mut successor = s.clone();
        successor.origin.code_tree_hash = "f".repeat(40);
        // Tree pin is checked by fresh daemon readiness, not guessed from records.
        assert_ne!(successor.origin, s.origin);
    }
    #[test]
    fn closed_settings_refuse_unknown_and_missing_fields() {
        assert!(serde_json::from_value::<Settings>(json!({"enabled":true})).is_err());
        assert!(serde_json::from_value::<Settings>(json!({})).is_err());
    }
}
