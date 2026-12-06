//! Language-neutral current-2.0 manage.read / manage.write / hub.status frames
//! through either real router listener into the actual DeviceHandler. Trusted-local
//! signed staging/install and the synthetic Engine state producer are prerequisites
//! only: not git-push-activate, native guest execution or daemon restart. No reply
//! is synthesized; independently reopened WAL state is checked after every case.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, Role, Session},
    wire,
};
use coglet_runtime::{
    DeviceConfig, DeviceHandler, Engine, EngineReport, ManageLimits, StepHost, TargetPin, digest,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
#[allow(dead_code)]
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[path = "support/router2_manage_oracle.rs"]
mod oracle;
#[path = "support/router2_sender.rs"]
mod sender;
#[path = "support/router2_sender_oracle.rs"]
mod sender_oracle;
#[path = "../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;
use backend::Backend;
type Error = Box<dyn std::error::Error + Send + Sync>;
const NOW: u64 = 1_800_000_000;
const CASES: &[&str] = &[
    "sender-ticketed-write-receipt",
    "sender-ticketed-inbox-receipt",
    "sender-write-receipt-retry",
    "sender-inbox-receipt-retry",
    "manage-read-scoped-allowed",
    "manage-read-actor-isolation",
    "manage-read-ended-ticket",
    "manage-read-missing-ticket",
    "manage-read-expired-scope",
    "manage-read-stale-generation-scope",
    "manage-read-revoked-grant",
    "manage-read-revoked-delegation",
    "manage-read-grant-is-not-write",
    "manage-write-stale-snapshot",
    "manage-status-scoped-allowed",
    "manage-status-actor-isolation",
    "manage-status-ended-ticket",
    "manage-status-missing-ticket",
    "manage-write-applied-retry",
    "manage-write-path-limits",
    "manage-write-wal-reopen",
    "manage-write-inbox-protected",
    "manage-write-traversal",
    "manage-inbox-durable-dedup",
    "manage-inbox-conflicting-id",
    "manage-step-requires-pause",
];
const TICKET_66: &str = "66666666666666666666666666666666";
const TICKET_77: &str = "77777777777777777777777777777777";
const TICKET_88: &str = "88888888888888888888888888888888";
const TICKET_AA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TICKET_BB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const METHODS: [&str; 9] = [
    "manage.patch",
    "hub.install",
    "hub.receipt",
    "hub.status",
    "manage.read",
    "manage.write",
    "hub.inbox",
    "manage.pause",
    "manage.step",
];

/// Synthetic state producer through the real committed WAL boundary.
struct StateScript(Vec<(String, Vec<u8>)>);
impl Engine for StateScript {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
        for (path, bytes) in &self.0 {
            host.guest_write(path, bytes)?;
        }
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

fn grant_for(
    authority: &Authority,
    hub: iroh::EndpointId,
    grants: &[Grant],
    methods: &[&str],
    actor: &str,
    ticket: Option<&str>,
) -> Result<(), Error> {
    let scope = Scope {
        actor: actor.into(),
        ticket: ticket.map(str::to_owned),
    };
    for grant in grants
        .iter()
        .filter(|g| methods.contains(&g.method.as_str()))
    {
        authority.provision_scope(hub, &scope, grant)?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    let sender_mode = case.starts_with("sender-");
    let ticketed = case.starts_with("sender-ticketed-");
    let refusal = case.starts_with("runtime-alias-") || case.starts_with("runtime-removed-");
    let authority_control = case.starts_with("authority-");
    let lifetime_control = matches!(
        case.as_str(),
        "manage-read-expired-scope"
            | "manage-read-stale-generation-scope"
            | "manage-read-revoked-grant"
            | "manage-read-revoked-delegation"
    );
    let observe_only = refusal || authority_control || lifetime_control;
    if !CASES.contains(&case.as_str()) && !refusal && !authority_control {
        return Err("unsupported manage fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("missing steps")?;
    let expected: Value = serde_json::from_slice(&std::fs::read(
        "crates/coglet-runtime/examples/support/router2-manage-expected.json",
    )?)?;
    let case_expected = expected["cases"][case.as_str()].clone();
    if case_expected.is_null() {
        return Err("case has no independent expected state".into());
    }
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
    if target != expected["target"] || format!("hub:{hub}") != expected["actor"] {
        return Err("fixed identities drifted from the Python-generated expectations".into());
    }
    let actor = format!("hub:{hub}");
    let foreign = format!("hub:{}", SecretKey::from_bytes(&[4; 32]).public());
    if foreign != expected["foreign_actor"] {
        return Err("foreign actor drifted".into());
    }
    let methods: Vec<_> = METHODS
        .iter()
        .copied()
        .chain(sender_mode.then_some("hub.cancel"))
        .collect();
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 1000,
            generation: 7,
        })
        .collect();
    let delegated_methods: Vec<_> = methods
        .iter()
        .copied()
        .filter(|m| case != "authority-delegation-missing-method" || *m != "manage.read")
        .collect();
    let delegation_expires = if case == "authority-delegation-expired" {
        NOW + 10
    } else {
        NOW + 1000
    };
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),"coglet":target,"generation":9,"expires":delegation_expires,"methods":delegated_methods});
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
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path)?;
    authority.open_window(Duration::from_secs(60))?;
    let mut peer_grants = grants.clone();
    if case == "authority-peer-grant-expired" {
        peer_grants
            .iter_mut()
            .find(|g| g.method == "manage.read")
            .ok_or("read grant")?
            .expires = NOW + 10;
    }
    let invite_hub = authority.issue_invite(hub, Duration::from_secs(60), peer_grants)?;
    authority.enroll(hub, Some(&invite_hub))?;
    // Legitimate router actor: no ticket, every method incl. staging/install.
    grant_for(&authority, hub, &grants, &methods, &actor, None)?;
    // Read/status-only actor: has no manage.write authority.
    grant_for(
        &authority,
        hub,
        &grants,
        &["manage.read", "hub.status"],
        &foreign,
        None,
    )?;
    let observe = ["manage.read", "hub.status"];
    let alias_authority = [
        "manage.read",
        "hub.status",
        "manage.write",
        "manage.pause",
        "manage.step",
    ];
    // Scoped ticket: allowed. Another actor's ticket: provisioned elsewhere.
    grant_for(&authority, hub, &grants, &observe, &target, Some(TICKET_66))?;
    grant_for(
        &authority,
        hub,
        &grants,
        &alias_authority,
        &actor,
        Some(TICKET_77),
    )?;
    // Ended ticket: every alias's canonical grant was really live, then ended.
    grant_for(
        &authority,
        hub,
        &grants,
        &alias_authority,
        &target,
        Some(TICKET_88),
    )?;
    // Setup assertions prevent missing-method grants from masking actor/ticket
    // isolation, including the pre-existing hub.status acceptance cases.
    for (owner, ticket) in [(&actor, TICKET_77), (&target, TICKET_88)] {
        for method in [
            "manage.read",
            "hub.status",
            "manage.write",
            "manage.pause",
            "manage.step",
        ] {
            let grant = grants
                .iter()
                .find(|g| g.method == method)
                .ok_or("missing fixture method grant")?;
            authority.authorize_scope(
                hub,
                &Scope {
                    actor: owner.clone(),
                    ticket: Some(ticket.into()),
                },
                grant,
                Some(NOW),
            )?;
        }
    }
    authority.end_ticket(&Scope {
        actor: target.clone(),
        ticket: Some(TICKET_88.into()),
    })?;
    // Authority-lifetime controls: a scope whose own expiry is exactly NOW and one
    // pinned at a stale generation are genuinely provisioned (peer grants live),
    // then refused by the real intersection at dispatch. No ticket is ended.
    let expired: Vec<Grant> = grants
        .iter()
        .map(|g| Grant {
            expires: NOW,
            ..g.clone()
        })
        .collect();
    grant_for(
        &authority,
        hub,
        &expired,
        &["manage.read"],
        &target,
        Some(TICKET_AA),
    )?;
    let stale: Vec<Grant> = grants
        .iter()
        .map(|g| Grant {
            generation: 6,
            ..g.clone()
        })
        .collect();
    grant_for(
        &authority,
        hub,
        &stale,
        &["manage.read"],
        &target,
        Some(TICKET_BB),
    )?;
    if ticketed {
        let extra: Vec<_> = methods
            .iter()
            .copied()
            .filter(|m| !alias_authority.contains(m))
            .collect();
        grant_for(&authority, hub, &grants, &extra, &actor, Some(TICKET_77))?;
    }
    authority.accept_delegation(hub, device, &target, &delegation, || Some(NOW))?;
    let config = DeviceConfig {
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
                manage: ManageLimits {
                    read_paths: vec!["/data/".into(), "/logs/".into()],
                    write_paths: if matches!(
                        case.as_str(),
                        "manage-write-inbox-protected" | "manage-write-traversal"
                    ) {
                        vec!["/data/".into()]
                    } else {
                        vec!["/data/notes/".into()]
                    },
                },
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
    drop(authority);
    let authority_time = Arc::new(AtomicU64::new(NOW));
    let new_handler = || -> Result<Arc<DeviceHandler>, Error> {
        Ok(Arc::new(DeviceHandler::new(
            config.clone(),
            Authority::open(&authority_path)?,
            root.path().join("unused-git-validator"),
            {
                let time = authority_time.clone();
                Arc::new(move || match time.load(Ordering::Acquire) {
                    0 => None,
                    n => Some(n),
                })
            },
        )?))
    };
    let mut handler = new_handler()?;
    // The actual responder's Session clock, not a requester-supplied field.
    // Start at setup time for signed install, then select the alias-clock fixture.
    // DeviceHandler's independent authority clock stays valid at NOW.
    let session_time = Arc::new(AtomicU64::new(NOW));
    let read_time = session_time.clone();
    let device_session = Session::with_clock(
        endpoint.connect(router.addr(), ALPN).await?,
        device,
        Role::Device,
        Arc::new(move || match read_time.load(Ordering::Acquire) {
            0 => None,
            value => Some(value),
        }),
    )?;
    let trace = handler_trace::Trace::default();
    let responder: Arc<dyn coglet_proto::transport::OperationHandler> =
        if sender_mode || authority_control {
            Arc::new(handler_trace::Observed {
                inner: handler.clone(),
                trace: trace.clone(),
            })
        } else {
            handler.clone()
        };
    let mut serving = tokio::spawn(device_session.clone().serve(responder));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"ff".repeat(16),"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await?;
    if enrolled["result"]["selection"]["version"] != "2.0" {
        return Err("real router enrollment failed".into());
    }
    let connection = router
        .connection(device)
        .await
        .ok_or("router lost accepted connection")?;
    let (patch, revision) = signed_patch(&hub.to_string(), &target, &expected)?;
    let applied = transfer(
        &connection,
        json!({"correlation_id":"01".repeat(16),"method":"manage.patch","target":target,"params":{"size":patch.len(),"sha256":hex::encode(Sha256::digest(&patch))},"context":{"actor":actor},"timeout_ms":10000}),
        &patch,
    )
    .await?;
    if applied["result"]["state"] != "applied" {
        return Err(format!("trusted-local staging failed: {applied}").into());
    }
    let installed = unary(
        &connection,
        json!({"correlation_id":"02".repeat(16),"method":"hub.install","target":target,"params":{"initial":revision,"delegation":delegation},"context":{"actor":actor},"timeout_ms":10000}),
    )
    .await?;
    if installed["result"]["state"] != "applied" {
        return Err(format!("trusted-local install failed: {installed}").into());
    }
    let setup = handler
        .share_service(&target)
        .ok_or("installed service missing")?
        .lock()
        .map_err(|_| "poisoned")?
        .managed_setup()
        .clone();
    produce(&handler, &target, &setup, &expected)?;
    if case == "manage-step-requires-pause" {
        // Actual persisted running/unpaused state, not native execution or hub.start proof.
        handler
            .share_service(&target)
            .ok_or("missing runtime")?
            .lock()
            .map_err(|_| "poisoned runtime")?
            .managed_start()?;
    }
    if matches!(
        case.as_str(),
        "manage-read-revoked-grant" | "manage-read-revoked-delegation"
    ) {
        let positive = unary(&connection, json!({"method":"manage.read","target":target,
            "params":{"path":"/data/test.txt","offset":0,"limit":64},
            "context":{"actor":target,"ticket":TICKET_66},"timeout_ms":2000,"correlation_id":"b1".repeat(16)})).await?;
        if positive["type"] != "reply" || positive["result"]["text"] != "original" {
            return Err(format!("pre-revocation read failed: {positive}").into());
        }
    }
    if case == "manage-read-revoked-grant" {
        // Real durable grant tombstone at a strictly higher generation, applied
        // through the authority API after install; the live handler must refuse
        // on its very next check (existing sessions are not a cached capability).
        let mut db = rusqlite::Connection::open(&authority_path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Authority::revoke_grant_in(&tx, hub, "manage.read", Some(&target), 8)?;
        tx.commit()?;
    }
    if case == "manage-read-revoked-delegation" {
        // Real durable delegation tombstone through the authority API after
        // install; the live handler's runtime boundary must refuse on its next check.
        Authority::open(&authority_path)?.revoke_delegation(hub, &target)?;
    }
    let original_wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    let guard_before = if case == "manage-step-requires-pause" {
        Some(std::fs::read(&original_wal)?)
    } else {
        None
    };
    if authority_control {
        // Check actual current authority on the live link before changing one layer.
        // Missing-method is independently provisioned without read; status stays live.
        let method = if case == "authority-delegation-missing-method" {
            "hub.status"
        } else {
            "manage.read"
        };
        let params = if method == "manage.read" {
            json!({"path":"/data/test.txt","offset":0,"limit":64})
        } else {
            json!({})
        };
        let positive = unary(
            &connection,
            json!({"method":method,"target":target,"params":params,
            "context":{"actor":actor},"timeout_ms":2000,"correlation_id":"b0".repeat(16)}),
        )
        .await?;
        if positive["type"] != "reply"
            || (method == "manage.read" && positive["result"]["text"] != "original")
        {
            return Err(format!("pre-transition authority control failed: {positive}").into());
        }
        if case == "authority-peer-grant-generation" {
            let mut db = rusqlite::Connection::open(&authority_path)?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            Authority::configure_grant_in(
                &tx,
                hub,
                &Grant {
                    method: "manage.read".into(),
                    target: Some(target.clone()),
                    expires: NOW + 1000,
                    generation: 8,
                },
                Some(NOW),
            )?;
            tx.commit()?;
        }
        if case == "authority-delegation-generation" {
            let mut successor = delegation.clone();
            successor["statement"]["generation"] = json!(10);
            successor["signature"] = json!(hex::encode(
                key.sign(&signing::preimage("delegation", &successor["statement"])?)
                    .to_bytes()
            ));
            Authority::open(&authority_path)?.replace_delegation(
                hub,
                device,
                &target,
                &successor,
                || Some(NOW),
            )?;
        }
        if matches!(
            case.as_str(),
            "authority-peer-grant-expired" | "authority-delegation-expired"
        ) {
            authority_time.store(NOW + 10, Ordering::Release);
        }
        if case == "authority-clock-unavailable" {
            authority_time.store(0, Ordering::Release);
        }
    }
    let sql_baseline = if observe_only {
        let authority = authority_path.clone();
        let router_db = router.state_path().join("kernel.db");
        Some(
            tokio::task::spawn_blocking(move || -> Result<_, Error> {
                Ok((
                    sql_snapshot::dump(&authority)?,
                    sql_snapshot::dump(&router_db)?,
                ))
            })
            .await??,
        )
    } else {
        None
    };
    let mut last_wal = if observe_only {
        Some(std::fs::read(&original_wal)?)
    } else {
        None
    };
    let sender_policy = if sender_mode {
        let policy_actor = &actor;
        let ticket = ticketed.then_some(TICKET_77);
        let policy = sender::policy(&device.to_string(), &target, policy_actor, ticket, &actor);
        router.service().configure_sender(policy.clone()).await?;
        tokio::time::timeout(Duration::from_secs(3), async {
            while router
                .service()
                .gateway_session(&device.to_string())
                .is_none()
            {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let mut write = json!({"method":"manage.write","target":target,"params":{"actor":actor,
            "path":"/data/notes/note.txt","text":"probe","expected_hash":expected["hashes"]["initial"]},
            "correlation_id":"d1".repeat(16),"timeout_ms":2000});
        let mut inbox = json!({"method":"hub.inbox","target":target,"params":{"actor":actor,
            "message":{"id":"d2".repeat(16),"sender":actor,"event":{"source":actor,"seq":0,"logical_time":0,
            "kind":"hub.note","payload":{},"correlation_id":"d3".repeat(16)}}},
            "correlation_id":"d4".repeat(16),"timeout_ms":2000});
        for req in [&mut write, &mut inbox] {
            req["params"]["actor"] = json!(policy_actor);
            if let Some(t) = ticket {
                req["params"]["ticket"] = json!(t);
            }
        }
        sender::denials(
            &router,
            &policy,
            &original_wal,
            &authority_path,
            &trace,
            &write,
            &inbox,
        )
        .await?;
        Some(policy)
    } else {
        None
    };
    // Independently pinned from spec/hub-protocol.md, not the producer constant.
    let cutoff = 1_803_513_600; // 2027-02-25T00:00:00Z
    if case.contains("missing-clock") {
        session_time.store(0, Ordering::Release);
    } else if case.starts_with("runtime-alias-") {
        session_time.store(
            if case.ends_with("-cutoff") && !case.ends_with("-before-cutoff") {
                cutoff
            } else {
                cutoff - 1
            },
            Ordering::Release,
        );
    }
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut active: Option<(
        iroh::endpoint::SendStream,
        iroh::endpoint::RecvStream,
        Value,
    )> = None;
    let mut client_reply: Option<Value> = None;
    let mut client_originals = std::collections::BTreeSet::new();
    let mut completed = 0usize;
    let mut install_trace = None;
    for step in steps {
        if step.get("send").is_some() {
            let frame = wire::read_frame(&mut input).await?;
            if frame.get("method").is_none() || active.is_some() {
                return Err("manage fixture must send one request per operation".into());
            }
            if sender_mode
                && matches!(
                    frame["method"].as_str(),
                    Some("manage.write" | "hub.inbox" | "hub.receipt" | "hub.cancel")
                )
            {
                if client_reply.is_some() {
                    return Err("overlapping sender operation".into());
                }
                let before = std::fs::read(&original_wal)?;
                let read_only = frame["method"] == "hub.receipt"
                    || !client_originals.insert(
                        frame["correlation_id"]
                            .as_str()
                            .ok_or("client id")?
                            .to_owned(),
                    );
                sender::exact_authority(
                    &router,
                    sender_policy.as_ref().ok_or("sender policy")?,
                    &original_wal,
                    &authority_path,
                    &trace,
                    &frame,
                )
                .await?;
                client_reply = Some(router.service().send_client(sender::peer(), frame).await?);
                if read_only && std::fs::read(&original_wal)? != before {
                    return Err("client receipt/retry appended original WAL".into());
                }
                continue;
            }
            if authority_control && frame["method"] == "hub.install" {
                install_trace = Some(trace.snapshot());
                // A closed, well-framed bad proof gets a typed refusal below.
                // An extra envelope field remains malformed and MUST reset1.
                let mut malformed = frame.clone();
                malformed["unexpected"] = json!(true);
                let (mut send, mut recv) = connection.open_bi().await?;
                wire::write_frame(&mut send, &malformed).await?;
                send.finish()?;
                let result =
                    tokio::time::timeout(Duration::from_secs(3), recv.read(&mut [0; 4])).await?;
                if !matches!(result, Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner() == 1)
                {
                    return Err(format!(
                        "malformed install must reset1 without disclosure: {result:?}"
                    )
                    .into());
                }
                if install_trace.as_ref() != Some(&trace.snapshot()) {
                    return Err("malformed install invoked receiver handler".into());
                }
            }
            let (mut send, recv) = connection.open_bi().await?;
            wire::write_frame(&mut send, &frame).await?;
            send.finish()?;
            active = Some((send, recv, frame));
        } else if step.get("match").is_some() {
            if let Some(reply) = client_reply.take() {
                oracle::check_denial(&reply)?;
                completed += 1;
                wire::write_frame(&mut output, &reply).await?;
                output.flush().await?;
                continue;
            }
            let (_, recv, request) = active.as_mut().ok_or("read without request")?;
            let reply =
                tokio::time::timeout(Duration::from_secs(8), wire::read_frame(recv)).await??;
            oracle::check_denial(&reply)?;
            if request["method"] == "hub.install"
                && authority_control
                && install_trace.take().as_ref() != Some(&trace.snapshot())
            {
                return Err("invalid install proof invoked receiver handler".into());
            }
            if reply["correlation_id"] != request["correlation_id"] {
                return Err("manage reply changed original correlation".into());
            }
            if observe_only {
                let bytes = std::fs::read(&original_wal)?;
                // Only the first alias write may change WAL. The canonical exact
                // retry must be read-only despite its original expected_hash.
                let first_write = case == "runtime-alias-write-canonical-retry" && completed == 0;
                if !first_write && last_wal.as_ref() != Some(&bytes) {
                    return Err("read/alias retry changed original WAL bytes".into());
                }
                last_wal = Some(bytes);
            }
            if !matches!(reply["type"].as_str(), Some("reply" | "error")) {
                return Err(format!("non-terminal frame on unary manage op: {reply}").into());
            }
            let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
            if eof.is_some() {
                return Err("unexpected trailing receiver bytes".into());
            }
            active.take();
            completed += 1;
            if matches!(
                case.as_str(),
                "manage-write-wal-reopen" | "manage-inbox-durable-dedup"
            ) && completed == 1
            {
                // Retire the original handler; reopen from SQL authority + WAL on
                // the same authenticated encrypted link (not daemon SIGKILL).
                serving.abort();
                let _ = (&mut serving).await;
                drop(handler);
                handler = new_handler()?;
                serving = tokio::spawn(device_session.clone().serve(handler.clone()));
            }
            if refusal && step["match"]["error.code"] == "invalid_argument" {
                let want = json!({"type":"error","correlation_id":reply["correlation_id"],
                    "error":{"code":"invalid_argument","message":"invalid_argument","retryable":false}});
                if reply != want {
                    return Err(format!("noncanonical/disclosing method refusal: {reply}").into());
                }
                if Some(std::fs::read(&original_wal)?) != last_wal {
                    return Err("runtime refusal changed original WAL".into());
                }
                check_sql(
                    sql_baseline.as_ref().ok_or("missing SQL baseline")?,
                    &authority_path,
                    &router.state_path().join("kernel.db"),
                )
                .await?;
                // Same authenticated connection remains usable after typed refusal.
                let control = json!({"method":"manage.read","target":target,
                "timeout_ms":2000,"correlation_id":"c0".repeat(16),
                "context":{"actor":actor},"params":{"path":"/data/test.txt","offset":0,"limit":64}});
                let reply = unary(&connection, control.clone()).await?;
                let want = json!({"type":"reply","correlation_id":control["correlation_id"],
                "result":{"text":"original","snapshot_hash":expected["hashes"]["initial"],
                    "next_offset":8,"eof":true,"step":0}});
                if reply != want {
                    return Err(
                        format!("post-refusal canonical same-link read differs: {reply}").into(),
                    );
                }
                if Some(std::fs::read(&original_wal)?) != last_wal {
                    return Err("post-refusal canonical read changed original WAL".into());
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else {
            return Err("unsupported manage schedule step".into());
        }
        if let Some(baseline) = &sql_baseline {
            check_sql(
                baseline,
                &authority_path,
                &router.state_path().join("kernel.db"),
            )
            .await?;
        }
    }
    if active.is_some() || client_reply.is_some() {
        return Err("unterminated manage operation".into());
    }
    if sender_mode {
        let requests: Vec<Value> = steps
            .iter()
            .filter_map(|s| s.get("send").cloned())
            .collect();
        sender_oracle::verify(&router.state_path().join("kernel.db"), &requests)?;
        let original = steps
            .iter()
            .find_map(|s| {
                s.get("send")
                    .filter(|r| matches!(r["method"].as_str(), Some("manage.write" | "hub.inbox")))
            })
            .ok_or("missing original client mutation")?
            .clone();
        sender::receiver_denial(
            &router,
            &authority_path,
            &original_wal,
            &trace,
            hub,
            original.clone(),
        )
        .await?;
        if ticketed {
            sender::ended_ticket(
                &router,
                &authority_path,
                &original_wal,
                &trace,
                &actor,
                TICKET_77,
                original,
            )
            .await?;
        }
    }
    serving.abort();
    let _ = serving.await;
    drop(handler);
    let wal = root
        .path()
        .join("wal")
        .join(digest(target.as_bytes()))
        .join("state.wal");
    if let Some(before) = guard_before
        && std::fs::read(&original_wal)? != before
    {
        return Err("rejected step changed original WAL bytes".into());
    }
    tokio::task::spawn_blocking(move || oracle::verify(&wal, &case_expected)).await??;
    endpoint.close().await;
    router.close().await?;
    Ok(())
}

async fn check_sql(
    baseline: &(sql_snapshot::Dump, sql_snapshot::Dump),
    authority: &std::path::Path,
    router: &std::path::Path,
) -> Result<(), Error> {
    let (authority, router, baseline) = (authority.to_owned(), router.to_owned(), baseline.clone());
    tokio::task::spawn_blocking(move || -> Result<(), Error> {
        sql_snapshot::identical(&baseline.0, &sql_snapshot::dump(&authority)?)?;
        sql_snapshot::identical(&baseline.1, &sql_snapshot::dump(&router)?)
    })
    .await?
}

/// Commit the initial private /data through RuntimeService::run_next.
fn produce(
    handler: &DeviceHandler,
    target: &str,
    setup: &Value,
    expected: &Value,
) -> Result<(), Error> {
    let ops: Vec<(String, Vec<u8>)> = expected["initial_writes"]
        .as_array()
        .ok_or("initial_writes")?
        .iter()
        .map(|w| {
            Ok((
                w["path"].as_str().ok_or("path")?.to_owned(),
                hex::decode(w["hex"].as_str().ok_or("hex")?)?,
            ))
        })
        .collect::<Result<_, Error>>()?;
    let service = handler
        .share_service(target)
        .ok_or("installed service missing")?;
    let mut service = service.lock().map_err(|_| "poisoned service")?;
    let seq = service.records().len() as u64;
    let now = NOW * 1_000_000 + seq;
    service.managed_start()?;
    let context = json!({"trace_id":"55".repeat(16),"logical_time":now,"seed":7,"engine":{"build":"synthetic-state-producer","policy":"TBD-by-ADR-0003"},"budgets":setup["manifest"]["budgets"],"grants":[],"boundary":[]});
    let event = json!({"source":target,"correlation_id":"ab".repeat(16),"seq":seq,"logical_time":now,"kind":"sensor.tick","payload":{}});
    service.enqueue(event)?;
    let result = service
        .run_next(&context, &mut StateScript(ops))?
        .ok_or("no committed step")?;
    if result["journal"]["status"] != "committed" {
        return Err(format!("state step failed: {result}").into());
    }
    service.managed_stop(now)?;
    Ok(())
}

fn signed_patch(hub: &str, target: &str, expected: &Value) -> Result<(Vec<u8>, String), Error> {
    // Code bytes were independently assembled/encoded by the Python generator.
    let mut files = BTreeMap::new();
    for (path, bytes) in expected["code_files"].as_object().ok_or("code_files")? {
        files.insert(path.clone(), bytes.as_str().ok_or("hex")?.to_owned());
    }
    let revision = code_tree_hash(&files)?;
    if revision != expected["code_revision"] {
        return Err("Rust and Python code tree hashes differ".into());
    }
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value =
        json!({"revision":revision,"generation":5,"files":changes,"signature":"00".repeat(64)});
    let parsed = Patch::from_value(value.clone())?;
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    value["signature"] = json!(hex::encode(
        hub_key.sign(&parsed.preimage(hub, target)?).to_bytes()
    ));
    Ok((wire::encode(&value)?, revision))
}

async fn transfer(
    connection: &iroh::endpoint::Connection,
    request: Value,
    data: &[u8],
) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    let mut sent = 0usize;
    let id = request["correlation_id"].clone();
    loop {
        let frame =
            tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
        if frame["type"] == "credit" {
            let allow = frame["bytes"].as_u64().ok_or("credit")? as usize;
            while sent < allow.min(data.len()) {
                let end = (sent + 32768).min(allow).min(data.len());
                wire::write_frame(
                    &mut send,
                    &json!({"type":"chunk","correlation_id":id,"offset":sent,"hex":hex::encode(&data[sent..end])}),
                )
                .await?;
                sent = end;
            }
            if sent == data.len() {
                wire::write_frame(&mut send, &json!({"type":"end","correlation_id":id})).await?;
                send.finish()?;
            }
            continue;
        }
        let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
        if eof.is_some() {
            return Err("trailing patch bytes".into());
        }
        return Ok(frame);
    }
}

async fn unary(connection: &iroh::endpoint::Connection, request: Value) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    send.finish()?;
    let reply =
        tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
    let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
    if eof.is_some() {
        return Err("trailing unary bytes".into());
    }
    Ok(reply)
}
