use super::*;
use crate::{authority::accepted_refs::AcceptedRefStore, signing};
use serde_json::json;
use std::cell::Cell;

struct TestDir(std::path::PathBuf);
impl TestDir {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (TestDir, Authority, EndpointId, EndpointId, [String; 2]) {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = TestDir(std::env::temp_dir().join(format!(
        "browser-delegation-{}-{nonce}-{serial}",
        std::process::id()
    )));
    std::fs::create_dir(&dir.0).unwrap();
    let a = Authority::open(dir.path().join("authority.sqlite")).unwrap();
    AcceptedRefStore::new(a.clone()).unwrap();
    let hub = SecretKey::from_bytes(&[2; 32]).public();
    let device = SecretKey::from_bytes(&[3; 32]).public();
    let keys = [
        SecretKey::from_bytes(&[5; 32]),
        SecretKey::from_bytes(&[6; 32]),
    ];
    let targets = keys.each_ref().map(|k| format!("coglet:{}", k.public()));
    a.open_window(Duration::from_secs(60)).unwrap();
    let grants = targets
        .iter()
        .flat_map(|t| {
            ["hub.start", "hub.stop"].map(|method| Grant {
                method: method.into(),
                target: Some(t.clone()),
                expires: 1000,
                generation: 7,
            })
        })
        .collect();
    let invite = a
        .issue_invite(hub, Duration::from_secs(60), grants)
        .unwrap();
    a.enroll(hub, Some(&invite)).unwrap();
    for (key, target) in keys.iter().zip(&targets) {
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":13,"expires":1000,"methods":["hub.start","hub.stop"]});
        let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
        let signed = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())});
        a.accept_delegation(hub, device, target, &signed, || Some(1))
            .unwrap();
    }
    (dir, a, hub, device, targets)
}

#[test]
fn browser_delegation_both_original_targets_current_generation_and_time_required() {
    for revoked in 0..2 {
        let (_dir, a, hub, device, t) = fixture();
        let call = |generation, clock| {
            a.browser_delegation_boundary(
                hub,
                device,
                [(&t[0], 13), (&t[1], generation)],
                || clock,
                |recheck| recheck().map(|_| ()),
            )
        };
        assert!(call(13, Some(1)).is_ok());
        assert!(call(14, Some(1)).is_err());
        assert!(call(13, None).is_err());
        assert!(call(13, Some(1000)).is_err());
        a.revoke_delegation(hub, &t[revoked]).unwrap();
        assert!(call(13, Some(1)).is_err());
    }
}

#[test]
fn browser_delegation_resamples_expiry_and_clock_rollback_inside_guard() {
    let (_dir, a, hub, device, t) = fixture();
    for expired in [0, 1000] {
        let now = Cell::new(1);
        let result = a.browser_delegation_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(now.get()),
            |recheck| {
                now.set(expired);
                assert!(recheck().is_err());
                Ok(())
            },
        );
        assert!(result.is_ok());
    }
}

#[test]
fn browser_delegation_other_connection_revoke_waits_for_final_poll_fence() {
    let (dir, a, hub, device, t) = fixture();
    let other = Authority::open(dir.path().join("authority.sqlite")).unwrap();
    let target = t[1].clone();
    let (entered, ready) = std::sync::mpsc::channel();
    let (finished, done) = std::sync::mpsc::channel();
    let join = a
        .browser_delegation_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(1),
            |recheck| {
                let join = std::thread::spawn(move || {
                    entered.send(()).unwrap();
                    other.revoke_delegation(hub, &target).unwrap();
                    finished.send(()).unwrap();
                });
                ready.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(done.recv_timeout(Duration::from_millis(100)).is_err());
                recheck()?;
                Ok(join)
            },
        )
        .unwrap();
    join.join().unwrap();
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        a.browser_delegation_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(1),
            |_| Ok(())
        )
        .is_err()
    );
}

#[test]
fn browser_poll_uncertain_authority_hold_survives_reopen_and_blocks_exact_mutations() {
    let (dir, a, hub, device, t) = fixture();
    let path = dir.path().join("authority.sqlite");
    let result: std::result::Result<(), String> = a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || Some(1),
        Some("original-poll"),
        |recheck| {
            recheck()?;
            let concurrent = Authority::open(&path).unwrap();
            assert!(concurrent.revoke_delegation(hub, &t[0]).is_err());
            Err("uncertain return".into())
        },
    );
    assert!(result.is_err());
    drop(a);
    let reopened = Authority::open(&path).unwrap();
    assert!(reopened.resolve_browser_poll("wrong-ordinal").is_err());
    assert!(reopened.revoke_delegation(hub, &t[1]).is_err());
    assert!(reopened.revoke_peer(hub).is_err());
    reopened.resolve_browser_poll("original-poll").unwrap();
    reopened.revoke_delegation(hub, &t[1]).unwrap();
}

#[test]
fn browser_poll_runtime_order_allows_begin_and_resolve_with_concurrent_stop() {
    let (_dir, a, hub, device, targets) = fixture();
    let target = targets[0].clone();
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.stop".into(),
        target: Some(target.clone()),
        expires: 1000,
        generation: 7,
    };
    a.provision_scope(hub, &scope, &grant).unwrap();
    let order = a.lock_runtime_order().unwrap();
    let runtime = Arc::new(Mutex::new(()));
    let stop_runtime = runtime.clone();
    let running = runtime.lock().unwrap();
    let stop_authority = a.clone();
    let (entered, ready) = std::sync::mpsc::channel();
    let (starting, started) = std::sync::mpsc::channel();
    let stop = std::thread::spawn(move || {
        starting.send(()).unwrap();
        stop_authority.runtime_boundary(
            hub,
            device,
            &target,
            &scope,
            &grant,
            13,
            None,
            || {
                let _ = entered.send(());
                Some(1)
            },
            |_, _| {
                let _runtime = stop_runtime.lock().unwrap();
                Ok(())
            },
        )
    });
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    // Give Stop time to block on the runtime order lock before the poll.
    std::thread::sleep(Duration::from_millis(200));
    a.browser_poll_boundary(
        hub,
        device,
        [(&targets[0], 13), (&targets[1], 13)],
        || Some(1),
        Some("ordered-poll"),
        |_| {
            assert!(
                ready.try_recv().is_err(),
                "Stop must wait outside Authority"
            );
            a.resolve_browser_poll("ordered-poll")
                .map_err(|e| e.to_string())
        },
    )
    .unwrap();
    drop(running);
    drop(order);
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    stop.join().unwrap().unwrap();
}

fn expire_holds(a: &Authority) {
    a.0.lock()
        .unwrap()
        .db
        .execute("UPDATE proto_browser_poll_holds SET until=1", [])
        .unwrap();
}

#[test]
fn browser_poll_lapsed_hold_denies_late_final_writer_recheck() {
    let (_dir, a, hub, device, t) = fixture();
    let result: std::result::Result<(), String> = a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || Some(1),
        Some("late-poll"),
        |recheck| {
            recheck()?;
            expire_holds(&a);
            // Revocation is no longer fenced once the hold lapsed, so the
            // cached signed delegations must not authorize the final syscall.
            assert!(recheck().is_err());
            Ok(())
        },
    );
    result.unwrap();
}

#[test]
fn browser_poll_lapsed_hold_does_not_block_fresh_request_or_revocation() {
    let (_dir, a, hub, device, t) = fixture();
    let begin = |token: &str| {
        a.browser_poll_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(1),
            Some(token),
            |recheck| recheck().map(|_| ()),
        )
    };
    begin("stale").unwrap();
    // The unresolved live hold still fences mutations and fresh holds.
    assert!(a.revoke_delegation(hub, &t[0]).is_err());
    assert!(begin("fresh-too-early").is_err());
    expire_holds(&a);
    begin("fresh").unwrap();
    assert!(a.resolve_browser_poll("stale").is_err());
    assert!(a.revoke_delegation(hub, &t[0]).is_err());
    a.resolve_browser_poll("fresh").unwrap();
    a.revoke_delegation(hub, &t[0]).unwrap();
}

#[test]
fn browser_poll_final_check_needs_exact_live_hold_with_margin_and_signed_delegation() {
    use super::browser_poll::WALL_FIXED;
    let (_dir, a, hub, device, t) = fixture();
    let run = |token: &str, remaining: i64| {
        a.browser_poll_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(1),
            Some(token),
            |recheck| {
                recheck()?;
                // Hold rows untouched; a fixed wall clock leaves `remaining` s.
                let until = a.0.lock().unwrap().db.query_row(
                    "SELECT until FROM proto_browser_poll_holds LIMIT 1",
                    [],
                    |r| r.get::<_, i64>(0),
                );
                WALL_FIXED.with(|f| f.set(Some(until.unwrap() - remaining)));
                let late = recheck();
                WALL_FIXED.with(|f| f.set(None));
                late.map(|_| ())
            },
        )
    };
    // 11s left passes; exactly the 10s margin (and below) is refused.
    run("margin-ok", 11).unwrap();
    expire_holds(&a);
    assert!(run("margin-exact", 10).is_err());
    expire_holds(&a);
    assert!(run("margin-late", 5).is_err());
    expire_holds(&a);
    // Exact retained row required: any changed `until` is not this hold.
    let result: std::result::Result<(), String> = a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || Some(1),
        Some("margin-2"),
        |recheck| {
            recheck()?;
            a.0.lock()
                .unwrap()
                .db
                .execute("UPDATE proto_browser_poll_holds SET until=until+1", [])
                .unwrap();
            assert!(recheck().is_err());
            Ok(())
        },
    );
    result.unwrap();
}

#[test]
fn browser_poll_wall_clock_rollback_cannot_revive_revoked_delegation() {
    let (_dir, a, hub, device, t) = fixture();
    a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || Some(1),
        Some("rollback"),
        |recheck| {
            recheck()?;
            // Lapse, revoke, then the exact hold row "returns" (clock stepped back).
            let until = a.0.lock().unwrap().db.query_row(
                "SELECT until FROM proto_browser_poll_holds LIMIT 1",
                [],
                |r| r.get::<_, i64>(0),
            );
            let until = until.unwrap();
            a.0.lock()
                .unwrap()
                .db
                .execute("UPDATE proto_browser_poll_holds SET until=1", [])
                .unwrap();
            a.revoke_delegation(hub, &t[0]).unwrap();
            let revived = until;
            a.0.lock()
                .unwrap()
                .db
                .execute("UPDATE proto_browser_poll_holds SET until=?1", [revived])
                .unwrap();
            assert!(recheck().is_err());
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn browser_poll_token_is_never_reusable_after_reclaim_so_stale_resolve_cannot_touch_replacement() {
    let (_dir, a, hub, device, t) = fixture();
    let hold = |token: &str| {
        a.browser_poll_boundary(
            hub,
            device,
            [(&t[0], 13), (&t[1], 13)],
            || Some(1),
            Some(token),
            |recheck| recheck().map(|_| ()),
        )
    };
    hold("original").unwrap();
    expire_holds(&a);
    hold("replacement").unwrap();
    // The reclaimed token cannot come back to shadow or delete the live hold.
    assert!(hold("original").is_err());
    assert!(a.resolve_browser_poll("original").is_err());
    assert!(a.revoke_delegation(hub, &t[0]).is_err());
    a.resolve_browser_poll("replacement").unwrap();
    assert!(hold("replacement").is_err());
}

#[test]
fn browser_poll_final_check_denies_after_hub_revocation_even_if_hold_rows_return() {
    let (_dir, a, hub, device, t) = fixture();
    a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || Some(1),
        Some("peer"),
        |recheck| {
            recheck()?;
            let db = |sql: &str| a.0.lock().unwrap().db.execute(sql, []).unwrap();
            let rows = a.0.lock().unwrap().db.query_row(
                "SELECT until FROM proto_browser_poll_holds LIMIT 1",
                [],
                |r| r.get::<_, i64>(0),
            );
            let until = rows.unwrap();
            db("UPDATE proto_browser_poll_holds SET until=1");
            a.revoke_peer(hub).unwrap();
            // Wall clock steps back: the exact original rows are live again.
            db(&format!(
                "UPDATE proto_browser_poll_holds SET until={until}"
            ));
            assert!(recheck().is_err());
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn browser_poll_held_path_denies_delegation_expiring_during_verification() {
    let (_dir, a, hub, device, t) = fixture();
    let now = Cell::new(1);
    let step = Cell::new(0);
    let result = a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || {
            let v = now.get();
            now.set(v + step.get());
            Some(v)
        },
        Some("expiring"),
        |recheck| {
            // Each trusted-clock sample jumps past the 1000 expiry afterwards.
            step.set(1000);
            assert!(recheck().is_err());
            Ok(())
        },
    );
    result.unwrap();
}

#[test]
fn browser_poll_margin_is_rechecked_after_final_trusted_clock_sample() {
    use super::browser_poll::WALL_FIXED;
    let (_dir, a, hub, device, t) = fixture();
    let calls = Cell::new(0);
    a.browser_poll_boundary(
        hub,
        device,
        [(&t[0], 13), (&t[1], 13)],
        || {
            // Inside the held recheck the clock is sampled twice (initial, then
            // FINAL after signature work); `calls` is rebased to 100 in apply
            // so only the final sample (102) moves the wall clock.
            calls.set(calls.get() + 1);
            if calls.get() == 102 {
                let until = a.0.lock().map(|s| {
                    s.db.query_row(
                        "SELECT until FROM proto_browser_poll_holds LIMIT 1",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                });
                if let Ok(Ok(until)) = until {
                    WALL_FIXED.with(|f| f.set(Some(until - 5)));
                }
            }
            Some(1)
        },
        Some("late-margin"),
        |recheck| {
            calls.set(100);
            let result = recheck();
            WALL_FIXED.with(|f| f.set(None));
            assert!(result.is_err());
            Ok(())
        },
    )
    .unwrap();
}
