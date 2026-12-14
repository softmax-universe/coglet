//! Comprehensive ADR-0046 deterministic verification suite:
//! - Parity with EVERY case in `spec/fixtures/peering/authority.fixture`
//! - 4-layer authority intersection (no widening by peer or wire claims)
//! - ADR-0038 private provenance classification, non-disclosure, forbidden exports
//! - Outbound once-mapped deadline retention, permanent text-free tombstones,
//!   atomic inbox/tombstone/audit commit & rollback on audit failure
//! - Softmax outage: cross-router fails closed, mini-local direct low-risk succeeds
//! - Local latched kill isolation on both routers & fresh grants after reset
//! - End-to-end real iroh `coglet/peering/0` mutual enrollment, route, & revocation
use coglet_hub::{
    Error, Store,
    peering::{
        ActorOwnerBinding, AuthorityLayer, LocalDirectGrant, OriginBinding, PeerLinkPin,
        PeerRoutePin, PeeringLimits, PeeringRouter, PrivateClassification, RouteAdmissionInput,
    },
};
use coglet_proto::peering::{PEERING_ALPN, PeeringHandler, PeeringSession};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn hub_id(c: &str) -> String {
    format!("hub:{}", c.repeat(64))
}

fn coglet_id(c: &str) -> String {
    format!("coglet:{}", c.repeat(64))
}

#[allow(clippy::too_many_arguments)]
fn setup_authorized_store(
    dir: &tempfile::TempDir,
    household: &str,
    sender: &str,
    receiver: &str,
    attending: &str,
    origin: &str,
    target: &str,
    actor: &str,
    ticket: Option<&str>,
    capability: &str,
) -> (Store, PeerRoutePin) {
    let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
    store
        .peering_pin_link(&PeerLinkPin {
            household: household.into(),
            local_router: receiver.into(),
            remote_router: sender.into(),
            attending: attending.into(),
        })
        .unwrap();
    let route = PeerRoutePin {
        household: household.into(),
        sender: sender.into(),
        receiver: receiver.into(),
        origin: origin.into(),
        target: target.into(),
        capability: capability.into(),
    };
    store.peering_pin_route(&route).unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: sender.into(),
            origin: origin.into(),
            actor: actor.into(),
            ticket: ticket.map(str::to_owned),
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, capability, true)
            .unwrap();
    }
    (store, route)
}

#[test]
fn peering_authority_matches_all_spec_oracle_fixture_cases() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest.join("../../spec/fixtures/peering/authority.fixture");
    let cases: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
    assert!(!cases.is_empty());

    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let request = &case["request"];
        let state = &case["state"];
        let expected = case["result"].as_str().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("kernel.db")).unwrap();

        let local_router = state["local_router"].as_str().unwrap();
        let transport_peer = state["transport_peer"].as_str().unwrap();
        let household = state["household"].as_str().unwrap();
        let attending = state["attending"].as_str().unwrap();
        if local_router != transport_peer
            && (attending == local_router || attending == transport_peer)
        {
            store
                .peering_pin_link(&PeerLinkPin {
                    household: household.into(),
                    local_router: local_router.into(),
                    remote_router: transport_peer.into(),
                    attending: attending.into(),
                })
                .unwrap();
        }

        let route_arr = state["route"].as_array().unwrap();
        let route_pin = PeerRoutePin {
            household: route_arr[0].as_str().unwrap().into(),
            sender: route_arr[1].as_str().unwrap().into(),
            receiver: route_arr[2].as_str().unwrap().into(),
            origin: route_arr[3].as_str().unwrap().into(),
            target: route_arr[4].as_str().unwrap().into(),
            capability: route_arr[5].as_str().unwrap().into(),
        };
        store.peering_pin_route(&route_pin).unwrap();

        let origin_binding = state["origin_binding"].as_array().unwrap();
        if origin_binding.len() == 4 {
            store
                .peering_pin_origin_binding(&OriginBinding {
                    sender: origin_binding[0].as_str().unwrap().into(),
                    origin: origin_binding[1].as_str().unwrap().into(),
                    actor: origin_binding[2].as_str().unwrap().into(),
                    ticket: origin_binding[3].as_str().map(str::to_owned),
                })
                .unwrap();
        }

        for (layer_enum, key) in [
            (AuthorityLayer::SendingPolicy, "sending_policy"),
            (AuthorityLayer::ReceivingPolicy, "receiving_policy"),
            (AuthorityLayer::Delegation, "delegation"),
            (AuthorityLayer::AdapterGrants, "adapter_grants"),
        ] {
            for cap in state[key].as_array().unwrap() {
                store
                    .peering_set_layer_grant(layer_enum, cap.as_str().unwrap(), true)
                    .unwrap();
            }
        }

        if let Some(priv_obj) = state["private_record"].as_object() {
            store
                .peering_set_private_classification(
                    &route_pin,
                    &PrivateClassification::Private {
                        source: priv_obj["source"].as_str().unwrap().into(),
                        owner: priv_obj["owner"].as_str().unwrap().into(),
                        epoch: priv_obj["epoch"].as_u64().unwrap(),
                        active: state["private_active"].as_bool().unwrap(),
                    },
                )
                .unwrap();
        } else {
            store
                .peering_set_private_classification(&route_pin, &PrivateClassification::Public)
                .unwrap();
        }

        if let Some(ao) = state["actor_owner"].as_array() {
            store
                .peering_set_actor_owner_binding(
                    &ActorOwnerBinding {
                        actor: ao[0].as_str().unwrap().into(),
                        owner: ao[1].as_str().unwrap().into(),
                        source: ao[2].as_str().unwrap().into(),
                        epoch: ao[3].as_u64().unwrap(),
                    },
                    true,
                )
                .unwrap();
        }

        if state["killed"].as_bool().unwrap() {
            store.peering_latch_local_kill().unwrap();
        }

        let input = RouteAdmissionInput {
            mutual_enrollment: state["mutual_enrollment"].as_bool().unwrap(),
            transport_peer_hub: transport_peer.into(),
            local_router_hub: local_router.into(),
            authority_current: state["authority_current"].as_bool().unwrap(),
            receiver_logical_now: state["clock_mapped"]
                .as_bool()
                .unwrap()
                .then(|| state["now"].as_u64().unwrap()),
            limits: PeeringLimits::default(),
        };

        let outcome = store.peering_admit_route(&input, request);
        let actual = match outcome {
            Ok(reply) => {
                assert_eq!(reply["method"], "peer.accepted");
                "accepted"
            }
            Err(Error::Unauthenticated) => "unauthenticated",
            Err(Error::DeadlineExceeded) => "deadline_exceeded",
            Err(Error::Denied) => "permission_denied",
            Err(other) => panic!("case `{name}` unexpected error: {other}"),
        };
        assert_eq!(actual, expected, "spec authority fixture case `{name}`");
    }
}

#[test]
fn peering_revocation_blocked_io_fencing_privacy_nondisclosure_and_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let household = "2".repeat(32);
    let sender = hub_id("a");
    let receiver = hub_id("b");
    let origin = coglet_id("c");
    let target = coglet_id("d");
    let actor = "f".repeat(64);
    let ticket = "4".repeat(32);
    let source = format!("surface:{}", "e".repeat(64));

    let (mut store, route) = setup_authorized_store(
        &dir,
        &household,
        &sender,
        &receiver,
        &sender,
        &origin,
        &target,
        &actor,
        Some(&ticket),
        "memory.export_answer",
    );
    store
        .peering_set_private_classification(
            &route,
            &PrivateClassification::Private {
                source: source.clone(),
                owner: target.clone(),
                epoch: 2,
                active: true,
            },
        )
        .unwrap();
    store
        .peering_set_actor_owner_binding(
            &ActorOwnerBinding {
                actor: actor.clone(),
                owner: target.clone(),
                source: source.clone(),
                epoch: 2,
            },
            true,
        )
        .unwrap();

    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: sender.clone(),
        local_router_hub: receiver.clone(),
        authority_current: true,
        receiver_logical_now: Some(500),
        limits: PeeringLimits::default(),
    };

    // 1. Authorized owner-scoped answer export succeeds.
    let valid_req = json!({
        "method": "peer.route",
        "correlation_id": "31".repeat(16),
        "household": household,
        "sender": sender,
        "receiver": receiver,
        "origin": origin,
        "target": target,
        "actor": actor,
        "ticket": ticket,
        "capability": "memory.export_answer",
        "deadline": 1000,
        "payload": {"answer": "private summary"},
        "private": {"source": source, "owner": target, "epoch": 2}
    });
    assert_eq!(
        store.peering_admit_route(&input, &valid_req).unwrap()["method"],
        "peer.accepted"
    );
    // Audit MUST be metadata-only: never contains private payload text!
    let audit_text = serde_json::to_string(&store.audit().unwrap()).unwrap();
    assert!(!audit_text.contains("private summary"));

    // 2. While work is queued (simulating blocked I/O), fencing the private
    // source immediately blocks dequeue, disclosure, AND retained-receipt lookup!
    store
        .peering_set_private_classification(
            &route,
            &PrivateClassification::Private {
                source: source.clone(),
                owner: target.clone(),
                epoch: 2,
                active: false,
            },
        )
        .unwrap();
    assert!(matches!(
        store.peering_dequeue_authorized(true),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.peering_authorize_disclosure(
            &route,
            &actor,
            Some(&ticket),
            valid_req.get("private"),
            true,
        ),
        Err(Error::Denied)
    ));
    // Re-sending identical request also fails permission_denied (does NOT disclose
    // retained receipt once authority/private source is fenced!).
    assert!(matches!(
        store.peering_admit_route(&input, &valid_req),
        Err(Error::Denied)
    ));

    // 3. Mixed/unclassifiable records fail closed with identical permission_denied.
    store
        .peering_set_private_classification(&route, &PrivateClassification::MixedOrUnclassifiable)
        .unwrap();
    assert!(matches!(
        store.peering_admit_route(&input, &valid_req),
        Err(Error::Denied)
    ));

    // 4. Forbidden bulk store / raw audio / camera export capabilities are denied
    // even if someone provisioned all 4 policy layers!
    for forbidden in ["store.bulk_export", "speech.raw_audio", "camera.export"] {
        let bad_route = PeerRoutePin {
            capability: forbidden.into(),
            ..route.clone()
        };
        store.peering_pin_route(&bad_route).unwrap();
        for layer in AuthorityLayer::ALL {
            store
                .peering_set_layer_grant(layer, forbidden, true)
                .unwrap();
        }
        let bad_req = json!({
            "method": "peer.route",
            "correlation_id": "32".repeat(16),
            "household": household,
            "sender": sender,
            "receiver": receiver,
            "origin": origin,
            "target": target,
            "actor": actor,
            "ticket": ticket,
            "capability": forbidden,
            "deadline": 1000,
            "payload": {}
        });
        assert!(matches!(
            store.peering_admit_route(&input, &bad_req),
            Err(Error::Denied)
        ));
    }

    // 5. `memory.export_answer` NEVER authorizes `memory.write_shared` (separate grant).
    let shared_req = json!({
        "method": "peer.route",
        "correlation_id": "33".repeat(16),
        "household": household,
        "sender": sender,
        "receiver": receiver,
        "origin": origin,
        "target": target,
        "actor": actor,
        "ticket": ticket,
        "capability": "memory.write_shared",
        "deadline": 1000,
        "payload": {"key": "k", "value": "v"}
    });
    assert!(matches!(
        store.peering_admit_route(&input, &shared_req),
        Err(Error::Denied)
    ));
}

#[test]
fn independent_runtime_epochs_require_explicit_once_only_mapping() {
    // Captured Mini deadline, with synthetic independent receiving epochs.
    // This reproduces the failure mechanism, not the unobserved live host clock.
    for offset in [8_000_000_000_i64, -900_000, 0] {
        let dir = tempfile::tempdir().unwrap();
        let household = "2".repeat(32);
        let sender = hub_id("a");
        let receiver = hub_id("b");
        let origin = coglet_id("c");
        let target = coglet_id("d");
        let actor = "f".repeat(64);
        let mut outgoing = Store::open(dir.path().join("sender.db")).unwrap();
        outgoing
            .peering_pin_link(&PeerLinkPin {
                household: household.clone(),
                local_router: sender.clone(),
                remote_router: receiver.clone(),
                attending: sender.clone(),
            })
            .unwrap();
        outgoing
            .peering_pin_route(&PeerRoutePin {
                household: household.clone(),
                sender: sender.clone(),
                receiver: receiver.clone(),
                origin: origin.clone(),
                target: target.clone(),
                capability: "home.query".into(),
            })
            .unwrap();
        outgoing
            .peering_set_layer_grant(AuthorityLayer::SendingPolicy, "home.query", true)
            .unwrap();
        let (mut incoming, _) = setup_authorized_store(
            &dir,
            &household,
            &sender,
            &receiver,
            &sender,
            &origin,
            &target,
            &actor,
            None,
            "home.query",
        );
        let request = json!({
            "method": "peer.route", "correlation_id": "41".repeat(16),
            "household": household, "sender": sender, "receiver": receiver,
            "origin": origin, "target": target, "actor": actor,
            "capability": "home.query", "deadline": 15_946_490, "payload": {"q": "temp"}
        });
        let mapped_deadline = (15_946_490_i64 + offset) as u64;
        let mut input = RouteAdmissionInput {
            mutual_enrollment: true,
            transport_peer_hub: sender,
            local_router_hub: receiver,
            authority_current: true,
            receiver_logical_now: Some(mapped_deadline - 1),
            limits: PeeringLimits::default(),
        };
        if offset > 0 {
            // A zero-offset request is already expired in this independent epoch.
            assert!(matches!(
                incoming.peering_admit_route(&input, &request),
                Err(Error::DeadlineExceeded)
            ));
            assert_eq!(incoming.peering_inbox_len().unwrap(), 0);
            assert_eq!(incoming.peering_receipt_count().unwrap(), 0);
        }
        let mapped = outgoing
            .peering_prepare_outbound_route(true, request.clone(), Some(offset))
            .unwrap();
        assert_eq!(mapped.request["deadline"], mapped_deadline);
        let retry = outgoing
            .peering_prepare_outbound_route(true, request, Some(offset + 123))
            .unwrap();
        assert_eq!(
            mapped.cbor_bytes, retry.cbor_bytes,
            "retained deadlines are never renewed"
        );
        // Boundary refusal consumes no receiving ID; one microsecond before is valid.
        input.receiver_logical_now = Some(mapped_deadline);
        assert!(matches!(
            incoming.peering_admit_route(&input, &mapped.request),
            Err(Error::DeadlineExceeded)
        ));
        assert_eq!(incoming.peering_receipt_count().unwrap(), 0);
        input.receiver_logical_now = Some(mapped_deadline - 1);
        assert_eq!(
            incoming
                .peering_admit_route(&input, &mapped.request)
                .unwrap()["method"],
            "peer.accepted"
        );
    }
}

#[test]
fn peering_outbound_once_mapped_deadline_dedup_capacity_and_audit_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let household = "2".repeat(32);
    let sender = hub_id("a");
    let receiver = hub_id("b");
    let origin = coglet_id("c");
    let target = coglet_id("d");
    let actor = "f".repeat(64);

    // Sender store: pin link where sender is local_router!
    let mut sender_store = Store::open(dir.path().join("sender.db")).unwrap();
    sender_store
        .peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: sender.clone(),
            remote_router: receiver.clone(),
            attending: sender.clone(),
        })
        .unwrap();
    sender_store
        .peering_pin_route(&PeerRoutePin {
            household: household.clone(),
            sender: sender.clone(),
            receiver: receiver.clone(),
            origin: origin.clone(),
            target: target.clone(),
            capability: "home.query".into(),
        })
        .unwrap();
    sender_store
        .peering_set_layer_grant(AuthorityLayer::SendingPolicy, "home.query", true)
        .unwrap();

    let raw_req = json!({
        "method": "peer.route",
        "correlation_id": "41".repeat(16),
        "household": household,
        "sender": sender,
        "receiver": receiver,
        "origin": origin,
        "target": target,
        "actor": actor,
        "capability": "home.query",
        "deadline": 1000,
        "payload": {"q": "temp"}
    });

    // Offline peer -> fails closed (NO offline cross-router queue!).
    assert!(matches!(
        sender_store.peering_prepare_outbound_route(false, raw_req.clone(), Some(50)),
        Err(Error::Unavailable)
    ));
    // Missing clock mapping -> fails deadline_exceeded!
    assert!(matches!(
        sender_store.peering_prepare_outbound_route(true, raw_req.clone(), None),
        Err(Error::DeadlineExceeded)
    ));
    // Mapped ONCE with offset +50 -> deadline=1050 retained; retry with different
    // offset (+999) returns EXACT persisted bytes (deadline STILL 1050, never remapped!).
    let p1 = sender_store
        .peering_prepare_outbound_route(true, raw_req.clone(), Some(50))
        .unwrap();
    assert_eq!(p1.request["deadline"], 1050);
    let p2 = sender_store
        .peering_prepare_outbound_route(true, raw_req.clone(), Some(999))
        .unwrap();
    assert_eq!(p1.cbor_bytes, p2.cbor_bytes);
    assert_eq!(p2.request["deadline"], 1050);

    // Conflicting reuse of correlation_id on sender fails conflict!
    let mut conflicting = raw_req.clone();
    conflicting["payload"] = json!({"q": "different"});
    assert!(matches!(
        sender_store.peering_prepare_outbound_route(true, conflicting, Some(50)),
        Err(Error::Conflict(_))
    ));

    // Receiver store: test audit failure rollback (consumes NO ID!) and tombstone capacity.
    let recv_dir = tempfile::tempdir().unwrap();
    let (mut recv_store, _route) = setup_authorized_store(
        &recv_dir,
        &household,
        &sender,
        &receiver,
        &sender,
        &origin,
        &target,
        &actor,
        None,
        "home.query",
    );
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: sender.clone(),
        local_router_hub: receiver.clone(),
        authority_current: true,
        receiver_logical_now: Some(500),
        limits: PeeringLimits {
            max_pending_inbox: 10,
            max_receipt_tombstones: 1,
            max_inbox_bytes: 1024 * 1024,
        },
    };

    // Inject audit failure via temporary SQLite trigger -> rollback consumes NO ID!
    let raw_conn = Connection::open(recv_dir.path().join("kernel.db")).unwrap();
    raw_conn
        .execute_batch(
            "CREATE TRIGGER fail_audit_once BEFORE INSERT ON audit
             BEGIN SELECT RAISE(ABORT, 'injected audit failure'); END;",
        )
        .unwrap();
    assert!(recv_store.peering_admit_route(&input, &p1.request).is_err());
    assert_eq!(recv_store.peering_inbox_len().unwrap(), 0);
    assert_eq!(recv_store.peering_receipt_count().unwrap(), 0);

    // Remove injected audit fault: the SAME correlation ID succeeds cleanly!
    raw_conn
        .execute_batch("DROP TRIGGER fail_audit_once;")
        .unwrap();
    assert_eq!(
        recv_store.peering_admit_route(&input, &p1.request).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(recv_store.peering_inbox_len().unwrap(), 1);
    assert_eq!(recv_store.peering_receipt_count().unwrap(), 1);

    // Identical retry returns retained peer.accepted without duplicating inbox!
    assert_eq!(
        recv_store.peering_admit_route(&input, &p1.request).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(recv_store.peering_inbox_len().unwrap(), 1);

    // Conflicting reuse of same correlation ID returns conflict!
    let mut bad_reuse = p1.request.clone();
    bad_reuse["payload"] = json!({"q": "forged"});
    assert!(matches!(
        recv_store.peering_admit_route(&input, &bad_reuse),
        Err(Error::Conflict(_))
    ));

    // Tombstone capacity (max_receipt_tombstones = 1) fails closed resource_exhausted
    // instead of evicting existing identities!
    let mut second_req = p1.request.clone();
    second_req["correlation_id"] = json!("42".repeat(16));
    assert!(matches!(
        recv_store.peering_admit_route(&input, &second_req),
        Err(Error::Full)
    ));
    // Tombstones are immutable & non-deletable even at SQLite level!
    assert!(
        raw_conn
            .execute("DELETE FROM peering_receipts", [])
            .is_err()
    );
}

#[test]
fn peering_outage_local_direct_calls_and_local_kill_isolation() {
    let server_dir = tempfile::tempdir().unwrap();
    let mini_dir = tempfile::tempdir().unwrap();

    let household = "2".repeat(32);
    let server_hub = hub_id("a");
    let mini_hub = hub_id("b");
    let origin = coglet_id("c");
    let target = coglet_id("d");
    let actor = "f".repeat(64);

    let mut server = Store::open(server_dir.path().join("kernel.db")).unwrap();
    let (mut mini, _route) = setup_authorized_store(
        &mini_dir,
        &household,
        &server_hub,
        &mini_hub,
        &server_hub,
        &origin,
        &target,
        &actor,
        None,
        "home.query",
    );

    // Provision server link & route for cross-router sending.
    server
        .peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: server_hub.clone(),
            remote_router: mini_hub.clone(),
            attending: server_hub.clone(),
        })
        .unwrap();
    server
        .peering_pin_route(&PeerRoutePin {
            household: household.clone(),
            sender: server_hub.clone(),
            receiver: mini_hub.clone(),
            origin: origin.clone(),
            target: target.clone(),
            capability: "home.query".into(),
        })
        .unwrap();
    server
        .peering_set_layer_grant(AuthorityLayer::SendingPolicy, "home.query", true)
        .unwrap();

    // Provision independent mini-local low-risk direct call (room-voice).
    mini.peering_set_local_risk("speech.room_voice", true)
        .unwrap();
    mini.peering_set_local_risk("admin.high_risk", false)
        .unwrap();
    let local_grant = LocalDirectGrant {
        actor: actor.clone(),
        coglet: target.clone(),
        capability: "speech.room_voice".into(),
    };
    mini.peering_grant_local_direct(&local_grant).unwrap();

    // 1. Softmax outage / partition:
    // Cross-router intent fails closed (no offline queue), while mini-local
    // room-voice direct call continues to succeed!
    let cross_req = json!({
        "method": "peer.route",
        "correlation_id": "51".repeat(16),
        "household": household,
        "sender": server_hub,
        "receiver": mini_hub,
        "origin": origin,
        "target": target,
        "actor": actor,
        "capability": "home.query",
        "deadline": 1000,
        "payload": {}
    });
    assert!(matches!(
        server.peering_prepare_outbound_route(false, cross_req.clone(), Some(0)),
        Err(Error::Unavailable)
    ));
    assert!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "speech.room_voice")
            .is_ok()
    );
    // Unauthenticated or non-low-risk local calls fail closed.
    assert!(matches!(
        mini.peering_admit_local_direct_call(false, &actor, &target, "speech.room_voice"),
        Err(Error::Unauthenticated)
    ));
    assert!(matches!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "admin.high_risk"),
        Err(Error::Denied)
    ));

    // 2. Local kill isolation: killing SERVER fences server ONLY; mini is unaffected!
    server.peering_latch_local_kill().unwrap();
    assert!(server.peering_is_locally_killed().unwrap());
    assert!(!mini.peering_is_locally_killed().unwrap());
    assert!(matches!(
        server.peering_prepare_outbound_route(true, cross_req.clone(), Some(0)),
        Err(Error::Denied)
    ));
    assert!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "speech.room_voice")
            .is_ok()
    );
    // Remote kill claim from server across partition is REJECTED by mini!
    assert!(matches!(
        mini.peering_reject_remote_kill(&server_hub),
        Err(Error::Denied)
    ));

    // 3. Killing MINI fences mini's local calls and inbound routes, while reset
    // bumps generation so old grants do NOT resurrect until freshly provisioned!
    mini.peering_latch_local_kill().unwrap();
    assert!(matches!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "speech.room_voice"),
        Err(Error::Denied)
    ));
    let new_gen = mini.peering_reset_local_kill().unwrap();
    assert_eq!(new_gen, 1);
    // Pre-kill grant is still INVALID after reset!
    assert!(matches!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "speech.room_voice"),
        Err(Error::Denied)
    ));
    // Re-provisioning fresh grant after reset restores local direct calls.
    mini.peering_grant_local_direct(&local_grant).unwrap();
    assert!(
        mini.peering_admit_local_direct_call(true, &actor, &target, "speech.room_voice")
            .is_ok()
    );
}

#[tokio::test]
async fn peering_end_to_end_real_iroh_mutual_enrollment_route_and_revocation() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    let ep_a = Endpoint::builder(presets::Minimal)
        .alpns(vec![PEERING_ALPN.to_vec()])
        .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let ep_b = Endpoint::builder(presets::Minimal)
        .alpns(vec![PEERING_ALPN.to_vec()])
        .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();

    let hub_a = format!("hub:{}", ep_a.id());
    let hub_b = format!("hub:{}", ep_b.id());
    let household = "7".repeat(32);
    let origin = coglet_id("c");
    let target = coglet_id("d");
    let actor = "f".repeat(64);

    let mut store_a = Store::open(dir_a.path().join("kernel.db")).unwrap();
    store_a
        .peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: hub_a.clone(),
            remote_router: hub_b.clone(),
            attending: hub_a.clone(),
        })
        .unwrap();

    let (store_b, _route) = setup_authorized_store(
        &dir_b,
        &household,
        &hub_a,
        &hub_b,
        &hub_a,
        &origin,
        &target,
        &actor,
        None,
        "home.query",
    );

    let auth_b_ok = Arc::new(AtomicBool::new(true));
    let router_a = Arc::new(PeeringRouter::new(
        ep_a.id(),
        Arc::new(Mutex::new(store_a)),
        Arc::new(|| Some(100)),
        Arc::new(|| true),
        PeeringLimits::default(),
    ));
    let router_b = Arc::new(PeeringRouter::new(
        ep_b.id(),
        Arc::new(Mutex::new(store_b)),
        Arc::new(|| Some(100)),
        {
            let flag = auth_b_ok.clone();
            Arc::new(move || flag.load(Ordering::Acquire))
        },
        PeeringLimits::default(),
    ));

    let b_listen = ep_b.clone();
    let accepted = tokio::spawn(async move { b_listen.accept().await.unwrap().await.unwrap() });
    let addr_b =
        EndpointAddr::new(ep_b.id()).with_ip_addr(ep_b.bound_sockets().into_iter().next().unwrap());
    let conn_a = ep_a.connect(addr_b, PEERING_ALPN).await.unwrap();
    let conn_b = accepted.await.unwrap();

    let sess_a = PeeringSession::new(conn_a, ep_a.id()).unwrap();
    let sess_b = PeeringSession::new(conn_b, ep_b.id()).unwrap();
    let serve_a = tokio::spawn(
        sess_a
            .clone()
            .serve(router_a.clone() as Arc<dyn PeeringHandler>),
    );
    let serve_b = tokio::spawn(
        sess_b
            .clone()
            .serve(router_b.clone() as Arc<dyn PeeringHandler>),
    );

    // Mutual bilateral enrollment (both directions!) succeeds with version 0.1.
    let e_ab = sess_a
        .enroll(json!({
            "method": "peer.enroll",
            "correlation_id": "81".repeat(16),
            "household": household,
            "sender": hub_a,
            "receiver": hub_b,
            "attending": hub_a,
            "offer": {"versions": ["0.1"]}
        }))
        .await
        .unwrap();
    assert_eq!(e_ab["method"], "peer.enrolled");
    assert_eq!(e_ab["selection"]["version"], "0.1");

    let e_ba = sess_b
        .enroll(json!({
            "method": "peer.enroll",
            "correlation_id": "82".repeat(16),
            "household": household,
            "sender": hub_b,
            "receiver": hub_a,
            "attending": hub_a,
            "offer": {"versions": ["0.1"]}
        }))
        .await
        .unwrap();
    assert_eq!(e_ba["method"], "peer.enrolled");
    assert!(sess_a.is_mutually_enrolled());
    assert!(sess_b.is_mutually_enrolled());

    // Authorized route succeeds and is durably retained on router B.
    let req = json!({
        "method": "peer.route",
        "correlation_id": "83".repeat(16),
        "household": household,
        "sender": hub_a,
        "receiver": hub_b,
        "origin": origin,
        "target": target,
        "actor": actor,
        "capability": "home.query",
        "deadline": 500,
        "payload": {"metric": "humidity"}
    });
    let reply = sess_a.route(req.clone()).await.unwrap();
    assert_eq!(reply["method"], "peer.accepted");
    assert_eq!(
        router_b
            .store()
            .lock()
            .unwrap()
            .peering_inbox_len()
            .unwrap(),
        1
    );

    // Revoking authority on B immediately denies even identical retry!
    auth_b_ok.store(false, Ordering::Release);
    let denied = sess_a.route(req.clone()).await.unwrap();
    assert_eq!(denied["method"], "peer.failure");
    assert_eq!(denied["error"]["code"], "permission_denied");

    // Revoking the peering session closes the QUIC connection immediately.
    sess_b.revoke();
    assert!(sess_a.route(req).await.is_err());

    serve_a.abort();
    serve_b.abort();
    ep_a.close().await;
    ep_b.close().await;
}
