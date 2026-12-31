use super::*;

#[test]
fn oversized_report_and_config_are_ignored_and_busy_does_not_consume_number() {
    let mut d = Disk::new();
    let mut r = request(1);
    r["padding"] = json!("x".repeat(4096));
    d.hears(FACE, "cogent.ask", r);
    assert!(d.actions.is_empty());
    d.files
        .insert("/code/settings.json".into(), vec![b' '; 16 * 1024 + 1]);
    d.hears(FACE, "cogent.ask", request(1));
    assert!(d.actions.is_empty());
    d.put("/code/settings.json", config());
    d.hears(FACE, "cogent.ask", request(1));
    let (id, _, _) = d.sent();
    d.hears(FACE, "cogent.ask", request(2));
    assert_eq!(d.sent().2["audit_summary"]["status"], "busy");
    // Unrelated outcomes cannot clear or claim successful delivery.
    d.settle("unrelated", "succeeded");
    assert!(d.actions.is_empty());
    d.settle(&id, "unrecognized");
    assert_eq!(d.sent().2["audit_summary"]["status"], "unknown");
    d.hears(FACE, "cogent.ask", request(2));
    assert_eq!(d.sent().2["seq"], 2);
}

#[test]
fn state_corruption_or_exhaustion_never_resets_sequence() {
    for saved in [
        "bad".into(),
        json!({"seq":u64::MAX,"pending":null,"requests":{}}).to_string(),
    ] {
        let mut d = Disk::new();
        d.files.insert(STATE.into(), saved.into_bytes());
        let step = 1;
        let event: Event = serde_json::from_value(json!({"source":format!("surface:{}", "2".repeat(64)),
            "kind":"router.message","seq":step,"logical_time":step,"payload":{},"correlation_id":"3".repeat(32)})).unwrap();
        let manifest = json!({"id":format!("coglet:{}", "1".repeat(64))});
        assert!(
            heard(
                &mut Context::new(&mut d, step, step, 7),
                &manifest,
                FACE,
                "cogent.ask",
                &request(1).to_string(),
                &event
            )
            .is_err()
        );
        assert!(d.actions.is_empty());
    }
}
