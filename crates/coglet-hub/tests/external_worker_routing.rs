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
