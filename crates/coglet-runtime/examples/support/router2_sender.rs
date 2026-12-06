//! Integration-only client bridge. All accepted replies come unchanged from the
//! production Service sender and actual DeviceHandler; local refusals are checked
//! as typed Rust errors, NEVER fabricated as hub error frames.
use super::{Backend, Error, handler_trace, sql_snapshot};
use coglet_hub::{
    Error as HubError,
    operator::{
        PeerIdentity,
        service::{SenderMapping, SenderPolicy},
    },
};
use serde_json::{Value, json};

const UID: u32 = 1000;
const METHODS: &[&str] = &[
    "manage.write",
    "manage.pause",
    "manage.step",
    "hub.inbox",
    "hub.receipt",
    "hub.cancel",
];
pub fn peer() -> PeerIdentity {
    PeerIdentity {
        uid: UID,
        gid: None,
        pid: None,
    }
}
pub fn policy(
    device: &str,
    target: &str,
    actor: &str,
    ticket: Option<&str>,
    inbox_sender: &str,
) -> SenderPolicy {
    SenderPolicy {
        uid: UID,
        mappings: vec![SenderMapping {
            actor: actor.into(),
            ticket: ticket.map(str::to_owned),
            device: device.into(),
            target: target.into(),
            methods: METHODS.iter().map(|m| (*m).into()).collect(),
            write_paths: vec!["/data/notes/note.txt".into()],
            inbox_senders: vec![inbox_sender.into()],
            max_expires_unix_s: 1_800_001_000,
        }],
    }
}

/// Each refusal precedes admission. Check actual callback count, original WAL
/// bytes, and independently reopened all-table snapshots on BOTH authorities.
/// Baselines follow policy configuration, so configuration isn't mislabelled as
/// a sender side effect. These are local sender denials, not receiver wire errors.
pub async fn denials(
    router: &Backend,
    policy: &SenderPolicy,
    wal: &std::path::Path,
    authority: &std::path::Path,
    trace: &handler_trace::Trace,
    write: &Value,
    inbox: &Value,
) -> Result<(), Error> {
    let mut requests = vec![write.clone(), inbox.clone()];
    let mut context = json!({"actor":policy.mappings[0].actor});
    if let Some(ticket) = &policy.mappings[0].ticket {
        context["ticket"] = json!(ticket);
    }
    for method in ["manage.pause", "manage.step", "hub.receipt", "hub.cancel"] {
        let params = if matches!(method, "hub.receipt" | "hub.cancel") {
            json!({"operation_id":write["correlation_id"]})
        } else {
            json!({})
        };
        requests.push(
            json!({"method":method,"target":write["target"],"context":context,
            "params":params,"timeout_ms":2000,"correlation_id":"d0".repeat(16)}),
        );
    }
    for request in requests {
        let method = request["method"].as_str().ok_or("method")?;
        let key = if matches!(method, "manage.write" | "hub.inbox") {
            "params"
        } else {
            "context"
        };
        let mut missing = request.clone();
        missing[key]
            .as_object_mut()
            .ok_or("context")?
            .remove("actor");
        let mut foreign = request.clone();
        foreign[key]["actor"] = json!(format!(
            "hub:{}",
            iroh::SecretKey::from_bytes(&[4; 32]).public()
        ));
        let mut ticket = request.clone();
        if policy.mappings[0].ticket.is_some() {
            ticket[key]
                .as_object_mut()
                .ok_or("context")?
                .remove("ticket");
        } else {
            ticket[key]["ticket"] = json!("ab".repeat(16));
        }
        for (negative, invalid) in [(missing, true), (foreign, false), (ticket, false)] {
            denied(router, wal, authority, trace, negative, invalid).await?;
        }
        let mut absent = policy.clone();
        absent.mappings[0].methods.retain(|m| m != method);
        router.service().configure_sender(absent).await?;
        denied(router, wal, authority, trace, request.clone(), false).await?;
        // Keep the request valid and change only one trusted mapping dimension.
        // Neighboring grants/methods stay live; baseline follows configuration.
        let mut foreign_uid = policy.clone();
        foreign_uid.uid = UID + 1;
        router.service().configure_sender(foreign_uid).await?;
        denied(router, wal, authority, trace, request.clone(), false).await?;
        router.service().configure_sender(policy.clone()).await?;
        let mut foreign_target = request.clone();
        foreign_target["target"] = json!(format!(
            "coglet:{}",
            iroh::SecretKey::from_bytes(&[9; 32]).public()
        ));
        denied(router, wal, authority, trace, foreign_target, false).await?;
    }
    Ok(())
}
async fn denied(
    router: &Backend,
    wal: &std::path::Path,
    authority: &std::path::Path,
    trace: &handler_trace::Trace,
    request: Value,
    invalid: bool,
) -> Result<(), Error> {
    let bytes = std::fs::read(wal)?;
    let events = trace.snapshot();
    let kernel_db = router.state_path().join("kernel.db");
    let baseline = (
        sql_snapshot::dump(authority)?,
        sql_snapshot::dump(&kernel_db)?,
    );
    let result = router.service().send_client(peer(), request.clone()).await;
    let expected = if invalid {
        matches!(result, Err(HubError::Invalid))
    } else {
        matches!(result, Err(HubError::Denied))
    };
    if !expected {
        return Err(format!("sender denial differs for {request}: {result:?}").into());
    }
    if trace.snapshot() != events || std::fs::read(wal)? != bytes {
        return Err("sender denial invoked receiver or changed original WAL".into());
    }
    sql_snapshot::identical(&baseline.0, &sql_snapshot::dump(authority)?)?;
    sql_snapshot::identical(&baseline.1, &sql_snapshot::dump(&kernel_db)?)?;
    Ok(())
}
/// Isolate receiver authority: sender policy/grants remain fully live. A fresh
/// operation must actually invoke DeviceHandler and return its correlated full
/// permission_denied frame, without appending even rejection custody to WAL.
pub async fn receiver_denial(
    router: &Backend,
    authority: &std::path::Path,
    wal: &std::path::Path,
    trace: &handler_trace::Trace,
    hub: iroh::EndpointId,
    mut request: Value,
) -> Result<(), Error> {
    let method = request["method"].as_str().ok_or("method")?.to_owned();
    let target = request["target"].as_str().ok_or("target")?.to_owned();
    let mut db = rusqlite::Connection::open(authority)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    coglet_proto::authority::Authority::revoke_grant_in(&tx, hub, &method, Some(&target), 8)?;
    tx.commit()?;
    request["correlation_id"] = json!("e2".repeat(16));
    let before = std::fs::read(wal)?;
    let baseline = sql_snapshot::dump(authority)?;
    let callbacks = trace.snapshot().len();
    let reply = router
        .service()
        .send_client(peer(), request.clone())
        .await?;
    let want = json!({"type":"error","correlation_id":request["correlation_id"],
        "error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
    if reply != want || trace.snapshot().len() <= callbacks || std::fs::read(wal)? != before {
        return Err(format!("receiver-only grant refusal differs: {reply}").into());
    }
    sql_snapshot::identical(&baseline, &sql_snapshot::dump(authority)?)?;
    Ok(())
}

pub async fn ended_ticket(
    router: &Backend,
    authority: &std::path::Path,
    wal: &std::path::Path,
    trace: &handler_trace::Trace,
    actor: &str,
    ticket: &str,
    request: Value,
) -> Result<(), Error> {
    router.kernel().end_ticket(actor, ticket).await?;
    denied(router, wal, authority, trace, request, false).await
}
