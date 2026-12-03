//! Opt-in single fixed-origin local runtime gateway. No daemon is launched.
//! One blocking task owns its database, provider and dedicated sender sequence.
use crate::{operator::service::Service, session_inbox::SessionInbox};
use coglet_llm::{
    Gateway, Route,
    aws_secrets::AwsSecretStore,
    driver::{Receiver, StepTarget},
    http::{Api, HttpConfig},
    runtime_authority::{RuntimeAuthority, RuntimePins},
};
use coglet_proto::{
    authority::{Authority, Scope},
    transport::Session,
};
use coglet_runtime::{GatewayOriginPin, GatewayReadiness};
use serde::Deserialize;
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

#[derive(Clone, Deserialize)]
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
    pub aws_secret_id: String,
    pub ceiling: i64,
    pub max_output_tokens: u32,
    pub max_prompt_bytes: u32,
    pub input_micro_per_token: i64,
    pub output_micro_per_token: i64,
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        self.device
            .parse::<iroh::EndpointId>()
            .map_err(|_| "invalid gateway device")?;
        for (rule, value) in [
            ("source-id", &self.actor),
            ("coglet-id", &self.origin.coglet),
            ("correlation-id", &self.origin.trace_id),
        ] {
            coglet_types_current::encode_typed(rule, value)?;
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
        Ok(())
    }
    fn http(&self) -> HttpConfig {
        HttpConfig {
            api: Api::OpenAi,
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            secret_name: self.secret_name.clone(),
            max_output_tokens: self.max_output_tokens,
            max_prompt_bytes: self.max_prompt_bytes,
            input_micro_per_token: self.input_micro_per_token,
            output_micro_per_token: self.output_micro_per_token,
            timeout: Duration::from_secs(15),
        }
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
        if self.stop.load(Ordering::SeqCst)
            || self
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
        )?;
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
impl Receiver for Transport {
    fn authorize(&mut self, _: &str) -> Result<()> {
        self.boundary.lock().map_err(|_| "gateway lock")?.check()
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
/// Reads only committed ordinary records, never settled trace receipts. Only the
/// exact absent next record is idle; any other refusal terminates this worker.
fn read_record(
    session: &Session,
    handle: &tokio::runtime::Handle,
    s: &Settings,
    step: u64,
) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    let mut offset = 0u64;
    loop {
        let request = json!({"method":"manage.read","target":s.origin.coglet,"correlation_id":hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]),
            "timeout_ms":3000,"context":{"actor":s.actor},"params":{"path":format!("@step/{step}"),"offset":offset,"limit":65536}});
        let reply = handle
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), session.request(request)).await
            })
            .map_err(|_| "gateway read deadline")?
            .map_err(|_| "gateway read unavailable")?;
        if offset == 0 && reply["type"] == "error" && reply["error"]["code"] == "not_found" {
            return Ok(None);
        }
        if reply["type"] != "reply" {
            return Err("gateway record read refused".into());
        }
        let result = &reply["result"];
        let text = result["text"].as_str().ok_or("gateway record text")?;
        let next = result["next_offset"]
            .as_u64()
            .ok_or("gateway record offset")?;
        let eof = result["eof"].as_bool().ok_or("gateway record eof")?;
        if next
            != offset
                .checked_add(text.len() as u64)
                .ok_or("record overflow")?
            || (!eof && text.is_empty())
            || bytes.len() + text.len() > 16_777_216
        {
            return Err("gateway invalid record page".into());
        }
        bytes.extend_from_slice(text.as_bytes());
        if eof {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| "gateway invalid record JSON".into());
        }
        offset = next;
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
    coglet_runtime::ContractProfile::Surface01.validate("step-record", record)?;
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
    let boundary = Arc::new(std::sync::Mutex::new(Boundary {
        settings: s.clone(),
        service,
        session: session.clone(),
        token,
        stop: stop.clone(),
        instance: None,
    }));
    boundary.lock().map_err(|_| "gateway lock")?.check()?;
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
        json!({"coglet":s.origin.coglet,"operations":["llm.complete"]}),
        Arc::new(now),
    )?;
    let secrets = AwsSecretStore::new(
        BTreeMap::from([(s.secret_name.clone(), s.aws_secret_id.clone())]),
        Duration::from_secs(5),
    )?;
    let mut pool = authority.pool(s.http(), secrets, s.provider.clone())?;
    if s.ceiling < pool.required_ceiling() {
        return Err("gateway ceiling below configured pricing".into());
    }
    let mut gateway = Gateway::open(
        root.join("llm-gateway.db"),
        BTreeMap::from([(
            s.route.clone(),
            Route {
                provider: s.provider.clone(),
                ceiling: s.ceiling,
            },
        )]),
    )?;
    gateway.set_budget(&s.origin.coglet, s.budget)?;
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
    // Cursor is volatile only: restart revalidates the complete chain and rebinds
    // idempotently. bind_step FULL commit precedes advancement, including pump.
    let mut step = 0u64;
    let mut previous = Value::Null;
    while !stop.load(Ordering::SeqCst) {
        boundary.lock().map_err(|_| "gateway lock")?.check()?;
        authority.authorize(&s.origin.coglet)?;
        if let Some(record) = read_record(&session, &handle, &s, step)? {
            validate_record(&s, &record, step, &previous)?;
            gateway.bind_step(
                &StepTarget {
                    coglet: &s.origin.coglet,
                    router: &s.actor,
                    target: &s.device,
                    trace: &s.origin.trace_id,
                    step,
                    seq_floor: 0,
                },
                &record,
                &mut receiver,
            )?;
            previous = record["record_hash"].clone();
            step = step.checked_add(1).ok_or("gateway step overflow")?;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_origin_committed_record_chain_and_tamper_controls() {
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
        let pin = GatewayOriginPin::from_setup(
            &setup,
            setup["inputs"]["trace_id"].as_str().unwrap().into(),
        )
        .unwrap();
        let s: Settings = serde_json::from_value(json!({
            "device":iroh::SecretKey::generate().public().to_string(),"actor":format!("hub:{}","1".repeat(64)),"origin":pin,
            "authority_file":"/synthetic/authority.db","readiness_socket":"/synthetic/ready.sock","runtime_uid":1000,
            "grant_generation":1,"delegation_generation":1,"budget":100,"route":"fixture","provider":"pool",
            "endpoint":"http://127.0.0.1:1/v1/chat/completions","model":"fixture","secret_name":"fixture","aws_secret_id":"synthetic",
            "ceiling":10,"max_output_tokens":1,"max_prompt_bytes":1,"input_micro_per_token":1,"output_micro_per_token":1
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
