use super::*;

#[test]
fn come_here_during_active_slow_action_pauses_before_reflex_with_no_body_overlap_then_reports_preempted()
 {
    // Default installed binding: `come here` is not cursor-preserving.
    let mut r = Rig::new();
    let (lease, work) = r.working();
    assert_eq!(r.open.as_slice(), std::slice::from_ref(&work.id));
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    // Pause and fence are staged; the reflex is NOT actuated while work is open.
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    assert_eq!(arg(&a[0], "kind"), "pause");
    assert_eq!(r.state().mode, Mode::Pausing);
    assert!(r.state().lease > lease, "pause fences every queued step");
    assert_eq!(arg(find(&a, "body.pause"), "action_id"), work.id);
    // A queued Slow Loop step cannot actuate while the body is being fenced.
    let late = r.send(
        SLOW,
        "slow.step",
        json!({"lease":lease,"mission":"build","step":2,"skill":"advance"}),
    );
    assert!(late.iter().all(|a| !is_actuation(a)), "{:?}", kinds(&late));
    // Only the acknowledged fence releases the reflex; then exactly one actuation.
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    assert!(r.open == [reflex[0].id.clone()], "only the reflex is open");
    // The preempted action's late receipt cannot advance the cursor or act.
    assert!(r.done(&work).is_empty());
    let end = r.done(&reflex[0]);
    let preempted = control(&end, "preempted").expect("reported to Slow Loop for reconciliation");
    assert_eq!(arg(preempted, "kind"), "preempted");
    assert_eq!((r.state().mode, r.state().cursor), (Mode::Idle, None));
    assert!(r.open.is_empty());
    // Order: pause control, pause fence, then and only then the reflex.
    let order: Vec<_> = r.log.iter().map(|a| a.capability.as_str()).collect();
    let at = |cap| order.iter().position(|c| *c == cap).unwrap();
    assert!(at("slow.control") < at("body.pause") && at("body.pause") < at("body.come"));
    assert_eq!(r.bodies(), ["body.advance", "body.pause", "body.come"]);
    assert_eq!(r.llm_attempts, 0);
}

#[test]
fn come_here_resumes_only_from_last_verified_step_else_reports_preempted() {
    // Verified step 1, then `come here` (cursor-preserving binding): resume from step 1.
    let mut r = Rig::resumable();
    let (lease, work) = r.working();
    r.done(&work);
    assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    let end = r.done(&reflex[0]);
    assert_eq!(
        arg(control(&end, "resume_available").unwrap(), "kind"),
        "resume_available"
    );
    assert_eq!(r.state().mode, Mode::Paused);
    let paused = r.state().lease;
    // A stale lease or a wrong verified step is refused and nothing actuates.
    for (l, v) in [(lease, 1), (paused, 0), (paused, 2)] {
        let a = r.send(
            SLOW,
            "slow.resume",
            json!({"lease":l,"mission":"build","verified_step":v}),
        );
        assert_eq!(kinds(&a), ["slow.route"], "lease {l} step {v}");
        assert_eq!(r.state().mode, Mode::Paused);
    }
    let a = r.send(
        SLOW,
        "slow.resume",
        json!({"lease":paused,"mission":"build","verified_step":1}),
    );
    assert_eq!(kinds(&a), ["slow.control"]);
    assert_eq!(arg(&a[0], "kind"), "resume");
    let resumed = r.state().lease;
    assert!(resumed > paused && r.state().mode == Mode::Slow);
    // Replaying the verified step is refused; the next step continues the mission.
    let again = r.send(
        SLOW,
        "slow.step",
        json!({"lease":resumed,"mission":"build","step":1,"skill":"advance"}),
    );
    assert_eq!(kinds(&again), ["slow.route"]);
    let next = r.step_of(resumed, 2);
    r.done(&next);
    assert_eq!(r.state().cursor.unwrap().verified_step, 2);

    // Step 2 still unverified when `come here` lands: never resumable, even when preserving.
    let mut r = Rig::resumable();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert!(r.state().cursor.unwrap().uncertain);
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    let end = r.done(&reflex[0]);
    assert!(control(&end, "resume_available").is_none());
    assert!(control(&end, "preempted").is_some());
    assert_eq!((r.state().mode, r.state().cursor), (Mode::Idle, None));
    assert!(r.done(&work).is_empty(), "late receipt is inert");
    assert!(r.open.is_empty());

    // An unconfirmed fence is reported as preempted, and the reflex never actuates.
    let mut r = Rig::new();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    let out = r.receipt(
        &a[1],
        "failed",
        json!({"code":"conflict","message":"busy","retryable":true}),
    );
    assert!(r.bodies().iter().all(|c| *c != "body.come"));
    assert_eq!(
        control(&out, "preempted").map(|a| arg(a, "kind")),
        Some("preempted")
    );
    assert!(out.iter().any(|a| a.capability == "slow.route"));
    assert_eq!(
        r.open.as_slice(),
        std::slice::from_ref(&work.id),
        "old action is still open: body not released"
    );
}

#[test]
fn higher_priority_stop_replaces_queued_reflex_but_actuates_once_after_one_fence() {
    let mut r = Rig::new();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    // `stop` outranks `come here` while the same fence is outstanding: no second pause.
    let b = r.send(USER, "user.request", json!({"intent":"stop"}));
    assert!(
        b.iter()
            .all(|a| a.capability != "body.pause" && !is_actuation(a))
    );
    let c = r.ack(&a[1]);
    assert_eq!(kinds(&c), ["body.stop"]);
    r.done(&c[0]);
    assert!(r.done(&work).is_empty());
    assert_eq!(r.bodies(), ["body.advance", "body.pause", "body.stop"]);
    assert_eq!(r.state().mode, Mode::Idle);
}
