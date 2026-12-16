use coglet_llm::think_queue::*;
use std::collections::BTreeMap;

fn cfg(slots: usize) -> Config {
    Config {
        max_queue: 64,
        routes: BTreeMap::from([("small".into(), slots), ("big".into(), 1)]),
        batch_wait_ms: 100,
        epsilon: 0.1,
        rethink_interval_ms: 10_000,
        recency_floor: DEFAULT_RECENCY_FLOOR,
    }
}
fn req(c: &str, route: &str, score: f64, rank: u64) -> Request {
    Request {
        coglet: c.into(),
        route: route.into(),
        score,
        rank,
        why: "watch".into(),
    }
}
fn q(slots: usize) -> ThinkQueue {
    ThinkQueue::new(cfg(slots)).unwrap()
}
fn names(s: &[Start]) -> Vec<&str> {
    s.iter().map(|s| s.coglet.as_str()).collect()
}
/// No slot or queue entry is left behind.
fn assert_drained(t: &ThinkQueue) {
    let s = t.stats();
    assert_eq!((s.queued, s.running), (0, 0));
    assert_eq!(t.route_running("small"), Some(0));
    assert_eq!(t.route_running("big"), Some(0));
}

#[test]
fn fifty_coglets_are_served_by_score_then_rank() {
    let mut t = q(50);
    // Distinct scores 0.99, 0.98 ... assigned in a scrambled arrival order.
    for i in 0..50u64 {
        let k = (i * 17) % 50; // 17 is coprime to 50: a permutation
        let score = 0.99 - 0.01 * k as f64;
        t.submit(0, req(&format!("c{k:02}"), "small", score, 0))
            .unwrap();
    }
    let started = t.poll(0).unwrap();
    let got = names(&started);
    let want: Vec<String> = (0..50).map(|k| format!("c{k:02}")).collect();
    assert_eq!(got, want.iter().map(String::as_str).collect::<Vec<_>>());
    for (k, s) in started.iter().enumerate() {
        assert_eq!(s.reason, StartReason::Idle);
        assert!((s.effective_score - (0.99 - 0.01 * k as f64)).abs() < 1e-12);
        assert_eq!(s.why, "watch");
    }
    assert_eq!(t.route_running("small"), Some(50));
    for s in started {
        t.complete(1, s.ticket).unwrap();
    }
    assert_drained(&t);
}

#[test]
fn equal_scores_tie_break_on_rank_then_arrival_then_id() {
    let mut t = q(1);
    t.submit(0, req("d", "small", 0.5, 2)).unwrap();
    t.submit(0, req("b", "small", 0.5, 1)).unwrap();
    t.submit(0, req("a", "small", 0.5, 1)).unwrap();
    t.submit(0, req("c", "small", 0.5, 1)).unwrap();
    let mut order = vec![];
    for now in 0..4 {
        let s = t.poll(now).unwrap();
        assert_eq!(s.len(), 1);
        order.push(s[0].coglet.clone());
        t.complete(now, s[0].ticket).unwrap();
    }
    // rank 1 first in arrival order (b, a, c), then rank 2.
    assert_eq!(order, ["b", "a", "c", "d"]);
}

#[test]
fn recent_thinker_yields_to_equal_score_and_recovers() {
    let mut t = q(1);
    t.submit(0, req("recent", "small", 0.8, 0)).unwrap();
    let s = t.poll(0).unwrap();
    t.complete(1_000, s[0].ticket).unwrap();
    assert!((t.recency("recent", 1_000) - DEFAULT_RECENCY_FLOOR).abs() < 1e-12);

    // "recent" arrives first, but "fresh" wins at equal score.
    t.submit(1_000, req("recent", "small", 0.8, 0)).unwrap();
    t.submit(1_000, req("fresh", "small", 0.8, 9)).unwrap();
    let s = t.poll(1_000).unwrap();
    assert_eq!(names(&s), ["fresh"]);
    assert!((s[0].effective_score - 0.8).abs() < 1e-12);
    t.complete(1_001, s[0].ticket).unwrap();
    let s = t.poll(1_001).unwrap();
    assert_eq!(names(&s), ["recent"]);
    assert!(s[0].effective_score < 0.8 * 0.6);
    t.complete(1_002, s[0].ticket).unwrap();

    // Recency rises linearly: halfway through the half-interval is the midpoint.
    let mid = 1_002 + 2_500;
    let want = DEFAULT_RECENCY_FLOOR + (1.0 - DEFAULT_RECENCY_FLOOR) * 0.5;
    assert!((t.recency("recent", mid) - want).abs() < 1e-12);
    // ... and is 1 after half the rethink interval.
    assert_eq!(t.recency("recent", 1_002 + 5_000), 1.0);
    assert_eq!(t.recency("never", 0), 1.0);
}

#[test]
fn recency_weighting_can_reorder_unequal_scores() {
    let mut t = q(1);
    t.submit(0, req("hot", "small", 0.9, 0)).unwrap();
    let s = t.poll(0).unwrap();
    t.complete(0, s[0].ticket).unwrap();
    // 0.9 * 0.51 = 0.459 < 0.5
    t.submit(0, req("hot", "small", 0.9, 0)).unwrap();
    t.submit(0, req("calm", "small", 0.5, 0)).unwrap();
    assert_eq!(names(&t.poll(0).unwrap()), ["calm"]);
}

#[test]
fn below_epsilon_is_dropped_without_queueing() {
    let mut t = q(1);
    assert_eq!(
        t.submit(0, req("low", "small", 0.05, 0)).unwrap(),
        Admission::DroppedBelowEpsilon {
            effective_score: 0.05
        }
    );
    assert_eq!(t.stats().queued, 0);
    assert_eq!(t.stats().dropped_below_epsilon, 1);
    assert!(t.poll(0).unwrap().is_empty());
    // A dropped coglet can submit again (nothing was held).
    assert!(matches!(
        t.submit(0, req("low", "small", 0.5, 0)).unwrap(),
        Admission::Queued { .. }
    ));
    // Recency can push a decent score under epsilon: 0.15 * 0.51 < 0.1.
    let s = t.poll(0).unwrap();
    t.complete(0, s[0].ticket).unwrap();
    assert!(matches!(
        t.submit(0, req("low", "small", 0.15, 0)).unwrap(),
        Admission::DroppedBelowEpsilon { .. }
    ));
    assert_eq!(t.stats().dropped_below_epsilon, 2);
    assert_drained(&t);
}

#[test]
fn mid_decode_work_waits_then_starts_together_on_deadline() {
    let mut t = q(3);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    let a = t.poll(0).unwrap();
    assert_eq!(a[0].reason, StartReason::Idle);

    // Two more arrive while "a" decodes: neither starts.
    t.submit(10, req("b", "small", 0.8, 0)).unwrap();
    t.submit(20, req("c", "small", 0.7, 0)).unwrap();
    assert!(t.poll(20).unwrap().is_empty());
    assert!(t.poll(109).unwrap().is_empty());
    // The wait is measured from when the first one began waiting (t=10).
    assert_eq!(t.next_wake(), Some(110));
    let wave = t.poll(110).unwrap();
    assert_eq!(names(&wave), ["b", "c"]);
    assert!(wave.iter().all(|s| s.reason == StartReason::BatchWait));
    assert_eq!(wave[0].waited_ms, 100);
    assert_eq!(wave[1].waited_ms, 90);
    assert_eq!(t.route_running("small"), Some(3));
    assert_eq!(t.next_wake(), None);
}

#[test]
fn fifty_mid_decode_arrivals_start_together_in_priority_order_only_after_the_wait() {
    let mut t = q(60);
    t.submit(0, req("busy", "small", 0.9, 0)).unwrap();
    let busy = t.poll(0).unwrap();
    assert_eq!(names(&busy), ["busy"]);

    // 50 coglets arrive over t=10..=59 (scrambled scores) while "busy" decodes.
    for i in 0..50u64 {
        let k = (i * 17) % 50;
        let score = 0.99 - 0.01 * k as f64;
        t.submit(10 + i, req(&format!("c{k:02}"), "small", score, 0))
            .unwrap();
    }
    // Polling at every tick before the window (opened at t=10) closes starts
    // nothing, even though 59 slots are free and the queue is full of work.
    for now in 59..110 {
        assert!(
            t.poll(now).unwrap().is_empty(),
            "started mid-decode at {now}"
        );
        assert_eq!(t.next_wake(), Some(110));
    }
    let wave = t.poll(110).unwrap();
    let want: Vec<String> = (0..50).map(|k| format!("c{k:02}")).collect();
    assert_eq!(
        names(&wave),
        want.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(wave.iter().all(|s| s.reason == StartReason::BatchWait));
    // Together: one poll, one route, and waits measured from each arrival.
    for s in &wave {
        let arrival = 10
            + (0..50u64)
                .find(|i| format!("c{:02}", (i * 17) % 50) == s.coglet)
                .unwrap();
        assert_eq!(s.waited_ms, 110 - arrival);
    }
    assert_eq!(t.route_running("small"), Some(51));
    assert_eq!(t.stats().queued, 0);
    assert_eq!(t.next_wake(), None);
}

#[test]
fn wave_is_capped_by_free_slots_and_a_late_arrival_opens_a_fresh_window() {
    let mut t = q(3);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    let a = t.poll(0).unwrap();
    t.submit(10, req("b", "small", 0.8, 0)).unwrap();
    t.submit(20, req("c", "small", 0.7, 0)).unwrap();
    t.submit(30, req("d", "small", 0.95, 0)).unwrap();
    // Only two slots are free: the wave takes the best two, not the earliest two.
    let wave = t.poll(110).unwrap();
    assert_eq!(names(&wave), ["d", "b"]);
    assert!(wave.iter().all(|s| s.reason == StartReason::BatchWait));
    // "c" stays queued behind a full route; no window is open while no slot is free.
    assert_eq!(t.stats().queued, 1);
    assert_eq!(t.next_wake(), None);
    assert!(t.poll(150).unwrap().is_empty());

    // A slot frees at 200: a NEW window opens then (not at c's arrival, t=20),
    // so c may not start mid-decode before 300.
    t.complete(200, a[0].ticket).unwrap();
    assert!(t.poll(299).unwrap().is_empty());
    assert_eq!(t.next_wake(), Some(300));
    let late = t.poll(300).unwrap();
    assert_eq!(names(&late), ["c"]);
    assert_eq!(late[0].reason, StartReason::BatchWait);
    assert_eq!(late[0].waited_ms, 280);
}

/// Independent model of the wave window on "small" (4 slots).
fn track(t: &ThinkQueue, opened: &mut Option<u64>, now: u64) {
    let r = t.route_running("small").unwrap();
    let open = t.stats().queued > 0 && r > 0 && r < 4;
    *opened = match (open, *opened) {
        (true, None) => Some(now),
        (true, keep) => keep,
        (false, _) => None,
    };
}

#[test]
fn no_start_while_route_is_mid_decode_unless_the_window_has_passed() {
    // Deterministic churn against an independent model of the wave window: it
    // opens when work is queued behind a route that is running but not full, and
    // closes when that stops being true. A start on a route that already had work
    // running must be a BatchWait at least batch_wait_ms (100) after the window opened.
    let mut t = q(4);
    let mut live: Vec<Ticket> = vec![];
    let mut opened: Option<u64> = None;
    let (mut mid_decode_starts, mut idle_starts) = (0, 0);
    for now in 0..1_000u64 {
        if now % 3 == 0 {
            let score = 0.3 + (now % 7) as f64 / 10.0;
            let _ = t.submit(now, req(&format!("c{now}"), "small", score, now % 5));
            track(&t, &mut opened, now);
        }
        // Never drain the route: it must stay mid-decode for waves to matter,
        // but go idle sometimes so both start reasons are exercised.
        let release = now % 25 == 24 && (live.len() > 2 || now % 250 == 249);
        if release {
            let tk = live.pop().expect("a running think to release");
            t.complete(now, tk).unwrap();
            track(&t, &mut opened, now);
        }
        let before = t.route_running("small").unwrap();
        let window = opened;
        let started = t.poll(now).unwrap();
        for s in &started {
            if before == 0 {
                idle_starts += 1;
                assert_eq!(s.reason, StartReason::Idle);
            } else {
                mid_decode_starts += 1;
                assert_eq!(s.reason, StartReason::BatchWait);
                let w = window.expect("mid-decode start without an open window");
                assert!(
                    now - w >= 100,
                    "started {} ms into a 100 ms window",
                    now - w
                );
            }
            live.push(s.ticket);
        }
        track(&t, &mut opened, now);
        // The advertised wake is never in the past and never earlier than the window end.
        if let (Some(wake), Some(w)) = (t.next_wake(), opened) {
            assert!(
                wake >= now && wake >= w + 100,
                "wake {wake} before window end"
            );
        }
    }
    assert!(
        mid_decode_starts > 0 && idle_starts > 0,
        "scenario missed a path: mid={mid_decode_starts} idle={idle_starts}"
    );
}

#[test]
fn mid_decode_work_starts_immediately_when_route_goes_idle() {
    let mut t = q(3);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    let a = t.poll(0).unwrap();
    t.submit(5, req("b", "small", 0.8, 0)).unwrap();
    assert!(t.poll(6).unwrap().is_empty());
    t.complete(7, a[0].ticket).unwrap();
    let s = t.poll(7).unwrap();
    assert_eq!(names(&s), ["b"]);
    assert_eq!(s[0].reason, StartReason::Idle);
}

#[test]
fn freed_slot_waits_for_the_batch_window_while_others_decode() {
    let mut t = q(2);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    t.submit(0, req("b", "small", 0.9, 1)).unwrap();
    let s = t.poll(0).unwrap();
    assert_eq!(s.len(), 2);
    t.submit(1, req("c", "small", 0.9, 0)).unwrap();
    // Route full: nothing may start and no window is open yet.
    assert!(t.poll(500).unwrap().is_empty());
    assert_eq!(t.next_wake(), None);
    // A slot frees at 600 while "b" still decodes: the window opens now.
    t.complete(600, s[0].ticket).unwrap();
    assert!(t.poll(699).unwrap().is_empty());
    assert_eq!(t.next_wake(), Some(700));
    assert_eq!(names(&t.poll(700).unwrap()), ["c"]);
}

#[test]
fn routes_are_independent() {
    let mut t = q(2);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    t.poll(0).unwrap();
    t.submit(1, req("b", "small", 0.9, 0)).unwrap();
    t.submit(1, req("z", "big", 0.9, 0)).unwrap();
    // "small" is mid-decode, "big" is idle.
    assert_eq!(names(&t.poll(2).unwrap()), ["z"]);
}

#[test]
fn zero_batch_wait_starts_immediately() {
    let mut c = cfg(2);
    c.batch_wait_ms = 0;
    let mut t = ThinkQueue::new(c).unwrap();
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    t.poll(0).unwrap();
    t.submit(0, req("b", "small", 0.9, 0)).unwrap();
    assert_eq!(names(&t.poll(0).unwrap()), ["b"]);
}

#[test]
fn duplicate_requests_fail_closed() {
    let mut t = q(1);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    assert_eq!(
        t.submit(0, req("a", "small", 0.9, 0)),
        Err(ThinkError::Duplicate)
    );
    let s = t.poll(0).unwrap();
    // Also while running, and even on another route.
    assert_eq!(
        t.submit(1, req("a", "big", 0.9, 0)),
        Err(ThinkError::Duplicate)
    );
    assert_eq!((t.stats().queued, t.stats().running), (0, 1));
    t.complete(2, s[0].ticket).unwrap();
    assert_drained(&t);
}

#[test]
fn completion_is_exactly_once() {
    let mut t = q(2);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    t.submit(0, req("b", "small", 0.9, 1)).unwrap();
    let s = t.poll(0).unwrap();
    t.complete(1, s[0].ticket).unwrap();
    assert_eq!(t.complete(1, s[0].ticket), Err(ThinkError::NotFound));
    assert_eq!(t.complete(1, Ticket(999)), Err(ThinkError::NotFound));
    assert_eq!(t.route_running("small"), Some(1));
    assert_eq!(t.stats().completed, 1);
    t.complete(2, s[1].ticket).unwrap();
    assert_drained(&t);
}

#[test]
fn cancellation_releases_queue_entry_or_slot() {
    let mut t = q(2);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    t.poll(0).unwrap();
    t.submit(1, req("b", "small", 0.8, 0)).unwrap();
    assert_eq!(t.cancel(2, "b"), Ok(Cancelled::Queued));
    assert_eq!(t.cancel(2, "b"), Err(ThinkError::NotFound));
    assert!(t.poll(2).unwrap().is_empty());
    assert_eq!(t.next_wake(), None);

    assert_eq!(t.cancel(3, "a"), Ok(Cancelled::Running));
    assert_eq!(t.cancel(3, "a"), Err(ThinkError::NotFound));
    assert_drained(&t);
    // A cancelled think is not a think: no recency penalty, and the id is reusable.
    assert_eq!(t.recency("a", 3), 1.0);
    t.submit(3, req("a", "small", 0.9, 0)).unwrap();
    let s = t.poll(3).unwrap();
    assert!((s[0].effective_score - 0.9).abs() < 1e-12);
    // The stale ticket of the cancelled run cannot free this new slot.
    assert_eq!(t.stats().cancelled, 2);
}

#[test]
fn stale_ticket_cannot_release_a_reused_slot() {
    let mut t = q(1);
    t.submit(0, req("a", "small", 0.9, 0)).unwrap();
    let old = t.poll(0).unwrap()[0].ticket;
    t.cancel(1, "a").unwrap();
    t.submit(1, req("a", "small", 0.9, 0)).unwrap();
    let new = t.poll(1).unwrap()[0].ticket;
    assert_ne!(old, new);
    assert_eq!(t.complete(2, old), Err(ThinkError::NotFound));
    assert_eq!(t.route_running("small"), Some(1));
    t.complete(2, new).unwrap();
    assert_drained(&t);
}

#[test]
fn invalid_numbers_and_inputs_fail_closed() {
    let mut t = q(1);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 1.0000001] {
        assert!(
            matches!(
                t.submit(0, req("a", "small", bad, 0)),
                Err(ThinkError::InvalidRequest(_))
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        t.submit(0, req("", "small", 0.5, 0)),
        Err(ThinkError::InvalidRequest(_))
    ));
    assert!(matches!(
        t.submit(0, req("a\n", "small", 0.5, 0)),
        Err(ThinkError::InvalidRequest(_))
    ));
    let mut r = req("a", "small", 0.5, 0);
    r.why = String::new();
    assert!(matches!(
        t.submit(0, r.clone()),
        Err(ThinkError::InvalidRequest(_))
    ));
    r.why = "x".repeat(MAX_WHY_BYTES + 1);
    assert!(matches!(t.submit(0, r), Err(ThinkError::InvalidRequest(_))));
    assert_eq!(
        t.submit(0, req("a", "nope", 0.5, 0)),
        Err(ThinkError::UnknownRoute)
    );
    assert_drained(&t);
    assert_eq!(t.stats().submitted, 0);

    for (name, edit) in [
        (
            "nan eps",
            Box::new(|c: &mut Config| c.epsilon = f64::NAN) as Box<dyn Fn(&mut Config)>,
        ),
        ("big eps", Box::new(|c| c.epsilon = 1.5)),
        ("neg floor", Box::new(|c| c.recency_floor = -0.5)),
        ("inf floor", Box::new(|c| c.recency_floor = f64::INFINITY)),
        ("zero interval", Box::new(|c| c.rethink_interval_ms = 0)),
        ("zero queue", Box::new(|c| c.max_queue = 0)),
        ("huge queue", Box::new(|c| c.max_queue = MAX_QUEUE + 1)),
        ("no routes", Box::new(|c| c.routes.clear())),
        (
            "zero slots",
            Box::new(|c| {
                c.routes.insert("small".into(), 0);
            }),
        ),
        (
            "huge slots",
            Box::new(|c| {
                c.routes.insert("small".into(), MAX_PARALLEL + 1);
            }),
        ),
        (
            "blank route",
            Box::new(|c| {
                c.routes.insert(String::new(), 1);
            }),
        ),
    ] {
        let mut c = cfg(1);
        edit(&mut c);
        assert!(
            matches!(ThinkQueue::new(c), Err(ThinkError::InvalidConfig(_))),
            "{name}"
        );
    }
}

#[test]
fn queue_overflow_fails_closed_without_leaking() {
    let mut c = cfg(1);
    c.max_queue = 3;
    let mut t = ThinkQueue::new(c).unwrap();
    t.submit(0, req("run", "small", 0.9, 0)).unwrap();
    t.poll(0).unwrap(); // running work does not count against the queue
    for i in 0..3 {
        t.submit(0, req(&format!("w{i}"), "small", 0.5, 0)).unwrap();
    }
    assert_eq!(
        t.submit(0, req("over", "small", 0.9, 0)),
        Err(ThinkError::QueueFull)
    );
    assert_eq!(t.stats().queued, 3);
    assert_eq!(t.stats().submitted, 4);
    // The rejected coglet holds nothing: after space frees it can enter.
    t.cancel(1, "w0").unwrap();
    t.submit(1, req("over", "small", 0.9, 0)).unwrap();
    // A below-epsilon drop never needs queue space.
    t.submit(1, req("tiny", "small", 0.01, 0)).unwrap();
    for c in ["w1", "w2", "over", "run"] {
        t.cancel(2, c).unwrap();
    }
    assert_drained(&t);
}

#[test]
fn clock_regression_is_rejected_and_changes_nothing() {
    let mut t = q(1);
    t.submit(100, req("a", "small", 0.9, 0)).unwrap();
    assert_eq!(
        t.submit(99, req("b", "small", 0.9, 0)),
        Err(ThinkError::ClockRegressed)
    );
    assert_eq!(t.poll(99), Err(ThinkError::ClockRegressed));
    let tk = t.poll(100).unwrap()[0].ticket;
    assert_eq!(t.complete(50, tk), Err(ThinkError::ClockRegressed));
    assert_eq!(t.cancel(50, "a"), Err(ThinkError::ClockRegressed));
    assert_eq!(t.route_running("small"), Some(1));
    t.complete(100, tk).unwrap();
    assert_drained(&t);
}

#[test]
fn next_wake_is_none_when_idle_and_now_when_startable() {
    let mut t = q(1);
    assert_eq!(t.next_wake(), None);
    t.submit(40, req("a", "small", 0.9, 0)).unwrap();
    assert_eq!(t.next_wake(), Some(40));
    t.poll(40).unwrap();
    assert_eq!(t.next_wake(), None);
}

#[test]
fn heavy_churn_never_leaks_slots() {
    let mut t = q(4);
    let mut now = 0;
    let mut live: Vec<Ticket> = vec![];
    for i in 0..500u64 {
        now += 7;
        let _ = t.submit(
            now,
            req(
                &format!("c{}", i % 60),
                "small",
                0.2 + (i % 8) as f64 / 10.0,
                i % 5,
            ),
        );
        for s in t.poll(now).unwrap() {
            live.push(s.ticket);
        }
        if i % 3 == 0
            && let Some(tk) = live.pop()
        {
            // A think cancelled meanwhile has already released its slot.
            let _ = t.complete(now, tk);
        }
        if i % 11 == 0 {
            let _ = t.cancel(now, &format!("c{}", (i + 3) % 60));
        }
        let s = t.stats();
        assert!(s.queued <= 64 && s.running <= 4);
        assert_eq!(t.route_running("small"), Some(s.running));
    }
    for i in 0..60 {
        let _ = t.cancel(now, &format!("c{i}"));
    }
    assert_drained(&t);
}

// Use real admissions/starts so metrics cannot count rejected or cancelled work.
fn wait_sample(t: &mut ThinkQueue, now: &mut u64, route: &str, why: &str, wait: u64) {
    let mut r = req("sample", route, 0.9, 0);
    r.why = why.into();
    t.submit(*now, r).unwrap();
    *now += wait;
    let starts = t.poll(*now).unwrap();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].waited_ms, wait);
    t.complete(*now, starts[0].ticket).unwrap();
}

#[test]
fn wait_quantiles_are_isolated_by_route_and_reason() {
    let mut t = q(1).with_wait_telemetry();
    assert!(t.wait_telemetry().unwrap().quantiles().is_empty());
    let mut now = 0;
    for (route, why, wait) in [
        ("small", "watch", 10),
        ("big", "watch", 200),
        ("small", "event", 50),
        ("small", "watch", 30),
    ] {
        wait_sample(&mut t, &mut now, route, why, wait);
    }
    let metrics = t.wait_telemetry().unwrap().quantiles();
    assert_eq!(
        metrics,
        vec![
            WaitQuantiles {
                route: "big".into(),
                why: "watch".into(),
                samples: 1,
                p50_ms: 200,
                p99_ms: 200
            },
            WaitQuantiles {
                route: "small".into(),
                why: "event".into(),
                samples: 1,
                p50_ms: 50,
                p99_ms: 50
            },
            WaitQuantiles {
                route: "small".into(),
                why: "watch".into(),
                samples: 2,
                p50_ms: 10,
                p99_ms: 30
            },
        ]
    );
    // Observing a snapshot is repeatable and non-destructive.
    assert_eq!(metrics, t.wait_telemetry().unwrap().quantiles());
    assert_drained(&t);
}

#[test]
fn wait_quantiles_use_documented_deterministic_rank() {
    for (waits, median, tail) in [
        (vec![0], 0, 0),
        (vec![10, 0], 0, 10),
        (vec![9, 1, 5], 5, 9),
        // n=100 selects rank 50 and 99, not interpolation or the max.
        ((0..100).rev().collect(), 49, 98),
        ((0..101).rev().collect(), 50, 99),
        (vec![7; MAX_WAIT_SAMPLES], 7, 7),
        (vec![u64::MAX], u64::MAX, u64::MAX),
    ] {
        let mut t = q(1).with_wait_telemetry();
        let mut now = 0;
        for wait in &waits {
            wait_sample(&mut t, &mut now, "small", "watch", *wait);
        }
        let metric = &t.wait_telemetry().unwrap().quantiles()[0];
        assert_eq!(
            (metric.samples, metric.p50_ms, metric.p99_ms),
            (waits.len(), median, tail)
        );
    }
}

#[test]
fn wait_telemetry_bounds_samples_and_reason_cardinality() {
    let mut t = q(1).with_wait_telemetry();
    let mut now = 0;
    // The large old samples must disappear from the recent window.
    for _ in 0..MAX_WAIT_SAMPLES {
        wait_sample(&mut t, &mut now, "small", "retained", 10_000);
    }
    for _ in 0..MAX_WAIT_SAMPLES {
        wait_sample(&mut t, &mut now, "small", "retained", 1);
    }
    for i in 1..MAX_WAIT_KEYS {
        wait_sample(&mut t, &mut now, "small", &format!("why-{i}"), 3);
    }
    // Overflow covers both a new reason and a new route/reason combination.
    for _ in 0..500 {
        wait_sample(&mut t, &mut now, "small", "overflow", 999);
        wait_sample(&mut t, &mut now, "big", "retained", 999);
    }
    // An existing pair continues collecting even when the key budget is full.
    wait_sample(&mut t, &mut now, "small", "retained", 2);
    let telemetry = t.wait_telemetry().unwrap();
    assert_eq!(telemetry.dropped_keys(), 1000);
    assert_eq!(telemetry.evicted_samples(), (MAX_WAIT_SAMPLES + 1) as u64);
    let metrics = telemetry.quantiles();
    assert_eq!(metrics.len(), MAX_WAIT_KEYS);
    assert!(metrics.iter().all(|m| m.samples <= MAX_WAIT_SAMPLES));
    assert_eq!(
        metrics.iter().map(|m| m.samples).sum::<usize>(),
        MAX_WAIT_SAMPLES + MAX_WAIT_KEYS - 1
    );
    let kept = metrics.iter().find(|m| m.why == "retained").unwrap();
    assert_eq!(
        (kept.samples, kept.p50_ms, kept.p99_ms),
        (MAX_WAIT_SAMPLES, 1, 1)
    );
    assert!(
        !metrics
            .iter()
            .any(|m| m.why == "overflow" || m.route == "big")
    );
    assert_drained(&t);
}

#[test]
fn wait_telemetry_does_not_change_wave_order() {
    let mut off = q(3);
    let mut on = q(3).with_wait_telemetry();
    assert!(off.wait_telemetry().is_none());
    let mut emitted = 0;
    for now in 0..400u64 {
        let mut r = req(
            &format!("c{}", now % 23),
            if now % 7 == 0 { "big" } else { "small" },
            if now % 11 == 0 {
                0.01
            } else {
                0.5 + (now % 4) as f64 / 10.0
            },
            now % 3,
        );
        r.why = format!("reason-{now}");
        assert_eq!(off.submit(now, r.clone()), on.submit(now, r));
        if now % 5 == 0 {
            let c = format!("c{}", (now + 3) % 23);
            assert_eq!(off.cancel(now, &c), on.cancel(now, &c));
        }
        assert_eq!(off.next_wake(), on.next_wake());
        let a = off.poll(now).unwrap();
        let b = on.poll(now).unwrap();
        assert_eq!(a, b); // Includes scores, waits, reasons, tickets and order.
        emitted += a.len();
        for s in a {
            if now % 2 == 0 {
                assert_eq!(off.complete(now, s.ticket), on.complete(now, s.ticket));
                assert_eq!(off.complete(now, s.ticket), on.complete(now, s.ticket));
            }
        }
        assert_eq!(off.stats(), on.stats());
        assert_eq!(
            off.poll(now.saturating_sub(1)),
            on.poll(now.saturating_sub(1))
        );
    }
    assert!(emitted > 3);
    for i in 0..23 {
        let c = format!("c{i}");
        assert_eq!(off.cancel(400, &c), on.cancel(400, &c));
    }
    assert_drained(&on);
    assert_eq!(off.stats(), on.stats());
    let telemetry = on.wait_telemetry().unwrap();
    let retained: usize = telemetry.quantiles().iter().map(|m| m.samples).sum();
    assert_eq!(
        retained as u64 + telemetry.dropped_keys() + telemetry.evicted_samples(),
        emitted as u64
    );
    // Enabling on an already-used queue starts a new window without replay.
    let reset = on.with_wait_telemetry();
    assert!(reset.wait_telemetry().unwrap().quantiles().is_empty());
    assert_eq!(reset.stats(), off.stats());
}
