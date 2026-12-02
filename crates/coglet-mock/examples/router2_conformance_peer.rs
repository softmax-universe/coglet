//! Shared isolated fixtures for plain Kernel and coglet-mock::hub. No fixture
//! method is installed on the ALPN; every request traverses encrypted Session.
use coglet_hub::{EventGrant, Registration};
use coglet_mock::hub::Result;
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;

#[path = "support/router2_oracle.rs"]
mod oracle;

#[path = "support/router2_backend.rs"]
pub mod backend;
use backend::Backend;

struct UnselectedDevice;
impl OperationHandler for UnselectedDevice {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        _: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async { panic!("pre-enrollment request reached device policy") })
    }
}

fn expected_events(case: &str) -> Option<usize> {
    match case {
        "event-batch-dedup"
        | "event-offset-conflict"
        | "event-source-repeat"
        | "event-empty-probe" => Some(1),
        "event-source-gap" | "event-retry-a-after-b" => Some(2),
        "event-gap"
        | "event-runtime-wake"
        | "event-coglet-forged-event"
        | "event-foreign-coglet" => Some(0),
        _ => None,
    }
}

fn enrollment_supported(case: &str) -> bool {
    matches!(
        case,
        "enroll-reconnect"
            | "health-minimal"
            | "enroll-unsupported-version"
            | "enroll-one-use"
            | "enroll-expired"
            | "enroll-window-closed"
            | "enroll-wrong-node"
            | "start-before-enroll"
    )
}

async fn enroll(session: &Session, token: Option<&str>, id: &str) -> Result<()> {
    let reply = session
        .request(json!({"method":"hub.enroll", "target":null,
        "timeout_ms":2000, "correlation_id":id.repeat(16),
        "params":{"offer":{"versions":["2.0"]},"invite":token}}))
        .await?;
    if reply["type"] != "reply" {
        return Err("fixture enrollment failed".into());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    let expected = expected_events(&case);
    if expected.is_none() && !enrollment_supported(&case) {
        return Err("unsupported isolated router fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let requests = fixture["steps"]
        .as_array()
        .ok_or("bad case")?
        .iter()
        .filter(|step| step.get("send").is_some())
        .count();
    // Independent expected admitted request indices, not inferred from replies.
    // Each frozen admitted batch here contains one event; the empty probe and
    // rejected/retried batches must not add either payloads or admission audits.
    let admitted: Vec<usize> = match case.as_str() {
        "event-empty-probe" => vec![1],
        "event-source-gap" | "event-retry-a-after-b" => vec![0, 1],
        _ if expected == Some(1) => vec![0],
        _ => vec![],
    };
    let sends: Vec<_> = fixture["steps"]
        .as_array()
        .ok_or("bad steps")?
        .iter()
        .filter_map(|step| step.get("send"))
        .collect();
    let expected_payloads: Vec<Value> = admitted
        .iter()
        .flat_map(|index| {
            sends[*index]["params"]["events"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned()
        })
        .collect();
    let router = Backend::start().await?;
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[3; 32]))
        .bind()
        .await?;
    let mut target = None;
    let mut grants = vec![Grant {
        method: "hub.health".into(),
        target: None,
        expires: u64::MAX,
        generation: 0,
    }];
    if expected.is_some() {
        let signatures: Value =
            serde_json::from_slice(&std::fs::read("spec/fixtures/hub/signatures.json")?)?;
        let mut delegation = signatures[0].clone();
        delegation
            .as_object_mut()
            .ok_or("bad delegation")?
            .remove("preimage_hex");
        let coglet = delegation["statement"]["coglet"]
            .as_str()
            .ok_or("bad target")?
            .to_owned();
        grants.push(Grant {
            method: "hub.events".into(),
            target: Some(coglet.clone()),
            expires: 4102444800,
            generation: 0,
        });
        router
            .kernel()
            .register(Registration {
                coglet: coglet.clone(),
                device: device.id().to_string(),
                grant_generation: 0,
                delegation,
                events: vec![EventGrant {
                    source: format!("surface:{}", device.id()),
                    kind: "test.event".into(),
                }],
                actions: vec![],
            })
            .await?;
        target = Some(coglet);
    }
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let peer = if case == "enroll-wrong-node" {
        SecretKey::from_bytes(&[4; 32]).public()
    } else {
        device.id()
    };
    let token = "11".repeat(32);
    let ttl = if case == "enroll-expired" {
        Duration::from_millis(1)
    } else {
        Duration::from_secs(60)
    };
    router
        .kernel()
        .test_invite(peer, token.clone(), ttl, grants.clone())
        .await?;
    if case == "enroll-expired" {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    if case == "enroll-window-closed" {
        router.kernel().test_close_window().await?;
    }
    if matches!(case.as_str(), "enroll-reconnect" | "health-minimal") {
        let conn = device.connect(router.addr(), ALPN).await?;
        let session = Session::new(conn.clone(), device.id(), Role::Device)?;
        enroll(&session, Some(&token), "ff").await?;
        conn.close(0u32.into(), b"fixture reconnect");
        conn.closed().await;
    }
    let mut session = Session::new(
        device.connect(router.addr(), ALPN).await?,
        device.id(),
        Role::Device,
    )?;
    let mut reverse = None;
    if case == "start-before-enroll" {
        reverse = Some(tokio::spawn(
            session.clone().serve(Arc::new(UnselectedDevice)),
        ));
        session = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(s) = router.session(device.id()).await {
                    break s;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await?;
    } else if case == "health-minimal" {
        enroll(&session, None, "fe").await?;
    } else if expected.is_some() {
        enroll(&session, Some(&token), "ff").await?;
    }
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    for index in 0..requests {
        let request = wire::read_frame(&mut input).await?;
        let reply = session.request(request).await?;
        if index + 1 == requests {
            let path = router.state_path().join("kernel.db");
            let peer = device.id();
            let enrolled = expected.is_some()
                || matches!(
                    case.as_str(),
                    "enroll-reconnect" | "health-minimal" | "enroll-one-use"
                );
            let invited_peer = if case == "enroll-wrong-node" {
                SecretKey::from_bytes(&[4; 32]).public()
            } else {
                peer
            };
            let grants = grants.clone();
            let health = (case == "health-minimal").then(|| sends[0]["params"].clone());
            tokio::task::spawn_blocking(move || {
                oracle::enrollment(
                    &path,
                    &peer.to_string(),
                    &invited_peer.to_string(),
                    enrolled,
                    &grants,
                )?;
                oracle::health(&path, &peer.to_string(), health.as_ref())
            })
            .await??;
        }
        if index + 1 == requests
            && let Some(count) = expected
        {
            // Reopen independently: reply matches cannot establish once-only
            // relay admission or the absence of effects from rejected batches.
            let path = router.state_path().join("kernel.db");
            let target = target.clone().ok_or("missing event target")?;
            let payloads = expected_payloads.clone();
            let expected_audits: Vec<Value> = admitted
                .iter()
                .map(|index| {
                    let params = &sends[*index]["params"];
                    let offset = params["offset"].as_u64().unwrap();
                    json!({"method":"hub.events", "peer":device.id().to_string(),
                       "target":target,"offset":offset,
                       "next_offset":offset + params["events"].as_array().unwrap().len() as u64,
                       "outcome":"admitted"})
                })
                .collect();
            if payloads.len() != count {
                return Err(
                    "fixture event count disagrees with independent admission inventory".into(),
                );
            }
            let expected_batches: Vec<Value> = admitted
                .iter()
                .map(|index| sends[*index]["params"].clone())
                .collect();
            let peer = device.id().to_string();
            tokio::task::spawn_blocking(move || {
                oracle::events(&path, &target, &payloads, &expected_audits)?;
                oracle::admission(&path, &peer, &target, &expected_batches)
            })
            .await??;
        }
        wire::write_frame(&mut output, &reply).await?;
        output.flush().await?;
    }
    device.close().await;
    if let Some(task) = reverse {
        let _ = task.await?;
    }
    router.close().await?;
    Ok(())
}
