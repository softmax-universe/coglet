//! Production cogletd + encrypted iroh patch/install/native log tail, actual
//! SIGKILL/reopen, stable consumed cursor and newly committed postrestart Wasm.
//! Operator provisioning is not installation. All installed bytes enter through
//! manage.patch; the non-existent validator path must never be executed.
#![cfg(all(target_os = "linux", feature = "device", feature = "native-engine"))]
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn production_daemon_patch_install_native_tail_sigkill_resume_and_later_wasm() {
    tokio::time::timeout(Duration::from_secs(100), qualify(false))
        .await
        .expect("bounded daemon qualification");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn production_daemon_changed_wasm_patch_sigkill_reconstructs_replacement_engine() {
    tokio::time::timeout(Duration::from_secs(100), qualify(true))
        .await
        .expect("bounded changed-Wasm daemon qualification");
}
async fn qualify(replace_wasm: bool) {
    let root = tempfile::Builder::new()
        .prefix("manage-tail-")
        .tempdir()
        .unwrap();
    let root = root.path();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hub_key = SecretKey::from_bytes(&[81; 32]);
    let device_key = SecretKey::from_bytes(&[82; 32]);
    let coglet_key = SecretKey::from_bytes(&[83; 32]);
    let surface = format!("surface:{}", SecretKey::from_bytes(&[84; 32]).public());
    let coglet = format!("coglet:{}", coglet_key.public());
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
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.to_string(),"coglet":coglet,"generation":9,"expires":expires,"methods":methods});
    let delegation = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
    let authority_path = root.join("authority.sqlite");
    {
        let authority = Authority::open(&authority_path).unwrap();
        authority.open_window(Duration::from_secs(60)).unwrap();
        let grants: Vec<_> = methods
            .iter()
            .map(|m| Grant {
                method: (*m).into(),
                target: Some(coglet.clone()),
                expires,
                generation: 7,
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
        authority
            .accept_delegation(hub.id(), device, &coglet, &delegation, || Some(now))
            .unwrap();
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
    std::fs::write(&kill, br#"{"latched":false}"#).unwrap();
    let binding = root.join("binding.json");
    std::fs::write(
        &binding,
        serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[coglet]})).unwrap(),
    )
    .unwrap();
    let socket = root.join("s");
    let config_path = root.join("router.json");
    let mut config = json!({"hub":hub.id().to_string(),"device":device.to_string(),"identity_path":key_path,"authority_path":authority_path,
        "validator_path":root.join("no-git-validator"),"wal_root":root.join("wal"),"quarantine":root.join("quarantine"),"catalog":catalog(),
        "grants":{"coglet":coglet,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"]},"kill_switch":kill,
        "hub_addr":hub.addr().ip_addrs().next().unwrap(),"invite":invite,
        "targets":{(coglet.clone()):{"grant_generation":7,"delegation_generation":9,"manage":{"read_paths":["/logs/"],"write_paths":[]},
            "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}}},
        "adapter":{"socket":socket,"binding":binding,"uid":unsafe{libc::geteuid()},"coglet":coglet}});
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let mut child = Daemon::spawn(&config_path, &root.join("first.log"));
    let first = session(&hub, device, &mut child).await;
    let root_files = files(&coglet);
    let tree = code_tree_hash(&root_files).unwrap();
    let wasm = hex::decode(&root_files["bin/step.wasm"]).unwrap();
    let bytes = patch(&hub_key, &coglet, &root_files, &tree);
    let patch_req = request(
        &hub_key,
        &coglet,
        0x20,
        "manage.patch",
        json!({"size":bytes.len(),"sha256":hash(&bytes)}),
    );
    let staged = first.patch(patch_req.clone(), &mut bytes.as_slice()).await;
    child.alive();
    let staged = staged.expect("production daemon must negotiate current 2.0 for manage.patch");
    assert_eq!(staged["result"]["state"], "applied", "{staged}");
    assert_eq!(
        staged["result"]["operation_id"],
        patch_req["correlation_id"]
    );
    let wal = root
        .join("wal")
        .join(coglet_runtime::digest(coglet.as_bytes()))
        .join("state.wal");
    assert!(!wal.exists(), "staged patch is not a seeded install");
    let install = request(
        &hub_key,
        &coglet,
        0x21,
        "hub.install",
        json!({"initial":tree,"delegation":delegation}),
    );
    let installed = first.request(install.clone()).await.unwrap();
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    assert_eq!(
        installed["result"]["operation_id"],
        install["correlation_id"]
    );
    let status = first
        .request(request(&hub_key, &coglet, 0x22, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["live_tree"], tree, "{status}");
    assert_eq!(status["result"]["generation"], 5);
    assert_eq!(status["result"]["state"], "stopped");
    let started = first
        .request(request(&hub_key, &coglet, 0x23, "hub.start", json!({})))
        .await
        .unwrap();
    assert_eq!(started["result"]["state"], "applied", "{started}");
    let adapter = event(&socket, &surface, &coglet, 1, 1).await;
    let before = step(&first, &hub_key, &coglet, 0, 0x24).await;
    let (prefix, cursor) = tail(&first, &hub_key, &coglet, 0x25, 0).await;
    assert!(
        prefix.len() > 32768,
        "real guest requires bounded multiple chunks"
    );
    let entries: Vec<Value> = prefix
        .split_inclusive(|b| *b == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["path"], "/logs/stdout");
    assert_eq!(entries[0]["file_offset"], 0);
    assert!(
        hex::decode(entries[0]["hex"].as_str().unwrap())
            .unwrap()
            .starts_with(b"native-tail-guest\n")
    );
    // Equality must wait, return no bytes, and preserve the consumed cursor.
    assert_eq!(
        tail(&first, &hub_key, &coglet, 0x26, cursor).await,
        (vec![], cursor)
    );
    let (live_tree, live_wasm, live_generation, marker, replacement) = if replace_wasm {
        let files = files_with_marker(&coglet, "native-next-guest");
        let next_tree = code_tree_hash(&files).unwrap();
        let next_wasm = hex::decode(&files["bin/step.wasm"]).unwrap();
        assert_ne!(next_wasm, wasm);
        assert_ne!(next_tree, tree);
        let bytes = patch_at(&hub_key, &coglet, &files, &next_tree, Some(&tree), 6);
        let req = request(
            &hub_key,
            &coglet,
            0x27,
            "manage.patch",
            json!({"size":bytes.len(),"sha256":hash(&bytes)}),
        );
        let reply = first
            .patch(req.clone(), &mut bytes.as_slice())
            .await
            .unwrap();
        assert_eq!(reply["result"]["state"], "applied", "{reply}");
        let current = first
            .request(request(&hub_key, &coglet, 0x28, "hub.status", json!({})))
            .await
            .unwrap();
        assert_eq!(current["result"]["live_tree"], next_tree);
        assert_eq!(current["result"]["generation"], 6);
        assert_eq!(
            current["result"]["step"], before["result"]["step"],
            "patch alone executes no guest"
        );
        (
            next_tree,
            next_wasm,
            6,
            b"native-next-guest\n".as_slice(),
            Some((req, reply)),
        )
    } else {
        (
            tree.clone(),
            wasm.clone(),
            5,
            b"native-tail-guest\n".as_slice(),
            None,
        )
    };
    child.kill();
    drop(adapter);
    let original_journal = journal(&wal, &wasm, 1);
    assert_eq!(original_journal["step"], before["result"]["step"]);
    // Supervisor cleanup ONLY of its exact reaped child's stale adapter socket;
    // this is not proof of daemon-owned automatic socket reclamation.
    std::fs::remove_file(&socket).unwrap();
    tokio::time::timeout(Duration::from_secs(50), async {
        while hub.session(device).await.is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SIGKILL transport retires before replacement observation");
    config["invite"] = Value::Null;
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let mut restarted = Daemon::spawn(&config_path, &root.join("restart.log"));
    let second = session(&hub, device, &mut restarted).await;
    // No second hub.start: persisted running state must reconstruct the engine.
    let status = step(
        &second,
        &hub_key,
        &coglet,
        before["result"]["step"].as_u64().unwrap(),
        0x30,
    )
    .await;
    assert_eq!(status["result"]["live_tree"], live_tree);
    assert_eq!(status["result"]["generation"], live_generation);
    assert_eq!(status["result"]["step"], before["result"]["step"]);
    for (n, original, reply) in [(0x31, &patch_req, &staged), (0x32, &install, &installed)] {
        let receipt = second
            .request(request(
                &hub_key,
                &coglet,
                n,
                "hub.receipt",
                json!({"operation_id":original["correlation_id"]}),
            ))
            .await
            .unwrap();
        assert_eq!(
            receipt["result"], reply["result"],
            "original operation receipt survives actual daemon restart"
        );
    }
    if let Some((original, reply)) = replacement {
        let retained = second
            .request(request(
                &hub_key,
                &coglet,
                0x39,
                "hub.receipt",
                json!({"operation_id":original["correlation_id"]}),
            ))
            .await
            .unwrap();
        assert_eq!(retained["result"], reply["result"]);
    }
    assert_eq!(
        tail(&second, &hub_key, &coglet, 0x33, 0).await,
        (prefix.clone(), cursor)
    );
    assert_eq!(
        tail(&second, &hub_key, &coglet, 0x34, cursor).await,
        (vec![], cursor)
    );
    let adapter = event(&socket, &surface, &coglet, 2, 2).await;
    let after = step(
        &second,
        &hub_key,
        &coglet,
        before["result"]["step"].as_u64().unwrap() + 1,
        0x35,
    )
    .await;
    let (suffix, end) = tail(&second, &hub_key, &coglet, 0x36, cursor).await;
    assert!(end > cursor);
    let entry: Value = serde_json::from_slice(&suffix).unwrap();
    assert_eq!(entry["path"], "/logs/stdout");
    assert_eq!(entry["file_offset"], 20000);
    assert!(
        hex::decode(entry["hex"].as_str().unwrap())
            .unwrap()
            .starts_with(marker)
    );
    let (all, all_end) = tail(&second, &hub_key, &coglet, 0x37, 0).await;
    // A tail is capped at 65536; continue at its terminal cursor, never truncate
    // or assume one call contains the complete two-step canonical stream.
    let (rest, rest_end) = tail(&second, &hub_key, &coglet, 0x38, all_end).await;
    assert_eq!([all, rest].concat(), [prefix, suffix].concat());
    assert_eq!(rest_end, end);
    restarted.kill();
    drop(adapter);
    let new_journal = journal_marker(&wal, &live_wasm, 2, marker);
    if replace_wasm {
        // ABI steps restart per code-pinned trace; router status spans revisions.
        assert_eq!(new_journal["step"], 0);
        assert_eq!(
            after["result"]["step"],
            before["result"]["step"].as_u64().unwrap() + 1
        );
        assert_ne!(new_journal["code_hash"], original_journal["code_hash"]);
    } else {
        assert_eq!(new_journal["step"], after["result"]["step"]);
        assert!(new_journal["step"].as_u64().unwrap() > original_journal["step"].as_u64().unwrap());
    }
    let store = coglet_runtime::DurableStore::open(&wal).unwrap();
    assert_eq!(
        store
            .records()
            .iter()
            .filter(|r| r.get("step").is_some())
            .count(),
        2
    );
    drop(store);
    assert_eq!(journal(&wal, &wasm, 1), original_journal);
    assert!(!root.join("no-git-validator").exists());
}
