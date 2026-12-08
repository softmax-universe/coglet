//! Offline operator entry: uses supported Store/native APIs, never SQL surgery.
use super::*;
use coglet_runtime::{AdapterConfig, DeviceConfig, DeviceHandler, ProducerProfile, TargetPin};
use serde_json::Value;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recovery {
    router_config: PathBuf,
    request: String,
    operator: WitnessPin,
    reason: String,
}
// Same closed router configuration; execution-only fields are parsed, never
// activated. The initial offline recovery profile deliberately refuses plural
// adapters; it cannot silently replace their effective grants with global ones.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeConfig {
    hub: String,
    device: String,
    wal_root: PathBuf,
    quarantine: PathBuf,
    catalog: Value,
    grants: Value,
    authority_path: PathBuf,
    validator_path: PathBuf,
    identity_path: PathBuf,
    hub_addr: std::net::SocketAddr,
    #[serde(default)]
    invite: Option<String>,
    targets: BTreeMap<String, TargetPin>,
    #[serde(default)]
    kill_switch: Option<PathBuf>,
    #[serde(default)]
    adapter: Option<AdapterConfig>,
    #[serde(default)]
    adapters: Vec<AdapterConfig>,
    #[serde(default)]
    profile: Option<ProducerProfile>,
    #[serde(default)]
    readiness: Option<coglet_runtime::ReadinessProfile>,
    #[serde(default)]
    work_barrier: Option<coglet_runtime::WorkBarrierProfile>,
}
pub(super) async fn run(
    root: &Path,
    key: &SecretKey,
    uid: u32,
    r: Recovery,
) -> Result<Value, Box<dyn std::error::Error>> {
    let c: RuntimeConfig = read_private_json(&r.router_config, uid)?;
    if c.hub != key.public().to_string() || !c.adapters.is_empty() {
        return Err("foreign router or unsupported plural recovery profile".into());
    }
    // Parse but never enroll/connect/bind/reset or activate an execution field.
    let _execution_only = (
        c.identity_path,
        c.hub_addr,
        c.invite,
        c.readiness,
        c.work_barrier,
    );
    let handler = DeviceHandler::new_for_work_recovery(
        DeviceConfig {
            hub: c.hub.parse()?,
            device: c.device.parse()?,
            wal_root: c.wal_root,
            quarantine: c.quarantine,
            catalog: c.catalog,
            grants: c.grants,
            kill_switch: c.kill_switch,
            targets: c.targets,
            adapter: c.adapter,
            profile: c.profile,
        },
        Authority::open(c.authority_path)?,
        c.validator_path,
        Arc::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs())
        }),
    )?;
    let pin = r.operator;
    let operator = Witness {
        hub: pin.hub.parse()?,
        device: pin.device.parse()?,
        target: pin.target.clone(),
        scope: Scope {
            actor: pin.actor,
            ticket: pin.ticket,
        },
        grant: Grant {
            method: pin.method,
            target: Some(pin.target.clone()),
            generation: pin.generation,
            expires: pin.expires,
        },
        delegation_generation: pin.delegation_generation,
    };
    let admission = handler.admit_original_work_retirement(&pin.target).await?;
    let mut store = Store::open(root.join("kernel.db"))?;
    Ok(store.work_router_retire_unknown(
        &r.request,
        &operator,
        &r.reason,
        &handler,
        &admission,
        || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs())
        },
    )?)
}
