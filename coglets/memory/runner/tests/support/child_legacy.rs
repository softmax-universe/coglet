//! Synthetic ownership-row probe of the real legacy runner entry. This is not
//! child authentication/execution qualification; the hub target owns that proof.
use super::*;

#[test]
fn compiled_legacy_creation_refuses_child_owned_id_before_private_admission_or_wal() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    for child_owned in [false, true] {
        let f = Fixture::new();
        f.actor_seed();
        let id = "a7".repeat(16);
        let plan = QueryPlan::prepare_actor(
            &f.template,
            &Index::build(1, f.records.clone()).unwrap(),
            &id,
            90,
            "blue moon",
            8,
            &digest(&f.wasm),
            vec![],
        )
        .unwrap();
        if child_owned {
            // Seed ONLY inert metadata ownership. A valid child admission and
            // successful child execution are deliberately not claimed by this row.
            f.db()
                .execute(
                    "INSERT INTO work_memory_children_v1 VALUES(?1,?2,?3,'{}')",
                    rusqlite::params!["b8".repeat(16), f.w.target, id],
                )
                .unwrap();
        }
        let result = Runner::create_actor(f.store(), &f.wal(), &f.w, plan, || Some(11));
        if child_owned {
            let err = match result {
                Ok(_) => panic!("child-owned command escaped legacy creation"),
                Err(err) => err,
            };
            assert!(
                format!("{err:#}").to_lowercase().contains("denied"),
                "{err:#}"
            );
            assert!(!f.wal().exists());
            for table in ["scoped_memory_intents", "scoped_memory_runtime"] {
                assert_eq!(
                    f.db()
                        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    0,
                    "{table}"
                );
            }
        } else {
            let mut runner = result.unwrap();
            assert_eq!(runner.query_actor(&f.w, || Some(12)).unwrap().len(), 1);
            drop(runner);
            assert_eq!(DurableStore::open(&f.wal()).unwrap().records().len(), 1);
        }
    }
}
