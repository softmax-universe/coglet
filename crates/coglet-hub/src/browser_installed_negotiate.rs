//! Runtime clock sampling, catalog capabilities and epoch negotiation for the
//! finite installed WorkRouter owner (split from `browser_installed_router`).
use crate::work_router::{AdapterEpoch, AdapterNow, WitnessPin, WorkClock, WorkRole};
use crate::{Error, Result, Store, memory_boundary::Witness};
use coglet_runtime::RuntimeService;
use coglet_runtime::browser_work::BrowserRouterSession;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

const CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v2.json");
pub(super) const LEASE_US: u64 = 30_000_000;

pub(super) fn sample(runtime: &RuntimeService) -> Result<AdapterNow> {
    let logical = runtime
        .supervised_clock_mapping()
        .map_err(|_| Error::Unavailable)?
        .0;
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::DeadlineExceeded)?
        .as_secs();
    Ok(AdapterNow {
        adapter_us: Some(logical),
        work: WorkClock {
            unix_s: Some(unix),
            logical_us: Some(logical),
        },
    })
}
pub(super) fn logical_time(runtime: &RuntimeService) -> Result<u64> {
    sample(runtime)?
        .work
        .logical_us
        .ok_or(Error::DeadlineExceeded)
}
pub(super) fn now(session: &BrowserRouterSession) -> Result<AdapterNow> {
    let service = session.service();
    let runtime = service.lock().map_err(|_| Error::Unavailable)?;
    sample(&runtime)
}
pub(super) fn send(session: &mut BrowserRouterSession, message: Value) -> Result<()> {
    session.send(&message).map_err(|_| Error::Unavailable)
}

pub(super) fn capabilities() -> Result<Vec<Value>> {
    if hex::encode(Sha256::digest(CATALOG)) != coglet_types_current::browser_work::INTENT_PIN {
        return Err(Error::Unavailable);
    }
    let catalog: Value = serde_json::from_slice(CATALOG)?;
    let mut entries = Vec::new();
    for (name, resources) in catalog["entries"].as_object().ok_or(Error::Invalid)? {
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],
            "exclusive":resources,"schemas":{}});
        for (operation, spec) in catalog["operations"].as_object().ok_or(Error::Invalid)? {
            if spec["entry"] != *name {
                continue;
            }
            let direction = if spec["direction"] == "event" {
                "events"
            } else {
                "actions"
            };
            entry[direction]
                .as_array_mut()
                .ok_or(Error::Invalid)?
                .push(json!(operation));
            entry["schemas"][operation] = spec["input"].clone();
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// Burn the Store epoch BEFORE any negotiation/grant. Failed negotiation cannot
/// reuse it. Correlations are metadata derived from that durable unique epoch.
pub(super) fn negotiate(
    store: &mut Store,
    session: &mut BrowserRouterSession,
    witness: &Witness,
    role: WorkRole,
) -> Result<()> {
    let surface = session.session().surface().to_owned();
    let previous = store
        .work_adapter_surface_state(&surface)?
        .map_or(0, |(e, _)| e);
    let epoch = previous
        .max(session.session().grant_epoch())
        .checked_add(1)
        .ok_or(Error::Full)?;
    let start = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
    let expires = start.checked_add(LEASE_US).ok_or(Error::DeadlineExceeded)?;
    store.work_adapter_pin_epoch(&AdapterEpoch {
        surface: surface.clone(),
        role,
        coglet: witness.target.clone(),
        grant_epoch: epoch,
        expires_us: expires,
        witness: WitnessPin::of(witness),
    })?;
    negotiate_at(session, witness, role, epoch, start, expires)
}
pub(super) fn negotiate_at(
    session: &mut BrowserRouterSession,
    witness: &Witness,
    role: WorkRole,
    epoch: u64,
    start: u64,
    expires: u64,
) -> Result<()> {
    let surface = session.session().surface().to_owned();
    let corr = |part: &str| {
        hex::encode(
            &Sha256::digest(format!("coglet/installed-work/{surface}/{epoch}/{part}").as_bytes())
                [..16],
        )
    };
    send(
        session,
        json!({"type":"hello","body":{"surface":surface,
        "offer":{"versions":["0.2","0.1"]},"clock":start,"correlation_id":corr("hello")}}),
    )?;
    let clock = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
    send(
        session,
        json!({"type":"capabilities","body":{"revision":1,
        "clock":clock,"entries":capabilities()?,"correlation_id":corr("catalog")}}),
    )?;
    let operations = match role {
        WorkRole::Origin => vec!["intent.report", "intent.request", "intent.cancel"],
        WorkRole::Executor => vec!["intent.assign", "intent.complete"],
    };
    send(
        session,
        json!({"type":"grants","body":{"epoch":epoch,"entries":[{
        "coglet":witness.target,"operations":operations,"resources":[],"expires":expires}],
        "correlation_id":corr("grants")}}),
    )?;
    if session.session().is_closed() || session.session().grant_epoch() != epoch {
        return Err(Error::Denied);
    }
    Ok(())
}
