use coglet_memory::*;

fn coverage(t: &TemporalTimeline) -> Vec<TemporalEvent> {
    t.l2()
        .iter()
        .chain(t.l1())
        .flat_map(|s| t.events_for(&s.id).unwrap())
        .chain(t.l0().iter().cloned())
        .collect()
}

#[test]
fn generated_32000_events_roundtrip_and_continue() {
    let mut t = TemporalTimeline::default();
    for i in 0..32000 {
        t.append(i, &format!("event {i}")).unwrap();
    }
    assert!(t.l2().iter().any(|s| s.depth > 256));
    let json = t.to_json().unwrap();
    let mut back = TemporalTimeline::from_json(&json).unwrap();
    assert_eq!(back.to_json().unwrap(), json);
    let events = coverage(&back);
    assert_eq!(events, back.query_events(None, None));
    assert_eq!(events.len(), 32000);
    for (i, e) in events.iter().enumerate() {
        assert_eq!(e.seq, i as u64 + 1);
        assert_eq!(e.text, format!("event {i}"));
    }
    assert_eq!(back.events_for("e1").unwrap()[0], events[0]);
    assert_eq!(back.events_for("e32000").unwrap()[0], events[31999]);

    // Continue both the original and restored Rust timelines after a deep snapshot.
    for i in 32000..32100 {
        t.append(i, &format!("event {i}")).unwrap();
        back.append(i, &format!("event {i}")).unwrap();
    }
    assert_eq!(back.to_json().unwrap(), t.to_json().unwrap());
    assert_eq!(
        back,
        TemporalTimeline::from_json(&t.to_json().unwrap()).unwrap()
    );
    assert_eq!(coverage(&back).len(), 32100);
}

#[test]
fn cycles_duplicate_coverage_and_dangling_links_are_rejected() {
    let mut t = TemporalTimeline::default();
    for i in 0..700 {
        t.append(i, &format!("event {i}")).unwrap();
    }
    let original: serde_json::Value = serde_json::from_str(&t.to_json().unwrap()).unwrap();
    for kind in 0..4 {
        let mut o = original.clone();
        let root = o["l2"][0]["id"].clone();
        let child = o["l2"][0]["children"][0].as_str().unwrap().to_owned();
        match kind {
            0 => o["l2"][0]["children"][0] = root,
            1 => o["summary_archive"][&child]["children"][0] = root,
            2 => o["l2"][0]["children"]
                .as_array_mut()
                .unwrap()
                .push(child.into()),
            _ => o["l2"][0]["children"][0] = "missing-summary".into(),
        }
        assert!(
            TemporalTimeline::from_json(&o.to_string()).is_err(),
            "mutation {kind}"
        );
    }
}
