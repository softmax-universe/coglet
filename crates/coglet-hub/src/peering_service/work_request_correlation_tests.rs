//! Authenticated adapter -> peering correlation and retained retry controls.

#[test]
fn executor_original_correlation_survives_ingest_reopen_but_never_rebinds() {
    let f = Fixture::new();
    let corr = f.action["action"]["correlation_id"].as_str().unwrap();
    let request = f.action["action"]["args"]["request"].as_str().unwrap();
    let raw: String = f
        .store
        .db
        .query_row(
            "SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
            [corr],
            |r| r.get(0),
        )
        .unwrap();
    let route: Value = serde_json::from_str(&raw).unwrap();
    let mut r = super::correlation_receiver::receiver_route(&f.link, &route);
    let original = r.store.work_executor_original(&r.witness, request).unwrap();
    assert_eq!(original["args"], f.action["action"]["args"]);
    assert_eq!(original["coglet"], f.link.origin);
    assert_eq!(original["correlation_id"], corr);
    assert_eq!(
        coglet_runtime::RuntimeService::work_request_binding_pin(&original).unwrap(),
        f.pin
    );
    let replacement = Store::open(r._dir.path().join("kernel.db")).unwrap();
    drop(std::mem::replace(&mut r.store, replacement));
    r.store.work_router_recover().unwrap();
    assert_eq!(
        r.store.work_executor_original(&r.witness, request).unwrap(),
        original
    );
    // Same body under another authenticated transport correlation cannot replace
    // the original, even before assignment. Exercise real inbox staging/dequeue.
    let mut changed = route.clone();
    changed["correlation_id"] = json!("9".repeat(32));
    let input = crate::peering::RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: r.link.remote_router.clone(),
        local_router_hub: r.link.local_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(1),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        r.store.peering_admit_route(&input, &changed).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        r.store.work_router_ingest_inbox(true).unwrap(),
        crate::work_router::Ingested::Rejected
    );
    assert_eq!(
        r.store.work_executor_original(&r.witness, request).unwrap(),
        original
    );
    // Current independent Authority revoke still denies candidate disclosure.
    r.authority.revoke_peer(r.witness.hub).unwrap();
    assert!(r.store.work_executor_original(&r.witness, request).is_err());
}

#[test]
fn executor_original_candidate_refuses_legacy_missing_and_already_assigned() {
    let f = Fixture::new();
    let corr = f.action["action"]["correlation_id"].as_str().unwrap();
    let request = f.action["action"]["args"]["request"].as_str().unwrap();
    let raw: String = f
        .store
        .db
        .query_row(
            "SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
            [corr],
            |r| r.get(0),
        )
        .unwrap();
    let route: Value = serde_json::from_str(&raw).unwrap();
    let mut r = super::correlation_receiver::receiver_route(&f.link, &route);
    assert!(
        r.store
            .work_executor_original(&r.witness, &"9".repeat(32))
            .is_err()
    );
    // Ordinary once-only assignment burns access to the original candidate. This
    // is not calibrated execution and must never be upgraded/replayed as such.
    r.store
        .work_router_assign_for(&r.witness, request, true, &now())
        .unwrap();
    assert!(r.store.work_executor_original(&r.witness, request).is_err());
    let mut legacy = super::correlation_receiver::receiver_route(&f.link, &route);
    // Simulate a genuine pre-upgrade database by removing ONLY the new table and
    // its new triggers before reopening. No production migration backfills it.
    legacy
        .store
        .db
        .execute_batch("DROP TABLE work_request_correlations;")
        .unwrap();
    let replacement = Store::open(legacy._dir.path().join("kernel.db")).unwrap();
    drop(std::mem::replace(&mut legacy.store, replacement));
    assert!(
        legacy
            .store
            .work_executor_original(&legacy.witness, request)
            .is_err()
    );
    assert_eq!(
        legacy
            .store
            .work_router_state(WorkRole::Executor, request)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
}
use super::*;
use crate::work_router::{MsgKind, WorkRole};
fn now() -> WorkClock {
    WorkClock {
        unix_s: Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        ),
        logical_us: Some(1000),
    }
}
fn begin(f: &mut Fixture, request: &str) -> crate::Result<crate::work_router::DispatchPlan> {
    f.store
        .work_router_begin_dispatch(
            WorkRole::Origin,
            request,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &now(),
        )?
        .ok_or(Error::Unavailable)
}

#[test]
fn original_correlation_survives_transport_reopen_and_collision_refuses_before_prepare() {
    let mut f = Fixture::with_route(1000, 5_000_000, false);
    let id = "5".repeat(32);
    let first = begin(&mut f, &id).unwrap();
    assert_eq!(first.corr, f.action["action"]["correlation_id"]);
    assert_ne!(first.corr, id);
    assert_eq!(first.route["payload"], f.action["action"]["args"]);
    f.store
        .work_router_check_dispatch(WorkRole::Origin, &id, &first, Some(0), &now())
        .unwrap();
    let before: Vec<u8> = f
        .store
        .db
        .query_row(
            "SELECT cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
            [&first.corr],
            |r| r.get(0),
        )
        .unwrap();
    // Reopen the same original Store, keeping all attempt/receipt/tombstone rows.
    let path = f._dir.path().join("kernel.db");
    let replacement = Store::open(&path).unwrap();
    drop(std::mem::replace(&mut f.store, replacement));
    f.store.work_router_recover().unwrap();
    let retry = begin(&mut f, &id).unwrap();
    assert_eq!(retry.route, first.route);
    assert_eq!(retry.corr, first.corr);
    assert_eq!(retry.attempt, first.attempt + 1);
    let after: Vec<u8> = f
        .store
        .db
        .query_row(
            "SELECT cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
            [&first.corr],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
    // A later original action may reuse a correlation, but MUST NOT overwrite
    // the global message key or borrow the first request's transport receipt.
    let mut next = f.action.clone();
    next["action"]["id"] = json!("6".repeat(32));
    next["action"]["args"]["request"] = json!("6".repeat(32));
    next["action"]["args"]["call"] = json!("6".repeat(32));
    let surface = format!("surface:{}", "ab".repeat(32));
    let admitted = f
        .store
        .work_adapter_act(
            &surface,
            &f.witness,
            &next,
            &AdapterNow {
                adapter_us: Some(1000),
                work: now(),
            },
        )
        .unwrap();
    assert!(admitted.accepted);
    assert!(matches!(
        begin(&mut f, &"6".repeat(32)),
        Err(Error::Conflict(_))
    ));
    let rows: i64 = f
        .store
        .db
        .query_row("SELECT COUNT(*) FROM work_router_msgs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    let attempts: u32 = f
        .store
        .db
        .query_row(
            "SELECT attempts FROM work_router_msgs WHERE request=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attempts, retry.attempt);
    let attempted: bool = f
        .store
        .db
        .query_row(
            "SELECT attempted FROM work_router_items WHERE role='origin' AND request=?1",
            ["6".repeat(32)],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!attempted);
    let outbound: i64 = f
        .store
        .db
        .query_row("SELECT COUNT(*) FROM peering_outbound", [], |r| r.get(0))
        .unwrap();
    assert_eq!(outbound, 1);
}

#[test]
fn accepted_request_cannot_impersonate_another_requests_cancel() {
    let mut f = Fixture::with_route(1000, 5_000_000, false);
    let id = "5".repeat(32);
    let first = begin(&mut f, &id).unwrap();
    let other = "6".repeat(32);
    let collision =
        hex::encode(&Sha256::digest(format!("coglet/work-router/cancel/{id}").as_bytes())[..16]);
    let mut second = f.action.clone();
    second["action"]["id"] = json!(other);
    second["action"]["args"]["request"] = json!(other);
    second["action"]["args"]["call"] = json!(other);
    second["action"]["correlation_id"] = json!(collision);
    let admitted = f
        .store
        .work_adapter_act(
            &format!("surface:{}", "ab".repeat(32)),
            &f.witness,
            &second,
            &AdapterNow {
                adapter_us: Some(1000),
                work: now(),
            },
        )
        .unwrap();
    assert!(admitted.accepted);
    let sent = begin(&mut f, &other).unwrap();
    assert_eq!(sent.corr, collision);
    let accepted = json!({"method":"peer.accepted","correlation_id":sent.corr});
    assert_eq!(
        f.store
            .work_router_record_dispatch(WorkRole::Origin, &sent, Some(&accepted))
            .unwrap(),
        "accepted"
    );
    let mut cancel = f.action["action"]["args"].clone();
    cancel.as_object_mut().unwrap().remove("kind");
    cancel.as_object_mut().unwrap().remove("text");
    f.store
        .work_router_cancel(&f.witness, &cancel, &now())
        .unwrap();
    // Must be an explicit refusal, never Ok(None) borrowed from the unrelated
    // accepted message. That would silently suppress a legitimate cancellation.
    assert!(matches!(
        f.store.work_router_begin_dispatch(
            WorkRole::Origin,
            &id,
            MsgKind::Cancel,
            true,
            Some(0),
            true,
            &now(),
        ),
        Err(Error::Conflict(_))
    ));
    let owner: (String, String, u32) = f
        .store
        .db
        .query_row(
            "SELECT request,kind,attempts FROM work_router_msgs WHERE corr=?1",
            [&collision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(owner, (other, "request".into(), sent.attempt));
    let pending: i64 = f
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM work_router_msgs WHERE request=?1 AND kind='cancel'",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0);
    let _ = first; // Its historical attempted bytes remain retained, not repaired.
}

#[test]
fn legacy_preparation_without_work_attempt_keeps_exact_original_transport_key() {
    let mut f = Fixture::with_route(1000, 5_000_000, false);
    let id = "5".repeat(32);
    let old = json!({"method":"peer.route","correlation_id":id,"household":f.link.household,
        "sender":f.link.local_router,"receiver":f.link.remote_router,"origin":f.link.origin,
        "target":f.link.executor,"actor":f.link.send_actor,"capability":"intent.request",
        "deadline":f.action["action"]["args"]["deadline"],"payload":f.action["action"]["args"]});
    let prepared = f
        .store
        .peering_prepare_outbound_route(true, old, Some(0))
        .unwrap();
    let retained: Vec<u8> = f
        .store
        .db
        .query_row(
            "SELECT cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    let plan = begin(&mut f, &id).unwrap();
    assert_eq!(plan.corr, id);
    assert_eq!(plan.route, prepared.request);
    assert_ne!(
        plan.route["correlation_id"],
        f.action["action"]["correlation_id"]
    );
    let after: Vec<u8> = f
        .store
        .db
        .query_row(
            "SELECT cbor_bytes FROM peering_outbound WHERE correlation_id=?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retained, after);
    let outbound: i64 = f
        .store
        .db
        .query_row("SELECT COUNT(*) FROM peering_outbound", [], |r| r.get(0))
        .unwrap();
    assert_eq!(outbound, 1);
    f.store
        .work_router_check_dispatch(WorkRole::Origin, &id, &plan, Some(0), &now())
        .unwrap();
}
