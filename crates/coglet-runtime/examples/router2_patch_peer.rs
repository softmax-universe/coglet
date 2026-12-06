//! Language-neutral raw patch frames, through either real router listener into
//! DeviceHandler. No mock success replies, client validation or guest execution.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[path = "support/router2_patch_oracle.rs"]
mod oracle;
#[path = "../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    if !matches!(
        case.as_str(),
        "patch-staging-retry"
            | "patch-hash-mismatch"
            | "patch-invalid-signature"
            | "patch-coglet-signer"
            | "patch-foreign-signer"
            | "patch-offset-gap"
            | "receipt-original-scope"
            | "receipt-unknown"
            | "receipt-cross-actor"
    ) {
        return Err("unsupported patch fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let root = tempfile::tempdir()?;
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
    let methods = ["manage.patch", "hub.receipt", "hub.status"];
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: 7,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),"coglet":target,"generation":9,"expires":NOW+1000,"methods":methods});
    let signature = hex::encode(
        key.sign(&signing::preimage("delegation", &statement)?)
            .to_bytes(),
    );
    let delegation =
        json!({"statement":statement,"signer":key.public().to_string(),"signature":signature});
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
    let authority = Authority::open(root.path().join("authority.db"))?;
    authority.open_window(Duration::from_secs(60))?;
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), grants.clone())?;
    authority.enroll(hub, Some(&invite_hub))?;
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
    if case == "receipt-cross-actor" {
        // Both receipt and original-method authority are present for this actor.
        // A foreign-ID refusal must not be a withheld-grant side effect.
        for grant in &grants {
            authority.provision_scope(
                hub,
                &Scope {
                    actor: target.clone(),
                    ticket: None,
                },
                grant,
            )?;
        }
    }
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    let handler = Arc::new(DeviceHandler::new(
        DeviceConfig {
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
        },
        authority,
        root.path().join("unused-git-validator"),
        Arc::new(|| Some(NOW)),
    )?);
    let device_session = Session::new(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
    )?;
    let serving = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut active: Option<(iroh::endpoint::SendStream, iroh::endpoint::RecvStream, bool)> = None;
    let signer_control = matches!(
        case.as_str(),
        "patch-coglet-signer" | "patch-foreign-signer"
    );
    let mut baseline = None;
    for (index, step) in steps.iter().enumerate() {
        if step.get("send").is_some() {
            let frame = wire::read_frame(&mut input).await?;
            if frame.get("method").is_some() {
                if active.is_some() {
                    return Err("fixture opened overlapping operation".into());
                }
                let (send, recv) = connection.open_bi().await?;
                active = Some((send, recv, false));
            }
            let (send, _, finished) = active.as_mut().ok_or("frame without request")?;
            // No method/offset/signature validation here. The receiving runtime
            // must observe malformed frames and produce its own refusal.
            wire::write_frame(send, &frame).await?;
            if frame["type"] == "end"
                || (frame.get("method").is_some() && frame["method"] != "manage.patch")
            {
                send.finish()?;
                *finished = true;
            }
        } else if step.get("match").is_some() {
            let (send, recv, finished) = active.as_mut().ok_or("read without request")?;
            let reply =
                tokio::time::timeout(Duration::from_secs(5), wire::read_frame(recv)).await??;
            if matches!(reply["type"].as_str(), Some("reply" | "error")) {
                if !*finished {
                    send.finish()?;
                }
                let eof =
                    tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
                if eof.is_some() {
                    return Err("unexpected trailing receiver bytes".into());
                }
                active.take();
            }
            if signer_control && matches!(reply["type"].as_str(), Some("reply" | "error")) {
                let authority_db = root.path().join("authority.db");
                let router_db = router.state_path().join("kernel.db");
                let current = tokio::task::spawn_blocking(move || -> Result<_, Error> {
                    Ok((
                        sql_snapshot::dump(&authority_db)?,
                        sql_snapshot::dump(&router_db)?,
                    ))
                })
                .await??;
                if let Some((ref a, ref r)) = baseline {
                    sql_snapshot::identical(a, &current.0)?;
                    sql_snapshot::identical(r, &current.1)?;
                } else {
                    baseline = Some(current);
                }
                oracle::no_uploads(&root.path().join("quarantine"))?;
                if reply["type"] == "error"
                    && reply
                        != json!({"type":"error", "correlation_id":reply["correlation_id"],
                    "error":{"code":"unauthenticated","message":"unauthenticated","retryable":false}})
                {
                    return Err(format!("noncanonical signer refusal: {reply}").into());
                }
            }
            if index + 1 == steps.len() {
                observe(root.path(), &handler, &target, &case).await?;
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("expect_close").is_some() {
            let (_, recv, _) = active.as_mut().ok_or("reset without request")?;
            let result =
                tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0; 4])).await?;
            require_malformed_reset(result)?;
            active.take();
            if index + 1 != steps.len() {
                return Err("closure must be the final fixture step".into());
            }
            observe(root.path(), &handler, &target, &case).await?;
        } else {
            return Err("unsupported patch schedule step".into());
        }
    }
    if active.is_some() {
        return Err("unterminated patch operation".into());
    }
    endpoint.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), serving).await??;
    router.close().await?;
    Ok(())
}

async fn observe(
    root: &std::path::Path,
    handler: &DeviceHandler,
    target: &str,
    case: &str,
) -> Result<(), Error> {
    oracle::no_uploads(&root.join("quarantine"))?;
    let path = root.join("authority.db");
    let expected: Value = serde_json::from_slice(&std::fs::read(format!(
        "crates/coglet-runtime/examples/support/router2-patch-inputs/{case}.json"
    ))?)?;
    tokio::task::spawn_blocking(move || oracle::verify(&path, &expected)).await??;
    if handler.share_service(target).is_some()
        || (root.join("wal").is_dir() && root.join("wal").read_dir()?.next().is_some())
    {
        return Err("preinstall patch created live runtime state".into());
    }
    Ok(())
}

fn require_malformed_reset(
    result: Result<Option<usize>, iroh::endpoint::ReadError>,
) -> Result<(), Error> {
    if matches!(result, Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner() == 1) {
        Ok(())
    } else {
        Err(format!("malformed patch must reset exactly code 1 with no trailing credit/disclosure: {result:?}").into())
    }
}

#[cfg(test)]
mod reset_controls {
    use super::*;
    #[test]
    fn only_actual_code_one_reset_without_preceding_bytes_qualifies() {
        require_malformed_reset(Err(iroh::endpoint::ReadError::Reset(1u32.into()))).unwrap();
        for code in [0u32, 2, 100] {
            assert!(
                require_malformed_reset(Err(iroh::endpoint::ReadError::Reset(code.into())))
                    .is_err()
            );
        }
        assert!(require_malformed_reset(Ok(None)).is_err());
        assert!(require_malformed_reset(Ok(Some(1))).is_err());
    }
}
