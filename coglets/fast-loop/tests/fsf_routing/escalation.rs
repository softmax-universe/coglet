use super::*;

#[test]
fn tactical_failures_recover_in_slow_loop_and_never_file_factory_tickets() {
    for reason in ["out_of_reach", "occupied", "missing_materials", "other"] {
        let mut r = Rig::new();
        for n in 0..5 {
            let a = r.send(
                WORLD,
                "world.surprise",
                json!({"reason":reason,"key":"place"}),
            );
            assert_eq!(kinds(&a), ["slow.route"], "{reason} #{n}");
            assert_eq!(arg(&a[0], "reason"), "tactical_recovery");
        }
        assert!(r.log.iter().all(|a| a.capability != "feature.request"
            && a.capability != "ticket.submit"
            && !a.capability.starts_with("optimizer.")));
        assert_eq!(
            r.state().mode,
            Mode::Idle,
            "tactical failure never grabs the body"
        );
    }
    // A refused in-flight step (occupied) is verified against the receipt, reported to
    // Slow Loop for tactical recovery, forbids the identical retry, and files no ticket.
    let mut r = Rig::new();
    let (lease, work) = r.working();
    let out = r.receipt(
        &work,
        "failed",
        json!({"code":"conflict","message":"occupied","retryable":true}),
    );
    assert_eq!(
        kinds(&out),
        ["slow.route", "surprise.record", "slow.control"]
    );
    assert_eq!(arg(&out[0], "reason"), "tactical_recovery");
    assert_eq!(arg(&out[2], "kind"), "preempted");
    assert!(r.log.iter().all(|a| a.capability != "feature.request"));
    assert_eq!(r.state().mode, Mode::Idle);
    assert!(lease > 0 && r.open.is_empty());
}

#[test]
fn missing_op_or_skill_files_one_feature_request_for_optimizer_ticketing() {
    for reason in ["missing_op", "missing_skill"] {
        let mut r = Rig::new();
        let first = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.place"}),
        );
        assert_eq!(kinds(&first), ["feature.request"], "{reason}");
        assert_eq!(arg(&first[0], "reason"), reason);
        assert_eq!(arg(&first[0], "key"), "mc.place");
        // Deduplicated per identity: repeats stay tactical, new keys file anew.
        let again = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.place"}),
        );
        assert_eq!(kinds(&again), ["slow.route"]);
        let other = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.dig"}),
        );
        assert_eq!(kinds(&other), ["feature.request"]);
        // The Fast Loop only requests; ticketing is the Optimizer's, never emitted here.
        assert!(
            r.log
                .iter()
                .all(|a| a.capability != "ticket.submit" && !is_actuation(a))
        );
    }
    // A Slow Loop step naming an uninstalled skill is a missing skill, not a retry.
    let mut r = Rig::new();
    r.send(SLOW, "slow.start", json!({"mission":"build"}));
    let lease = r.state().lease;
    let a = r.send(
        SLOW,
        "slow.step",
        json!({"lease":lease,"mission":"build","step":1,"skill":"mc.place_roof"}),
    );
    assert_eq!(kinds(&a), ["feature.request", "slow.control", "slow.route"]);
    assert_eq!(arg(&a[0], "reason"), "missing_skill");
    assert_eq!(arg(&a[0], "key"), "mc.place_roof");
    assert_eq!(arg(&a[1], "kind"), "not_entered");
    assert!(r.bodies().is_empty());
    // Three same-key policy surprises are the only other structural trigger.
    let mut r = Rig::new();
    let outs: Vec<_> = (0..3)
        .map(|_| {
            r.send(
                WORLD,
                "world.surprise",
                json!({"reason":"policy_surprise","key":"k"}),
            )
        })
        .map(|a| kinds(&a).join(","))
        .collect();
    assert_eq!(outs, ["slow.route", "slow.route", "feature.request"]);
}
