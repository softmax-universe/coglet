use super::*;
use coglet_hub::{Error, memory_boundary::replay_capsules::*};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

const COMMAND: &[u8] = b"synthetic-private-capsule-canary-command";
const PREPARED: &[u8] = b"synthetic-private-capsule-canary-prepared";
fn hash(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
fn intent(f: &Fixture, id: u64, bytes: &[u8]) -> Intent {
    let mut i = f.intent();
    i.id = format!("{id:032x}");
    i.command_digest = hash(bytes);
    i
}
fn db(f: &Fixture) -> Connection {
    Connection::open(f.root.path().join("kernel.db")).unwrap()
}
fn counts(f: &Fixture) -> (u64, u64, u64) {
    let db = db(f);
    db.query_row("SELECT (SELECT COUNT(*) FROM scoped_memory_intents),(SELECT COUNT(*) FROM scoped_memory_capsule_commands_v1),(SELECT COUNT(*) FROM scoped_memory_capsule_prepared_v1)", [], |r|Ok((r.get::<_,u32>(0)? as u64,r.get::<_,u32>(1)? as u64,r.get::<_,u32>(2)? as u64))).unwrap()
}
fn configured() -> Fixture {
    let mut f = Fixture::new();
    f.configured();
    f
}
fn admit(f: &mut Fixture, i: &Intent) {
    f.store
        .memory_capsule_admit(&f.witness, i, &"12".repeat(32), COMMAND, Some(11))
        .unwrap();
}

#[test]
fn capsule_exact_admission_preparation_reopen_and_redacted_debug() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    f.store
        .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), COMMAND, Some(11))
        .unwrap();
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(12))
        .unwrap();
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(12))
        .unwrap();
    let mut s = f.second();
    let c = s.memory_capsule_read(&f.witness, &i, || Some(13)).unwrap();
    assert_eq!(c.as_bytes(), COMMAND);
    assert_eq!(format!("{c:?}"), "Capsule([REDACTED])");
    assert_eq!(
        s.memory_capsule_read_prepared(&f.witness, &i, &"34".repeat(32), || Some(13))
            .unwrap()
            .as_bytes(),
        PREPARED
    );
    assert_eq!(counts(&f), (1, 1, 1));
    let audit = serde_json::to_string(&s.audit().unwrap()).unwrap();
    for canary in [COMMAND, PREPARED] {
        assert!(!audit.contains(std::str::from_utf8(canary).unwrap()));
        assert!(!audit.contains(&hash(canary)));
    }
    assert!(!audit.contains("synthetic-owner"));
}
#[test]
fn capsule_conflicting_original_pins_and_metadata_only_adoption_deny() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    for changed in [
        Intent {
            deadline_unix_s: 101,
            ..i.clone()
        },
        Intent {
            corpus_revision: "55".repeat(32),
            ..i.clone()
        },
        Intent {
            command_digest: hash(PREPARED),
            ..i.clone()
        },
    ] {
        assert!(
            f.store
                .memory_capsule_admit(
                    &f.witness,
                    &changed,
                    &"12".repeat(32),
                    if changed.command_digest == hash(PREPARED) {
                        PREPARED
                    } else {
                        COMMAND
                    },
                    Some(11)
                )
                .is_err()
        );
    }
    assert!(
        f.store
            .memory_capsule_admit(&f.witness, &i, &"13".repeat(32), COMMAND, Some(11))
            .is_err()
    );
    let j = intent(&f, 2, COMMAND);
    f.store.memory_admit(&f.witness, &j, Some(11)).unwrap();
    assert!(
        f.store
            .memory_capsule_admit(&f.witness, &j, &"12".repeat(32), COMMAND, Some(11))
            .is_err()
    );
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(11))
        .unwrap();
    assert!(
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"35".repeat(32), PREPARED, Some(11))
            .is_err()
    );
    assert!(
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), COMMAND, Some(11))
            .is_err()
    );
    assert!(
        f.store
            .memory_capsule_read_prepared(&f.witness, &i, &"35".repeat(32), || Some(11))
            .is_err()
    );
    assert_eq!(counts(&f), (2, 1, 1));
}
#[test]
fn capsule_expiry_rollback_purpose_and_replacement_never_renew_old_ids() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    for t in [None, Some(10), Some(100)] {
        assert!(f.store.memory_capsule_read(&f.witness, &i, || t).is_err());
    }
    for purpose in [
        Purpose::Write,
        Purpose::ProviderDisclosure {
            provider: "pool".into(),
        },
    ] {
        let j = Intent {
            purpose,
            ..i.clone()
        };
        assert!(
            f.store
                .memory_capsule_read(&f.witness, &j, || Some(11))
                .is_err()
        );
    }
    let mut replacement = f.access.clone();
    replacement.generation += 1;
    f.second()
        .memory_provision_grant(&replacement, Some(12))
        .unwrap();
    assert!(
        f.store
            .memory_capsule_read(&f.witness, &i, || Some(12))
            .is_err()
    );
    assert!(
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), COMMAND, Some(12))
            .is_err()
    );
    assert_eq!(counts(&f), (1, 1, 0));
}
#[test]
fn capsule_full_union_fence_denies_before_blob_read() {
    let mut f = configured();
    let hidden = SourceBinding {
        source: "hidden-source".into(),
        ..f.source.clone()
    };
    f.store.memory_bind_source(&hidden).unwrap();
    f.store
        .memory_provision_grant(
            &AccessGrant {
                source: hidden.clone(),
                ..f.access.clone()
            },
            Some(11),
        )
        .unwrap();
    f.store
        .memory_append_dependencies(
            &f.witness,
            &Purpose::Query,
            std::slice::from_ref(&hidden),
            Some(11),
        )
        .unwrap();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    assert_eq!(
        f.store
            .memory_capsule_read(&f.witness, &i, || Some(11))
            .unwrap()
            .as_bytes(),
        COMMAND
    );
    // An authorizer regression would next hit this malformed storage value.
    // Correct current authorization instead returns Denied before decoding it.
    db(&f).execute_batch("DROP TRIGGER scoped_memory_capsule_commands_v1_u; UPDATE scoped_memory_capsule_commands_v1 SET bytes='not a blob';").unwrap();
    let mut other = f.second();
    other.memory_fence_source(&hidden).unwrap();
    assert!(matches!(
        f.store.memory_capsule_read(&f.witness, &i, || Some(12)),
        Err(Error::Denied)
    ));
}
#[test]
fn capsule_audit_failure_rolls_back_admission_and_preparation() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    let db = db(&f);
    db.execute_batch("CREATE TRIGGER fail_capsule_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'test audit failure'); END;").unwrap();
    assert!(
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), COMMAND, Some(11))
            .is_err()
    );
    assert_eq!(counts(&f), (0, 0, 0));
    db.execute_batch("DROP TRIGGER fail_capsule_audit").unwrap();
    admit(&mut f, &i);
    db.execute_batch("CREATE TRIGGER fail_capsule_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'test audit failure'); END;").unwrap();
    assert!(
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(12))
            .is_err()
    );
    assert!(
        f.store
            .memory_capsule_read(&f.witness, &i, || Some(12))
            .is_err()
    );
    assert_eq!(counts(&f), (1, 1, 0));
    db.execute_batch("DROP TRIGGER fail_capsule_audit").unwrap();
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(12))
        .unwrap();
}
#[test]
fn capsule_sql_update_delete_replace_and_corruption_controls() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(11))
        .unwrap();
    let db = db(&f);
    db.pragma_update(None, "recursive_triggers", false).unwrap();
    for table in [
        "scoped_memory_capsule_commands_v1",
        "scoped_memory_capsule_prepared_v1",
    ] {
        for sql in [
            format!("UPDATE {table} SET digest='x'"),
            format!("DELETE FROM {table}"),
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
        ] {
            assert!(db.execute_batch(&sql).is_err(), "{sql}");
        }
    }
    db.execute_batch("DROP TRIGGER scoped_memory_capsule_prepared_v1_u; UPDATE scoped_memory_capsule_prepared_v1 SET bytes=x'666f726569676e';").unwrap();
    let mut s = f.second();
    assert!(matches!(
        s.memory_capsule_read_prepared(&f.witness, &i, &"34".repeat(32), || Some(12)),
        Err(Error::Denied)
    ));
    db.execute_batch("DROP TRIGGER scoped_memory_capsule_commands_v1_u; UPDATE scoped_memory_capsule_commands_v1 SET digest='wrong';").unwrap();
    assert!(matches!(
        s.memory_capsule_read(&f.witness, &i, || Some(12)),
        Err(Error::Denied)
    ));
}
#[test]
fn capsule_callback_time_resample_and_authority_storage_fault_are_closed() {
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    let n = std::cell::Cell::new(11);
    assert!(
        f.store
            .memory_capsule_read(&f.witness, &i, || {
                let old = n.get();
                n.set(100);
                Some(old)
            })
            .is_err()
    );
    let db = db(&f);
    db.execute_batch("ALTER TABLE proto_scopes RENAME TO missing_scopes")
        .unwrap();
    assert!(matches!(
        f.store.memory_capsule_read(&f.witness, &i, || Some(11)),
        Err(Error::Authority(
            coglet_proto::authority::AuthorityError::Storage
        ))
    ));
    db.execute_batch("ALTER TABLE missing_scopes RENAME TO proto_scopes")
        .unwrap();
    assert_eq!(
        f.store
            .memory_capsule_read(&f.witness, &i, || Some(11))
            .unwrap()
            .as_bytes(),
        COMMAND
    );
}
#[test]
fn capsule_limits_refuse_before_id_and_preparation_releases_only_reserved_capacity() {
    let mut f = configured();
    let oversized = vec![b'x'; MAX_CAPSULE_BYTES as usize + 1];
    let bad = intent(&f, 1, &oversized);
    assert!(matches!(
        f.store
            .memory_capsule_admit(&f.witness, &bad, &"12".repeat(32), &oversized, Some(11)),
        Err(Error::Full)
    ));
    assert_eq!(counts(&f), (0, 0, 0));
    // Empty is never a valid retained capsule.
    let empty = intent(&f, 1, b"");
    assert!(
        f.store
            .memory_capsule_admit(&f.witness, &empty, &"12".repeat(32), b"", Some(11))
            .is_err()
    );
    let full = vec![b'x'; MAX_CAPSULE_BYTES as usize];
    let slots = MAX_TARGET_BYTES / (MAX_CAPSULE_BYTES * 2);
    for k in 0..slots {
        let i = intent(&f, k, &full);
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), &full, Some(11))
            .unwrap();
    }
    let blocked = intent(&f, slots, &full);
    assert!(matches!(
        f.store
            .memory_capsule_admit(&f.witness, &blocked, &"12".repeat(32), &full, Some(11)),
        Err(Error::Full)
    ));
    assert_eq!(counts(&f), (slots, slots, 0));
    for k in 0..slots {
        let i = intent(&f, k, &full);
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(11))
            .unwrap();
    }
    f.store
        .memory_capsule_admit(&f.witness, &blocked, &"12".repeat(32), &full, Some(11))
        .unwrap();
    assert_eq!(counts(&f), (slots + 1, slots + 1, slots));
    assert!(
        f.store
            .memory_capsule_prepare(&f.witness, &blocked, &"34".repeat(32), &oversized, Some(11))
            .is_err()
    );
}
#[test]
fn capsule_ninth_near_max_epoch_fits_bounded_256m_target_after_reopen() {
    let mut f = configured();
    // Representative live shape: eight immutable commands and preparations
    // retain about 131.7 MB. No fake rows, reservation release or history edits.
    let command = vec![b'x'; 8_231_580];
    let prepared = vec![b'y'; 8_231_812];
    for k in 0..8 {
        let i = intent(&f, k, &command);
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), &command, Some(11))
            .unwrap();
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), &prepared, Some(11))
            .unwrap();
    }
    let retained = 8 * (command.len() as u64 + prepared.len() as u64);
    let admission = command.len() as u64 + MAX_CAPSULE_BYTES;
    assert!(retained + admission > 128 * 1024 * 1024);
    assert!(retained + admission <= 256 * 1024 * 1024);
    let ninth = intent(&f, 8, &command);
    let mut reopened = f.second();
    reopened
        .memory_capsule_admit(&f.witness, &ninth, &"12".repeat(32), &command, Some(11))
        .unwrap();
    assert_eq!(counts(&f), (9, 9, 8));
    assert_eq!(MAX_TARGET_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_STORE_BYTES, 512 * 1024 * 1024);
    assert_eq!(MAX_CAPSULE_BYTES, 8 * 1024 * 1024);
}

#[test]
fn capsule_independent_connection_competing_final_target_slot() {
    let mut f = configured();
    let full = vec![b'x'; MAX_CAPSULE_BYTES as usize];
    let slots = MAX_TARGET_BYTES / (MAX_CAPSULE_BYTES * 2);
    for k in 0..slots - 1 {
        let i = intent(&f, k, &full);
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), &full, Some(11))
            .unwrap();
    }
    let path = f.root.path().join("kernel.db");
    let first = intent(&f, slots, &full);
    let second = intent(&f, slots + 1, &full);
    let witness = |w: &Witness| Witness {
        hub: w.hub,
        device: w.device,
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        delegation_generation: w.delegation_generation,
    };
    let w1 = witness(&f.witness);
    let w2 = witness(&f.witness);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles = [(w1, first), (w2, second)]
        .into_iter()
        .map(|(w, i)| {
            let path = path.clone();
            let barrier = barrier.clone();
            let full = full.clone();
            std::thread::spawn(move || {
                let mut s = Store::open(path).unwrap();
                barrier.wait();
                s.memory_capsule_admit(&w, &i, &"12".repeat(32), &full, Some(11))
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(Error::Full)))
            .count(),
        1
    );
    assert_eq!(counts(&f), (slots, slots, 0));
}

// Produce independent, legitimately signed targets in the SAME Store. No fake
// rows or lowered test-only quota constants establish the aggregate bound.
fn another_target(f: &mut Fixture, serial: u64) -> Witness {
    let owner = SecretKey::generate();
    let target = format!("coglet:{}", owner.public());
    let hub = SecretKey::generate().public();
    let device = f.witness.device;
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let mut grant = f.witness.grant.clone();
    grant.target = Some(target.clone());
    let authority = Authority::open(f.root.path().join("kernel.db")).unwrap();
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":f.witness.delegation_generation,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(11)).unwrap();
    let source = SourceBinding {
        source: format!("extra-source-{serial}"),
        target: target.clone(),
        ..f.source.clone()
    };
    f.store.memory_bind_source(&source).unwrap();
    let access = AccessGrant {
        source: source.clone(),
        actor: scope.actor.clone(),
        ..f.access.clone()
    };
    f.store.memory_provision_grant(&access, Some(11)).unwrap();
    let w = Witness {
        target,
        grant,
        hub,
        device,
        scope,
        delegation_generation: f.witness.delegation_generation,
    };
    f.store
        .memory_append_dependencies(&w, &Purpose::Query, &[source], Some(11))
        .unwrap();
    w
}

#[test]
fn capsule_storewide_reservations_include_other_targets_and_survive_reopen() {
    let mut f = configured();
    let full = vec![b'x'; MAX_CAPSULE_BYTES as usize];
    let targets = MAX_STORE_BYTES / MAX_TARGET_BYTES;
    let slots = MAX_TARGET_BYTES / (2 * MAX_CAPSULE_BYTES);
    for t in 0..targets {
        let w = another_target(&mut f, t);
        for k in 0..slots {
            let i = intent(&f, k, &full);
            f.store
                .memory_capsule_admit(&w, &i, &"12".repeat(32), &full, Some(11))
                .unwrap();
        }
    }
    let i = intent(&f, 999, COMMAND);
    let mut s = f.second();
    assert!(matches!(
        s.memory_capsule_admit(&f.witness, &i, &"12".repeat(32), COMMAND, Some(11)),
        Err(Error::Full)
    ));
    assert_eq!(counts(&f), (targets * slots, targets * slots, 0));
    let admitted: u32 = db(&f)
        .query_row(
            "SELECT count(*) FROM scoped_memory_intents WHERE target=?1",
            [&f.witness.target],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(admitted, 0);
}
#[test]
fn capsule_new_id_cannot_read_historical_payload_or_prepare_old_intent() {
    let mut f = configured();
    let old = intent(&f, 1, COMMAND);
    admit(&mut f, &old);
    let new = intent(&f, 2, COMMAND);
    f.store.memory_admit(&f.witness, &new, Some(11)).unwrap();
    assert!(matches!(
        f.store.memory_capsule_read(&f.witness, &new, || Some(11)),
        Err(Error::Denied)
    ));
    assert!(
        f.store
            .memory_capsule_prepare(&f.witness, &new, &"34".repeat(32), PREPARED, Some(11))
            .is_err()
    );
    // Fresh command admission is NOT completed-state recovery or expiry renewal.
    assert!(
        f.store
            .memory_capsule_read(&f.witness, &old, || Some(100))
            .is_err()
    );
    assert_eq!(counts(&f), (2, 1, 0));
}
#[test]
fn capsule_tiny_payloads_still_obey_per_target_row_bound() {
    let mut f = configured();
    for k in 0..MAX_COMMANDS_PER_TARGET {
        let i = intent(&f, k, b"x");
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), b"x", Some(11))
            .unwrap();
        f.store
            .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), b"y", Some(11))
            .unwrap();
    }
    let i = intent(&f, MAX_COMMANDS_PER_TARGET, b"x");
    assert!(matches!(
        f.store
            .memory_capsule_admit(&f.witness, &i, &"12".repeat(32), b"x", Some(11)),
        Err(Error::Full)
    ));
    assert_eq!(
        counts(&f),
        (
            MAX_COMMANDS_PER_TARGET,
            MAX_COMMANDS_PER_TARGET,
            MAX_COMMANDS_PER_TARGET
        )
    );
}
#[test]
fn capsule_fresh_subprocess_reads_exact_committed_blobs() {
    if let Ok(path) = std::env::var("COGLET_CAPSULE_TEST_DB") {
        let v: serde_json::Value =
            serde_json::from_str(&std::env::var("COGLET_CAPSULE_TEST_WITNESS").unwrap()).unwrap();
        let w = Witness {
            hub: v["hub"].as_str().unwrap().parse().unwrap(),
            device: v["device"].as_str().unwrap().parse().unwrap(),
            target: v["target"].as_str().unwrap().into(),
            scope: Scope {
                actor: v["actor"].as_str().unwrap().into(),
                ticket: None,
            },
            grant: serde_json::from_value(v["grant"].clone()).unwrap(),
            delegation_generation: v["delegation"].as_u64().unwrap(),
        };
        let i: Intent = serde_json::from_value(v["intent"].clone()).unwrap();
        let mut s = Store::open(path).unwrap();
        assert_eq!(
            s.memory_capsule_read(&w, &i, || Some(12))
                .unwrap()
                .as_bytes(),
            COMMAND
        );
        assert_eq!(
            s.memory_capsule_read_prepared(&w, &i, &"34".repeat(32), || Some(12))
                .unwrap()
                .as_bytes(),
            PREPARED
        );
        return;
    }
    let mut f = configured();
    let i = intent(&f, 1, COMMAND);
    admit(&mut f, &i);
    f.store
        .memory_capsule_prepare(&f.witness, &i, &"34".repeat(32), PREPARED, Some(11))
        .unwrap();
    let v = json!({"hub":f.witness.hub.to_string(),"device":f.witness.device.to_string(),"target":f.witness.target,"actor":f.witness.scope.actor,"grant":f.witness.grant,"delegation":f.witness.delegation_generation,"intent":i});
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "memory_boundary::replay_capsules::capsule_fresh_subprocess_reads_exact_committed_blobs",
            "--nocapture",
        ])
        .env("COGLET_CAPSULE_TEST_DB", f.root.path().join("kernel.db"))
        .env("COGLET_CAPSULE_TEST_WITNESS", v.to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
}
