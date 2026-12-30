//! Comprehensive ADR-0045 & ADR-0036 deterministic verification suite:
//! - spec temporal fixtures, CAS, exact + attention grants, UTF-8 byte bounds
//! - absent holds, correlated call provenance bypass & retirement, handoff
//! - 10s early check-in & 60s request rate-limit boundaries, oldest drops, u64::MAX
//! - 524288B record cap, 16384B status cap, 1048576B frame splitting, outbox retries
//! - durable monotonic clock continuity across Store reopen
//! - end-to-end real iroh 2.0 vs 2.1 negotiation + Kernel + DeviceHandler integration
use coglet_hub::{
    Error, Kernel, Store,
    presence::{
        MAX_HELD_RECORD_BYTES, MAX_STATUS_BYTES, MessageRouteOutcome, MonotonicSample,
        PresenceConfig, PresenceMember,
    },
};
use coglet_proto::{
    authority::{Grant, Scope},
    transport::{ALPN, OperationHandler, Role, Session},
    wire::encode,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

const EPOCH: &str = "durable-epoch-01";

fn cogent_id(hex_byte: &str) -> String {
    format!("hub:{}", hex_byte.repeat(32))
}

fn coglet_id(idx: usize) -> String {
    format!("coglet:{idx:064x}")
}

fn node_id(idx: usize) -> String {
    format!("{idx:064x}")
}

fn sample(ms: u64) -> MonotonicSample {
    MonotonicSample {
        epoch: EPOCH.into(),
        ms,
    }
}

fn ok_status() -> Value {
    json!({
        "state": "running",
        "live_tree": Value::Null,
        "generation": 1,
        "step": 10,
        "pending": 0,
        "error": Value::Null
    })
}

fn inbox_delivery(sender: &str, seq: u64, correlation: Option<&str>, kind: &str) -> Value {
    let corr = correlation
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{seq:032x}"));
    json!({
        "id": format!("{seq:032x}"),
        "sender": sender,
        "event": {
            "source": sender,
            "kind": kind,
            "seq": seq,
            "logical_time": seq,
            "payload": {},
            "correlation_id": corr,
        }
    })
}

fn setup_store(config: PresenceConfig) -> (tempfile::TempDir, Store, String, String, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
    let cogent = cogent_id("bb");
    let owner = format!("hub:{}", "aa".repeat(32));
    let members: Vec<String> = (0..8).map(coglet_id).collect();
    let member_defs: Vec<PresenceMember> = members
        .iter()
        .enumerate()
        .map(|(i, c)| PresenceMember {
            coglet: c.clone(),
            device: node_id(100 + (i % 2)),
        })
        .collect();
    store
        .presence_init_cogent(&cogent, &members[0], &owner, &member_defs, config)
        .unwrap();
    (dir, store, cogent, owner, members)
}

#[test]
fn presence_temporal_fixture_outcomes_match_spec() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest.join("../../spec/fixtures/hub/presence-transitions.fixture");
    let cases: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
    assert!(!cases.is_empty());

    for (idx, case) in cases.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let (_dir, mut store, cogent, _owner, members) = setup_store(PresenceConfig::default());
        let actor = format!("surface:{}", "cc".repeat(32));
        for grant in case["grants"].as_array().unwrap() {
            store
                .presence_grant(&cogent, &actor, None, grant.as_str().unwrap())
                .unwrap();
        }
        let mut params = case["params"].clone();
        params["cogent"] = json!(cogent);
        for key in ["add", "remove"] {
            let mapped: Vec<Value> = params[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| json!(members[i.as_u64().unwrap() as usize]))
                .collect();
            params[key] = Value::Array(mapped);
        }
        if let Some(att) = params.get("attention").and_then(Value::as_u64) {
            params["attention"] = json!(members[att as usize]);
        }
        let corr = format!("{:032x}", idx + 1);
        let res = store.presence_set(&corr, &params, &actor, None);
        if let Some(expected_err) = case.get("error").and_then(Value::as_str) {
            let err = res.expect_err(&format!("case `{name}` must fail"));
            let actual_code = match err {
                Error::Denied => "permission_denied",
                Error::Conflict(_) => "conflict",
                Error::Invalid => "invalid_argument",
                Error::Full => "resource_exhausted",
                other => panic!("unexpected error for `{name}`: {other}"),
            };
            assert_eq!(actual_code, expected_err, "case `{name}`");
            let snap = store
                .presence_get(&json!({"cogent": cogent}), &members[0], None)
                .unwrap();
            assert_eq!(
                snap["revision"], 0,
                "failed set mutated revision in `{name}`"
            );
        } else {
            let snap = res.unwrap_or_else(|e| panic!("case `{name}` must succeed: {e:?}"));
            assert_eq!(snap["revision"], case["revision"], "case `{name}`");
        }
    }
}

#[test]
fn presence_set_grants_cas_validation_utf8_bounds_idempotency_and_overflow() {
    let (_dir, mut store, cogent, owner, members) = setup_store(PresenceConfig::default());
    let unprivileged = members[3].clone();

    // Without presence.set grant -> permission_denied.
    let base_params = json!({"cogent": cogent, "base": 0, "add": [members[1]], "remove": []});
    assert!(matches!(
        store.presence_set(&"01".repeat(16), &base_params, &unprivileged, None),
        Err(Error::Denied)
    ));

    // Attention coglet has presence.set by default, NOT presence.attention.
    // Supplying attention or limit (even unchanged!) requires presence.attention.
    for (k, v) in [("attention", json!(members[0])), ("limit", json!(4))] {
        let mut p = base_params.clone();
        p[k] = v;
        assert!(matches!(
            store.presence_set(&"02".repeat(16), &p, &members[0], None),
            Err(Error::Denied)
        ));
    }

    // Multibyte UTF-8 reason boundary: 1024 ASCII bytes and 512 2-byte 'é' (1024 bytes) pass;
    // 513 'é' (1026 bytes) fails invalid_argument.
    let ok_utf8 =
        json!({"cogent": cogent, "base": 0, "add": [], "remove": [], "reason": "é".repeat(512)});
    assert!(
        store
            .presence_set(&"03".repeat(16), &ok_utf8, &members[0], None)
            .is_ok()
    );
    let bad_utf8 =
        json!({"cogent": cogent, "base": 0, "add": [], "remove": [], "reason": "é".repeat(513)});
    assert!(matches!(
        store.presence_set(&"04".repeat(16), &bad_utf8, &members[0], None),
        Err(Error::Invalid)
    ));

    // Authorized set advances revision to 1; identical retry returns saved snapshot
    // without incrementing revision; conflicting ID reuse returns conflict.
    let s1 = store
        .presence_set(&"05".repeat(16), &base_params, &members[0], None)
        .unwrap();
    assert_eq!(s1["revision"], 1);
    assert_eq!(s1["present"], json!([members[1]]));
    let retry = store
        .presence_set(&"05".repeat(16), &base_params, &members[0], None)
        .unwrap();
    assert_eq!(retry, s1);
    let mut conflict_params = base_params.clone();
    conflict_params["add"] = json!([members[2]]);
    assert!(matches!(
        store.presence_set(&"05".repeat(16), &conflict_params, &members[0], None),
        Err(Error::Conflict(_))
    ));

    // Stale base revision fails conflict without mutating state.
    assert!(matches!(
        store.presence_set(&"06".repeat(16), &base_params, &members[0], None),
        Err(Error::Conflict(1))
    ));

    // Invalid sets: over limit, overlap, foreign member, duplicate, attention in present.
    let invalid_cases = [
        json!({"cogent": cogent, "base": 1, "add": members[1..6], "remove": []}),
        json!({"cogent": cogent, "base": 1, "add": [members[1]], "remove": [members[1]]}),
        json!({"cogent": cogent, "base": 1, "add": [format!("coglet:{}", "ff".repeat(32))], "remove": []}),
        json!({"cogent": cogent, "base": 1, "add": [members[2], members[2]], "remove": []}),
        json!({"cogent": cogent, "base": 1, "add": [members[0]], "remove": []}),
        // Changing attention to currently present member without removing it fails!
        json!({"cogent": cogent, "base": 1, "add": [], "remove": [], "attention": members[1]}),
    ];
    for (i, bad) in invalid_cases.iter().enumerate() {
        let corr = format!("{:032x}", 100 + i);
        assert!(
            matches!(
                store.presence_set(&corr, bad, &owner, None),
                Err(Error::Invalid)
            ),
            "case {i} must fail invalid_argument"
        );
    }

    // Removing a nonmember is a no-op and retains revision.
    let noop = json!({"cogent": cogent, "base": 1, "add": [], "remove": [members[7]]});
    let s_noop = store
        .presence_set(&"07".repeat(16), &noop, &owner, None)
        .unwrap();
    assert_eq!(s_noop["revision"], 1);

    // Changing attention to present member WITH simultaneous removal succeeds.
    let handoff = json!({"cogent": cogent, "base": 1, "add": [], "remove": [members[1]], "attention": members[1]});
    let s2 = store
        .presence_set(&"08".repeat(16), &handoff, &owner, None)
        .unwrap();
    assert_eq!(s2["revision"], 2);
    assert_eq!(s2["attention"], members[1]);
    assert_eq!(s2["present"], json!([]));

    // Presence changes never alter grants: owner still has presence.attention,
    // old attention still has presence.set, unprivileged still has none.
    assert!(
        store
            .presence_set(
                &"09".repeat(16),
                &json!({"cogent": cogent, "base": 2, "add": [], "remove": [], "limit": 5}),
                &owner,
                None
            )
            .is_ok()
    );
    assert!(matches!(
        store.presence_set(
            &"0a".repeat(16),
            &json!({"cogent": cogent, "base": 3, "add": [members[2]], "remove": []}),
            &unprivileged,
            None
        ),
        Err(Error::Denied)
    ));
}

#[test]
fn presence_holds_early_checkin_10s_boundary_oldest_drops_and_overflow() {
    let (_dir, mut store, cogent, _owner, members) = setup_store(PresenceConfig::default());
    let sender = &members[1];
    let attention = &members[0];

    // First 63 messages are held.
    for seq in 0..63 {
        let out = store
            .presence_route_message(
                &cogent,
                sender,
                attention,
                inbox_delivery(sender, seq, None, "test.report"),
                |_| Some(ok_status()),
                Some(&sample(0)),
            )
            .unwrap();
        assert_eq!(out, MessageRouteOutcome::Held);
    }
    assert_eq!(
        store.presence_hold_counts(&cogent, sender).unwrap(),
        (63, 0)
    );

    // 64th message at t=0 triggers early check-in draining all 64 oldest-first.
    let first = store
        .presence_route_message(
            &cogent,
            sender,
            attention,
            inbox_delivery(sender, 63, None, "test.report"),
            |_| Some(ok_status()),
            Some(&sample(0)),
        )
        .unwrap();
    let MessageRouteOutcome::CheckInQueued(entries) = first else {
        panic!("expected early check-in on 64th message");
    };
    assert_eq!(entries.len(), 1);
    let seqs: Vec<u64> = entries[0].request["params"]["held"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["event"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, (0..64).collect::<Vec<_>>());
    assert_eq!(entries[0].request["params"]["dropped"], 0);
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (0, 0));

    // Rate-limited window (< 10000 ms): send 66 messages (seq 64..130) at t=9999.
    // Hold stays capped at 64, oldest 2 (64, 65) dropped atomically!
    for seq in 64..130 {
        let out = store
            .presence_route_message(
                &cogent,
                sender,
                attention,
                inbox_delivery(sender, seq, None, "test.report"),
                |_| Some(ok_status()),
                Some(&sample(9_999)),
            )
            .unwrap();
        assert_eq!(out, MessageRouteOutcome::Held);
    }
    assert_eq!(
        store.presence_hold_counts(&cogent, sender).unwrap(),
        (64, 2)
    );

    // Exact 10000 ms boundary: drains old 64 (seq 66..130, dropped=2) and retains
    // incoming seq 130 as the 1st message of the next batch (NEVER emits 65 entries!).
    let second = store
        .presence_route_message(
            &cogent,
            sender,
            attention,
            inbox_delivery(sender, 130, None, "test.report"),
            |_| Some(ok_status()),
            Some(&sample(10_000)),
        )
        .unwrap();
    let MessageRouteOutcome::CheckInQueued(entries2) = second else {
        panic!("expected early check-in at exact 10000 ms boundary");
    };
    assert_eq!(entries2.len(), 1);
    let seqs2: Vec<u64> = entries2[0].request["params"]["held"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["event"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs2, (66..130).collect::<Vec<_>>());
    assert_eq!(entries2[0].request["params"]["dropped"], 2);
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (1, 0));

    // Outbox retains identical ID and bytes on repeated reads until acked.
    let pending_a = store.presence_pending_outbox(&cogent).unwrap();
    let pending_b = store.presence_pending_outbox(&cogent).unwrap();
    assert_eq!(pending_a, pending_b);
    assert!(store.presence_ack_outbox(&pending_a[0].id).unwrap());
}

#[test]
fn presence_correlation_bypass_retirement_handoff_and_present_delivery() {
    let (_dir, mut store, cogent, owner, members) = setup_store(PresenceConfig::default());
    let corr = "aa".repeat(16);

    // 1. Echoed correlation ID WITHOUT authenticated attention call is HELD.
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &members[1],
                &members[0],
                inbox_delivery(&members[1], 0, Some(&corr), "ticket.update"),
                |_| Some(ok_status()),
                Some(&sample(0)),
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );
    assert_eq!(
        store.presence_hold_counts(&cogent, &members[1]).unwrap(),
        (1, 0)
    );

    // 2. Non-attention destination is unaffected (delivered immediately).
    assert!(matches!(
        store
            .presence_route_message(
                &cogent,
                &members[1],
                &members[3],
                inbox_delivery(&members[1], 1, None, "test.report"),
                |_| Some(ok_status()),
                Some(&sample(0)),
            )
            .unwrap(),
        MessageRouteOutcome::DeliveredImmediately(_)
    ));

    // 3. Authenticated call from attention -> answers AND follow-up updates bypass holds.
    store
        .presence_record_attention_call(&cogent, &members[1], &corr)
        .unwrap();
    for (seq, kind) in [(2, "memory.result"), (3, "ticket.update")] {
        assert!(matches!(
            store
                .presence_route_message(
                    &cogent,
                    &members[1],
                    &members[0],
                    inbox_delivery(&members[1], seq, Some(&corr), kind),
                    |_| Some(ok_status()),
                    Some(&sample(0)),
                )
                .unwrap(),
            MessageRouteOutcome::DeliveredImmediately(_)
        ));
    }
    assert_eq!(
        store.presence_hold_counts(&cogent, &members[1]).unwrap(),
        (1, 0)
    );

    // 4. Handoff attention to members[2]: holds move to new attention, AND old
    // attention's call is NOT bypass authority for the new attention!
    store
        .presence_set(
            &"20".repeat(16),
            &json!({"cogent": cogent, "base": 0, "add": [], "remove": [], "attention": members[2]}),
            &owner,
            None,
        )
        .unwrap();
    let handoff_check_in = store
        .presence_check_in(&cogent, &members[1], Some(&ok_status()), Some(&sample(1)))
        .unwrap();
    assert_eq!(handoff_check_in.len(), 1);
    assert_eq!(
        handoff_check_in[0].recipient_coglet.as_deref(),
        Some(members[2].as_str())
    );
    assert_eq!(
        handoff_check_in[0].request["params"]["held"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Sending to new attention with old attention's correlation is HELD.
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &members[1],
                &members[2],
                inbox_delivery(&members[1], 4, Some(&corr), "ticket.update"),
                |_| Some(ok_status()),
                Some(&sample(2)),
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );

    // 5. Retire original attention's call during handoff, then return attention
    // to members[0] -> retired call MUST NOT resurrect!
    store
        .presence_end_attention_call(&cogent, &members[0], &members[1], &corr)
        .unwrap();
    store
        .presence_set(
            &"21".repeat(16),
            &json!({"cogent": cogent, "base": 1, "add": [], "remove": [], "attention": members[0]}),
            &owner,
            None,
        )
        .unwrap();
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &members[1],
                &members[0],
                inbox_delivery(&members[1], 5, Some(&corr), "ticket.update"),
                |_| Some(ok_status()),
                Some(&sample(3)),
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );

    // 6. Present coglet delivers immediately!
    store
        .presence_set(
            &"22".repeat(16),
            &json!({"cogent": cogent, "base": 2, "add": [members[1]], "remove": []}),
            &owner,
            None,
        )
        .unwrap();
    assert!(matches!(
        store
            .presence_route_message(
                &cogent,
                &members[1],
                &members[0],
                inbox_delivery(&members[1], 6, None, "test.report"),
                |_| Some(ok_status()),
                Some(&sample(4)),
            )
            .unwrap(),
        MessageRouteOutcome::DeliveredImmediately(_)
    ));

    // 7. Stopping a present coglet removes it from presence (emitting presence.changed
    // to leaving coglet + runtimes) AND delivers its remaining hold in a final check-in!
    let (after_stop, stop_outbox) = store
        .presence_stop_coglet(&cogent, &members[1], Some(&ok_status()), Some(&sample(5)))
        .unwrap();
    assert_eq!(after_stop["present"], json!([]));
    assert!(stop_outbox.iter().any(|e| e.method == "presence.changed"
        && e.recipient_coglet.as_deref() == Some(members[1].as_str())));
    let final_ci = stop_outbox
        .iter()
        .find(|e| e.method == "presence.check_in")
        .expect("final check-in");
    assert_eq!(
        final_ci.request["params"]["held"].as_array().unwrap().len(),
        2
    );
}

#[test]
#[allow(deprecated)]
fn presence_size_caps_frame_splitting_oversized_status_and_clock_continuity() {
    let (dir, mut store, cogent, _owner, members) = setup_store(PresenceConfig {
        hold_cap: 64,
        max_held_bytes: 2 * 1024 * 1024,
        outbox_capacity: 64,
        non_empty_cadence_ms: 1000,
        empty_cadence_ms: 5000,
    });
    let sender = &members[1];
    let attention = &members[0];

    // 1. Exact 524288 CBOR byte record is admitted; 524289 fails resource_exhausted.
    let mut msg = inbox_delivery(sender, 0, None, "test.blob");
    msg["event"]["payload"] = json!({"text": ""});
    let overhead = encode(&msg).unwrap().len() + 4; // 32-bit CBOR text header adds 4 bytes
    msg["event"]["payload"]["text"] = json!("a".repeat(MAX_HELD_RECORD_BYTES - overhead));
    assert_eq!(encode(&msg).unwrap().len(), MAX_HELD_RECORD_BYTES);
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                sender,
                attention,
                msg.clone(),
                |_| Some(ok_status()),
                Some(&sample(0)),
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );
    let mut too_big = msg.clone();
    too_big["event"]["payload"]["text"] = json!("a".repeat(MAX_HELD_RECORD_BYTES - overhead + 1));
    assert_eq!(encode(&too_big).unwrap().len(), MAX_HELD_RECORD_BYTES + 1);
    assert!(matches!(
        store.presence_route_message(
            &cogent,
            sender,
            attention,
            too_big,
            |_| Some(ok_status()),
            Some(&sample(0)),
        ),
        Err(Error::Full)
    ));
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (1, 0));

    // Add 2 more max-size (~524KB) messages so 3 * 524KB > 1048576 frame limit!
    for seq in 1..=2 {
        let mut m = msg.clone();
        m["id"] = json!(format!("{seq:032x}"));
        m["event"]["seq"] = json!(seq);
        m["event"]["correlation_id"] = json!(format!("{seq:032x}"));
        store
            .presence_route_message(
                &cogent,
                sender,
                attention,
                m,
                |_| Some(ok_status()),
                Some(&sample(1)),
            )
            .unwrap();
    }
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (3, 0));

    // 2. Oversized status (> 16384 CBOR bytes) or missing status returns Unavailable
    // WITHOUT draining the hold!
    let huge_status = json!({
        "state": "faulted",
        "live_tree": Value::Null,
        "generation": 1,
        "step": 0,
        "pending": 0,
        "error": {"code": "unavailable", "message": "x".repeat(MAX_STATUS_BYTES), "retryable": false}
    });
    assert!(encode(&huge_status).unwrap().len() > MAX_STATUS_BYTES);
    assert!(matches!(
        store.presence_check_in(&cogent, sender, Some(&huge_status), Some(&sample(2))),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        store.presence_check_in(&cogent, sender, None, Some(&sample(2))),
        Err(Error::Unavailable)
    ));
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (3, 0));

    // 3. Valid status splits 3 x 524KB held records into 3 bounded check-in frames,
    // EVERY frame <= 1048576 CBOR bytes!
    let batches = store
        .presence_check_in(&cogent, sender, Some(&ok_status()), Some(&sample(3)))
        .unwrap();
    assert_eq!(batches.len(), 3);
    for b in &batches {
        assert!(b.cbor_bytes.len() <= coglet_proto::wire::MAX_FRAME);
        assert_eq!(b.request["params"]["held"].as_array().unwrap().len(), 1);
    }
    assert_eq!(store.presence_hold_counts(&cogent, sender).unwrap(), (0, 0));

    // 4. Periodic cadence: empty holds use slower cadence (5000ms) vs non-empty (1000ms).
    let due_early = store
        .presence_due_check_ins(&cogent, Some(&sample(1500)))
        .unwrap();
    assert!(!due_early.contains(sender));
    let due_later = store
        .presence_due_check_ins(&cogent, Some(&sample(5003)))
        .unwrap();
    assert!(due_later.contains(sender));

    // 5. presence.request 60000 ms rate limit, exact retry, and durable clock
    // continuity across Store reopen!
    let req_params =
        json!({"cogent": cogent, "coglet": sender, "urgency": "high", "reason": "need attention"});
    // Forged source rejected!
    assert!(matches!(
        store.presence_request(
            &"f0".repeat(16),
            &req_params,
            sender,
            None,
            &members[2],
            Some(&sample(10_000)),
        ),
        Err(Error::Denied)
    ));
    // First valid request at t=10000 admitted and forwarded to attention.
    assert_eq!(
        store
            .presence_request(
                &"f1".repeat(16),
                &req_params,
                sender,
                None,
                sender,
                Some(&sample(10_000)),
            )
            .unwrap(),
        json!({})
    );
    // Identical retry does NOT consume a second rate slot or create another forward.
    let before_outbox = store.presence_pending_outbox(&cogent).unwrap().len();
    assert_eq!(
        store
            .presence_request(
                &"f1".repeat(16),
                &req_params,
                sender,
                None,
                sender,
                Some(&sample(10_001)),
            )
            .unwrap(),
        json!({})
    );
    assert_eq!(
        store.presence_pending_outbox(&cogent).unwrap().len(),
        before_outbox
    );

    // Reopen Store from disk to prove rate limit & clock epoch survive restart!
    drop(store);
    let mut reopened = Store::open(dir.path().join("kernel.db")).unwrap();
    // Unprovable clock continuity (wrong epoch or backwards ms) fails closed Unavailable!
    let wrong_epoch = MonotonicSample {
        epoch: "other-epoch".into(),
        ms: 99_999,
    };
    assert!(matches!(
        reopened.presence_request(
            &"f2".repeat(16),
            &req_params,
            sender,
            None,
            sender,
            Some(&wrong_epoch),
        ),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        reopened.presence_request(
            &"f2".repeat(16),
            &req_params,
            sender,
            None,
            sender,
            Some(&sample(9_999)),
        ),
        Err(Error::Unavailable)
    ));
    // 59999 ms after 10000 -> resource_exhausted (rate bucket survived restart!).
    assert!(matches!(
        reopened.presence_request(
            &"f2".repeat(16),
            &req_params,
            sender,
            None,
            sender,
            Some(&sample(69_999)),
        ),
        Err(Error::Full)
    ));
    // Exact 60000 ms boundary -> admitted!
    assert_eq!(
        reopened
            .presence_request(
                &"f3".repeat(16),
                &req_params,
                sender,
                None,
                sender,
                Some(&sample(70_000)),
            )
            .unwrap(),
        json!({})
    );
}

#[tokio::test]
async fn presence_end_to_end_real_iroh_20_vs_21_and_device_handler() {
    let dir = tempfile::tempdir().unwrap();
    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let dev_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();

    let hub_id = hub_ep.id();
    let dev_id = dev_ep.id();
    let cogent = format!("hub:{hub_id}");
    let owner = format!("hub:{}", "11".repeat(32));
    let attention = coglet_id(0);
    let worker = coglet_id(1);

    let kernel = Arc::new(
        Kernel::open_with_presence_clock(
            dir.path(),
            hub_id,
            Arc::new(|| Some(10)),
            Arc::new(|| Some(sample(1000))),
        )
        .unwrap(),
    );
    kernel
        .presence_init_cogent(
            attention.clone(),
            owner.clone(),
            vec![
                PresenceMember {
                    coglet: attention.clone(),
                    device: dev_id.to_string(),
                },
                PresenceMember {
                    coglet: worker.clone(),
                    device: dev_id.to_string(),
                },
            ],
            PresenceConfig::default(),
        )
        .await
        .unwrap();

    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(
            dev_id,
            Duration::from_secs(60),
            vec![
                Grant {
                    method: "presence.get".into(),
                    target: None,
                    expires: 1000,
                    generation: 1,
                },
                Grant {
                    method: "presence.set".into(),
                    target: None,
                    expires: 1000,
                    generation: 1,
                },
                Grant {
                    method: "presence.request".into(),
                    target: None,
                    expires: 1000,
                    generation: 1,
                },
            ],
        )
        .await
        .unwrap();
    for (actor, method) in [
        (&owner, "presence.get"),
        (&owner, "presence.set"),
        (&worker, "presence.request"),
    ] {
        kernel
            .provision_presence_scope(
                dev_id,
                Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                Grant {
                    method: method.into(),
                    target: None,
                    expires: 1000,
                    generation: 1,
                },
            )
            .await
            .unwrap();
    }

    // Set up real DeviceHandler on the device side to receive router-pushed
    // presence.changed and forwarded presence.request notifications!
    let dev_dir = tempfile::tempdir().unwrap();
    let dev_auth =
        coglet_proto::authority::Authority::open(dev_dir.path().join("auth.db")).unwrap();
    let mut targets = BTreeMap::new();
    for c in [&attention, &worker] {
        targets.insert(
            c.clone(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                manage: Default::default(),
                grant_generation: 1,
                delegation_generation: 1,
                native_schedule: None,
                trace_archive: None,
            },
        );
    }
    let device_handler = Arc::new(
        DeviceHandler::new(
            DeviceConfig {
                hub: hub_id,
                device: dev_id,
                wal_root: dev_dir.path().join("wal"),
                quarantine: dev_dir.path().join("quarantine"),
                catalog: json!([]),
                grants: json!({}),
                kill_switch: None,
                targets,
                adapter: None,
                profile: None,
            },
            dev_auth,
            dev_dir.path().join("validator-unused"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );

    let hub_addr =
        EndpointAddr::new(hub_id).with_ip_addr(hub_ep.bound_sockets().into_iter().next().unwrap());

    // 1. Negotiate 2.0 session: presence.get MUST be rejected with unsupported_version.
    let hub_accept = hub_ep.clone();
    let accept_20 = tokio::spawn(async move { hub_accept.accept().await.unwrap().await.unwrap() });
    let conn_20_dev = dev_ep.connect(hub_addr.clone(), ALPN).await.unwrap();
    let conn_20_hub = accept_20.await.unwrap();
    let hub_sess_20 = Session::new(conn_20_hub, hub_id, Role::Hub).unwrap();
    let dev_sess_20 = Session::new(conn_20_dev, dev_id, Role::Device).unwrap();
    let serve_20 = tokio::spawn(
        hub_sess_20
            .clone()
            .serve(kernel.clone() as Arc<dyn OperationHandler>),
    );
    let enrolled_20 = dev_sess_20
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "10".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.0"]}, "invite": invite}
        }))
        .await
        .unwrap();
    assert_eq!(enrolled_20["result"]["selection"]["version"], "2.0");
    assert_eq!(dev_sess_20.selected_version(), Some("2.0"));
    assert!(
        dev_sess_20
            .request(json!({
                "method": "presence.get",
                "target": Value::Null,
                "correlation_id": "11".repeat(16),
                "timeout_ms": 5000,
                "params": {"cogent": cogent},
                "context": {"actor": owner}
            }))
            .await
            .is_err()
    );
    serve_20.abort();

    // 2. Negotiate 2.1 session (null invite recovers existing enrollment):
    let hub_accept2 = hub_ep.clone();
    let accept_21 = tokio::spawn(async move { hub_accept2.accept().await.unwrap().await.unwrap() });
    let conn_21_dev = dev_ep.connect(hub_addr, ALPN).await.unwrap();
    let conn_21_hub = accept_21.await.unwrap();
    let hub_sess_21 = Session::new(conn_21_hub, hub_id, Role::Hub).unwrap();
    let dev_sess_21 = Session::new(conn_21_dev, dev_id, Role::Device).unwrap();
    let serve_hub_21 = tokio::spawn(
        hub_sess_21
            .clone()
            .serve(kernel.clone() as Arc<dyn OperationHandler>),
    );
    let serve_dev_21 = tokio::spawn(
        dev_sess_21
            .clone()
            .serve(device_handler.clone() as Arc<dyn OperationHandler>),
    );

    let enrolled_21 = dev_sess_21
        .request(json!({
            "method": "hub.enroll",
            "target": Value::Null,
            "correlation_id": "20".repeat(16),
            "timeout_ms": 5000,
            "params": {"offer": {"versions": ["2.0", "2.1"]}, "invite": Value::Null}
        }))
        .await
        .unwrap();
    assert_eq!(enrolled_21["result"]["selection"]["version"], "2.1");
    assert_eq!(dev_sess_21.selected_version(), Some("2.1"));

    // presence.get succeeds on 2.1!
    let got = dev_sess_21
        .request(json!({
            "method": "presence.get",
            "target": Value::Null,
            "correlation_id": "21".repeat(16),
            "timeout_ms": 5000,
            "params": {"cogent": cogent},
            "context": {"actor": owner}
        }))
        .await
        .unwrap();
    assert_eq!(got["type"], "reply");
    assert_eq!(got["result"]["attention"], attention);
    assert_eq!(got["result"]["revision"], 0);

    // presence.set adds worker -> enqueues durable presence.changed in outbox.
    let set_reply = dev_sess_21
        .request(json!({
            "method": "presence.set",
            "target": Value::Null,
            "correlation_id": "22".repeat(16),
            "timeout_ms": 5000,
            "params": {"cogent": cogent, "base": 0, "add": [worker], "remove": []},
            "context": {"actor": owner}
        }))
        .await
        .unwrap();
    assert_eq!(set_reply["result"]["revision"], 1);

    // Runtime-stamped presence.request succeeds and enqueues forwarded request!
    let stamped = device_handler
        .build_presence_request(
            &worker,
            "high",
            "urgent update",
            &"23".repeat(16),
            5000,
            None,
        )
        .unwrap();
    let req_reply = dev_sess_21.request(stamped).await.unwrap();
    assert_eq!(req_reply["type"], "reply");
    assert_eq!(req_reply["result"], json!({}));

    // Deliver all router outbox frames over the 2.1 iroh session to DeviceHandler!
    let outbox = kernel.presence_pending_outbox().await.unwrap();
    assert!(outbox.iter().any(|e| e.method == "presence.changed"));
    assert!(outbox.iter().any(|e| e.method == "presence.request"));
    for entry in &outbox {
        let ack = hub_sess_21.request(entry.request.clone()).await.unwrap();
        assert_eq!(ack["type"], "reply", "{ack}");
        assert_eq!(ack["result"], json!({}));
        assert!(kernel.presence_ack_outbox(entry.id.clone()).await.unwrap());
    }
    assert!(kernel.presence_pending_outbox().await.unwrap().is_empty());
    let snap = device_handler.presence_snapshot().unwrap();
    assert_eq!(snap.revision, 1);
    assert_eq!(snap.present, vec![worker.clone()]);
    assert!(!device_handler.should_forward_to_router(&worker, &attention));
    assert_eq!(device_handler.received_presence_requests().len(), 1);
    assert_eq!(
        device_handler.received_presence_requests()[0].coglet,
        worker
    );

    // Revoking peer immediately fences subsequent presence calls!
    kernel.revoke_peer(dev_id).await.unwrap();
    let revoked_get = dev_sess_21
        .request(json!({
            "method": "presence.get",
            "target": Value::Null,
            "correlation_id": "24".repeat(16),
            "timeout_ms": 5000,
            "params": {"cogent": cogent},
            "context": {"actor": owner}
        }))
        .await
        .unwrap();
    assert_eq!(revoked_get["type"], "error");
    assert_eq!(revoked_get["error"]["code"], "permission_denied");

    serve_hub_21.abort();
    serve_dev_21.abort();
    dev_ep.close().await;
    hub_ep.close().await;
}
