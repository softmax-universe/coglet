//! Durable-store tests, not daemon or executable-policy qualification.
use super::patches::{PatchOperation, PatchPins, PatchStore};
use super::*;
use crate::manage_patch::{Patch, code_tree_hash};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};

mod basis;
mod cancellation;
mod custody;
mod lifetime;

fn cancel_request(op: &PatchOperation, id: u8) -> serde_json::Value {
    let mut request = op.request().clone();
    request["method"] = json!("hub.cancel");
    request["correlation_id"] = json!(format!("{id:02x}").repeat(16));
    request["params"] = json!({"operation_id":op.request()["correlation_id"]});
    request
}

#[test]
fn preinstall_cancel_retains_original_intent_and_atomic_receipt() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(91, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let cancel = cancel_request(&op, 92);
    let result = f
        .store
        .cancel_preinstall(
            f.pins().hub,
            &cancel,
            &f.pins(),
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        json!({"operation_id":op.request()["correlation_id"],"state":"cancelled","step":null,"error":null})
    );
    assert_eq!(f.store.receipt(&op, || Some(10)).unwrap().unwrap(), result);
    assert_eq!(
        f.store
            .cancel_preinstall(
                f.pins().hub,
                &cancel,
                &f.pins(),
                || Some(10),
                || panic!("retry checked absence"),
                || panic!("retry fence"),
                || Ok(())
            )
            .unwrap()
            .unwrap(),
        result
    );
    let mut changed = cancel.clone();
    changed["params"]["operation_id"] = json!("af".repeat(16));
    assert!(matches!(
        f.store.cancel_preinstall(
            f.pins().hub,
            &changed,
            &f.pins(),
            || Some(10),
            || Ok(true),
            || Ok(()),
            || Ok(())
        ),
        Err(super::patches::StoreError::Conflict)
    ));
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    assert!(
        f.store
            .pending(f.pins().hub, &f.coglet, 0)
            .unwrap()
            .is_empty()
    );
    // Completion cannot resurrect a cancelled original.
    assert_eq!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || panic!("cancelled absence"),
                |_| panic!("cancelled verifier")
            )
            .unwrap(),
        result
    );
    let state = f.authority.0.lock().unwrap();
    let saved: (String, Vec<u8>) = state
        .db
        .query_row(
            "SELECT request,patch FROM proto_patch_operations",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved.0).unwrap(),
        *op.request()
    );
    assert_eq!(saved.1, crate::wire::encode(patch.value()).unwrap());
    for (table, expected) in [
        ("proto_patch_cancellations", 1),
        ("proto_patch_audit", 1),
        ("proto_patch_watermarks", 0),
    ] {
        assert_eq!(
            state
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            expected
        );
    }
}

#[test]
fn preinstall_requires_absence_before_policy_and_never_terminalizes_installed_work() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(42, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    assert!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || Ok(false),
                |_| panic!("installed preinstall policy ran")
            )
            .is_err()
    );
    assert!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || Err("WAL unavailable".into()),
                |_| panic!("uncertain absence ran policy")
            )
            .is_err()
    );
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    let clock = std::cell::Cell::new(Some(10));
    assert!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || clock.get(),
                || {
                    clock.set(None);
                    Ok(true)
                },
                |_| Ok(())
            )
            .is_err()
    );
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    let terminal = f
        .store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(terminal["state"], "applied");
    assert_eq!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || panic!("terminal absence resampled"),
                |_| panic!("terminal policy rerun")
            )
            .unwrap(),
        terminal
    );
}

#[test]
fn preinstall_authority_loss_terminalizes_without_effect_and_uncertainty_stays_queued() {
    // Expiry before work, expiry at absence/verification, stale pins/revoke;
    // missing/rollback time, unknown custody and installed state remain queued.
    for mode in 0..11 {
        let f = Fixture::new(std::path::Path::new(":memory:"));
        let (op, patch) = f.operation(45, 1);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
        let mut pins = f.pins();
        if mode == 2 {
            pins.delegation_generation += 1;
        }
        if mode == 3 {
            f.authority.revoke_delegation(pins.hub, &f.coglet).unwrap();
        }
        let clock = std::cell::Cell::new(Some(if mode == 0 { 1000 } else { 10 }));
        let verified = std::cell::Cell::new(false);
        let completed = f.store.complete_preinstall(
            &op,
            &pins,
            || clock.get(),
            || {
                if mode == 1 {
                    clock.set(Some(1000));
                }
                if mode == 4 {
                    clock.set(None);
                }
                if mode == 5 {
                    clock.set(Some(9));
                }
                if mode == 6 {
                    return Err("unknown WAL custody".into());
                }
                Ok(mode != 10)
            },
            |_| {
                verified.set(true);
                match mode {
                    7 => clock.set(Some(1000)),
                    8 => clock.set(Some(9)),
                    9 => clock.set(None),
                    _ => {}
                }
                Ok(())
            },
        );
        assert_eq!(verified.get(), matches!(mode, 7..=9), "mode {mode}");
        let state = f.authority.0.lock().unwrap();
        for table in ["proto_patch_staging", "proto_patch_watermarks"] {
            assert_eq!(
                state
                    .db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0,
                "mode {mode}: {table}"
            );
        }
        let saved: String = state
            .db
            .query_row("SELECT receipt FROM proto_patch_operations", [], |r| {
                r.get(0)
            })
            .unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        if matches!(mode, 4..=6 | 8..=10) {
            assert!(completed.is_err(), "mode {mode}");
            assert_eq!(saved["state"], "queued");
        } else {
            let terminal = completed.unwrap();
            assert_eq!(terminal["state"], "failed", "mode {mode}");
            assert_eq!(terminal["operation_id"], op.request()["correlation_id"]);
            assert_eq!(terminal["error"]["code"], "permission_denied");
            assert_eq!(saved, terminal);
            assert_eq!(
                state
                    .db
                    .query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                1
            );
            drop(state);
            assert!(
                f.store
                    .complete_preinstall(
                        &op,
                        &f.pins(),
                        || None,
                        || panic!("terminal absence"),
                        |_| panic!("terminal verifier")
                    )
                    .is_err()
            );
            continue;
        }
        for table in [
            "proto_patch_staging",
            "proto_patch_watermarks",
            "proto_patch_audit",
        ] {
            assert_eq!(
                state
                    .db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0,
                "mode {mode}: {table}"
            );
        }
    }
}

#[test]
fn preinstall_authority_failure_audit_and_receipt_commit_together() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(46, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    f.authority.0.lock().unwrap().db.execute_batch("CREATE TRIGGER test_fail_receipt BEFORE UPDATE ON proto_patch_operations BEGIN SELECT RAISE(ABORT,'receipt fault'); END;").unwrap();
    assert!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(1000),
                || Ok(true),
                |_| panic!("expired verifier")
            )
            .is_err()
    );
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    let state = f.authority.0.lock().unwrap();
    for table in [
        "proto_patch_audit",
        "proto_patch_staging",
        "proto_patch_watermarks",
    ] {
        assert_eq!(
            state
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    state
        .db
        .execute_batch("DROP TRIGGER test_fail_receipt")
        .unwrap();
    drop(state);
    let terminal = f
        .store
        .complete_preinstall(
            &op,
            &f.pins(),
            || Some(1000),
            || Ok(true),
            |_| panic!("expired verifier"),
        )
        .unwrap();
    assert_eq!(terminal["state"], "failed");
    assert_eq!(terminal["error"]["code"], "permission_denied");
}

#[test]
fn admission_commit_gate_rolls_back_both_before_and_after_insert() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    for (id, refuse_at) in [(43, 1), (44, 2)] {
        let (op, patch) = f.operation(id, 1);
        let calls = std::cell::Cell::new(0);
        assert!(
            f.store
                .admit_guarded(
                    &op,
                    &patch,
                    &f.pins(),
                    || Some(10),
                    || Ok(()),
                    || {
                        calls.set(calls.get() + 1);
                        if calls.get() == refuse_at {
                            Err("unavailable".into())
                        } else {
                            Ok(())
                        }
                    }
                )
                .is_err()
        );
        assert_eq!(calls.get(), refuse_at);
        assert!(f.store.receipt(&op, || Some(10)).unwrap().is_none());
    }
}

struct Fixture {
    authority: Authority,
    store: PatchStore,
    hub: SigningKey,
    device: EndpointId,
    coglet: String,
}
impl Fixture {
    fn new(path: &std::path::Path) -> Self {
        let authority = Authority::open(path).unwrap();
        let hub = SigningKey::from_bytes(&[2; 32]);
        let peer: EndpointId = hex::encode(hub.verifying_key().as_bytes()).parse().unwrap();
        let key = SigningKey::from_bytes(&[3; 32]);
        let coglet = format!("coglet:{}", hex::encode(key.verifying_key().as_bytes()));
        let device = iroh::SecretKey::from_bytes(&[4; 32]).public();
        authority.open_window(Duration::from_secs(30)).unwrap();
        let install = Grant {
            method: "hub.install".into(),
            target: Some(coglet.clone()),
            expires: 1000,
            generation: 7,
        };
        let grant = Grant {
            method: "manage.patch".into(),
            target: Some(coglet.clone()),
            expires: 1000,
            generation: 7,
        };
        let cancel = Grant {
            method: "hub.cancel".into(),
            ..grant.clone()
        };
        let invite = authority
            .issue_invite(
                peer,
                Duration::from_secs(30),
                vec![grant.clone(), install.clone(), cancel.clone()],
            )
            .unwrap();
        authority.enroll(peer, Some(&invite)).unwrap();
        for g in [&grant, &install, &cancel] {
            authority
                .provision_scope(
                    peer,
                    &Scope {
                        actor: format!("hub:{peer}"),
                        ticket: None,
                    },
                    g,
                )
                .unwrap();
        }
        let statement = json!({"purpose":"delegation","hub":peer.to_string(),"device":device.to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["hub.cancel","hub.install","manage.patch"]});
        let signature = key.sign(&crate::signing::preimage("delegation", &statement).unwrap());
        let signed = json!({"statement":statement,"signer":hex::encode(key.verifying_key().as_bytes()),"signature":hex::encode(signature.to_bytes())});
        authority
            .accept_delegation(peer, device, &coglet, &signed, || Some(10))
            .unwrap();
        let store = PatchStore::new(authority.clone()).unwrap();
        Self {
            authority,
            store,
            hub,
            device,
            coglet,
        }
    }
    fn pins(&self) -> PatchPins {
        PatchPins {
            hub: hex::encode(self.hub.verifying_key().as_bytes())
                .parse()
                .unwrap(),
            device: self.device,
            grant_generation: 7,
            delegation_generation: 9,
        }
    }
    fn operation(&self, id: u8, generation: u64) -> (PatchOperation, Patch) {
        let files = BTreeMap::from([("bin/step.wasm".into(), "0061736d01000000".into())]);
        let mut value = json!({"revision":code_tree_hash(&files).unwrap(),"generation":generation,"files":[{"path":"bin/step.wasm","bytes":files["bin/step.wasm"]}],"signature":"00".repeat(64)});
        let patch = Patch::from_value(value.clone()).unwrap();
        value["signature"] = json!(hex::encode(
            self.hub
                .sign(
                    &patch
                        .preimage(&self.pins().hub.to_string(), &self.coglet)
                        .unwrap()
                )
                .to_bytes()
        ));
        let patch = Patch::from_value(value).unwrap();
        let bytes = crate::wire::encode(patch.value()).unwrap();
        let request = json!({"correlation_id":format!("{id:02x}").repeat(16),"method":"manage.patch","target":self.coglet,"params":{"size":bytes.len(),"sha256":hex::encode(Sha256::digest(&bytes))},"context":{"actor":format!("hub:{}", self.pins().hub)},"timeout_ms":1000});
        (
            PatchOperation::new(self.pins().hub, &request).unwrap(),
            patch,
        )
    }
}

#[test]
fn patch_admission_is_not_completion_and_exact_receipts_survive_reopen() {
    let root = std::env::temp_dir().join(format!(
        "patch-store-{}-{}",
        std::process::id(),
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("authority.db");
    let f = Fixture::new(&path);
    let (op, patch) = f.operation(1, 1);
    let receipt = f
        .store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    assert_eq!(receipt["state"], "queued");
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    let applied = f
        .store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(applied["state"], "applied");
    assert_eq!(
        f.store.pending(f.pins().hub, &f.coglet, 0).unwrap().len(),
        0
    );
    let hub = f.pins().hub;
    let target = f.coglet.clone();
    drop(f);
    let authority = Authority::open(&path).unwrap();
    let store = PatchStore::new(authority).unwrap();
    assert_eq!(store.receipt(&op, || Some(10)).unwrap().unwrap(), applied);
    let staged = store.staged(&hub, &target).unwrap().unwrap();
    assert_eq!(staged.generation(), 1);
    assert!(staged.files().contains_key("bin/step.wasm"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn patch_scope_revocation_and_boundary_policy_do_not_advance_watermark() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(2, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let failed = f
        .store
        .complete_preinstall(
            &op,
            &f.pins(),
            || Some(10),
            || Ok(true),
            |_| Err(crate::manage_patch::PatchError::Invalid("executable")),
        )
        .unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(
        f.store
            .complete_preinstall(
                &op,
                &f.pins(),
                || Some(10),
                || Ok(true),
                |_| panic!("terminal verification repeated")
            )
            .unwrap(),
        failed
    );
    let (op, patch) = f.operation(20, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    f.authority
        .revoke_delegation(f.pins().hub, &f.coglet)
        .unwrap();
    let failed = f
        .store
        .complete_preinstall(
            &op,
            &f.pins(),
            || Some(10),
            || Ok(true),
            |_| panic!("revoked verifier"),
        )
        .unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["error"]["code"], "permission_denied");
    assert!(f.store.receipt(&op, || Some(10)).is_err());
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    assert_eq!(
        f.store.pending(f.pins().hub, &f.coglet, 0).unwrap().len(),
        0
    );
}

#[test]
fn patch_cas_replay_and_operation_identity_are_durable() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(3, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let terminal = f
        .store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    // Exact retry bypasses fresh CAS, but never original authority.
    assert_eq!(
        f.store
            .admit(
                &op,
                &patch,
                &f.pins(),
                || Some(10),
                || panic!("duplicate effect")
            )
            .unwrap(),
        terminal
    );
    let (other, patch) = f.operation(4, 1);
    f.store
        .admit(&other, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let rejected = f
        .store
        .complete_preinstall(&other, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(rejected["state"], "failed");
    assert_eq!(rejected["error"]["code"], "conflict");
    let (same_id, different) = f.operation(3, 2);
    assert!(
        f.store
            .admit(&same_id, &different, &f.pins(), || Some(10), || Ok(()))
            .is_err()
    );
    assert_eq!(
        f.store
            .staged(&f.pins().hub, &f.coglet)
            .unwrap()
            .unwrap()
            .generation(),
        1
    );
    f.authority.revoke_peer(f.pins().hub).unwrap();
    assert!(f.store.receipt(&op, || Some(10)).is_err());
}

#[test]
fn patch_admission_rolls_back_on_runtime_id_collision_and_rechecks_time() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(5, 1);
    assert!(
        f.store
            .admit(
                &op,
                &patch,
                &f.pins(),
                || Some(10),
                || Err("conflict".into())
            )
            .is_err()
    );
    assert!(
        f.store
            .pending(f.pins().hub, &f.coglet, 0)
            .unwrap()
            .is_empty()
    );
    let clock = std::cell::Cell::new(10);
    assert!(
        f.store
            .admit(
                &op,
                &patch,
                &f.pins(),
                || Some(clock.get()),
                || {
                    clock.set(1000);
                    Ok(())
                }
            )
            .is_err()
    );
    assert!(
        f.store
            .pending(f.pins().hub, &f.coglet, 0)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn patch_ids_fence_runtime_boundary_without_blocking_new_ids() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    super::accepted_refs::AcceptedRefStore::new(f.authority.clone()).unwrap();
    let (op, patch) = f.operation(40, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let grant = Grant {
        method: "manage.patch".into(),
        target: Some(f.coglet.clone()),
        expires: 1000,
        generation: 7,
    };
    let scope = Scope {
        actor: format!("hub:{}", f.pins().hub),
        ticket: None,
    };
    let result: std::result::Result<(), String> = f.authority.runtime_boundary_operation(
        f.pins().hub,
        f.device,
        &f.coglet,
        &scope,
        &grant,
        9,
        None,
        Some(op.request()["correlation_id"].as_str().unwrap()),
        || Some(10),
        |_, _| panic!("colliding WAL effect"),
    );
    assert_eq!(result.unwrap_err(), "conflict");
    f.authority
        .runtime_boundary_operation(
            f.pins().hub,
            f.device,
            &f.coglet,
            &scope,
            &grant,
            9,
            None,
            Some(&"41".repeat(16)),
            || Some(10),
            |_, gate| {
                gate()?;
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn patch_recovery_paginates_past_unresolved_first_page() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    for id in 1..=129 {
        let (op, patch) = f.operation(id, id as u64);
        f.store
            .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
            .unwrap();
    }
    let first = f.store.pending(f.pins().hub, &f.coglet, 0).unwrap();
    assert_eq!(first.len(), 128);
    let second = f
        .store
        .pending(f.pins().hub, &f.coglet, first.last().unwrap().0)
        .unwrap();
    assert_eq!(second.len(), 1);
    assert!(second[0].0 > first.last().unwrap().0);
}

#[test]
fn patch_completion_audit_receipt_and_watermark_roll_back_together() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(30, 1);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    {
        let state = f.authority.0.lock().unwrap();
        state.db.execute_batch("CREATE TRIGGER test_receipt_failure BEFORE UPDATE ON proto_patch_operations BEGIN SELECT RAISE(ABORT,'test fault'); END;").unwrap();
    }
    assert!(
        f.store
            .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
            .is_err()
    );
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
    {
        let state = f.authority.0.lock().unwrap();
        assert_eq!(
            state
                .db
                .query_row("SELECT COUNT(*) FROM proto_patch_audit", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        state
            .db
            .execute_batch("DROP TRIGGER test_receipt_failure")
            .unwrap();
    }
    let receipt = f
        .store
        .complete_preinstall(&op, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    let state = f.authority.0.lock().unwrap();
    let audit: String = state
        .db
        .query_row("SELECT outcome FROM proto_patch_audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&audit).unwrap(),
        receipt
    );
    assert!(
        state
            .db
            .execute("UPDATE proto_patch_audit SET revision='bad'", [])
            .is_err()
    );
    assert!(
        state
            .db
            .execute("DELETE FROM proto_patch_audit", [])
            .is_err()
    );
    assert!(
        state
            .db
            .execute("UPDATE proto_patch_operations SET patch=x'00'", [])
            .is_err()
    );
}

#[test]
fn installed_patch_sql_mirror_recovers_original_wal_after_revocation() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(55, 4);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let fence = std::cell::Cell::new(false);
    f.store
        .sync_installed_fence(f.pins().hub, &f.coglet, |pending| {
            fence.set(pending);
            Ok(())
        })
        .unwrap();
    assert!(fence.get());
    f.authority.0.lock().unwrap().db.execute_batch("CREATE TRIGGER fail_installed_mirror BEFORE UPDATE OF receipt ON proto_patch_operations BEGIN SELECT RAISE(ABORT,'mirror interrupted'); END;").unwrap();
    let wal = std::cell::RefCell::new(None);
    let terminal = json!({"operation_id":op.request()["correlation_id"],"state":"applied","step":3,"error":null});
    assert!(
        f.store
            .reconcile_installed(
                &op,
                &f.pins(),
                || Some(10),
                |retained, watermark, gate| {
                    assert_eq!(retained.value(), patch.value());
                    assert_eq!(watermark, 0);
                    gate()?;
                    *wal.borrow_mut() = Some(terminal.clone());
                    Ok(terminal.clone())
                }
            )
            .is_err()
    );
    assert_eq!(
        f.store.receipt(&op, || Some(10)).unwrap().unwrap()["state"],
        "queued"
    );
    assert_eq!(
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row("SELECT COUNT(*) FROM proto_patch_audit", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row("SELECT COUNT(*) FROM proto_patch_watermarks", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    f.authority
        .0
        .lock()
        .unwrap()
        .db
        .execute_batch("DROP TRIGGER fail_installed_mirror;")
        .unwrap();
    f.authority.revoke_peer(f.pins().hub).unwrap();
    assert_eq!(
        f.store
            .reconcile_installed(
                &op,
                &f.pins(),
                || Some(10),
                |_, _, gate| {
                    assert!(gate().is_err());
                    Ok(wal.borrow().as_ref().unwrap().clone())
                }
            )
            .unwrap(),
        terminal
    );
    f.store
        .sync_installed_fence(f.pins().hub, &f.coglet, |pending| {
            assert!(!pending);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        f.authority
            .0
            .lock()
            .unwrap()
            .db
            .query_row("SELECT generation FROM proto_patch_watermarks", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "4"
    );
}

#[test]
fn installed_patch_gate_uses_original_pins_and_persistent_watermark() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    let (op, patch) = f.operation(56, 4);
    f.store
        .admit(&op, &patch, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let mut wrong = f.pins();
    wrong.delegation_generation += 1;
    assert!(
        f.store
            .reconcile_installed(
                &op,
                &wrong,
                || Some(10),
                |_, _, gate| {
                    gate()?;
                    unreachable!()
                }
            )
            .is_err()
    );
    let terminal = json!({"operation_id":op.request()["correlation_id"],"state":"applied","step":3,"error":null});
    assert_eq!(
        f.store
            .reconcile_installed(
                &op,
                &f.pins(),
                || Some(10),
                |_, _, gate| {
                    gate()?;
                    Ok(terminal.clone())
                }
            )
            .unwrap(),
        terminal
    );
    let (second, patch2) = f.operation(57, 4);
    f.store
        .admit(&second, &patch2, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    f.store.reconcile_installed(&second,&f.pins(),||Some(10),|_,watermark,gate| {
        assert_eq!(watermark,4); assert_eq!(gate().unwrap_err(),"conflict");
        Ok(json!({"operation_id":second.request()["correlation_id"],"state":"failed","step":null,"error":{"code":"conflict","message":"stale generation","retryable":false}}))
    }).unwrap();
    let (pre, patch3) = f.operation(58, 4);
    f.store
        .admit(&pre, &patch3, &f.pins(), || Some(10), || Ok(()))
        .unwrap();
    let failed = f
        .store
        .complete_preinstall(&pre, &f.pins(), || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["error"]["code"], "conflict");
    assert!(f.store.staged(&f.pins().hub, &f.coglet).unwrap().is_none());
}

#[test]
fn install_consumption_rederives_exact_original_patch_under_sql_writer() {
    let f = Fixture::new(std::path::Path::new(":memory:"));
    // Production binds the historical Git ledger too; ID fencing consults it.
    let _git = super::accepted_refs::AcceptedRefStore::new(f.authority.clone()).unwrap();
    let pins = f.pins();
    let install = Grant {
        method: "hub.install".into(),
        target: Some(f.coglet.clone()),
        expires: 1000,
        generation: 7,
    };
    let scope = Scope {
        actor: format!("hub:{}", pins.hub),
        ticket: None,
    };
    let (op, patch) = f.operation(60, 3);
    let tree = patch.value()["revision"].as_str().unwrap().to_owned();
    let consume = |tree: &str, grant: &Grant, id: &str| {
        f.authority.runtime_boundary_install_patch(
            pins.hub,
            pins.device,
            &f.coglet,
            &scope,
            grant,
            9,
            tree,
            id,
            || Some(10),
            |_, recheck, p| {
                recheck()?;
                Ok(p.clone())
            },
        )
    };
    let id = "aa".repeat(16);
    // Nothing queued/staged is not install authority.
    assert_eq!(
        consume(&tree, &install, &id).unwrap_err(),
        "permission_denied"
    );
    f.store
        .admit(&op, &patch, &pins, || Some(10), || Ok(()))
        .unwrap();
    assert_eq!(
        consume(&tree, &install, &id).unwrap_err(),
        "permission_denied"
    );
    f.store
        .complete_preinstall(&op, &pins, || Some(10), || Ok(true), |_| Ok(()))
        .unwrap();
    let got = consume(&tree, &install, &id).unwrap();
    assert_eq!(got.operation_id, op.request()["correlation_id"]);
    assert_eq!(got.intent, op.intent());
    assert_eq!(got.tree, tree);
    assert_eq!(got.generation, 3);
    assert_eq!(got.watermark, 3);
    assert_eq!((got.grant_generation, got.delegation_generation), (7, 9));
    assert_eq!(got.files.keys().collect::<Vec<_>>(), ["bin/step.wasm"]);
    assert_eq!(got.signed, *patch.value());
    // A different tree, the wrong method grant and a colliding operation ID are
    // refused; none mutates the retained operation or watermark.
    assert!(consume(&"42".repeat(32), &install, &id).is_err());
    let mut wrong = install.clone();
    wrong.method = "manage.patch".into();
    assert!(consume(&tree, &wrong, &id).is_err());
    assert_eq!(
        consume(&tree, &install, &got.operation_id).unwrap_err(),
        "conflict"
    );
}
