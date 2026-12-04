use super::*;
use coglet_memory_runner::ActorWriteInput;

impl Fixture {
    pub(super) fn actor_seed(&self) {
        // Independent trusted importer provisions the original corpus metadata.
        // The actor-facing Runner must never create this authority from a seed.
        let mut store = self.store();
        store
            .memory_append_dependencies(
                &self.w,
                &Purpose::Query,
                std::slice::from_ref(&self.source),
                Some(10),
            )
            .unwrap();
        for r in &self.records {
            store
                .memory_retain_record(
                    &self.w,
                    &Purpose::Query,
                    &Record {
                        id: r.id.clone(),
                        revision: r.revision,
                        source: self.source.clone(),
                        text_digest: digest(r.text.as_bytes()),
                    },
                    Some(10),
                )
                .unwrap();
        }
    }
    pub(super) fn write_grant(&self) -> AccessGrant {
        let mut g = self.access.clone();
        g.purpose = Purpose::Write;
        g
    }
    pub(super) fn actor_plan(&self, generation: u64) -> QueryPlan {
        let mut record = self.records[0].clone();
        record.id = "actor-note".into();
        record.text = "synthetic actor blue moon note".into();
        record.provenance.origin = Origin::Local;
        QueryPlan::prepare_actor(
            &self.template,
            &Index::build(1, self.records.clone()).unwrap(),
            &"ab".repeat(16),
            90,
            "blue moon",
            8,
            &digest(&self.wasm),
            vec![ActorWriteInput {
                write: LocalWriteInput {
                    id: "cd".repeat(16),
                    record,
                    expected_revision: None,
                },
                grant_generation: generation,
            }],
        )
        .unwrap()
    }
    pub(super) fn actor_create(&self) -> anyhow::Result<Runner> {
        Runner::create_actor(
            self.store(),
            &self.wal(),
            &self.w,
            self.actor_plan(1),
            || Some(11),
        )
    }
    pub(super) fn actor_reopen(&self, generation: u64) -> anyhow::Result<Runner> {
        Runner::reopen_actor(
            self.store(),
            &self.wal(),
            &self.w,
            self.actor_plan(generation),
            || Some(15),
        )
    }
}

#[test]
fn compiled_actor_write_executes_real_guest_and_reopen_never_reexecutes() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    f.store()
        .memory_provision_grant(&f.write_grant(), Some(10))
        .unwrap();
    let mut r = f.actor_create().unwrap();
    let result = r.query_actor(&f.w, || Some(12)).unwrap();
    assert!(
        result
            .iter()
            .any(|r| r.id == "actor-note" && r.text == "synthetic actor blue moon note")
    );
    drop(r);
    let before = std::fs::read(f.wal()).unwrap();
    let mut r = f.actor_reopen(1).unwrap();
    assert_eq!(r.query_actor(&f.w, || Some(16)).unwrap(), result);
    drop(r);
    assert_eq!(before, std::fs::read(f.wal()).unwrap());
    let wal = DurableStore::open(&f.wal()).unwrap();
    assert_eq!(wal.records().len(), 1);
    assert_eq!(wal.records()[0]["status"], "committed");
    drop(wal);
    assert!(
        f.actor_reopen(2).is_err(),
        "cannot rotate grant pins on retained bytes"
    );
}

#[test]
fn compiled_actor_write_missing_wrong_or_foreign_grants_refuse_before_wal() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "missing",
        "wrong-generation",
        "foreign-owner",
        "foreign-actor",
        "expired",
    ] {
        let f = Fixture::new();
        f.actor_seed();
        let mut grant = f.write_grant();
        match mode {
            "wrong-generation" => grant.generation = 2,
            "foreign-owner" => grant.source.owner = "other-owner".into(),
            "foreign-actor" => grant.actor = format!("hub:{}", SecretKey::generate().public()),
            "expired" => grant.expires_unix_s = 11,
            _ => {}
        }
        if mode == "foreign-owner" {
            assert!(f.store().memory_provision_grant(&grant, Some(10)).is_err());
        } else if mode != "missing" {
            f.store().memory_provision_grant(&grant, Some(10)).unwrap();
        }
        assert!(f.actor_create().is_err(), "{mode}");
        assert!(!f.wal().exists(), "{mode} created readable bytes");
    }
}

#[test]
fn compiled_actor_write_revoked_or_replaced_before_step_never_enters_guest() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["revoke", "replace"] {
        let f = Fixture::new();
        f.actor_seed();
        let mut grant = f.write_grant();
        f.store().memory_provision_grant(&grant, Some(10)).unwrap();
        let mut r = f.actor_create().unwrap();
        if mode == "revoke" {
            f.store().memory_revoke_grant(&grant, 2, Some(12)).unwrap();
        } else {
            grant.generation = 2;
            f.store().memory_provision_grant(&grant, Some(12)).unwrap();
        }
        assert!(r.query_actor(&f.w, || Some(13)).is_err(), "{mode}");
        drop(r);
        assert!(
            DurableStore::open(&f.wal()).unwrap().records().is_empty(),
            "{mode}"
        );
        assert!(f.actor_reopen(1).is_err(), "{mode}");
    }
}

#[test]
fn compiled_actor_cannot_inject_imported_seed_under_query_authority() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for provisioned in [false, true] {
        let mut f = Fixture::new();
        if provisioned {
            f.actor_seed();
            f.records[0].text = "forged imported content".into();
        }
        let plan = QueryPlan::prepare_actor(
            &f.template,
            &Index::build(1, f.records.clone()).unwrap(),
            &"ab".repeat(16),
            90,
            "blue moon",
            8,
            &digest(&f.wasm),
            vec![],
        )
        .unwrap();
        assert!(Runner::create_actor(f.store(), &f.wal(), &f.w, plan, || Some(11)).is_err());
        assert!(!f.wal().exists());
    }
}

#[test]
fn compiled_actor_entry_cannot_adopt_admin_plans_or_admin_wal() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    assert!(Runner::create_actor(f.store(), &f.wal(), &f.w, f.plan(), || Some(11)).is_err());
    assert!(!f.wal().exists());
    let mut admin_runner = f.create().unwrap();
    assert!(admin_runner.query_actor(&f.w, || Some(12)).is_err());
    drop(admin_runner);
    let actor_query = QueryPlan::prepare_actor(
        &f.template,
        &Index::build(1, f.records.clone()).unwrap(),
        &"ab".repeat(16),
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        vec![],
    )
    .unwrap();
    assert!(Runner::reopen_actor(f.store(), &f.wal(), &f.w, actor_query, || Some(13)).is_err());
}
