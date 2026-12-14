use coglet_types::{
    Event, ProfileMap, Value,
    mail_routing::{
        ErlangMailTable, RouteTarget, is_nondivertible_kind, is_reserved_nondivertible_domain,
    },
};

fn ev(kind: &str, entries: &[(&str, Value)]) -> Event {
    let mut payload = ProfileMap::new();
    for (k, v) in entries {
        payload.insert((*k).to_owned(), v.clone());
    }
    Event {
        source: format!("surface:{}", "1".repeat(64)),
        kind: kind.to_owned(),
        seq: 1,
        logical_time: 10,
        payload,
        correlation_id: "a".repeat(32),
    }
}

#[test]
fn erlang_receive_destructures_roundtrips_and_enforces_strict_deserialize_invariants() {
    let src = r#"
        receive
            {http, req, #{"Content-Type" := V: str, "a := _, b" := Second: str, "\b\u0000" := Third: int}} -> worker("w\"!\b\u0000") ! Msg;
            {metrics, Metric: str, #{sample := Sample: i64, neg := -7, ok := true}} -> worker("worker!1");
            Msg -> self
        end.
    "#;
    let table = ErlangMailTable::parse(src).unwrap();
    let canonical = table.to_canonical_erlang();
    assert_eq!(ErlangMailTable::parse(&canonical).unwrap(), table);

    let (target, bindings) = table
        .route_event(&ev(
            "metrics.latency",
            &[
                ("sample", Value::Integer(42.into())),
                ("neg", Value::Integer((-7).into())),
                ("ok", Value::Bool(true)),
            ],
        ))
        .unwrap();
    assert_eq!(*target, RouteTarget::Worker("worker!1".into()));
    assert_eq!(bindings.get("Metric"), Some(&Value::Text("latency".into())));

    // Reject malformed syntax & laxity edge cases:
    for bad in [
        "Msg -> self....",
        "{a, , b} -> self",
        "{a, #{k := 1, , v := 2}} -> self",
        r#"{"a.b"} -> self"#,
        r#"{"a/b"} -> self"#,
        "{a, (b} -> self",
    ] {
        assert!(
            ErlangMailTable::parse(bad).is_err(),
            "should reject {bad:?}"
        );
    }

    // Reject deserialized `Atom("true")` and non-negative `Int(42)` that would violate canonical round-trip!
    let bad_bool_atom = r#"{"clauses":[{"pattern":{"op":"tuple","segments":[{"op":"atom","value":"true"}],"tail_wildcard":false,"payload":{}},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(bad_bool_atom).is_err());
    let bad_pos_int = r#"{"clauses":[{"pattern":{"op":"tuple","segments":[{"op":"int","value":42}],"tail_wildcard":false,"payload":{}},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(bad_pos_int).is_err());

    // Reserved private-store and control domains are blocked consistently.
    for domain in [
        "speech",
        "runtime",
        "action",
        "mail",
        "health",
        "location",
        "person",
        "media",
        "people",
        "messaging",
    ] {
        assert!(is_reserved_nondivertible_domain(domain));
        assert!(is_nondivertible_kind(&format!("{domain}.event")));
    }
    assert!(!is_reserved_nondivertible_domain("metrics"));
    assert!(!is_nondivertible_kind("metrics.latency"));
}
