use coglet_hub::{Error, HubWorkerCapability, Store};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn mk_ev(source: &str, seq: u64, kind: &str, payload: Value) -> Value {
    json!({
        "source": source,
        "kind": kind,
        "seq": seq,
        "logical_time": seq * 10,
        "payload": payload,
        "correlation_id": format!("{seq:032x}"),
    })
}

#[test]
fn store_enforces_tree_exclusivity_reserved_domains_stalled_worker_fallback_and_independent_watermarks()
 {
    let mut store = Store::open(":memory:").unwrap();
    let cog_a = format!("coglet:{}", "1".repeat(64));
    let cog_b = format!("coglet:{}", "2".repeat(64));
    let cog_c = format!("coglet:{}", "3".repeat(64));
    let surface = format!("surface:{}", "9".repeat(64));

    // All reserved private-store & control domains are rejected at Store capability grant time.
    for reserved in [
        "speech",
        "runtime",
        "action",
        "mail",
        "health",
        "location",
        "person",
        "media",
        "people",
        "messaging",
    ] {
        assert!(matches!(
            store.grant_worker_capability(&HubWorkerCapability {
                supervisor: cog_a.clone(),
                worker: cog_b.clone(),
                generation: 1,
                allowed_prefixes: BTreeSet::from([reserved.to_owned()]),
            }),
            Err(Error::Denied)
        ));
    }

    store
        .grant_worker_capability(&HubWorkerCapability {
            supervisor: cog_a.clone(),
            worker: cog_b.clone(),
            generation: 1,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
        })
        .unwrap();

    // 1-level tree exclusivity blocks transitive chains and shared workers.
    for (sup, wrk) in [
        (&cog_b, &cog_c),
        (&cog_b, &cog_a),
        (&cog_c, &cog_a),
        (&cog_c, &cog_b),
    ] {
        assert!(matches!(
            store.grant_worker_capability(&HubWorkerCapability {
                supervisor: sup.clone(),
                worker: wrk.clone(),
                generation: 1,
                allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
            }),
            Err(Error::Denied)
        ));
    }

    // Apply 270 updates to verify `hub_mail_route_ops` stays bounded at 256 and records failure tombstones.
    let mut base_rev = store.hub_routing_state(&cog_a).unwrap().1;
    let mut first_act = Value::Null;
    let mut last_act = Value::Null;
    for i in 1..=270u64 {
        let src = format!(
            "receive\n    {{metrics, k_{i}}} -> worker(\"{cog_b}\");\n    {{metrics, latency}} -> worker(\"{cog_b}\");\n    Msg -> self\nend"
        );
        let act = json!({
            "id": format!("{i:032x}"),
            "coglet": cog_a,
            "capability": "hub.routing",
            "args": {
                "base_revision": base_rev,
                "mode": "replace",
                "source": src,
            },
            "deadline": 50_000,
            "correlation_id": format!("{i:032x}"),
        });
        let rep = store.apply_hub_routing_at(&cog_a, &act, Some(100)).unwrap();
        base_rev = rep["revision"].as_str().unwrap().to_owned();
        if i == 1 {
            first_act = act;
        } else if i == 270 {
            last_act = act;
        }
    }
    assert!(
        store
            .apply_hub_routing_at(&cog_a, &last_act, Some(99_999))
            .is_ok()
    );
    assert!(
        store
            .apply_hub_routing_at(&cog_a, &first_act, Some(100))
            .is_err()
    );

    // A failed `action_id` leaves a terminal tombstone: reusing the same `action_id`
    // with a different payload must return `Error::Conflict(0)`.
    let failed_id = "f".repeat(32);
    let bad_act = json!({
        "id": failed_id,
        "coglet": cog_a,
        "capability": "hub.routing",
        "args": {
            "base_revision": "0".repeat(64),
            "mode": "replace",
            "source": "Msg -> self",
        },
        "deadline": 50_000,
        "correlation_id": "e".repeat(32),
    });
    assert!(matches!(
        store.apply_hub_routing_at(&cog_a, &bad_act, Some(100)),
        Err(Error::Conflict(270))
    ));
    let reused_id_act = json!({
        "id": failed_id,
        "coglet": cog_a,
        "capability": "hub.routing",
        "args": {
            "base_revision": base_rev,
            "mode": "replace",
            "source": "Msg -> self",
        },
        "deadline": 50_000,
        "correlation_id": "e".repeat(32),
    });
    assert!(matches!(
        store.apply_hub_routing_at(&cog_a, &reused_id_act, Some(100)),
        Err(Error::Conflict(0))
    ));

    // Diverting `seq = 2` from `surface` through `cog_a` into `cog_b` MUST NOT wedge
    // `cog_b`'s own direct `hub.events` stream admitting `seq = 1` from `surface`!
    store
        .admit_events(
            "peer-a",
            &cog_a,
            0,
            &[mk_ev(&surface, 2, "metrics.latency", json!({}))],
        )
        .unwrap();
    assert_eq!(store.pending_events(&cog_b).unwrap().len(), 1);
    store
        .admit_events(
            "peer-b",
            &cog_b,
            0,
            &[mk_ev(&surface, 1, "system.heartbeat", json!({}))],
        )
        .unwrap();
    assert_eq!(store.pending_events(&cog_b).unwrap().len(), 2);

    // Stalled worker queue full (`256` pending events on `cog_b`) MUST NOT wedge
    // `cog_a`'s sequential cursor — events fall back safely to `cog_a`!
    let mut fill_offset = 1u64;
    let mut fill_seq = 2u64;
    while store.pending_events(&cog_b).unwrap().len() < 256 {
        let need = (256 - store.pending_events(&cog_b).unwrap().len()).min(32);
        let batch: Vec<Value> = (0..need)
            .map(|_| {
                fill_seq += 1;
                mk_ev(&surface, fill_seq, "system.heartbeat", json!({}))
            })
            .collect();
        fill_offset = store
            .admit_events("peer-b", &cog_b, fill_offset, &batch)
            .unwrap();
    }
    assert_eq!(store.pending_events(&cog_b).unwrap().len(), 256);

    // Now `cog_b` is full at 256, yet `cog_a`'s next batch `[metrics.latency, system.ping]`
    // admits cleanly at `offset = 1` by falling back `metrics.latency` onto `cog_a`!
    let next_a = store
        .admit_events(
            "peer-a",
            &cog_a,
            1,
            &[
                mk_ev(&surface, 1000, "metrics.latency", json!({})),
                mk_ev(&surface, 1001, "system.ping", json!({})),
            ],
        )
        .unwrap();
    assert_eq!(next_a, 3);
    assert_eq!(store.pending_events(&cog_b).unwrap().len(), 256);
    assert_eq!(store.pending_events(&cog_a).unwrap().len(), 2);
}

#[test]
fn revoked_worker_generation_survives_reopen_and_reassignment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let mut store = Store::open(&path).unwrap();
    let a = format!("coglet:{}", "1".repeat(64));
    let b = format!("coglet:{}", "2".repeat(64));
    let c = format!("coglet:{}", "3".repeat(64));
    let mut cap = HubWorkerCapability {
        supervisor: a.clone(),
        worker: b.clone(),
        generation: 9,
        allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
    };
    store.grant_worker_capability(&cap).unwrap();
    assert!(store.revoke_worker_capability(&a, &b).unwrap());
    drop(store);
    let mut store = Store::open(&path).unwrap();
    for supervisor in [&a, &c] {
        cap.supervisor = supervisor.clone();
        for generation in [1, 9] {
            cap.generation = generation;
            assert!(matches!(
                store.grant_worker_capability(&cap),
                Err(Error::Conflict(9))
            ));
        }
    }
    cap.generation = 10;
    store.grant_worker_capability(&cap).unwrap();
}

#[test]
fn full_supervisor_can_divert_but_mixed_batch_rolls_back_on_fallback() {
    let mut store = Store::open(":memory:").unwrap();
    let a = format!("coglet:{}", "1".repeat(64));
    let b = format!("coglet:{}", "2".repeat(64));
    let source = format!("surface:{}", "9".repeat(64));
    store
        .grant_worker_capability(&HubWorkerCapability {
            supervisor: a.clone(),
            worker: b.clone(),
            generation: 1,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
        })
        .unwrap();
    let revision = store.hub_routing_state(&a).unwrap().1;
    store
        .apply_hub_routing_at(
            &a,
            &json!({
                "id": "a".repeat(32), "coglet": a, "capability": "hub.routing",
                "args": {"base_revision": revision, "mode": "replace", "source": format!(
                    "receive {{metrics, latency}} -> worker(\"{b}\"); Msg -> self end")},
                "deadline": 50_000, "correlation_id": "a".repeat(32),
            }),
            Some(100),
        )
        .unwrap();
    for offset in (0..256u64).step_by(64) {
        let events: Vec<_> = (offset..offset + 64)
            .map(|n| mk_ev(&source, n + 1, "system.ping", json!({})))
            .collect();
        store.admit_events("peer", &a, offset, &events).unwrap();
    }
    let diverted = mk_ev(&source, 257, "metrics.latency", json!({}));
    let fallback = mk_ev(&source, 258, "system.ping", json!({}));
    assert!(matches!(
        store.admit_events("peer", &a, 256, &[diverted.clone(), fallback]),
        Err(Error::Full)
    ));
    assert!(store.pending_events(&b).unwrap().is_empty());
    assert_eq!(
        store.admit_events("peer", &a, 256, &[diverted]).unwrap(),
        257
    );
    assert_eq!(store.pending_events(&a).unwrap().len(), 256);
    assert_eq!(store.pending_events(&b).unwrap().len(), 1);
}

#[cfg(unix)]
mod kernel_and_operator_live_tests {
    use super::*;
    use coglet_hub::{
        ActionGrant, EventGrant, Kernel, Registration,
        operator::{
            PeerIdentity, Request as OperatorRequest,
            server::{Handler as OperatorHandler, Reply as OperatorReply},
            service::{GrantPolicy, Provisioning, Service},
        },
        presence::{PresenceConfig, PresenceMember},
    };
    use coglet_proto::{
        authority::{Grant, Scope},
        signing::preimage,
        transport::{OperationHandler, RequestContext},
    };
    use coglet_runtime::mail_routing::{CogletMailRouter, ExternalWorkerCapability};
    use iroh::{EndpointId, SecretKey};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    const REALISTIC_UNIX_NOW_S: u64 = 1_797_212_000;
    const EXPIRES_UNIX_S: u64 = REALISTIC_UNIX_NOW_S + 86_400;

    fn make_ctx(peer: EndpointId, local: EndpointId) -> RequestContext {
        RequestContext {
            invocation: Arc::new(()),
            peer,
            local,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        }
    }

    async fn enroll_device(
        kernel: &Kernel,
        hub: EndpointId,
        peer: EndpointId,
        grants: Vec<Grant>,
        corr_seed: u64,
    ) {
        let invite = kernel
            .invite(peer, Duration::from_secs(60), grants)
            .await
            .unwrap();
        let req = json!({
            "method": "hub.enroll",
            "target": null,
            "correlation_id": format!("{corr_seed:032x}"),
            "timeout_ms": 5000,
            "params": {
                "offer": { "versions": ["2.1", "2.0"] },
                "invite": invite,
            }
        });
        let reply = kernel.handle(make_ctx(peer, hub), req).await;
        assert_eq!(reply["result"]["selection"]["version"], "2.1", "{reply}");
    }

    async fn register_coglet(
        kernel: &Kernel,
        hub: EndpointId,
        peer: EndpointId,
        coglet_key: &SecretKey,
        events: Vec<EventGrant>,
        actions: Vec<ActionGrant>,
    ) -> String {
        let coglet_id = format!("coglet:{}", coglet_key.public());
        let statement = json!({
            "purpose": "delegation",
            "hub": hub.to_string(),
            "device": peer.to_string(),
            "coglet": coglet_id,
            "generation": 1,
            "expires": EXPIRES_UNIX_S,
            "methods": ["hub.events", "hub.actions"],
        });
        let sig = coglet_key.sign(&preimage("delegation", &statement).unwrap());
        kernel
            .register(Registration {
                coglet: coglet_id.clone(),
                device: peer.to_string(),
                grant_generation: 0,
                delegation: json!({
                    "statement": statement,
                    "signer": coglet_key.public().to_string(),
                    "signature": hex::encode(sig.to_bytes()),
                }),
                events,
                actions,
            })
            .await
            .unwrap();
        coglet_id
    }

    #[tokio::test]
    async fn live_kernel_and_operator_service_enforce_separate_clocks_scope_auth_and_revocation_fallback()
     {
        let dir = tempfile::tempdir().unwrap();
        let hub = SecretKey::generate().public();
        let sup_peer = SecretKey::generate().public();
        let worker_peer = SecretKey::generate().public();

        // Realistic Unix authority clock (~1.797e9 s) vs. runtime logical clock (2.5e6 us)!
        let unix_clock = Arc::new(AtomicU64::new(REALISTIC_UNIX_NOW_S));
        let unix_clock_fn = {
            let unix_clock = unix_clock.clone();
            Arc::new(move || Some(unix_clock.load(Ordering::SeqCst)))
        };
        let runtime_logical_us = Arc::new(AtomicU64::new(2_500_000));
        let runtime_clock_fn = {
            let runtime_logical_us = runtime_logical_us.clone();
            Arc::new(move || Some(runtime_logical_us.load(Ordering::SeqCst)))
        };

        let kernel = Kernel::open(dir.path(), hub, unix_clock_fn).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();

        let sup_key = SecretKey::generate();
        let worker_key = SecretKey::generate();
        let stranger_key = SecretKey::generate();
        let sup_id = format!("coglet:{}", sup_key.public());
        let worker_id = format!("coglet:{}", worker_key.public());
        let stranger_id = format!("coglet:{}", stranger_key.public());

        let surface_src = format!("surface:{}", "a".repeat(64));
        let ticket = "c".repeat(32);

        enroll_device(
            &kernel,
            hub,
            sup_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(sup_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            1,
        )
        .await;
        enroll_device(
            &kernel,
            hub,
            worker_peer,
            vec![
                Grant {
                    method: "hub.events".into(),
                    target: Some(worker_id.clone()),
                    expires: EXPIRES_UNIX_S,
                    generation: 0,
                },
                Grant {
                    method: "hub.events".into(),
                    target: Some(stranger_id.clone()),
                    expires: EXPIRES_UNIX_S,
                    generation: 0,
                },
            ],
            2,
        )
        .await;

        register_coglet(
            &kernel,
            hub,
            sup_peer,
            &sup_key,
            vec![
                EventGrant {
                    source: surface_src.clone(),
                    kind: "metrics.latency".into(),
                },
                EventGrant {
                    source: surface_src.clone(),
                    kind: "metrics.cpu".into(),
                },
                EventGrant {
                    source: surface_src.clone(),
                    kind: "mail.received".into(),
                },
                EventGrant {
                    source: surface_src.clone(),
                    kind: "speech.transcript".into(),
                },
                EventGrant {
                    source: surface_src.clone(),
                    kind: "system.ping".into(),
                },
            ],
            vec![ActionGrant {
                actor: sup_id.clone(),
                ticket: Some(ticket.clone()),
                capability: "hub.routing".into(),
            }],
        )
        .await;
        register_coglet(&kernel, hub, worker_peer, &worker_key, vec![], vec![]).await;
        register_coglet(&kernel, hub, worker_peer, &stranger_key, vec![], vec![]).await;

        kernel
            .presence_init_cogent(
                sup_id.clone(),
                surface_src.clone(),
                vec![
                    PresenceMember {
                        coglet: sup_id.clone(),
                        device: sup_peer.to_string(),
                    },
                    PresenceMember {
                        coglet: worker_id.clone(),
                        device: worker_peer.to_string(),
                    },
                ],
                PresenceConfig::default(),
            )
            .await
            .unwrap();

        // Provision `local-1` operator `Service` and grant `worker.capability.grant` through `Handler::admit`!
        let op_uid = 1000u32;
        let op_peer = PeerIdentity {
            uid: op_uid,
            gid: Some(op_uid),
            pid: Some(42),
        };
        let provisioning = Provisioning {
            uid: op_uid,
            actor: surface_src.clone(),
            operations: vec![
                "worker.capability.grant".into(),
                "worker.capability.revoke".into(),
            ],
            max_window_ms: 60_000,
            grants: vec![
                GrantPolicy {
                    peer: sup_peer.to_string(),
                    method: "hub.events".into(),
                    target: Some(sup_id.clone()),
                    max_expires_unix_s: EXPIRES_UNIX_S,
                },
                GrantPolicy {
                    peer: worker_peer.to_string(),
                    method: "hub.events".into(),
                    target: Some(worker_id.clone()),
                    max_expires_unix_s: EXPIRES_UNIX_S,
                },
            ],
            memory_sources: vec![],
        };
        let service = Service::new(kernel.clone(), op_uid, provisioning).unwrap();
        let grant_req = OperatorRequest::parse(
            serde_json::to_vec(&json!({
                "version": "local-1",
                "operation_id": "10".repeat(16),
                "op": "worker.capability.grant",
                "timeout_ms": 5000,
                "params": {
                    "supervisor": sup_id,
                    "worker": worker_id,
                    "generation": 1,
                    "allowed_prefixes": ["metrics"],
                }
            }))
            .unwrap()
            .as_slice(),
        )
        .unwrap();
        match service.admit(op_peer, grant_req).await.unwrap() {
            OperatorReply::Admitted(rx) => {
                assert_eq!(rx.borrow()["receipt"]["state"], "applied");
            }
            OperatorReply::Rejected(err) => panic!("operator grant rejected: {err}"),
            OperatorReply::Observation { .. } => panic!("unexpected observation reply"),
            OperatorReply::Async { .. } => panic!("unexpected async reply"),
        }

        // Cross-cogent grant to `stranger_id` is denied.
        assert!(matches!(
            kernel
                .grant_worker_capability(HubWorkerCapability {
                    supervisor: sup_id.clone(),
                    worker: stranger_id.clone(),
                    generation: 1,
                    allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
                })
                .await,
            Err(Error::Denied)
        ));

        let mut rt_router = CogletMailRouter::new(&sup_id).unwrap();
        rt_router
            .grant_external_worker(ExternalWorkerCapability {
                worker_coglet_id: worker_id.clone(),
                generation: 1,
                allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
            })
            .unwrap();
        let table_v1 = format!(
            r#"
            receive
                {{metrics, M: str}} -> worker("{worker_id}");
                Msg -> self
            end
            "#
        );

        // `action.deadline = 5_000_000` us (5s logical uptime), which is `< REALISTIC_UNIX_NOW_S` (~1.797e9)
        // yet `> runtime_logical_us` (2_500_000)!
        let (act1, rev1) = rt_router
            .stage_hub_routing_replace(&table_v1, &"3".repeat(32), 5_000_000, &"4".repeat(32))
            .unwrap();
        let valid_ctx = json!({ "actor": sup_id, "ticket": ticket });

        // 1. Before `provision_presence_scope`, `sup_peer` CANNOT forge `(actor = sup_id, ticket)`!
        assert!(matches!(
            kernel
                .apply_hub_routing(
                    sup_peer,
                    act1.clone(),
                    valid_ctx.clone(),
                    runtime_clock_fn.clone()
                )
                .await,
            Err(Error::Denied)
        ));

        // Provision explicit Authority scope for `(sup_peer, actor = sup_id, ticket, "hub.events", sup_id)`.
        kernel
            .provision_presence_scope(
                sup_peer,
                Scope {
                    actor: sup_id.clone(),
                    ticket: Some(ticket.clone()),
                },
                Grant {
                    method: "hub.events".into(),
                    target: Some(sup_id.clone()),
                    expires: EXPIRES_UNIX_S,
                    generation: 0,
                },
            )
            .await
            .unwrap();

        // 2. Forging another actor (`surface_src`) in `context` still fails closed (`actor != supervisor`)!
        assert!(matches!(
            kernel
                .apply_hub_routing(
                    sup_peer,
                    act1.clone(),
                    json!({ "actor": surface_src, "ticket": ticket }),
                    runtime_clock_fn.clone(),
                )
                .await,
            Err(Error::Denied)
        ));

        // 3. Authenticated `sup_peer` with provisioned scope and valid logical clock (`2.5e6 < 5.0e6`) succeeds!
        let rep1 = kernel
            .apply_hub_routing(sup_peer, act1, valid_ctx.clone(), runtime_clock_fn.clone())
            .await
            .unwrap();
        assert_eq!(rep1["revision"], rev1);
        rt_router.ack_hub_routing(&rev1).unwrap();

        // 4. Refine via git-style unified `diff` (`{metrics, latency, #{ms := Ms: u64}} -> worker`).
        let table_v2 = format!(
            r#"
            receive
                {{metrics, latency, #{{ms := Ms: u64}}}} -> worker("{worker_id}");
                Msg -> self
            end
            "#
        );
        let (act2, rev2) = rt_router
            .stage_hub_routing_diff(&table_v2, &"5".repeat(32), 5_000_000, &"6".repeat(32))
            .unwrap();
        let rep2 = kernel
            .apply_hub_routing(sup_peer, act2, valid_ctx, runtime_clock_fn)
            .await
            .unwrap();
        assert_eq!(rep2["revision"], rev2);
        rt_router.ack_hub_routing(&rev2).unwrap();

        // 5. Deliver a 5-event batch (`metrics.latency`, `metrics.cpu`, `mail.received`, `speech.transcript`, `system.ping`).
        let batch1 = json!({
            "method": "hub.events",
            "target": sup_id,
            "correlation_id": "7".repeat(32),
            "timeout_ms": 5000,
            "params": {
                "offset": 0,
                "events": [
                    mk_ev(&surface_src, 1, "metrics.latency", json!({ "ms": 17 })),
                    mk_ev(&surface_src, 2, "metrics.cpu", json!({ "pct": 65 })),
                    mk_ev(&surface_src, 3, "mail.received", json!({ "subject": "private" })),
                    mk_ev(&surface_src, 4, "speech.transcript", json!({ "text": "voice" })),
                    mk_ev(&surface_src, 5, "system.ping", json!({ "ok": true })),
                ]
            }
        });
        let admit1 = kernel.handle(make_ctx(sup_peer, hub), batch1).await;
        assert_eq!(admit1["result"]["next_offset"], 5, "{admit1}");

        let worker_events = kernel.events(&worker_id).await.unwrap();
        assert_eq!(worker_events.len(), 1);
        assert_eq!(worker_events[0]["kind"], "metrics.latency");

        let sup_events = kernel.events(&sup_id).await.unwrap();
        let sup_kinds: Vec<&str> = sup_events
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect();
        let expected_sup = if cfg!(feature = "private-ownership-foundation") {
            vec!["metrics.cpu", "mail.received", "system.ping"]
        } else {
            vec![
                "metrics.cpu",
                "mail.received",
                "speech.transcript",
                "system.ping",
            ]
        };
        assert_eq!(sup_kinds, expected_sup);

        // 6. Revoking `worker_peer` (`Kernel::revoke_peer`) IMMEDIATELY stops diverting to `worker_id`
        // and falls back safely to `sup_id` without wedging `sup_id`'s cursor!
        kernel.revoke_peer(worker_peer).await.unwrap();
        let batch2 = json!({
            "method": "hub.events",
            "target": sup_id,
            "correlation_id": "8".repeat(32),
            "timeout_ms": 5000,
            "params": {
                "offset": 5,
                "events": [mk_ev(&surface_src, 6, "metrics.latency", json!({ "ms": 29 }))]
            }
        });
        let admit2 = kernel.handle(make_ctx(sup_peer, hub), batch2).await;
        assert_eq!(admit2["result"]["next_offset"], 6, "{admit2}");
        assert_eq!(kernel.events(&worker_id).await.unwrap().len(), 1);
        assert_eq!(
            kernel.events(&sup_id).await.unwrap().len(),
            expected_sup.len() + 1
        );

        // 7. Revoking a supervisor's peer (`revoke_peer(sup_peer)`) purges its `worker_capabilities`
        // rows so a live worker can be reassigned to a replacement supervisor without `UNIQUE(worker)` wedging!
        let live_w_peer = SecretKey::generate().public();
        let sup2_peer = SecretKey::generate().public();
        let live_w_key = SecretKey::generate();
        let sup2_key = SecretKey::generate();
        let live_w_id = format!("coglet:{}", live_w_key.public());
        let sup2_id = format!("coglet:{}", sup2_key.public());
        enroll_device(
            &kernel,
            hub,
            live_w_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(live_w_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            3,
        )
        .await;
        enroll_device(
            &kernel,
            hub,
            sup2_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(sup2_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            4,
        )
        .await;
        register_coglet(&kernel, hub, live_w_peer, &live_w_key, vec![], vec![]).await;
        register_coglet(&kernel, hub, sup2_peer, &sup2_key, vec![], vec![]).await;

        // Re-initialize a fresh no-presence Kernel in a subdir to test pure `revoke_peer` supervisor failover.
        let dir2 = tempfile::tempdir().unwrap();
        let k2 = Kernel::open(dir2.path(), hub, Arc::new(|| Some(REALISTIC_UNIX_NOW_S))).unwrap();
        k2.open_window(Duration::from_secs(60)).await.unwrap();
        enroll_device(
            &k2,
            hub,
            sup_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(sup_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            10,
        )
        .await;
        enroll_device(
            &k2,
            hub,
            live_w_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(live_w_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            11,
        )
        .await;
        enroll_device(
            &k2,
            hub,
            sup2_peer,
            vec![Grant {
                method: "hub.events".into(),
                target: Some(sup2_id.clone()),
                expires: EXPIRES_UNIX_S,
                generation: 0,
            }],
            12,
        )
        .await;
        register_coglet(&k2, hub, sup_peer, &sup_key, vec![], vec![]).await;
        register_coglet(&k2, hub, live_w_peer, &live_w_key, vec![], vec![]).await;
        register_coglet(&k2, hub, sup2_peer, &sup2_key, vec![], vec![]).await;

        k2.grant_worker_capability(HubWorkerCapability {
            supervisor: sup_id.clone(),
            worker: live_w_id.clone(),
            generation: 1,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
        })
        .await
        .unwrap();
        k2.revoke_peer(sup_peer).await.unwrap();
        k2.grant_worker_capability(HubWorkerCapability {
            supervisor: sup2_id,
            worker: live_w_id,
            generation: 2,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
        })
        .await
        .unwrap();
    }
}
