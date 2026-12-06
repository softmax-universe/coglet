//! Ordinary compiled-browser completion and action-receipt atomicity only.
//! Uses the existing signed-install local Store/runtime fixture. Peer/browser
//! replies remain fixtures; this is NOT installed orchestration or enrollment.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled browser; ordinary completion/receipt writer controls"]
async fn browser_ordinary_completion_receipt_tests() {
    for mode in [
        "success",
        "storage",
        "fence",
        "adapter_expiry",
        "work_expiry",
        "clock_rollback",
    ] {
        run_compiled_browser_case(Some(&json!({"phase":"adapter_complete","mode":mode}))).await;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn exercise(
    store: &mut Store,
    path: &Path,
    w: &Witness,
    runtime: &mut RuntimeService,
    registration: &coglet_runtime::browser_work::BrowserRegistration,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    complete: &Value,
    mode: &str,
) {
    let request = complete["args"]["request"].as_str().unwrap();
    let surface = router.surface();
    let act = json!({"grant_epoch":1,"action":complete});
    store
        .work_adapter_pin_epoch(&AdapterEpoch {
            surface: surface.to_owned(),
            role: WorkRole::Executor,
            coglet: w.target.clone(),
            grant_epoch: 1,
            expires_us: 60_000_000,
            witness: WitnessPin::of(w),
        })
        .unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    let before = state(&db, request);
    // A final observation failure must roll back even after terminal, envelope,
    // receipt and audit were staged. There is no success to redispatch or export.
    if mode != "success" && mode != "storage" {
        let mut calls = 0;
        let result = store.work_browser_adapter_complete(surface, w, &act, || {
            calls += 1;
            if calls == 2 && mode == "fence" {
                runtime.fence_browser_work(request).unwrap();
            }
            let logical = if calls == 2 && mode == "work_expiry" {
                complete["args"]["deadline"].as_u64().unwrap()
            } else {
                200
            };
            let adapter = if calls == 2 && mode == "adapter_expiry" {
                complete["deadline"].as_u64().unwrap()
            } else if calls == 2 && mode == "clock_rollback" {
                199
            } else {
                200
            };
            Ok((
                AdapterNow {
                    adapter_us: Some(adapter),
                    work: clock(logical),
                },
                runtime
                    .browser_work_readiness(registration, router, browser, request, logical)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        });
        assert!(result.is_err(), "{mode}: {result:?}");
        assert_eq!(calls, 2, "must reach post-receipt final observation");
        assert_eq!(
            state(&db, request),
            before,
            "{mode} must roll back ALL Store writes"
        );
        *store = Store::open(path).unwrap();
        assert!(store.work_adapter_lookup(surface, &act).unwrap().is_none());
        return;
    }
    if mode == "storage" {
        for (op, table, condition) in [
            (
                "UPDATE",
                "work_router_items",
                "WHEN NEW.terminal IS NOT NULL AND OLD.terminal IS NULL",
            ),
            ("INSERT", "work_adapter_actions", ""),
            ("INSERT", "audit", ""),
        ] {
            for failure in ["IGNORE", "ABORT,'injected completion persistence failure'"] {
                db.execute_batch(&format!("CREATE TRIGGER fail_complete BEFORE {op} ON {table} {condition} BEGIN SELECT RAISE({failure}); END;")).unwrap();
                assert!(
                    store
                        .work_browser_adapter_complete(surface, w, &act, || Ok((
                            AdapterNow {
                                adapter_us: Some(200),
                                work: clock(200)
                            },
                            runtime
                                .browser_work_readiness(registration, router, browser, request, 200)
                                .map_err(|_| coglet_hub::Error::Denied)?
                        )))
                        .is_err(),
                    "{table}/{failure}"
                );
                assert_eq!(
                    state(&db, request),
                    before,
                    "{table}/{failure}: no partial terminal/receipt"
                );
                db.execute_batch("DROP TRIGGER fail_complete").unwrap();
                *store = Store::open(path).unwrap();
                assert!(store.work_adapter_lookup(surface, &act).unwrap().is_none());
            }
        }
    }
    let mut observations = 0;
    let done = store
        .work_browser_adapter_complete(surface, w, &act, || {
            observations += 1;
            Ok((
                AdapterNow {
                    adapter_us: Some(200),
                    work: clock(200),
                },
                runtime
                    .browser_work_readiness(registration, router, browser, request, 200)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        })
        .unwrap();
    assert!(done.accepted && !done.replayed);
    assert_eq!(done.state.as_deref(), Some("terminal"));
    assert_eq!(observations, 2);
    assert_eq!(done.receipt["correlation_id"], complete["correlation_id"]);
    let record = store
        .work_adapter_action(&w.target, complete["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(record.envelope, json!({"surface":surface,"act":act}));
    assert_eq!(record.request.as_deref(), Some(request));
    assert_eq!(record.receipt, done.receipt);
    assert_eq!(faults::terminal(&db, "executor", request), complete["args"]);
    runtime.fence_browser_work(request).unwrap();
    drop(db);
    *store = Store::open(path).unwrap();
    // Recovery answers historical exact envelope without ANY live authority
    // observation. It acknowledges neither browser effects nor provider delivery.
    let replay = store
        .work_browser_adapter_complete(surface, w, &act, || {
            panic!("historical receipt retry must never acquire readiness")
        })
        .unwrap();
    assert!(replay.accepted && replay.replayed);
    assert_eq!(replay.receipt, done.receipt);
    let mut changed = act.clone();
    changed["action"]["correlation_id"] = json!("0".repeat(32));
    assert!(
        store
            .work_browser_adapter_complete(surface, w, &changed, || {
                panic!("conflicting ID must fail before observation")
            })
            .is_err()
    );
}

fn state(db: &rusqlite::Connection, request: &str) -> (String, bool, bool, i64, i64) {
    db.query_row("SELECT state,terminal IS NOT NULL,body IS NOT NULL,(SELECT COUNT(*) FROM work_adapter_actions),(SELECT COUNT(*) FROM audit) FROM work_router_items WHERE role='executor' AND request=?1",[request],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}
