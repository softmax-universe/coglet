use coglet_hub::{
    Store,
    memory_boundary::{AccessGrant, Purpose, SourceBinding, Witness},
};
use coglet_memory::index::{Index, IndexedRecord, Origin, Provenance};
use coglet_memory_runner::{QueryPlan, Runner, TrustedLocal};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use coglet_runtime::{DurableStore, NativeEngine, Runtime, digest};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

#[test]
fn compiled_query_stale_grant_pins_clock_and_pre_step_revocation_refuse() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["revoke", "replace", "missing-time", "rollback-time"] {
        let f = Fixture::new();
        let mut r = f.create().unwrap();
        match mode {
            "revoke" => f
                .store()
                .memory_revoke_grant(&f.access, 2, Some(12))
                .unwrap(),
            "replace" => {
                let mut g = f.access.clone();
                g.generation = 2;
                f.store().memory_provision_grant(&g, Some(12)).unwrap();
            }
            _ => {}
        }
        let now = match mode {
            "missing-time" => None,
            "rollback-time" => Some(10),
            _ => Some(13),
        };
        assert!(r.query(&f.admin(), &f.w, || now).is_err(), "{mode}");
        drop(r);
        let wal = DurableStore::open(&f.wal()).unwrap();
        assert!(
            wal.records().is_empty(),
            "{mode} must refuse before guest entry"
        );
        drop(wal);
        if matches!(mode, "revoke" | "replace") {
            assert!(f.reopen().is_err(), "{mode}");
        }
    }
}

#[test]
fn compiled_query_begin_audit_failure_has_no_runtime_mutation() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    let before = std::fs::read(f.wal()).unwrap();
    f.db().execute_batch("CREATE TRIGGER fail_begin BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.runtime.custody' AND json_extract(NEW.record,'$.boundary')=2 BEGIN SELECT RAISE(ABORT,'injected begin audit failure'); END").unwrap();
    assert!(r.query(&f.admin(), &f.w, || Some(12)).is_err());
    drop(r);
    assert_eq!(std::fs::read(f.wal()).unwrap(), before);
    let db = f.db();
    assert_eq!(
        db.query_row("SELECT max(sequence) FROM scoped_memory_runtime", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.execute_batch("DROP TRIGGER fail_begin").unwrap();
    drop(db);
    let mut r = f.reopen().unwrap();
    assert_eq!(r.query(&f.admin(), &f.w, || Some(15)).unwrap().len(), 1);
}

// WAMR has process-global ownership; serialize actual native guest lifetimes.
static NATIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Fixture {
    root: tempfile::TempDir,
    template: Value,
    w: Witness,
    source: SourceBinding,
    access: AccessGrant,
    records: Vec<IndexedRecord>,
    wasm: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        Store::open(&path).unwrap();
        let authority = Authority::open(&path).unwrap();
        let owner = SecretKey::generate();
        let hub = SecretKey::generate().public();
        let device = SecretKey::generate().public();
        let target = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: 1,
            expires: u64::MAX,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
        let source = SourceBinding {
            source: "synthetic-source".into(),
            target: target.clone(),
            owner: "synthetic-owner".into(),
            scope: "household".into(),
            generation: 1,
        };
        let access = AccessGrant {
            source: source.clone(),
            actor: scope.actor.clone(),
            purpose: Purpose::Query,
            generation: 1,
            expires_unix_s: 100,
        };
        let wasm =
            std::fs::read(std::env::var("COGLET_MEMORY_WASM").expect("qualified guest required"))
                .unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut template = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        template["manifest"]["id"] = json!(target);
        template["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
        let mut provenance: Value = coglet_types::decode(
            "hub-build-record",
            &hex::decode(
                template["initial_files"]["/code/build/provenance.cbor"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap()
        .deserialized()
        .unwrap();
        provenance["rewritten_sha256"] = json!(digest(&wasm));
        template["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
            coglet_types::encode_typed("hub-build-record", &provenance).unwrap()
        ));
        let records = vec![IndexedRecord {
            id: "authorized".into(),
            text: "synthetic blue moon".into(),
            revision: 1,
            provenance: Provenance {
                origin: Origin::Imported,
                source_id: source.source.clone(),
                source_generation: 1,
                owner_principal: source.owner.clone(),
                scope: source.scope.clone(),
            },
        }];
        let f = Self {
            root,
            template,
            w: Witness {
                hub,
                device,
                target,
                scope,
                grant,
                delegation_generation: 1,
            },
            source,
            access,
            records,
            wasm,
        };
        f.store().memory_bind_source(&f.source).unwrap();
        f.store()
            .memory_provision_grant(&f.access, Some(10))
            .unwrap();
        f
    }
    fn store(&self) -> Store {
        Store::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn wal(&self) -> PathBuf {
        self.root.path().join("runtime.wal")
    }
    fn admin(&self) -> TrustedLocal {
        // Synthetic fixture is itself the authenticated trusted-local embedding.
        unsafe { TrustedLocal::from_authenticated_embedding() }
    }
    fn plan(&self) -> QueryPlan {
        QueryPlan::prepare(
            &self.admin(),
            &self.template,
            &Index::build(1, self.records.clone()).unwrap(),
            &"ab".repeat(16),
            90,
            "blue moon",
            8,
            &digest(&self.wasm),
        )
        .unwrap()
    }
    fn create(&self) -> anyhow::Result<Runner> {
        Runner::create(
            &self.admin(),
            self.store(),
            &self.wal(),
            &self.w,
            self.plan(),
            || Some(11),
        )
    }
    fn reopen(&self) -> anyhow::Result<Runner> {
        self.reopen_at(14)
    }
    fn reopen_at(&self, t: u64) -> anyhow::Result<Runner> {
        Runner::reopen(
            &self.admin(),
            self.store(),
            &self.wal(),
            &self.w,
            self.plan(),
            move || Some(t),
        )
    }
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.root.path().join("kernel.db")).unwrap()
    }
}
fn count(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
const MATERIALIZED: &str = "SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='memory.publication.materialize'";
const INTENTS: &str = "SELECT count(*) FROM scoped_memory_intents";
const DEPENDENCY_APPENDS: &str =
    "SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='memory.dependencies.append'";

/// ADR-0048 laundering obligation (ID selection; the local-summary half needs the
/// trusted-local write path). The compiled guest reads a second, non-matching
/// dependency and returns ONLY an otherwise authorized ID. Once that hidden
/// dependency loses authority, the retained target-wide union denies the query,
/// reopen, and a "deleted"/code-cut successor corpus on a fresh WAL. An isolated
/// target that never read the dependency succeeds.
#[test]
fn memory_query_refuses_authorized_id_and_summary_laundering() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut f = Fixture::new();
    let hidden_source = SourceBinding {
        source: "hidden-source".into(),
        owner: "hidden-owner".into(),
        ..f.source.clone()
    };
    let hidden_access = AccessGrant {
        source: hidden_source.clone(),
        ..f.access.clone()
    };
    f.store().memory_bind_source(&hidden_source).unwrap();
    f.store()
        .memory_provision_grant(&hidden_access, Some(10))
        .unwrap();
    let mut hidden = f.records[0].clone();
    hidden.id = "hidden-dependency".into();
    hidden.text = "synthetic unrelated fact".into();
    hidden.provenance.source_id = hidden_source.source.clone();
    hidden.provenance.owner_principal = hidden_source.owner.clone();
    f.records.push(hidden);

    let mut r = f.create().unwrap();
    let selected = r.query(&f.admin(), &f.w, || Some(12)).unwrap();
    // The guest selects only the authorized ID; the hidden record is never a candidate.
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "authorized");
    assert_eq!(count(&f.db(), MATERIALIZED), 1);

    f.store()
        .memory_revoke_grant(&hidden_access, 2, Some(13))
        .unwrap();
    // Same authorized ID, same completed step: the full-union fence denies.
    assert!(r.query(&f.admin(), &f.w, || Some(14)).is_err());
    drop(r);
    assert!(f.reopen_at(15).is_err(), "reopen must not resurrect");
    assert_eq!(
        count(&f.db(), MATERIALIZED),
        1,
        "zero disclosure after loss"
    );

    // Deletion / code cut: a successor corpus WITHOUT the hidden record, a new
    // operation ID and query configuration, on a fresh WAL. Dependency history
    // cannot narrow, so admission refuses before any intent or byte install.
    let successor = || -> anyhow::Result<Runner> {
        let plan = QueryPlan::prepare(
            &f.admin(),
            &f.template,
            &Index::build(1, vec![f.records[0].clone()]).unwrap(),
            &"cd".repeat(16),
            90,
            "moon",
            4,
            &digest(&f.wasm),
        )
        .unwrap();
        Runner::create(
            &f.admin(),
            f.store(),
            &f.root.path().join("successor.wal"),
            &f.w,
            plan,
            || Some(16),
        )
    };
    let (intents, appends) = (count(&f.db(), INTENTS), count(&f.db(), DEPENDENCY_APPENDS));
    assert!(successor().is_err());
    assert!(!f.root.path().join("successor.wal").exists());
    assert_eq!(
        count(&f.db(), INTENTS),
        intents,
        "denied at the union fence"
    );
    assert_eq!(count(&f.db(), DEPENDENCY_APPENDS), appends);
    // Attribution control: re-granting ONLY the hidden dependency lets the same
    // successor pass the union/admission stage (a new intent row is admitted);
    // the one-runtime-per-target custody then still refuses a second runtime.
    let mut regrant = hidden_access.clone();
    regrant.generation = 3;
    f.store()
        .memory_provision_grant(&regrant, Some(16))
        .unwrap();
    assert!(successor().is_err());
    assert_eq!(
        count(&f.db(), INTENTS),
        intents + 1,
        "union was the only fence"
    );
    assert_eq!(count(&f.db(), MATERIALIZED), 1);

    // Isolated authorized control: a target that never read the hidden source.
    let control = Fixture::new();
    let mut r = control.create().unwrap();
    assert_eq!(
        r.query(&control.admin(), &control.w, || Some(12))
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn compiled_query_authorized_reopens_retries_and_independently_replays() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    let result = r.query(&f.admin(), &f.w, || Some(12)).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].text, "synthetic blue moon");
    assert_eq!(r.query(&f.admin(), &f.w, || Some(13)).unwrap(), result);
    drop(r);
    let mut r = f.reopen().unwrap();
    assert_eq!(r.query(&f.admin(), &f.w, || Some(15)).unwrap(), result);
    drop(r);
    // Retire RuntimeService before acquiring its exclusive WAL as DurableStore.
    let wal = DurableStore::open(&f.wal()).unwrap();
    let records = wal.records().to_vec();
    let saved = wal.state().unwrap();
    assert_eq!(records.len(), 1);
    assert!(records[0]["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(records[0]["status"], "committed");
    assert!(records[0]["calls"].as_array().unwrap().is_empty());
    let setup = saved["runtime"]["initial_setup"].clone();
    let mut replay = Runtime::from_fixture(&setup).unwrap();
    let mut engine = NativeEngine::new(
        f.wasm.clone(),
        &setup["manifest"]["budgets"],
        32000000,
        262144,
    )
    .unwrap();
    let hashes = replay.replay(&records, &mut engine).unwrap();
    assert_eq!(hashes.len(), 1);
    assert_eq!(hashes[0], records[0]["output_hash"]);
    println!(
        "native compute={} independent replay={hashes:?}",
        records[0]["usage"]["compute"]
    );
}
#[test]
fn compiled_query_refuses_foreign_missing_and_stale_before_wal_creation() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["foreign", "missing", "stale"] {
        let mut f = Fixture::new();
        if mode == "foreign" {
            let mut foreign = f.records[0].clone();
            foreign.id = "foreign-hidden".into();
            foreign.text = "not a matching term".into();
            foreign.provenance.source_id = "foreign-source".into();
            foreign.provenance.owner_principal = "foreign-owner".into();
            let source = SourceBinding {
                source: "foreign-source".into(),
                owner: "foreign-owner".into(),
                ..f.source.clone()
            };
            f.store().memory_bind_source(&source).unwrap();
            f.records.push(foreign);
        } else if mode == "missing" {
            let source = SourceBinding {
                source: "missing-grant-source".into(),
                ..f.source.clone()
            };
            f.store().memory_bind_source(&source).unwrap();
            f.records[0].provenance.source_id = source.source;
        } else {
            f.records[0].provenance.source_generation = 2;
        }
        assert!(f.create().is_err(), "{mode}");
        assert!(!f.wal().exists(), "no bytes before {mode} admission");
    }
}
#[test]
fn compiled_query_revoke_expiry_and_foreign_audience_refuse_after_real_step_and_restart() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    r.query(&f.admin(), &f.w, || Some(12)).unwrap();
    drop(r);
    let original = std::fs::read(f.wal()).unwrap();
    let mut r = f.reopen().unwrap();
    let foreign = Witness {
        scope: Scope {
            actor: format!("hub:{}", SecretKey::generate().public()),
            ticket: None,
        },
        hub: f.w.hub,
        device: f.w.device,
        target: f.w.target.clone(),
        grant: f.w.grant.clone(),
        delegation_generation: 1,
    };
    assert!(r.query(&f.admin(), &foreign, || Some(15)).is_err());
    assert!(r.query(&f.admin(), &f.w, || Some(100)).is_err());
    // Denied observation does not advance the committed Store clock.
    f.store()
        .memory_revoke_grant(&f.access, 2, Some(16))
        .unwrap();
    assert!(r.query(&f.admin(), &f.w, || Some(17)).is_err());
    drop(r);
    // Reopen above every committed clock so ONLY the revocation can refuse it.
    let e = f.reopen_at(18).err().expect("revoked reopen must fail");
    let e = format!("{e:#}");
    assert!(
        !e.contains("runtime refused") && !e.contains("runtime custody mismatch"),
        "Store must deny before any runtime comparison: {e}"
    );
    assert_eq!(std::fs::read(f.wal()).unwrap(), original);
}
#[test]
fn compiled_query_consistent_runtime_rollback_and_missing_custody_deny() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let r = f.create().unwrap();
    drop(r);
    let initial = std::fs::read(f.wal()).unwrap();
    let raw = coglet_runtime::DurableStore::open(&f.wal()).unwrap();
    let setup = raw.state().unwrap()["runtime"]["initial_setup"].clone();
    drop(raw);
    let mut r = f.reopen().unwrap();
    r.query(&f.admin(), &f.w, || Some(15)).unwrap();
    drop(r);
    // Positive control: the authentic completed WAL reopens above the committed clock.
    drop(f.reopen_at(20).unwrap());
    // Both memory files and every runtime record/clock/queue roll back consistently.
    std::fs::write(f.wal(), &initial).unwrap();
    // The rolled-back WAL is internally consistent and independently opens;
    // refusal comes from the separate sole Store's newer retained cutoff.
    let control = coglet_runtime::RuntimeService::open(&f.wal(), &setup, 16).unwrap();
    assert!(control.records().is_empty());
    drop(control);
    // Clock 21 is above every committed Store clock, so the clock fence cannot be
    // the cause: only the retained runtime pin comparison can refuse.
    let e = f.reopen_at(21).err().expect("rolled-back WAL must fail");
    assert_eq!(format!("{e:#}"), "runtime custody mismatch");
    assert_eq!(std::fs::read(f.wal()).unwrap(), initial);
    // Catastrophic missing Store table must not adopt a preexisting runtime.
    f.db()
        .execute_batch("DROP TABLE scoped_memory_runtime")
        .unwrap();
    assert!(f.reopen_at(22).is_err());
    assert!(f.create().is_err());
}
#[test]
fn compiled_query_store_denies_before_runtime_bytes_are_opened() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    r.query(&f.admin(), &f.w, || Some(12)).unwrap();
    drop(r);
    drop(f.reopen_at(13).unwrap()); // positive control
    f.store()
        .memory_revoke_grant(&f.access, 2, Some(14))
        .unwrap();
    // Not a valid WAL: a runtime-first implementation would report a runtime error.
    std::fs::write(f.wal(), b"garbage-not-a-wal").unwrap();
    let e = f.reopen_at(15).err().expect("revoked reopen must fail");
    let e = format!("{e:#}");
    assert!(
        !e.contains("runtime refused") && !e.contains("runtime custody mismatch"),
        "{e}"
    );
    assert_eq!(std::fs::read(f.wal()).unwrap(), b"garbage-not-a-wal");
}
#[test]
fn compiled_query_authority_loss_at_every_clock_boundary_fails_closed() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    // (clock call revoked, WAL records afterwards, max custody sequence).
    // Calls 1-4 are outside any transaction; 5-6 are inside materialize, where an
    // expired deadline (90) is the independent authority loss.
    for (k, records, seq) in [
        (1, 0, 1),
        (2, 0, 1),
        (3, 1, 2),
        (4, 1, 3),
        (5, 1, 3),
        (6, 1, 3),
    ] {
        let f = Fixture::new();
        let mut r = f.create().unwrap();
        let calls = std::cell::Cell::new(0u64);
        let res = r.query(&f.admin(), &f.w, || {
            let n = calls.get() + 1;
            calls.set(n);
            if n < k {
                return Some(11 + n);
            }
            if k <= 4 {
                f.store()
                    .memory_revoke_grant(&f.access, 2, Some(11 + n))
                    .unwrap();
                return Some(12 + n);
            }
            Some(91)
        });
        assert!(res.is_err(), "boundary {k}");
        drop(r);
        let wal = DurableStore::open(&f.wal()).unwrap();
        assert_eq!(wal.records().len(), records, "boundary {k}");
        drop(wal);
        let db = f.db();
        assert_eq!(
            db.query_row("SELECT max(sequence) FROM scoped_memory_runtime", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            seq,
            "boundary {k}"
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='memory.publication.materialize'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0,
            "boundary {k} must not publish"
        );
    }
}
#[test]
fn compiled_query_stray_runtime_file_does_not_burn_target_and_bounds_hold() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    std::fs::write(f.wal(), b"stray").unwrap();
    assert!(f.create().is_err());
    let none: Option<i64> = f
        .db()
        .query_row("SELECT max(sequence) FROM scoped_memory_runtime", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        none.is_none(),
        "precheck must precede the sequence-0 reserve"
    );
    std::fs::remove_file(f.wal()).unwrap();
    let mut r = f.create().unwrap(); // positive control: same target still usable
    assert_eq!(r.query(&f.admin(), &f.w, || Some(12)).unwrap().len(), 1);
    // Planning bounds: limit 9 and a 2049-byte record are refused; 2048 is accepted.
    let attempt = |len: usize, limit: usize| -> bool {
        let mut recs = f.records.clone();
        let pad = len - 10;
        recs[0].text = format!("blue moon {}{}", "x ".repeat(pad / 2), "x".repeat(pad % 2));
        assert_eq!(recs[0].text.len(), len);
        let Ok(index) = Index::build(1, recs) else {
            return false;
        };
        QueryPlan::prepare(
            &f.admin(),
            &f.template,
            &index,
            &"ab".repeat(16),
            90,
            "blue moon",
            limit,
            &digest(&f.wasm),
        )
        .is_ok()
    };
    assert!(attempt(2048, 8));
    assert!(!attempt(2049, 8));
    assert!(!attempt(100, 9));
}
#[test]
fn compiled_query_pending_complete_audit_failure_fences_reopen() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    f.db().execute_batch("CREATE TRIGGER fail_complete BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='memory.runtime.custody' AND json_extract(NEW.record,'$.boundary')=3 BEGIN SELECT RAISE(ABORT,'injected complete audit failure'); END").unwrap();
    assert!(r.query(&f.admin(), &f.w, || Some(12)).is_err());
    drop(r);
    f.db().execute_batch("DROP TRIGGER fail_complete").unwrap();
    assert!(f.reopen().is_err());
    let wal = DurableStore::open(&f.wal()).unwrap();
    assert_eq!(wal.records().len(), 1);
    assert_eq!(wal.records()[0]["status"], "committed");
    drop(wal);
    let db = f.db();
    assert_eq!(
        db.query_row("SELECT max(sequence) FROM scoped_memory_runtime", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    for sql in [
        "DELETE FROM scoped_memory_runtime",
        "UPDATE scoped_memory_runtime SET body=body",
        "INSERT OR REPLACE INTO scoped_memory_runtime SELECT * FROM scoped_memory_runtime",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
}
#[test]
fn compiled_query_inconsistent_runtime_snapshot_denies_reopen() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut r = f.create().unwrap();
    r.query(&f.admin(), &f.w, || Some(12)).unwrap();
    drop(r);
    let mut wal = DurableStore::open(&f.wal()).unwrap();
    let mut saved = wal.state().unwrap().clone();
    // Remove BOTH guest-owned files, not merely one side of the component pair.
    let files = saved["runtime"]["files"].as_object_mut().unwrap();
    assert!(files.remove("/data/memory-state.json").is_some());
    assert!(files.remove("/data/memory-candidates.json").is_some());
    wal.commit(&saved, None).unwrap();
    drop(wal);
    assert!(f.reopen().is_err());
}
