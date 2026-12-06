//! Language-neutral installed-state `manage.patch` CAS/recovery frames through
//! either real router listener into the actual DeviceHandler (the SAME handler
//! behind Kernel and MockHub via the shared router2_backend.rs).
//!
//! Honest scope: the raw accepted-connection seam deliberately bypasses the
//! Kernel's sender policy (trusted-local transport access). Staging and install
//! are fixture frames signed by Python/OpenSSL, sent raw; the ABI/provenance tree
//! is synthetic (installed CAS only, not a qualified build or native Wasm run).
//! "Reopen" retires the original handler/Authority/WAL custody and reopens the
//! same files on the same encrypted link: not daemon death or process restart.
//! No reply is synthesized and no expected value is derived from a wire reply.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin, digest};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[path = "support/router2_installed_oracle.rs"]
mod oracle;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &[
    "installed-identical-retry",
    "installed-successor-catch-up",
    "installed-equal-generation-conflict",
    "installed-older-generation-conflict",
    "original-actor-ticket-receipt-reopen",
];

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    if !CASES.contains(&case.as_str()) {
        return Err("unsupported installed fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let global: Value = serde_json::from_slice(&std::fs::read(
        "crates/coglet-runtime/examples/support/router2-installed-expected.json",
    )?)?;
    let expected = global["cases"][case.as_str()].clone();
    if expected.is_null() || global["now"] != NOW {
        return Err("case has no independent expected state".into());
    }
    let mut root = Arc::new(handler_trace::Custody::new()?);
    let fixture_context = json!({"case":case});
    root.phase("installed:router-setup", &fixture_context)?;
    let router = Backend::start().await?;
    let hub = router.addr().id;
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[5; 32]))
        .bind()
        .await?;
    let device = endpoint.id();
    let key = SecretKey::from_bytes(&[3; 32]);
    let target = format!("coglet:{}", key.public());
    let actor = format!("hub:{hub}");
    // Fixed identities must match the Python/OpenSSL derivations exactly.
    if global["hub"] != hub.to_string()
        || global["target"] != target
        || global["actor"] != actor
        || global["device"] != hex::encode(device.as_bytes())
    {
        return Err("fixed identities drifted from the Python-generated expectations".into());
    }
    let methods = ["manage.patch", "hub.install", "hub.receipt", "hub.status"];
    let mut grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: 7,
        })
        .collect();
    let receipt_authority = checkpoint(&expected, 2)?.and_then(|c| c.get("authority"));
    if let Some(authority) = receipt_authority {
        let second = authority["second_target"].as_str().ok_or("second target")?;
        let extra: Vec<_> = grants
            .iter()
            .cloned()
            .map(|mut grant| {
                grant.target = Some(second.into());
                grant
            })
            .collect();
        grants.extend(extra);
    }
    // Python/OpenSSL-signed delegation; Rust never signs an expected input.
    let delegation = global["delegation"].clone();
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = router
        .kernel()
        .invite(device, Duration::from_secs(60), grants.clone())
        .await?;
    router
        .kernel()
        .register(coglet_hub::Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 7,
            delegation: delegation.clone(),
            events: vec![],
            actions: vec![],
        })
        .await?;
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path)?;
    authority.open_window(Duration::from_secs(60))?;
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&invite_hub))?;
    if let Some(provisioning) = receipt_authority {
        for row in provisioning["scopes"].as_array().ok_or("scopes")? {
            authority.provision_scope(
                hub,
                &Scope {
                    actor: row["actor"].as_str().ok_or("actor")?.into(),
                    ticket: row["ticket"]
                        .as_str()
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned),
                },
                &Grant {
                    method: row["method"].as_str().ok_or("method")?.into(),
                    target: Some(row["target"].as_str().ok_or("target")?.into()),
                    expires: row["expires"].as_str().ok_or("expires")?.parse()?,
                    generation: 7,
                },
            )?;
        }
        authority.accept_delegation(
            hub,
            device,
            provisioning["second_target"]
                .as_str()
                .ok_or("second target")?,
            &provisioning["second_delegation"],
            || Some(NOW),
        )?;
    } else {
        for grant in &grants {
            authority.provision_scope(
                hub,
                &Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                grant,
            )?;
        }
    }
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    let mut config = DeviceConfig {
        hub,
        device,
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            target.clone(),
            TargetPin {
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
                manage: Default::default(),
                trace_archive: None,
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    if let Some(provisioning) = receipt_authority {
        let second = provisioning["second_target"]
            .as_str()
            .ok_or("second target")?;
        config
            .targets
            .insert(second.into(), config.targets[&target].clone());
    }
    drop(authority);
    let clock = Arc::new(AtomicU64::new(NOW));
    let new_handler = || -> Result<Arc<DeviceHandler>, Error> {
        let clock = clock.clone();
        Ok(Arc::new(DeviceHandler::new(
            config.clone(),
            Authority::open(&authority_path)?,
            root.path().join("unused-git-validator"),
            Arc::new(move || Some(clock.load(Ordering::SeqCst))),
        )?))
    };
    let mut handler = new_handler()?;
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let observed = |handler: Arc<DeviceHandler>| {
        Arc::new(handler_trace::Observed {
            inner: handler,
            trace: root.trace.clone(),
        })
    };
    let mut serving = tokio::spawn(device_session.clone().serve(observed(handler.clone())));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let reopen_after: Vec<u64> = serde_json::from_value(expected["reopen_after"].clone())?;
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut active: Option<(iroh::endpoint::SendStream, iroh::endpoint::RecvStream, bool)> = None;
    let mut completed = 0u64;
    let mut reopened = 0usize;
    let mut request = fixture_context;
    let mut receipt_wal_before = None;
    for step in steps {
        if step.get("send").is_some() {
            root.phase("installed:stdin-read", &request)?;
            let frame = wire::read_frame(&mut input).await?;
            if frame.get("method").is_some() {
                request = frame.clone();
                receipt_wal_before =
                    if receipt_authority.is_some() && frame["method"] == "hub.receipt" {
                        Some(std::fs::read(&wal)?)
                    } else {
                        None
                    };
                root.phase("installed:open-stream", &request)?;
                if active.is_some() {
                    return Err("fixture opened overlapping operation".into());
                }
                let (send, recv) = connection.open_bi().await?;
                active = Some((send, recv, false));
            }
            let (send, _, finished) = active.as_mut().ok_or("frame without request")?;
            // No client-side method/offset/signature validation: the receiving
            // runtime must itself accept or refuse what the neutral bytes say.
            root.phase("installed:send-frame", &request)?;
            wire::write_frame(send, &frame).await?;
            if frame["type"] == "end"
                || (frame.get("method").is_some() && frame["method"] != "manage.patch")
            {
                send.finish()?;
                *finished = true;
            }
        } else if step.get("match").is_some() {
            root.phase("installed:reply-read", &request)?;
            let (send, recv, finished) = active.as_mut().ok_or("read without request")?;
            let reply = root
                .observe_serving(
                    &wal,
                    "installed:reply-read",
                    &request,
                    &mut serving,
                    async {
                        Ok(
                            tokio::time::timeout(Duration::from_secs(10), wire::read_frame(recv))
                                .await??,
                        )
                    },
                )
                .await?;
            let terminal = matches!(reply["type"].as_str(), Some("reply" | "error"));
            if terminal {
                if !*finished {
                    send.finish()?;
                }
                let eof =
                    tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
                if eof.is_some() {
                    return Err("unexpected trailing receiver bytes".into());
                }
                active.take();
                completed += 1;
                if let Some(before) = receipt_wal_before.take()
                    && std::fs::read(&wal)? != before
                {
                    return Err("read-only receipt lookup changed original WAL".into());
                }
                if let Some(checkpoint) = checkpoint(&expected, completed)? {
                    root.phase("installed:checkpoint-oracle", &request)?;
                    observe(&authority_path, &wal, checkpoint, &global)?;
                    root.phase("installed:checkpoint-oracle:completed", &request)?;
                }
                if let Some(want) = step["match"].get("result") {
                    oracle::check_reply(
                        &reply,
                        &json!({"type":"reply","correlation_id":step["match"]["correlation_id"],"result":want}),
                    )?;
                } else if step["match"].get("error").is_some() {
                    oracle::check_reply(&reply, &step["match"])?;
                }
                if reopen_after.contains(&completed) {
                    // Retire original handler/Authority/WAL custody, reopen same files.
                    root.phase("installed:reopen-read-original-wal", &request)?;
                    let before = std::fs::read(&wal)?;
                    root.phase("installed:reopen-retire-serving", &request)?;
                    retire(&mut serving).await?;
                    root.phase("installed:reopen-drain-callbacks", &request)?;
                    if !root.trace.drain().await {
                        return Err("installed callbacks did not retire before reopen".into());
                    }
                    root.phase("installed:reopen-drop-handler", &request)?;
                    drop(handler);
                    root.phase("installed:reopen-new-handler", &request)?;
                    handler = new_handler()?;
                    // Recovery may append an equivalent durable snapshot; observe
                    // BOTH original strict WAL and independently expected state.
                    if let Some(checkpoint) = checkpoint(&expected, completed)? {
                        root.phase("installed:reopen-oracle", &request)?;
                        oracle::verify(&authority_path, &wal, checkpoint, &global, None)?;
                        oracle::verify_wal(&before, checkpoint, &global)?;
                    }
                    serving = tokio::spawn(device_session.clone().serve(observed(handler.clone())));
                    root.phase("installed:reopen:completed", &request)?;
                    reopened += 1;
                }
                // Local provisioning controls are not protocol methods. They
                // run only after the preceding original-state oracle, and the
                // next wire response is checked against the new exact authority.
                if let Some(control) = expected["controls"].get(completed.to_string()) {
                    root.phase("installed:authority-control", control)?;
                    if let Some(now) = control["now"].as_u64() {
                        clock.store(now, Ordering::SeqCst);
                    }
                    if let Some(scope) = control.get("end_ticket") {
                        Authority::open(&authority_path)?.end_ticket(&Scope {
                            actor: scope["actor"].as_str().ok_or("end actor")?.into(),
                            ticket: Some(scope["ticket"].as_str().ok_or("end ticket")?.into()),
                        })?;
                    }
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else {
            return Err("unsupported installed schedule step".into());
        }
    }
    if active.is_some() {
        return Err("unterminated installed operation".into());
    }
    if reopened != reopen_after.len() {
        return Err("fixture/expectation reopen schedule drifted".into());
    }
    root.phase("installed:final-retire-serving", &request)?;
    retire(&mut serving).await?;
    root.phase("installed:final-drain-callbacks", &request)?;
    if !root.trace.drain().await {
        return Err("installed callbacks did not retire before final oracle".into());
    }
    root.phase("installed:final-drop-handler", &request)?;
    drop(handler);
    // Final independent observation: read-only SQL + the ORIGINAL strict WAL.
    root.phase("installed:final-read-original-wal", &request)?;
    let wal_before = std::fs::read(&wal)?;
    let (path, wal2, expected2, global2) = (
        authority_path.clone(),
        wal.clone(),
        expected.clone(),
        global.clone(),
    );
    let controls_root = root.clone();
    let controls_context = request.clone();
    root.phase("installed:oracle-worker-queued", &request)?;
    tokio::task::spawn_blocking(move || {
        controls_root.phase("installed:final-oracle", &controls_context)?;
        oracle::verify(&path, &wal2, &expected2, &global2, Some(&wal_before))?;
        controls_root.phase("installed:final-oracle:completed", &controls_context)?;
        oracle::corruption_controls(
            &path,
            &wal2,
            &expected2,
            &global2,
            controls_root.path(),
            |phase, detail| {
                controls_root
                    .phase(phase, &json!({"request":controls_context,"control":detail}))?;
                Ok(())
            },
        )
    })
    .await??;
    root.phase("installed:quarantine-check", &request)?;
    if std::fs::read_dir(root.path().join("quarantine"))?
        .next()
        .is_some()
    {
        return Err("receiver leaked temporary upload storage".into());
    }
    root.phase("installed:endpoint-close", &request)?;
    endpoint.close().await;
    root.phase("installed:router-close", &request)?;
    router.close().await?;
    root.phase("installed:completed", &request)?;
    Arc::get_mut(&mut root)
        .ok_or("installed diagnostic custody still shared")?
        .success();
    Ok(())
}

fn checkpoint(expected: &Value, completed: u64) -> Result<Option<&Value>, Error> {
    let Some(entry) = expected["checkpoints"].get(completed.to_string()) else {
        return if completed == 1 {
            Ok(None)
        } else {
            Err("missing installed checkpoint".into())
        };
    };
    if let Some(key) = entry.as_str() {
        Ok(Some(
            expected["states"]
                .get(key)
                .filter(|v| v.is_object())
                .ok_or("missing referenced checkpoint state")?,
        ))
    } else {
        if !entry.is_object() {
            return Err("invalid installed checkpoint".into());
        }
        Ok(Some(entry))
    }
}

fn observe(
    path: &std::path::Path,
    wal: &std::path::Path,
    expected: &Value,
    global: &Value,
) -> Result<(), Error> {
    let before = std::fs::read(wal)?;
    oracle::verify(path, wal, expected, global, Some(&before))?;
    if std::fs::read(wal)? != before {
        return Err("observer changed original WAL".into());
    }
    Ok(())
}

async fn retire<T: Send + 'static>(task: &mut tokio::task::JoinHandle<T>) -> Result<(), Error> {
    if task.is_finished() {
        return Err("device serving ended before retirement".into());
    }
    task.abort();
    match task.await {
        Err(error) if error.is_cancelled() => Ok(()),
        _ => Err("device serving failed or completed unexpectedly during retirement".into()),
    }
}

#[cfg(test)]
mod retirement_controls {
    use super::*;
    #[test]
    fn absent_or_invalid_checkpoint_reference_cannot_skip_the_oracle() {
        assert!(checkpoint(&json!({}), 1).unwrap().is_none());
        for bad in [
            json!({}),
            json!({"checkpoints":{"2":"missing"}}),
            json!({"checkpoints":{"2":"ref"},"states":{"ref":null}}),
            json!({"checkpoints":{"2":[]}}),
        ] {
            assert!(checkpoint(&bad, 2).is_err());
        }
        let direct = json!({"checkpoints":{"2":{"original":true}}});
        let referenced = json!({"checkpoints":{"2":"ref"},"states":{"ref":{"original":true}}});
        assert_eq!(
            checkpoint(&direct, 2).unwrap(),
            checkpoint(&referenced, 2).unwrap()
        );
    }
    #[tokio::test]
    async fn intentional_cancellation_is_not_a_swallowed_panic_or_early_return() {
        let mut pending = tokio::spawn(std::future::pending::<()>());
        retire(&mut pending).await.unwrap();
        for panic in [false, true] {
            let mut task = tokio::spawn(async move {
                assert!(!panic, "injected serve panic");
            });
            tokio::time::timeout(Duration::from_secs(1), async {
                while !task.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(retire(&mut task).await.is_err());
        }
    }
}
