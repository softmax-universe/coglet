//! Per-target output gates around real Wasm in one production daemon.
#![cfg(all(
    any(target_os = "linux", target_os = "macos"),
    feature = "device",
    feature = "native-engine"
))]
#![allow(dead_code)] // Shared support also contains single-target tail helpers.
use coglet_mock::hub::MockHub;
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    manage_patch::code_tree_hash,
    signing,
    transport::Session,
    wire,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[path = "support/manage_tail_daemon.rs"]
mod support;
use support::*;

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

#[path = "support/multi_adapter_gates.rs"]
mod gates;
use gates::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_native_targets_independent_output_leases_and_boot_closed_restart() {
    tokio::time::timeout(Duration::from_secs(100), qualify_gates())
        .await
        .unwrap();
}

async fn qualify_gates() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::Builder::new().prefix("ma").tempdir().unwrap();
    let root = temp.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Production accepts only absolute normalized socket paths. Use a short
    // TMPDIR when the harness scratch directory exceeds macOS sun_path limits.
    let socket_root = std::fs::canonicalize(root).unwrap();
    let sockets = [socket_root.join("a"), socket_root.join("b")];
    assert!(
        sockets.iter().all(|s| s.as_os_str().len() < 100),
        "set TMPDIR to a short private test directory for Unix-domain sockets"
    );
    let hub_key = SecretKey::from_bytes(&[91; 32]);
    let device_key = SecretKey::from_bytes(&[92; 32]);
    let keys = [
        SecretKey::from_bytes(&[93; 32]),
        SecretKey::from_bytes(&[94; 32]),
    ];
    let coglets = keys.each_ref().map(|k| format!("coglet:{}", k.public()));
    let surfaces =
        [95, 96].map(|n| format!("surface:{}", SecretKey::from_bytes(&[n; 32]).public()));
    let device = device_key.public();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let expires = now + 3600;
    let hub = MockHub::with_clock(hub_key.clone(), Arc::new(move || Some(now)))
        .await
        .unwrap();
    let methods = [
        "manage.patch",
        "hub.install",
        "hub.start",
        "hub.status",
        "hub.receipt",
        "manage.tail_log",
        "hub.stop",
    ];
    let delegations: Vec<Value> = (0..2)
        .map(|i| {
            let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),
            "device":device.to_string(),"coglet":coglets[i],"generation":9,"expires":expires,"methods":methods});
            json!({"statement":statement,"signer":keys[i].public().to_string(),
            "signature":hex::encode(keys[i].sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes())})
        })
        .collect();
    let authority_path = root.join("authority.sqlite");
    {
        let authority = Authority::open(&authority_path).unwrap();
        authority.open_window(Duration::from_secs(60)).unwrap();
        let grants: Vec<_> = coglets
            .iter()
            .flat_map(|c| {
                methods.iter().map(move |m| Grant {
                    method: (*m).into(),
                    target: Some(c.clone()),
                    expires,
                    generation: 7,
                })
            })
            .collect();
        let invite = authority
            .issue_invite(hub.id(), Duration::from_secs(60), grants.clone())
            .unwrap();
        authority.enroll(hub.id(), Some(&invite)).unwrap();
        let scope = Scope {
            actor: format!("hub:{}", hub.id()),
            ticket: None,
        };
        for grant in &grants {
            authority.provision_scope(hub.id(), &scope, grant).unwrap();
        }
        for i in 0..2 {
            authority
                .accept_delegation(hub.id(), device, &coglets[i], &delegations[i], || Some(now))
                .unwrap();
        }
    }
    let invite = hub
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.health".into(),
                target: None,
                expires,
                generation: 0,
            }],
        )
        .await
        .unwrap();
    let key_path = root.join("identity");
    identity(&key_path, &device_key);
    let kill = root.join("kill.json");
    save(&kill, &json!({"latched":false}));
    let mut targets = serde_json::Map::new();
    let mut adapters = vec![];
    for i in 0..2 {
        let binding = root.join(format!("binding-{i}.json"));
        save(
            &binding,
            &json!({"surface":surfaces[i],"permitted_coglets":[coglets[i]]}),
        );
        targets.insert(
            coglets[i].clone(),
            json!({"grant_generation":7,"delegation_generation":9,
            "manage":{"read_paths":["/logs/"],"write_paths":[]},
            "native_schedule":{"trace_id":format!("{:02x}", 17+i).repeat(16),"seed":i+1,
                "runtime_bytes":8_388_608,"stack_bytes":65_536}}),
        );
        adapters.push(json!({"socket":sockets[i],"binding":binding,"uid":unsafe{libc::geteuid()},
            "coglet":coglets[i],"grants":{"coglet":coglets[i],"operations":["speech.start","speech.speak_chunk"],
                "resources":["audio.mic","audio.speaker"]}}));
    }
    // Deliberately unusable global grants: both installs must use their own policy.
    let mut config = json!({"hub":hub.id().to_string(),"device":device.to_string(),
        "identity_path":key_path,"authority_path":authority_path,"validator_path":root.join("no-git-validator"),
        "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),"catalog":action_catalog(),
        "grants":{},"kill_switch":kill,"hub_addr":hub.addr().ip_addrs().next().unwrap(),
        "invite":invite,"targets":targets,"adapters":adapters});

    let actor = format!("hub:{}", hub.id());
    config["profile"] = json!({"socket":socket_root.join("p"),"principals":(0..2).map(|i| json!({
        "principal":format!("p{i}"),"uid":unsafe {libc::geteuid()},"actor":actor,"target":coglets[i],
        "stop":{"actor":actor,"operation_id":correlation(0xeeee+i as u64),"params":{}}
    })).collect::<Vec<_>>()});
    let path = root.join("router.json");
    save(&path, &config);
    let mut child = Daemon::spawn(&path, &root.join("gates-first.log"));
    let first = session(&hub, device, &mut child).await;
    let files = (0..2)
        .map(|i| action_files(&coglets[i]))
        .collect::<Vec<_>>();
    let wasms = files
        .iter()
        .map(|f| hex::decode(&f["bin/step.wasm"]).unwrap())
        .collect::<Vec<_>>();
    assert_ne!(wasms[0], wasms[1]);
    let mut pins = vec![];
    for i in 0..2 {
        let tree = code_tree_hash(&files[i]).unwrap();
        let bytes = patch(&hub_key, &coglets[i], &files[i], &tree);
        let reply = first
            .patch(
                request(
                    &hub_key,
                    &coglets[i],
                    0x100 + i as u64 * 16,
                    "manage.patch",
                    json!({"size":bytes.len(),"sha256":hash(&bytes)}),
                ),
                &mut bytes.as_slice(),
            )
            .await
            .unwrap();
        assert_eq!(reply["result"]["state"], "applied", "{reply}");
        let installed = first
            .request(request(
                &hub_key,
                &coglets[i],
                0x101 + i as u64 * 16,
                "hub.install",
                json!({"initial":tree,"delegation":delegations[i]}),
            ))
            .await
            .unwrap();
        assert_eq!(installed["result"]["state"], "applied", "{installed}");
        let started = first
            .request(request(
                &hub_key,
                &coglets[i],
                0x102 + i as u64 * 16,
                "hub.start",
                json!({}),
            ))
            .await
            .unwrap();
        assert_eq!(started["result"]["state"], "applied", "{started}");
        pins.push(json!({"generation":5,"commit":tree,"executable_sha256":hash(&wasms[i])}));
    }
    let producer = socket_root.join("p");
    // A's enable cannot open B's gate. Both targets have installed real native
    // engines; every positive observation below comes from guest-emitted acts.
    let first_instance = enable(&producer, &actor, &coglets[0], 0, &pins[0]).await;
    let (a, act_a) = action_event(&sockets[0], &surfaces[0], &coglets[0], 1, 1).await;
    closed(&sockets[1], &surfaces[1]).await;
    assert_eq!(
        enable(&producer, &actor, &coglets[1], 1, &pins[1]).await,
        first_instance
    );
    let (b, act_b) = action_event(&sockets[1], &surfaces[1], &coglets[1], 1, 1).await;
    assert_ne!(
        act_a["body"]["action"]["coglet"],
        act_b["body"]["action"]["coglet"]
    );
    let wals = coglets.each_ref().map(|c| {
        root.join("wal")
            .join(coglet_runtime::digest(c.as_bytes()))
            .join("state.wal")
    });
    child.kill();
    drop((a, b));
    let original = (0..2)
        .map(|i| action_journal(&wals[i], &wasms[i], &coglets[i], 1))
        .collect::<Vec<_>>();
    for (i, received) in [&act_a, &act_b].into_iter().enumerate() {
        let emitted = original[i]["calls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["op"] == "emit")
            .unwrap();
        let mut projected = emitted["argument"].clone();
        // The immutable journal uses runtime time; the surface deadline is
        // translated once. All remaining action fields must match exactly.
        projected["deadline"] = received["body"]["action"]["deadline"].clone();
        assert_eq!(projected, received["body"]["action"]);
        let id = received["body"]["action"]["id"].as_str().unwrap();
        let store = coglet_runtime::DurableStore::open(&wals[i]).unwrap();
        assert_eq!(
            store.state().unwrap()["dispatches"][id]["envelope_hex"],
            hex::encode(coglet_runtime::cbor(received).unwrap()),
            "exact exposed action was durable"
        );
    }
    for s in &sockets {
        std::fs::remove_file(s).unwrap();
    }
    // The producer endpoint is also owned by this exact reaped child.
    for s in [producer.clone(), producer.with_extension("revoke")] {
        if s.exists() {
            std::fs::remove_file(s).unwrap();
        }
    }
    tokio::time::timeout(Duration::from_secs(50), async {
        while hub.session(device).await.is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    config["invite"] = Value::Null;
    save(&path, &config);
    let mut restarted = Daemon::spawn(&path, &root.join("gates-restart.log"));
    let second = session(&hub, device, &mut restarted).await;
    for i in 0..2 {
        let status = second
            .request(request(
                &hub_key,
                &coglets[i],
                0x400 + i as u64,
                "hub.status",
                json!({}),
            ))
            .await
            .unwrap();
        assert_eq!(
            status["result"]["state"], "running",
            "no new start: {status}"
        );
        closed(&sockets[i], &surfaces[i]).await;
    }
    // Original prearmed stops remain unresolved after SIGKILL. Re-enabling
    // without their reconciliation/fresh stop IDs MUST refuse, not bypass the
    // existing custody contract merely to obtain a postrestart action.
    let next = refused_enable(&producer, &actor, &coglets[0], 0, &pins[0]).await;
    assert_ne!(
        next, first_instance,
        "restart never reuses an output lease instance"
    );
    assert_eq!(
        refused_enable(&producer, &actor, &coglets[1], 1, &pins[1]).await,
        next
    );
    for i in 0..2 {
        closed(&sockets[i], &surfaces[i]).await;
    }
    restarted.kill();
    for i in 0..2 {
        assert_eq!(
            action_journal(&wals[i], &wasms[i], &coglets[i], 1),
            original[i]
        );
        let store = coglet_runtime::DurableStore::open(&wals[i]).unwrap();
        assert_eq!(
            store
                .records()
                .iter()
                .filter(|r| r["step"].is_number())
                .count(),
            1,
            "closed-lease restart runs no speculative new guest work"
        );
    }
}
