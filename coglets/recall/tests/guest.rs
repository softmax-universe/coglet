mod support;
use coglet_memory::recall::{DAY_MS, Store};
use coglet_recall::{
    INSTALL, MAX_BATCH, MAX_JOURNAL, STATE,
    commands::{Binding, Install},
};
use serde_json::json;
use support::*;
fn reconstructed(h: &Local) -> Store {
    let s = state(h);
    let mut store = Store::new(s.install.config().unwrap()).unwrap();
    for op in &s.history {
        store.apply(op).unwrap();
    }
    assert_eq!(store.digest(), s.digest);
    store
}
fn opt_in(h: &mut Local) {
    let mut install: Install = serde_json::from_slice(&h.files[INSTALL]).unwrap();
    install.last_seen = true;
    h.files
        .insert(INSTALL.into(), serde_json::to_vec(&install).unwrap());
}
fn look(now: Option<&str>) -> serde_json::Value {
    json!({"op":"look","thing":"chest","now":now})
}
fn diff(h: &Local) -> serde_json::Value {
    serde_json::to_value(&state(h).replies).unwrap()[0]["reply"].clone()
}
#[test]
fn last_seen_change_and_disappearance_told_once_after_restart() {
    let mut h = host();
    opt_in(&mut h);
    for (n, (now, expected)) in [
        (None, json!(null)),
        (Some("full"), json!(null)),
        (Some("full"), json!(null)),
        (
            Some("empty"),
            json!({"thing":"chest","was":"full","now":"empty"}),
        ),
        (Some("empty"), json!(null)),
        (None, json!({"thing":"chest","was":"empty","now":null})),
        (None, json!(null)),
        (Some("full"), json!(null)),
        (
            Some("empty"),
            json!({"thing":"chest","was":"full","now":"empty"}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let e = append(&mut h, look(now), n as u64);
        // run constructs a fresh Context and wake reconstructs a fresh SDK Store.
        run(&mut h, std::slice::from_ref(&e)).unwrap();
        assert_eq!(diff(&h), json!({"result":"diff","diff":expected}));
        let before = h.files.clone();
        let writes = h.writes;
        run(&mut h, &[e]).unwrap();
        assert_eq!(h.files, before);
        assert_eq!(h.writes, writes);
        reconstructed(&h);
    }
}
#[test]
fn last_seen_requires_installer_opt_in_and_keeps_old_install_bytes() {
    let mut h = host();
    let install = h.files[INSTALL].clone();
    assert!(
        !serde_json::from_slice::<serde_json::Value>(&install)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("last_seen")
    );
    assert_eq!(
        serde_json::to_vec(&serde_json::from_slice::<Install>(&install).unwrap()).unwrap(),
        install
    );
    let e = append(&mut h, look(Some("full")), 0);
    assert!(run(&mut h, &[e]).is_err());
    assert!(!h.files.contains_key(STATE));
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    opt_in(&mut h);
    let e = append(&mut h, look(Some("full")), 0);
    let before = h.files.clone();
    assert!(
        run(&mut h, &[e]).is_err(),
        "install cannot be changed after first commit"
    );
    assert_eq!(h.files, before);
}
#[test]
fn last_seen_uses_only_installed_reader_and_isolates_readers() {
    const OTHER: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let mut h = host();
    opt_in(&mut h);
    let mut install: Install = serde_json::from_slice(&h.files[INSTALL]).unwrap();
    install.bindings.insert(
        OTHER.into(),
        Binding {
            writer: "other-writer".into(),
            witnesses: vec![],
            reader: "other-reader".into(),
        },
    );
    h.files
        .insert(INSTALL.into(), serde_json::to_vec(&install).unwrap());
    for (source, now, expected) in [
        (SOURCE, Some("full"), json!(null)),
        (OTHER, Some("empty"), json!(null)),
        (
            SOURCE,
            Some("empty"),
            json!({"thing":"chest","was":"full","now":"empty"}),
        ),
        (
            OTHER,
            None,
            json!({"thing":"chest","was":"empty","now":null}),
        ),
        (SOURCE, Some("empty"), json!(null)),
    ] {
        let e = append_from(&mut h, source, look(now), 0);
        run(&mut h, &[e]).unwrap();
        assert_eq!(diff(&h), json!({"result":"diff","diff":expected}));
    }
    let s = state(&h);
    assert!(
        matches!(&s.history[0], coglet_memory::recall::Op::Look {reader, ..} if reader == "synthetic-reader")
    );
    assert!(
        matches!(&s.history[1], coglet_memory::recall::Op::Look {reader, ..} if reader == "other-reader")
    );
}
#[test]
fn invalid_last_seen_batch_does_not_advance_seen_state_or_cursor() {
    for bad in [
        json!({"op":"look","thing":"chest"}),
        json!({"op":"look","thing":"","now":"empty"}),
        json!({"op":"look","thing":"chest","now":3}),
        json!({"op":"look","thing":"chest","now":"x".repeat(coglet_memory::recall::MAX_STATE_BYTES + 1)}),
        json!({"op":"look","thing":"chest","now":null,"reader":"forged"}),
        json!({"op":"look","thing":"chest","now":null,"now_ms":0}),
    ] {
        let mut h = host();
        opt_in(&mut h);
        let e = append(&mut h, look(Some("full")), 0);
        run(&mut h, &[e]).unwrap();
        let good = append(&mut h, look(Some("empty")), 1);
        let bad = append(&mut h, bad, 1);
        let before = h.files.clone();
        let writes = h.writes;
        assert!(run(&mut h, &[good.clone(), bad]).is_err());
        assert_eq!(h.files, before);
        assert_eq!(h.writes, writes);
        run(&mut h, &[good]).unwrap();
        assert_eq!(
            diff(&h)["diff"],
            json!({"thing":"chest","was":"full","now":"empty"})
        );
    }
    let mut h = host();
    opt_in(&mut h);
    let e = append_from(
        &mut h,
        "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        look(Some("full")),
        0,
    );
    assert_eq!(
        run(&mut h, &[e]),
        Err(coglet_guest_rust::HostError::PermissionDenied)
    );
    assert!(!h.files.contains_key(STATE));
}
#[test]
fn last_seen_boundaries_and_failed_write_preserve_pending_diff() {
    let mut h = host();
    opt_in(&mut h);
    let thing = "t".repeat(coglet_memory::recall::MAX_ID_BYTES);
    let now = "x".repeat(coglet_memory::recall::MAX_STATE_BYTES);
    let e = append(&mut h, json!({"op":"look","thing":thing,"now":now}), 2);
    run(&mut h, &[e]).unwrap();
    let e = append(&mut h, json!({"op":"look","thing":thing,"now":null}), 3);
    let before = h.files.clone();
    h.fail_write = true;
    assert!(run(&mut h, std::slice::from_ref(&e)).is_err());
    assert_eq!(h.files, before);
    h.fail_write = false;
    run(&mut h, &[e]).unwrap();
    assert_eq!(
        diff(&h)["diff"],
        json!({"thing":thing,"was":now,"now":null})
    );
}
#[test]
fn last_seen_journal_and_reply_remapping_refuse_on_restart() {
    for field in ["history", "replies"] {
        let mut h = host();
        opt_in(&mut h);
        for now in [Some("full"), Some("empty")] {
            let e = append(&mut h, look(now), 0);
            run(&mut h, &[e]).unwrap();
        }
        let mut s: serde_json::Value = serde_json::from_slice(&h.files[STATE]).unwrap();
        if field == "history" {
            s["history"][0]["Look"]["reader"] = json!("forged");
        } else {
            s["replies"][0]["reply"]["diff"]["was"] = json!("forged");
        }
        // Serialize through State to retain the required canonical field order.
        let s: coglet_recall::State = serde_json::from_value(s).unwrap();
        h.files
            .insert(STATE.into(), serde_json::to_vec(&s).unwrap());
        let e = append(&mut h, look(None), 0);
        let before = h.files.clone();
        assert!(run(&mut h, &[e]).is_err());
        assert_eq!(h.files, before);
    }
}
#[test]
fn remember_recall_and_forget_persist_across_fresh_instances() {
    let mut h = host();
    for (command, time) in [
        (remember("episode", false), 0),
        (recall(), 0),
        (json!({"op":"forget_faded"}), 1000 * DAY_MS),
    ] {
        let e = append(&mut h, command, time);
        run(&mut h, &[e]).unwrap();
    }
    assert!(reconstructed(&h).is_empty());
    assert_eq!(state(&h).next_index, 3);
    assert_eq!(
        serde_json::to_value(&state(&h).replies).unwrap()[0]["reply"]["dropped"],
        1
    );
}
#[test]
fn recorded_embedding_replays_with_adapter_offline() {
    let mut h = host();
    let mut q = recall();
    q["text"] = json!("");
    q["embedding"] = json!("query");
    for command in [
        remember("episode", true),
        json!({"op":"embed","key":"episode","vector":[10,0]}),
        json!({"op":"embed","key":"query","vector":[10,0]}),
        q,
    ] {
        let e = append(&mut h, command, 0);
        run(&mut h, &[e]).unwrap();
    }
    assert_eq!(reconstructed(&h).get("episode").unwrap().uses, 1);
    let before = h.files[STATE].clone();
    let e = append(&mut h, recall(), 0);
    run(&mut h, &[e]).unwrap();
    assert_ne!(before, h.files[STATE]);
}
#[test]
fn caller_cannot_forge_witness_or_writer() {
    for field in ["writer", "witnesses", "known_by", "now_ms"] {
        let mut h = host();
        let mut c = remember("episode", true);
        c[field] = json!("forged");
        let e = append(&mut h, c, 0);
        assert!(run(&mut h, &[e]).is_err());
        assert!(!h.files.contains_key(STATE));
    }
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let s = reconstructed(&h);
    let m = s.get("episode").unwrap();
    assert_eq!(m.writer, "synthetic-writer");
    assert_eq!(m.known_by.len(), 2);
    assert!(m.known_by.contains("synthetic-reader"));
}
#[test]
fn duplicate_inbox_does_not_touch_stability_twice() {
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let e = append(&mut h, recall(), DAY_MS);
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let before = h.files.clone();
    let writes = h.writes;
    run(&mut h, &[e]).unwrap();
    assert_eq!(before, h.files);
    assert_eq!(writes, h.writes);
    assert_eq!(reconstructed(&h).get("episode").unwrap().uses, 1);
}
#[test]
fn oversized_or_invalid_batch_rolls_back_cursor_history_and_reply() {
    let mut h = host();
    let e = append(&mut h, remember("episode", true), 0);
    run(&mut h, &[e]).unwrap();
    let e = append(&mut h, recall(), 0);
    let bad = append(&mut h, json!({"op":"unknown"}), 0);
    let before = h.files.clone();
    assert!(run(&mut h, &[e.clone(), bad]).is_err());
    assert_eq!(before, h.files);
    assert!(run(&mut h, &vec![e.clone(); MAX_BATCH + 1]).is_err());
    assert_eq!(before, h.files);
    h.fail_write = true;
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(before, h.files);
}
#[test]
fn journal_exhaustion_never_truncates_history() {
    let mut h = host();
    for _ in 0..MAX_JOURNAL {
        let e = append(&mut h, json!({"op":"forget_faded"}), 0);
        run(&mut h, &[e]).unwrap();
    }
    let e = append(&mut h, json!({"op":"forget_faded"}), 0);
    let before = h.files.clone();
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(before, h.files);
    assert_eq!(state(&h).history.len(), MAX_JOURNAL);
}
