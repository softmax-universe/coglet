//! Two installed native guests, one production daemon and one encrypted Session.
//! No seeded WALs. Socket cleanup after SIGKILL is supervisor-owned, not a claim
//! of automatic stale-socket reclamation. Action/output gates are NOT qualified.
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
#[path = "../support/manage_tail_daemon.rs"]
mod support;
use support::*;

fn save(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

// Observe refusal throughout startup, not merely socket absence after exit.
async fn refused(config: &Value, root: &Path, sockets: &[PathBuf], name: &str) {
    use std::process::{Command, Stdio};
    let path = root.join(format!("config-{name}.json"));
    let log = root.join(format!("{name}.log"));
    save(&path, config);
    let mut child = Command::new(env!("CARGO_BIN_EXE_cogletd"))
        .args(["--router-service"])
        .arg(&path)
        .env("TOKIO_WORKER_THREADS", "2")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if sockets.iter().any(|p| p.exists()) {
                return Err("adapter socket exposed before startup refusal");
            }
            if let Some(status) = child.try_wait().unwrap() {
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await;
    // Reap even on a failed assertion so a bad implementation leaves no daemon.
    let _ = child.kill();
    let _ = child.wait();
    let stderr = std::fs::read_to_string(log).unwrap();
    let status = outcome
        .expect("invalid startup must terminate promptly")
        .unwrap_or_else(|e| panic!("{name}: {e}; {stderr}"));
    assert!(!status.success(), "{name}: unexpectedly succeeded");
    assert!(!stderr.is_empty(), "{name}: missing refusal diagnostic");
    let expected = match name {
        "foreign-grants" | "missing-grants" => Some("adapter grants owner mismatch"),
        "wrong-binding" => Some("adapter binding must permit exactly its target"),
        "duplicate-socket" => Some("duplicate adapter socket"),
        "recovery-policy-mismatch" => Some("installed target grants mismatch"),
        _ => None,
    };
    if let Some(expected) = expected {
        assert!(
            stderr.contains(expected),
            "{name}: wrong refusal seam: {stderr}"
        );
    }
    assert!(sockets.iter().all(|p| !p.exists()), "{name}: leaked socket");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_native_adapters_signed_install_sigkill_resume_and_startup_refusals() {
    tokio::time::timeout(Duration::from_secs(150), qualify())
        .await
        .expect("bounded two-target production qualification");
}

async fn qualify() {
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
        adapters.push(
            json!({"socket":sockets[i],"binding":binding,"uid":unsafe{libc::geteuid()},
            "coglet":coglets[i],"grants":{"coglet":coglets[i],"operations":["speech.start"],
                "resources":["audio.mic","audio.speaker"]}}),
        );
    }
    // Deliberately unusable global grants: both installs must use their own policy.
    let mut config = json!({"hub":hub.id().to_string(),"device":device.to_string(),
        "identity_path":key_path,"authority_path":authority_path,"validator_path":root.join("no-git-validator"),
        "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),"catalog":catalog(),
        "grants":{},"kill_switch":kill,"hub_addr":hub.addr().ip_addrs().next().unwrap(),
        "invite":invite,"targets":targets,"adapters":adapters});
    let foreign = format!("coglet:{}", SecretKey::from_bytes(&[97; 32]).public());
    let wrong_binding = root.join("wrong-binding.json");
    save(
        &wrong_binding,
        &json!({"surface":surfaces[1],"permitted_coglets":[coglets[0]]}),
    );
    let duplicate_surface = root.join("duplicate-surface.json");
    save(
        &duplicate_surface,
        &json!({"surface":surfaces[0],"permitted_coglets":[coglets[1]]}),
    );
    let array_binding = root.join("array-binding.json");
    save(&array_binding, &json!([surfaces[1], [coglets[1]]]));
    let malformed_binding = root.join("malformed-binding.json");
    std::fs::write(&malformed_binding, b"not-json").unwrap();
    for case in [
        "malformed-owner",
        "duplicate-target",
        "duplicate-socket",
        "duplicate-surface",
        "array-binding",
        "array-adapter",
        "unknown-adapter-field",
        "over-eight",
        "foreign-target",
        "foreign-grants",
        "wrong-binding",
        "malformed-binding",
        "legacy-and-list",
        "missing-grants",
    ] {
        let mut bad = config.clone();
        match case {
            "malformed-owner" => bad["adapters"][1]["coglet"] = json!("not-a-coglet"),
            "duplicate-target" => bad["adapters"][1]["coglet"] = json!(coglets[0]),
            "duplicate-socket" => bad["adapters"][1]["socket"] = json!(sockets[0]),
            "duplicate-surface" => bad["adapters"][1]["binding"] = json!(duplicate_surface),
            "array-binding" => bad["adapters"][1]["binding"] = json!(array_binding),
            "array-adapter" => {
                bad["adapters"][1] = json!([
                    sockets[1],
                    adapters[1]["binding"],
                    unsafe { libc::geteuid() },
                    coglets[1],
                    adapters[1]["grants"]
                ])
            }
            "unknown-adapter-field" => bad["adapters"][1]["unknown"] = json!(true),
            "over-eight" => bad["adapters"] = json!(vec![adapters[0].clone(); 9]),
            "foreign-target" => bad["adapters"][1]["coglet"] = json!(foreign),
            "foreign-grants" => bad["adapters"][1]["grants"]["coglet"] = json!(coglets[0]),
            "wrong-binding" => bad["adapters"][1]["binding"] = json!(wrong_binding),
            "malformed-binding" => bad["adapters"][1]["binding"] = json!(malformed_binding),
            "legacy-and-list" => bad["adapter"] = adapters[0].clone(),
            "missing-grants" => {
                bad["adapters"][1].as_object_mut().unwrap().remove("grants");
            }
            _ => unreachable!(),
        }
        refused(&bad, root, &sockets, case).await;
        if case == "over-eight" {
            assert!(
                std::fs::read_to_string(root.join("over-eight.log"))
                    .unwrap()
                    .contains("at most eight adapters"),
                "count limit, not duplicate rejection"
            );
        }
        assert!(
            !root.join("wal").exists(),
            "{case}: admission mutated runtime storage"
        );
    }
    let config_path = root.join("router.json");
    save(&config_path, &config);
    let mut child = Daemon::spawn(&config_path, &root.join("first.log"));
    let first = session(&hub, device, &mut child).await;
    let markers = ["native-tail-guest", "native-next-guest"];
    let files = (0..2)
        .map(|i| files_with_marker(&coglets[i], markers[i]))
        .collect::<Vec<_>>();
    let wasms = files
        .iter()
        .map(|f| hex::decode(&f["bin/step.wasm"]).unwrap())
        .collect::<Vec<_>>();
    assert_ne!(
        wasms[0], wasms[1],
        "two distinct real installed Wasm guests"
    );
    let wals = coglets.each_ref().map(|c| {
        root.join("wal")
            .join(coglet_runtime::digest(c.as_bytes()))
            .join("state.wal")
    });
    let mut originals = vec![];
    let mut before = vec![];
    let mut links = vec![];
    for i in 0..2 {
        let id = 0x100 + i as u64 * 0x100;
        let tree = code_tree_hash(&files[i]).unwrap();
        let bytes = patch(&hub_key, &coglets[i], &files[i], &tree);
        let staged_req = request(
            &hub_key,
            &coglets[i],
            id,
            "manage.patch",
            json!({"size":bytes.len(),"sha256":hash(&bytes)}),
        );
        let staged = first
            .patch(staged_req.clone(), &mut bytes.as_slice())
            .await
            .unwrap();
        assert_eq!(staged["result"]["state"], "applied", "{staged}");
        assert!(
            !wals[i].exists(),
            "patch is staging, not a seeded installation"
        );
        let install_req = request(
            &hub_key,
            &coglets[i],
            id + 1,
            "hub.install",
            json!({"initial":tree,"delegation":delegations[i]}),
        );
        let installed = first.request(install_req.clone()).await.unwrap();
        assert_eq!(installed["result"]["state"], "applied", "{installed}");
        for (req, reply) in [(staged_req, staged), (install_req, installed)] {
            assert_eq!(reply["result"]["operation_id"], req["correlation_id"]);
            originals.push((i, req, reply));
        }
        let started = first
            .request(request(
                &hub_key,
                &coglets[i],
                id + 2,
                "hub.start",
                json!({}),
            ))
            .await
            .unwrap();
        assert_eq!(started["result"]["state"], "applied", "{started}");
        links.push(event(&sockets[i], &surfaces[i], &coglets[i], 1, 1).await);
        let status = step(&first, &hub_key, &coglets[i], 0, id + 3).await;
        assert_eq!(status["result"]["live_tree"], tree);
        before.push(status["result"]["step"].as_u64().unwrap());
    }
    child.kill();
    drop(links);
    let journals = (0..2)
        .map(|i| {
            journal_marker(
                &wals[i],
                &wasms[i],
                1,
                format!("{}\n", markers[i]).as_bytes(),
            )
        })
        .collect::<Vec<_>>();
    for i in 0..2 {
        assert_eq!(journals[i]["step"], before[i]);
        std::fs::remove_file(&sockets[i]).unwrap(); // exact reaped child's sockets only
    }
    tokio::time::timeout(Duration::from_secs(50), async {
        while hub.session(device).await.is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SIGKILL session retires before replacement");
    config["invite"] = Value::Null;
    // Valid owner-bound policy, but different from the installed policy pin on
    // the LAST target in recovery's sorted order: no earlier target may listen.
    let snapshots = wals.each_ref().map(|p| std::fs::read(p).unwrap());
    let mut changed = config.clone();
    let last = usize::from(coglets[1] > coglets[0]);
    changed["adapters"][last]["grants"]["resources"] = json!(["audio.mic"]);
    refused(&changed, root, &sockets, "recovery-policy-mismatch").await;
    for i in 0..2 {
        assert_eq!(
            std::fs::read(&wals[i]).unwrap(),
            snapshots[i],
            "refused recovery changed WAL"
        );
    }
    save(&config_path, &config);
    let mut restarted = Daemon::spawn(&config_path, &root.join("restart.log"));
    let second = session(&hub, device, &mut restarted).await;
    // No fresh hub.start: recover both persisted running states and engines.
    for i in 0..2 {
        let status = step(&second, &hub_key, &coglets[i], before[i], 0x400 + i as u64).await;
        assert_eq!(
            status["result"]["step"], before[i],
            "recovery must not execute unsolicited work"
        );
    }
    for (n, (i, req, reply)) in originals.iter().enumerate() {
        let mut collision = request(&hub_key, &coglets[*i], 0, "hub.start", json!({}));
        collision["correlation_id"] = req["correlation_id"].clone();
        let denied = second.request(collision).await.unwrap();
        assert_eq!(denied["error"]["code"], "conflict", "{denied}");
        let receipt = second
            .request(request(
                &hub_key,
                &coglets[*i],
                0x500 + n as u64,
                "hub.receipt",
                json!({"operation_id":req["correlation_id"]}),
            ))
            .await
            .unwrap();
        assert_eq!(
            receipt["result"], reply["result"],
            "original receipt survives restart AND ID collision"
        );
        let retried = if req["method"] == "manage.patch" {
            let tree = code_tree_hash(&files[*i]).unwrap();
            let bytes = patch(&hub_key, &coglets[*i], &files[*i], &tree);
            assert_eq!(json!(hash(&bytes)), req["params"]["sha256"]);
            second
                .patch(req.clone(), &mut bytes.as_slice())
                .await
                .unwrap()
        } else {
            second.request(req.clone()).await.unwrap()
        };
        assert_eq!(
            retried["result"], reply["result"],
            "same original ID retry must not duplicate effects"
        );
    }
    let mut links = vec![];
    let mut after = vec![];
    for i in 0..2 {
        links.push(event(&sockets[i], &surfaces[i], &coglets[i], 2, 2).await);
        let status = step(
            &second,
            &hub_key,
            &coglets[i],
            before[i] + 1,
            0x600 + i as u64,
        )
        .await;
        after.push(status["result"]["step"].as_u64().unwrap());
    }
    restarted.kill();
    drop(links);
    for i in 0..2 {
        assert_eq!(
            journal_marker(
                &wals[i],
                &wasms[i],
                1,
                format!("{}\n", markers[i]).as_bytes()
            ),
            journals[i]
        );
        let new = journal_marker(
            &wals[i],
            &wasms[i],
            2,
            format!("{}\n", markers[i]).as_bytes(),
        );
        assert_eq!(new["step"], after[i]);
        assert!(after[i] > before[i]);
        assert_eq!(new["code_hash"], journals[i]["code_hash"]);
        let store = coglet_runtime::DurableStore::open(&wals[i]).unwrap();
        assert_eq!(
            store
                .records()
                .iter()
                .filter(|r| r["step"].is_number())
                .count(),
            2
        );
    }
    assert!(!root.join("no-git-validator").exists());
}
#[path = "../support/multi_adapter_gates.rs"]
mod gates;
use gates::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_native_targets_independent_output_leases_and_boot_closed_restart() {
    tokio::time::timeout(Duration::from_secs(100), qualify_gates(true))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_native_targets_publish_new_actions_after_sigkill_without_profile() {
    tokio::time::timeout(Duration::from_secs(100), qualify_gates(false))
        .await
        .unwrap();
}

async fn qualify_gates(profile: bool) {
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
    if !profile {
        config.as_object_mut().unwrap().remove("profile");
    }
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
    let first_instance = if profile {
        enable(&producer, &actor, &coglets[0], 0, &pins[0]).await
    } else {
        Value::Null
    };
    let (a, act_a) = action_event(&sockets[0], &surfaces[0], &coglets[0], 1, 1).await;
    if profile {
        closed(&sockets[1], &surfaces[1]).await;
        assert_eq!(
            enable(&producer, &actor, &coglets[1], 1, &pins[1]).await,
            first_instance
        );
    }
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
        if profile {
            closed(&sockets[i], &surfaces[i]).await;
        }
    }
    if !profile {
        // Ordinary routing has no producer lease to restore. Both recovered
        // guests must execute and expose a NEW durable action without start.
        let mut received = vec![];
        for i in 0..2 {
            let (link, action) = action_event(&sockets[i], &surfaces[i], &coglets[i], 2, 2).await;
            assert_ne!(
                action["body"]["action"]["id"],
                [&act_a, &act_b][i]["body"]["action"]["id"]
            );
            received.push((link, action));
        }
        restarted.kill();
        for (i, (_, action)) in received.iter().enumerate() {
            let record = action_journal(&wals[i], &wasms[i], &coglets[i], 2);
            assert!(record["step"].as_u64().unwrap() > original[i]["step"].as_u64().unwrap());
            let emitted = record["calls"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["op"] == "emit")
                .unwrap();
            let mut projected = emitted["argument"].clone();
            projected["deadline"] = action["body"]["action"]["deadline"].clone();
            assert_eq!(projected, action["body"]["action"]);
            let store = coglet_runtime::DurableStore::open(&wals[i]).unwrap();
            let id = action["body"]["action"]["id"].as_str().unwrap();
            assert_eq!(
                store.state().unwrap()["dispatches"][id]["envelope_hex"],
                hex::encode(coglet_runtime::cbor(action).unwrap())
            );
        }
        return;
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
