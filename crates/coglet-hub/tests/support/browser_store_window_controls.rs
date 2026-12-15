//! Current-row selected-pair temporal guard proof. Explicit signed-install and
//! transport fixtures, not native enrollment/provider/installed owner proof.
use super::*;
#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    case: &Value,
    path: &Path,
    origin: &Witness,
    executor: &Witness,
    signer: &SecretKey,
    store: &mut Store,
    runtime: &mut RuntimeService,
    registration: &coglet_runtime::browser_work::BrowserRegistration,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    request: &str,
    action: &Value,
) {
    use std::{
        cell::Cell,
        io::{Read, Write},
        task::Poll,
    };
    let w = if case["side"] == "origin" {
        origin
    } else {
        executor
    };
    let db = rusqlite::Connection::open(path).unwrap();
    match case["bound"].as_str().unwrap() {
        "grant" => assert_eq!(db.execute(
            "UPDATE proto_grants SET expires=?1 WHERE peer=?2 AND method=?3 AND target=?4",
            rusqlite::params![(T0 + 100).to_string(),w.hub.to_string(),w.grant.method,w.target]).unwrap(), 1),
        "scope" => assert_eq!(db.execute(
            "UPDATE proto_scopes SET expires=?1 WHERE peer=?2 AND actor=?3 AND ticket=?4 AND method=?5 AND target=?6",
            rusqlite::params![(T0 + 100).to_string(),w.hub.to_string(),w.scope.actor,w.scope.ticket.as_deref().unwrap_or_default(),w.grant.method,w.target]).unwrap(), 1),
        "delegation" => {
            assert_eq!(format!("coglet:{}", signer.public()), w.target);
            let raw: String = db.query_row("SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND device=?3 AND purpose='delegation' AND active=1",rusqlite::params![w.hub.to_string(),w.target,w.device.to_string()], |r|r.get(0)).unwrap();
            let mut signed: Value = serde_json::from_str(&raw).unwrap();
            signed["statement"]["expires"] = json!(T0 + 100);
            let sig = signer.sign(&coglet_proto::signing::preimage("delegation", &signed["statement"]).unwrap());
            signed["signature"] = json!(hex::encode(sig.to_bytes()));
            assert_eq!(db.execute("UPDATE proto_delegations SET signed=?1 WHERE hub=?2 AND coglet=?3 AND device=?4 AND purpose='delegation' AND active=1", rusqlite::params![signed.to_string(), w.hub.to_string(),w.target,w.device.to_string()]).unwrap(), 1);
        }
        _ => panic!("unrecognized window fixture"),
    }
    drop(db);
    // Passed Witness pins still have their original long expiry. The guard MUST
    // use actual checked current SQL/proof bounds, not those carried values.
    assert!(w.grant.expires > T0 + 100);
    let mut attempt = store
        .work_browser_prepare_dispatch(
            executor,
            request,
            action["id"].as_str().unwrap(),
            runtime,
            registration,
            router,
            browser,
            || clock(140),
        )
        .unwrap();
    let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
    let unix = Cell::new(T0);
    let mut checked = false;
    let result = store
        .work_browser_poll_dispatch(
            executor,
            runtime,
            registration,
            router,
            browser,
            &mut attempt,
            || WorkClock {
                unix_s: Some(unix.get()),
                logical_us: Some(140),
            },
            |bytes, recheck| {
                // Ordinary Store + runtime checks have completed, while logical
                // work/action/session authority stays live. Only Unix time moves.
                unix.set(T0 + 99);
                recheck().unwrap();
                unix.set(T0 + 100);
                checked = true;
                Poll::Ready(recheck().and_then(|()| sender.write(bytes)))
            },
        )
        .unwrap();
    assert!(checked);
    assert!(matches!(result,Poll::Ready(Err(e)) if e.kind()==std::io::ErrorKind::PermissionDenied));
    assert!(
        attempt.finished(),
        "denied original attempt is abandoned, never replayable"
    );
    receiver.set_nonblocking(true).unwrap();
    assert_eq!(
        receiver.read(&mut [0; 1]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
