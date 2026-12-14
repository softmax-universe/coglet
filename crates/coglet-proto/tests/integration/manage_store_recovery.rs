//! Current-protocol successors of the accepted-store process/race controls.
//! Real SQLite files and SIGKILL, but a SYNTHETIC executable-policy callback:
//! these tests do not qualify guest execution, cogletd or language-neutral wire conformance.
#![cfg(target_os = "linux")]

use coglet_proto::{
    authority::{
        Authority, AuthorityError, Grant, Scope,
        patches::{PatchOperation, PatchPins, PatchStore, StoreError},
    },
    manage_patch::{Patch, code_tree_hash},
    signing, wire,
};
use ed25519_dalek::{Signer, SigningKey};
use iroh::{EndpointId, SecretKey};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("manage-store-{}", SecretKey::generate().public()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn db(&self) -> PathBuf {
        self.0.join("authority.sqlite")
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Fixture {
    authority: Authority,
    store: PatchStore,
    key: SigningKey,
    peer: EndpointId,
    device: EndpointId,
    target: String,
    scope: Scope,
}
impl Fixture {
    fn open(path: &Path) -> Self {
        let authority = Authority::open(path).unwrap();
        let store = PatchStore::new(authority.clone()).unwrap();
        let key = SigningKey::from_bytes(&[2; 32]);
        let peer = hex::encode(key.verifying_key().as_bytes()).parse().unwrap();
        Self {
            authority,
            store,
            key,
            peer,
            device: SecretKey::from_bytes(&[4; 32]).public(),
            target: format!("coglet:{}", SecretKey::from_bytes(&[3; 32]).public()),
            scope: Scope {
                actor: format!("hub:{peer}"),
                ticket: Some("ab".repeat(16)),
            },
        }
    }
    fn provision(path: &Path) -> Self {
        let f = Self::open(path);
        f.authority.open_window(Duration::from_secs(30)).unwrap();
        let grant = Grant {
            method: "manage.patch".into(),
            target: Some(f.target.clone()),
            expires: 1000,
            generation: 7,
        };
        let invite = f
            .authority
            .issue_invite(f.peer, Duration::from_secs(30), vec![grant.clone()])
            .unwrap();
        f.authority.enroll(f.peer, Some(&invite)).unwrap();
        f.authority
            .provision_scope(f.peer, &f.scope, &grant)
            .unwrap();
        let statement = json!({"purpose":"delegation","hub":f.peer.to_string(),"device":f.device.to_string(),"coglet":f.target,"generation":9,"expires":1000,"methods":["manage.patch"]});
        let key = SecretKey::from_bytes(&[3; 32]);
        let signed = json!({"signer":key.public().to_string(),"signature":hex::encode(key.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes()),"statement":statement});
        f.authority
            .accept_delegation(f.peer, f.device, &f.target, &signed, || Some(10))
            .unwrap();
        f
    }
    fn pins(&self) -> PatchPins {
        PatchPins {
            hub: self.peer,
            device: self.device,
            grant_generation: 7,
            delegation_generation: 9,
        }
    }
    fn operation(&self, id: u8, generation: u64) -> (PatchOperation, Patch) {
        // Deliberately data-only Wasm, not a valid executable qualification.
        let files = BTreeMap::from([
            ("bin/step.wasm".into(), "0061736d01000000".into()),
            (
                "prompts/system.txt".into(),
                hex::encode(format!("generation {generation}")),
            ),
        ]);
        let mut value = json!({"revision":code_tree_hash(&files).unwrap(),"generation":generation,"files":files.iter().map(|(path, bytes)| json!({"path":path,"bytes":bytes})).collect::<Vec<_>>(),"signature":"00".repeat(64)});
        let unsigned = Patch::from_value(value.clone()).unwrap();
        value["signature"] = json!(hex::encode(
            self.key
                .sign(
                    &unsigned
                        .preimage(&self.peer.to_string(), &self.target)
                        .unwrap()
                )
                .to_bytes()
        ));
        let patch = Patch::from_value(value).unwrap();
        let bytes = wire::encode(patch.value()).unwrap();
        let request = json!({"correlation_id":format!("{id:02x}").repeat(16),"method":"manage.patch","target":self.target,"params":{"size":bytes.len(),"sha256":hex::encode(Sha256::digest(bytes))},"context":{"actor":self.scope.actor,"ticket":self.scope.ticket},"timeout_ms":1000});
        (PatchOperation::new(self.peer, &request).unwrap(), patch)
    }
    fn admit(&self, op: &PatchOperation, patch: &Patch) -> Value {
        self.store
            .admit(op, patch, &self.pins(), || Some(10), || Ok(()))
            .unwrap()
    }
    fn complete(&self, op: &PatchOperation) -> Value {
        self.store
            .complete_preinstall(op, &self.pins(), || Some(10), || Ok(true), |_| Ok(()))
            .unwrap()
    }
}

/// Exact retained custody, independent of the PatchStore read projection.
fn snapshot(path: &Path) -> Value {
    let db = Connection::open(path).unwrap();
    let queries = [
        (
            "operations",
            "SELECT peer,operation_id,target,digest,request,hex(patch),grant_generation,delegation_generation,device,receipt FROM proto_patch_operations ORDER BY peer,operation_id,target",
        ),
        (
            "audit",
            "SELECT peer,operation_id,target,digest,actor,ticket,generation,revision,outcome,completed_at FROM proto_patch_audit ORDER BY peer,operation_id,target",
        ),
        (
            "staging",
            "SELECT hub,target,generation,revision,files,operation_id FROM proto_patch_staging ORDER BY hub,target",
        ),
        (
            "watermarks",
            "SELECT hub,target,generation FROM proto_patch_watermarks ORDER BY hub,target",
        ),
    ];
    let mut result = json!({});
    for (name, query) in queries {
        let mut statement = db.prepare(query).unwrap();
        let columns = statement.column_count();
        let rows = statement
            .query_map([], |row| {
                Ok((0..columns)
                    .map(|column| row.get::<_, Option<String>>(column).unwrap())
                    .collect::<Vec<_>>())
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        result[name] = json!(rows);
    }
    result
}

/// Always reap an exact owned child, including assertion/timeout unwinding.
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn hold(root: &Path, marker: &str) {
    let marker_path = root.join("reached.tmp");
    fs::write(&marker_path, marker).unwrap();
    fs::rename(marker_path, root.join("reached")).unwrap();
    // No clock controls production authority here. This is a bounded test-child
    // rendezvous, SIGKILLed by its parent before its own safety watchdog fires.
    std::thread::sleep(Duration::from_secs(60));
    panic!("parent failed to terminate process-death fixture");
}

#[test]
#[ignore = "subprocess fixture: invoked by patch_process_death_retains_exact_original_custody"]
fn patch_crash_child() {
    let root = PathBuf::from(std::env::var_os("COGLET_PATCH_CRASH_ROOT").unwrap());
    let phase = std::env::var("COGLET_PATCH_CRASH_PHASE").unwrap();
    let f = Fixture::open(&root.join("authority.sqlite"));
    let (op, patch) = f.operation(1, 5);
    if phase == "admit-before" || phase == "admit-after" {
        let calls = std::cell::Cell::new(0);
        let stop = if phase == "admit-before" { 1 } else { 2 };
        f.store
            .admit_guarded(
                &op,
                &patch,
                &f.pins(),
                || Some(10),
                || Ok(()),
                || {
                    calls.set(calls.get() + 1);
                    if calls.get() == stop {
                        hold(&root, &phase);
                    }
                    Ok(())
                },
            )
            .unwrap();
        panic!("admission barrier not reached");
    }
    f.admit(&op, &patch);
    if phase == "policy" {
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || Ok(true),
                |_| {
                    hold(&root, &phase);
                    Ok(())
                },
            )
            .unwrap();
        panic!("policy barrier not reached");
    }
    assert_eq!(phase, "terminal");
    assert_eq!(f.complete(&op)["state"], "applied");
    hold(&root, &phase);
}

#[test]
fn patch_process_death_retains_exact_original_custody() {
    use std::os::unix::process::ExitStatusExt;
    for phase in ["admit-before", "admit-after", "policy", "terminal"] {
        let root = Root::new();
        drop(Fixture::provision(&root.db()));
        let mut child = OwnedChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "manage_store_recovery::patch_crash_child",
                    "--nocapture",
                ])
                .env("COGLET_PATCH_CRASH_ROOT", &root.0)
                .env("COGLET_PATCH_CRASH_PHASE", phase)
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if root.0.join("reached").exists() {
                break;
            }
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "{phase}: child exited before actual barrier"
            );
            assert!(Instant::now() < deadline, "{phase}: barrier watchdog");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fs::read_to_string(root.0.join("reached")).unwrap(), phase);
        child.0.kill().unwrap();
        assert_eq!(
            child.0.wait().unwrap().signal(),
            Some(9),
            "{phase}: must be actual SIGKILL"
        );
        let f = Fixture::open(&root.db());
        let (op, patch) = f.operation(1, 5);
        let recovered = snapshot(&root.db());
        let admitted = phase == "policy" || phase == "terminal";
        let applied = phase == "terminal";
        assert_eq!(
            recovered["operations"].as_array().unwrap().len(),
            usize::from(admitted),
            "{phase}"
        );
        assert_eq!(
            recovered["audit"].as_array().unwrap().len(),
            usize::from(applied),
            "{phase}"
        );
        assert_eq!(
            recovered["staging"].as_array().unwrap().len(),
            usize::from(applied),
            "{phase}"
        );
        assert_eq!(recovered["watermarks"], json!([]));
        if admitted {
            assert_eq!(recovered["operations"][0][3], op.intent());
            assert_eq!(
                recovered["operations"][0][4],
                serde_json::to_string(op.request()).unwrap()
            );
            assert_eq!(
                recovered["operations"][0][5],
                hex::encode_upper(wire::encode(patch.value()).unwrap())
            );
            assert_eq!(recovered["operations"][0][6], "7");
            assert_eq!(recovered["operations"][0][7], "9");
            assert_eq!(recovered["operations"][0][8], f.device.to_string());
            assert_eq!(
                f.store.receipt(&op, || Some(10)).unwrap().unwrap()["state"],
                if applied { "applied" } else { "queued" }
            );
        } else {
            assert!(f.store.receipt(&op, || Some(10)).unwrap().is_none());
        }
        f.admit(&op, &patch); // Identical original ID, not a replacement operation.
        let terminal = f.complete(&op);
        assert_eq!(terminal["state"], "applied");
        let candidate = f.store.staged(&f.peer, &f.target).unwrap().unwrap();
        assert_eq!(candidate.generation(), 5);
        assert_eq!(
            candidate.revision(),
            patch.value()["revision"].as_str().unwrap()
        );
        assert_eq!(
            candidate.files()["prompts/system.txt"],
            hex::encode("generation 5")
        );
        let completed = snapshot(&root.db());
        assert_terminal_identity(&completed, &f, &op, &patch, &terminal);
        assert_eq!(completed["operations"].as_array().unwrap().len(), 1);
        assert_eq!(completed["audit"].as_array().unwrap().len(), 1);
        assert_eq!(
            serde_json::from_value::<Vec<Vec<Option<String>>>>(completed["audit"].clone()).unwrap()
                [0][8],
            Some(serde_json::to_string(&terminal).unwrap())
        );
        drop(f);
        let reopened = Fixture::open(&root.db());
        assert_eq!(reopened.admit(&op, &patch), terminal);
        assert_eq!(reopened.complete(&op), terminal);
        assert_eq!(
            snapshot(&root.db()),
            completed,
            "{phase}: retry must not write a second audit or change custody"
        );
        println!("executed SIGKILL/reopen boundary {phase}");
    }
}

/// Two independent SQL connections with a bounded rendezvous. If a writer
/// panics before ready, the peer times out instead of hanging at a Barrier.
/// This races completion starts; it does not claim a particular SQL lock order.
fn concurrent_completions(path: &Path, inputs: [(u8, u64); 2]) -> [(u8, u64, Value); 2] {
    std::thread::scope(|threads| {
        let (ready_send, ready_receive) = mpsc::channel();
        let writers = inputs.map(|(id, generation)| {
            let path = path.to_owned();
            let ready_send = ready_send.clone();
            let (start_send, start_receive) = mpsc::channel();
            let writer = threads.spawn(move || {
                let f = Fixture::open(&path);
                let (op, patch) = f.operation(id, generation);
                assert_eq!(f.admit(&op, &patch)["state"], "queued");
                ready_send.send(()).unwrap();
                start_receive.recv_timeout(Duration::from_secs(10)).unwrap();
                (id, generation, f.complete(&op))
            });
            (writer, start_send)
        });
        drop(ready_send);
        for _ in 0..2 {
            ready_receive.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        for (_, start_send) in &writers {
            start_send.send(()).unwrap();
        }
        writers.map(|(writer, _)| writer.join().unwrap())
    })
}

fn assert_terminal_identity(
    snapshot: &Value,
    f: &Fixture,
    op: &PatchOperation,
    patch: &Patch,
    receipt: &Value,
) {
    let id = op.request()["correlation_id"].as_str().unwrap();
    let operation = snapshot["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[1] == id)
        .unwrap();
    let audit = snapshot["audit"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[1] == id)
        .unwrap();
    assert_eq!(operation[0], f.peer.to_string());
    assert_eq!(operation[2], f.target);
    assert_eq!(operation[3], op.intent());
    assert_eq!(operation[4], serde_json::to_string(op.request()).unwrap());
    assert_eq!(
        operation[5],
        hex::encode_upper(wire::encode(patch.value()).unwrap())
    );
    assert_eq!(operation[6], "7");
    assert_eq!(operation[7], "9");
    assert_eq!(operation[8], f.device.to_string());
    assert_eq!(operation[9], serde_json::to_string(receipt).unwrap());
    assert_eq!(audit[0], operation[0]);
    assert_eq!(audit[2], operation[2]);
    assert_eq!(audit[3], operation[3]);
    assert_eq!(audit[4], f.scope.actor);
    assert_eq!(audit[5], json!(f.scope.ticket));
    assert_eq!(
        audit[6],
        patch.value()["generation"].as_u64().unwrap().to_string()
    );
    assert_eq!(audit[7], patch.value()["revision"]);
    assert_eq!(audit[8], operation[9]);
    assert_eq!(audit[9], "10");
    assert_eq!(receipt["operation_id"], id);
}

#[test]
fn independent_patch_writers_have_one_cas_winner_and_retained_loser() {
    let root = Root::new();
    drop(Fixture::provision(&root.db()));
    let results = concurrent_completions(&root.db(), [(11, 5), (12, 5)]);
    assert_eq!(
        results
            .iter()
            .filter(|(_, _, r)| r["state"] == "applied")
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|(_, _, r)| r["state"] == "failed" && r["error"]["code"] == "conflict")
            .count(),
        1
    );
    let before = snapshot(&root.db());
    let f = Fixture::open(&root.db());
    let winner = results
        .iter()
        .find(|(_, _, r)| r["state"] == "applied")
        .unwrap()
        .0;
    assert_eq!(before["staging"][0][5], format!("{winner:02x}").repeat(16));
    for (id, generation, original) in results {
        let (op, patch) = f.operation(id, generation);
        assert_terminal_identity(&before, &f, &op, &patch, &original);
        assert_eq!(f.admit(&op, &patch), original);
        assert_eq!(f.complete(&op), original);
    }
    assert_eq!(snapshot(&root.db()), before);
    assert_eq!(before["operations"].as_array().unwrap().len(), 2);
    assert_eq!(before["audit"].as_array().unwrap().len(), 2);
    assert_eq!(before["staging"].as_array().unwrap().len(), 1);
    assert_eq!(
        f.store
            .staged(&f.peer, &f.target)
            .unwrap()
            .unwrap()
            .generation(),
        5
    );
}

#[test]
fn independent_patch_writers_never_rewind_a_newer_generation() {
    let root = Root::new();
    drop(Fixture::provision(&root.db()));
    let results = concurrent_completions(&root.db(), [(31, 5), (32, 6)]);
    let f = Fixture::open(&root.db());
    let candidate = f.store.staged(&f.peer, &f.target).unwrap().unwrap();
    assert_eq!(candidate.generation(), 6);
    assert_eq!(
        candidate.files()["prompts/system.txt"],
        hex::encode("generation 6")
    );
    let before = snapshot(&root.db());
    assert_eq!(before["staging"][0][5], format!("{:02x}", 32).repeat(16)); // original ID 32 owns generation 6
    for (id, generation, receipt) in results {
        if generation == 6 {
            assert_eq!(receipt["state"], "applied");
        } else {
            assert!(
                receipt["state"] == "applied"
                    || (receipt["state"] == "failed" && receipt["error"]["code"] == "conflict")
            );
        }
        let (op, patch) = f.operation(id, generation);
        assert_terminal_identity(&before, &f, &op, &patch, &receipt);
        assert_eq!(f.admit(&op, &patch), receipt);
        assert_eq!(f.complete(&op), receipt);
    }
    assert_eq!(snapshot(&root.db()), before);
    let (stale, patch) = f.operation(33, 5);
    f.admit(&stale, &patch);
    let refused = f.complete(&stale);
    assert_eq!(refused["state"], "failed");
    assert_eq!(refused["error"]["code"], "conflict");
    assert_eq!(
        f.store
            .staged(&f.peer, &f.target)
            .unwrap()
            .unwrap()
            .generation(),
        6
    );
    drop(f);
    let f = Fixture::open(&root.db());
    assert_eq!(f.store.receipt(&stale, || Some(10)).unwrap(), Some(refused));
    assert_eq!(
        f.store
            .staged(&f.peer, &f.target)
            .unwrap()
            .unwrap()
            .generation(),
        6
    );
}

#[test]
fn expiry_after_synthetic_verification_retains_terminal_original_and_no_effect() {
    let root = Root::new();
    let f = Fixture::provision(&root.db());
    let (op, patch) = f.operation(40, 5);
    f.admit(&op, &patch);
    let before = snapshot(&root.db());
    let time = std::cell::Cell::new(10);
    let entered = std::cell::Cell::new(false);
    let result = f.store.complete_preinstall(
        &op,
        &f.pins(),
        || Some(time.get()),
        || Ok(true),
        |_| {
            entered.set(true);
            time.set(1000);
            Ok(())
        },
    );
    assert!(
        entered.get(),
        "must cross actual policy callback, not an earlier refusal"
    );
    let terminal = result.unwrap();
    assert_eq!(terminal["state"], "failed");
    assert_eq!(terminal["error"]["code"], "permission_denied");
    assert!(f.store.receipt(&op, || Some(1000)).is_err());
    let after = snapshot(&root.db());
    assert_eq!(after["staging"], before["staging"]);
    assert_eq!(after["watermarks"], before["watermarks"]);
    let mut original = after["operations"].clone();
    original[0][9] = before["operations"][0][9].clone();
    assert_eq!(
        original, before["operations"],
        "only terminal receipt may change"
    );
    assert_eq!(after["audit"].as_array().unwrap().len(), 1);
    drop(f);
    let f = Fixture::open(&root.db());
    // A separately authorized test-clock epoch may disclose, never resurrect
    // the original. This is not production rollback permission.
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap(),
        Some(terminal.clone())
    );
    assert_eq!(f.complete(&op), terminal);
    assert_eq!(snapshot(&root.db()), after);
}

#[test]
fn precredit_and_original_retry_recheck_authority_without_storage_mutation() {
    let root = Root::new();
    let f = Fixture::provision(&root.db());
    let (op, patch) = f.operation(20, 5);
    let empty = snapshot(&root.db());
    f.store.precheck(&op, &f.pins(), || Some(10)).unwrap();
    assert_eq!(snapshot(&root.db()), empty);
    f.admit(&op, &patch);
    let terminal = f.complete(&op);
    let completed = snapshot(&root.db());
    for pins in [
        PatchPins {
            hub: SecretKey::generate().public(),
            ..f.pins()
        },
        PatchPins {
            device: SecretKey::generate().public(),
            ..f.pins()
        },
        PatchPins {
            grant_generation: 8,
            ..f.pins()
        },
        PatchPins {
            delegation_generation: 10,
            ..f.pins()
        },
    ] {
        assert!(matches!(
            f.store.precheck(&op, &pins, || Some(10)),
            Err(StoreError::Authority(AuthorityError::PermissionDenied))
        ));
        let result = f.store.admit(
            &op,
            &patch,
            &pins,
            || Some(10),
            || panic!("unauthorized retry reached fence"),
        );
        if pins.hub != f.peer {
            // Wrong router fails signed target binding before SQL authorization.
            assert!(matches!(
                result,
                Err(StoreError::Patch(
                    coglet_proto::manage_patch::PatchError::Signature
                ))
            ));
        } else {
            assert!(matches!(
                result,
                Err(StoreError::Authority(AuthorityError::PermissionDenied))
            ));
        }
    }
    for now in [None, Some(1000)] {
        assert!(matches!(
            f.store.precheck(&op, &f.pins(), || now),
            Err(StoreError::Authority(AuthorityError::PermissionDenied))
        ));
        assert!(f.store.receipt(&op, || now).is_err());
    }
    let mut foreign = op.request().clone();
    foreign["context"]["ticket"] = json!("cd".repeat(16));
    let foreign = PatchOperation::new(f.peer, &foreign).unwrap();
    assert!(f.store.receipt(&foreign, || Some(10)).unwrap().is_none());
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap().unwrap(),
        terminal
    );
    f.authority.revoke_peer(f.peer).unwrap();
    assert!(f.store.precheck(&op, &f.pins(), || Some(10)).is_err());
    assert!(
        f.store
            .admit(
                &op,
                &patch,
                &f.pins(),
                || Some(10),
                || panic!("revoked retry reached fence")
            )
            .is_err()
    );
    assert!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || panic!("revoked retry reached absence"),
                |_| panic!("revoked retry reached verifier")
            )
            .is_err()
    );
    assert_eq!(snapshot(&root.db()), completed);
}
