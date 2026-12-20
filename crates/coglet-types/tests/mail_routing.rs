use coglet_types::{
    Event, MAX_DEPTH, ProfileMap, Value,
    mail_routing::{
        ErlangMailTable, ErlangSendTemplate, MAX_NEST_DEPTH, RouteTarget, RoutingPatch,
        RoutingUpdate, apply_unified_diff, is_nondivertible_kind, is_reserved_nondivertible_domain,
        unified_diff,
    },
};
use std::collections::BTreeMap;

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

const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn erlang_receive_and_send_destructure_structure_and_enforce_deserialize_bounds() {
    let worker_a = "worker!1";
    let src = format!(
        r#"
        receive
            {{http, req, #{{"Content-Type" := V: str, "a := _, b" := Second: str, "\b\u0000" := Third: int}}}} -> worker("w\"!\b\u0000") ! Msg;
            {{metrics, Metric: str, #{{sample := Sample: i64, neg := -7, ok := true}}}} -> worker("{worker_a}") ! Msg;
            Msg -> self
        end.
        "#
    );
    let table = ErlangMailTable::parse(&src).unwrap();
    assert_eq!(
        ErlangMailTable::parse(&table.to_canonical_erlang()).unwrap(),
        table
    );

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
    assert_eq!(*target, RouteTarget::Worker(worker_a.into()));

    let send_tpl = ErlangSendTemplate::parse(
        r#"stdout ! {metrics, rollup, #{metric => Metric, total => Sample, note => "alert! ok!"} }."#,
    )
    .unwrap();
    let (out_kind, out_map) = send_tpl.structure(&bindings).unwrap();
    assert_eq!(out_kind, "metrics.rollup");
    assert_eq!(out_map.get("note"), Some(&Value::Text("alert! ok!".into())));

    // Reject invalid `!` LHS, invalid capability-name shapes, and invalid deserialized send templates.
    assert!(ErlangSendTemplate::parse("} { @#$ ! {metrics, rollup}").is_err());
    assert!(
        ErlangSendTemplate::parse("{metrics}")
            .unwrap()
            .structure(&bindings)
            .is_err()
    );
    assert!(serde_json::from_str::<ErlangSendTemplate>(r#"{"segments":[],"payload":{}}"#).is_err());

    // Reject malformed syntax & deserialized canonical round-trip breakers.
    for bad in [
        "Msg -> self....",
        "{a, , b} -> self",
        "{a, #{k := 1, , v := 2}} -> self",
        r#"{"a.b"} -> self"#,
        "{a, (b} -> self",
    ] {
        assert!(
            ErlangMailTable::parse(bad).is_err(),
            "should reject {bad:?}"
        );
    }
    let bad_bool_atom = r#"{"clauses":[{"pattern":{"op":"tuple","segments":[{"op":"atom","value":"true"}],"tail_wildcard":false,"payload":{}},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(bad_bool_atom).is_err());
    let bad_pos_int = r#"{"clauses":[{"pattern":{"op":"tuple","segments":[{"op":"int","value":42}],"tail_wildcard":false,"payload":{}},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(bad_pos_int).is_err());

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
        assert!(is_nondivertible_kind(&format!("{domain}.item")));
    }
}

#[test]
fn rejects_deeply_nested_maps_and_off_by_one_event_depth_overflow() {
    let deep_pat = format!(
        "{{a, {}1{}}} -> self",
        "#{a:=".repeat(10_000),
        "}".repeat(10_000)
    );
    assert!(ErlangMailTable::parse(&deep_pat).is_err());

    let deep_send = format!(
        "{{a, b, {}1{}}}",
        "#{a=>".repeat(MAX_NEST_DEPTH + 3),
        "}".repeat(MAX_NEST_DEPTH + 3)
    );
    assert!(ErlangSendTemplate::parse(&deep_send).is_err());

    // A (MAX_DEPTH - 1)-deep value inside `payload` reaches depth MAX_DEPTH + 1 inside `Event`/`Action`
    // and must fail right inside `ErlangSendTemplate::structure`!
    let mut v = Value::Integer(1.into());
    for _ in 0..(MAX_DEPTH - 1) {
        v = Value::Array(vec![v]);
    }
    let mut b = BTreeMap::new();
    b.insert("Deep63".to_owned(), v);
    let tpl = ErlangSendTemplate::parse("{metrics, rollup, #{k => Deep63}}").unwrap();
    assert!(tpl.structure(&b).is_err());
}

#[test]
fn unified_diff_handles_empty_u0_rejects_bad_headers_multifile_and_conflicting_args() {
    // Empty-to-empty diff round-trips cleanly.
    let empty_d = unified_diff("", "");
    assert_eq!(apply_unified_diff("", &empty_d).unwrap(), "");

    let t1 = ErlangMailTable::default_self();
    let git_u0_diff = "\
diff --git a/hub/routing b/hub/routing
index 1111111..2222222 100644
--- a/hub/routing
+++ b/hub/routing
@@ -1,0 +2,1 @@
+    {metrics, M: str} -> self;
\\ No newline at end of file
";
    let patched_src = apply_unified_diff(&t1.to_canonical_erlang(), git_u0_diff).unwrap();
    let t2 = ErlangMailTable::parse(&patched_src).unwrap();
    assert_eq!(t2.clauses().len(), 2);

    // Missing closing `@@`, wrong `new_start`, hunk line-count overflow, or multi-file diff fails closed.
    assert!(
        apply_unified_diff(
            &t1.to_canonical_erlang(),
            "@@ -1,0 +2,1\n+    Msg -> self;\n"
        )
        .is_err()
    );
    assert!(
        apply_unified_diff(
            &t1.to_canonical_erlang(),
            "@@ -1,0 +9,1 @@\n+    Msg -> self;\n"
        )
        .is_err()
    );
    assert!(
        apply_unified_diff(
            &t1.to_canonical_erlang(),
            "@@ -2,1 +2,1 @@\n+    {metrics, a} -> self;\n+    {metrics, b} -> self;\n-    Msg -> self\n"
        )
        .is_err()
    );
    assert!(
        apply_unified_diff(
            &t1.to_canonical_erlang(),
            "@@ -2,1 +2,3 @@\n     Msg -> self\n end\n+    Msg -> self\n"
        )
        .is_err()
    );
    let multifile = format!(
        "{git_u0_diff}diff --git a/other b/other\n--- a/other\n+++ b/other\n@@ -1,0 +2,1 @@\n+    Msg -> self;\n"
    );
    assert!(apply_unified_diff(&t1.to_canonical_erlang(), &multifile).is_err());

    // Pathological high-line-count strings stay linear in memory and round-trip cleanly via fallback hunk!
    assert!(!unified_diff(&"a\n".repeat(32_000), &"b\n".repeat(32_000)).is_empty());
    let tall_old = "a\n".repeat(10_000);
    let tall_new = "b\n".repeat(10_000);
    let tall_diff = unified_diff(&tall_old, &tall_new);
    assert_eq!(apply_unified_diff(&tall_old, &tall_diff).unwrap(), tall_new);

    // `#[serde(deny_unknown_fields)]` rejects unknown fields on closed routing records.
    assert!(
        serde_json::from_str::<ErlangMailTable>(
            r#"{"clauses":[{"pattern":{"op":"any","bind":null},"target":{"kind":"self_supervisor"}}],"extra":1}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<ErlangSendTemplate>(
            r#"{"segments":[{"Atom":"metrics"},{"Atom":"cpu"}],"payload":{},"extra":1}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<RoutingUpdate>(&format!(
            r#"{{"base_revision":"{}","patch":{{"mode":"replace","source":"Msg -> self"}},"extra":1}}"#,
            REVISION.to_owned()
        ))
        .is_err()
    );

    // `update_from_action_args` rejects extra keys or contradictory `source` + `diff`.
    let mut bad_args = ProfileMap::new();
    bad_args.insert("base_revision".into(), Value::Text(REVISION.to_owned()));
    bad_args.insert("source".into(), Value::Text("Msg -> self".into()));
    bad_args.insert("diff".into(), Value::Text(git_u0_diff.into()));
    assert!(ErlangMailTable::update_from_action_args(&bad_args).is_err());

    let mut extra_args = ErlangMailTable::update_to_action_args(&RoutingUpdate {
        base_revision: REVISION.to_owned(),
        patch: RoutingPatch::Replace {
            source: "Msg -> self".into(),
        },
    });
    extra_args.insert("unexpected".into(), Value::Bool(true));
    assert!(ErlangMailTable::update_from_action_args(&extra_args).is_err());
}
#[test]
fn canonical_bytes_and_caller_owned_revision_updates() {
    let table = ErlangMailTable::parse("% comment\n receive Msg -> self end.").unwrap();
    assert_eq!(table.canonical_bytes(), b"receive\n    Msg -> self\nend\n");
    assert_eq!(
        table.canonical_bytes(),
        ErlangMailTable::default_self().canonical_bytes()
    );
    let next =
        ErlangMailTable::parse("{metrics, N: u64} -> worker(\"metrics\"); Msg -> self").unwrap();
    assert_ne!(table.canonical_bytes(), next.canonical_bytes());
    for patch in [
        RoutingPatch::Replace {
            source: next.to_canonical_erlang(),
        },
        RoutingPatch::UnifiedDiff {
            diff: table.unified_diff_to(&next),
        },
    ] {
        let update = RoutingUpdate {
            base_revision: REVISION.into(),
            patch,
        };
        let args = ErlangMailTable::update_to_action_args(&update);
        assert_eq!(
            ErlangMailTable::update_from_action_args(&args).unwrap(),
            update
        );
        assert_eq!(table.apply_update(&update, REVISION).unwrap(), next);
        assert!(table.apply_update(&update, &"b".repeat(64)).is_err());
        assert!(table.apply_update(&update, "not-a-revision").is_err());
        let mut invalid = update.clone();
        invalid.base_revision = "A".repeat(64);
        assert!(table.apply_update(&invalid, REVISION).is_err());
    }
}

#[test]
fn routing_guards_repeated_variables_and_limits() {
    let table = ErlangMailTable::parse(
        "{metrics, X: u64, #{sample := X: u64}} -> worker(\"w\"); {metrics, *} -> self",
    )
    .unwrap();
    assert_eq!(
        table
            .route_event(&ev("metrics.42", &[("sample", Value::Integer(42.into()))]))
            .unwrap()
            .0,
        &RouteTarget::Worker("w".into())
    );
    assert_eq!(
        table
            .route_event(&ev("metrics.42", &[("sample", Value::Integer(43.into()))]))
            .unwrap()
            .0,
        &RouteTarget::SelfSupervisor
    );
    assert!(ErlangMailTable::parse(&"Msg -> self;".repeat(65)).is_err());
    assert!(ErlangMailTable::parse(&format!("{{{}}} -> self", vec!["a"; 17].join(","))).is_err());
    assert!(ErlangMailTable::parse(&" ".repeat(64 * 1024 + 1)).is_err());
    assert!(ErlangMailTable::parse("{metrics, #{a := 1, a := 2}} -> self").is_err());
    assert!(ErlangSendTemplate::parse("{metrics, sample, #{a => 1, a => 2}}").is_err());
}
#[test]
fn canonical_size_depth_and_nested_closed_records() {
    use coglet_types::mail_routing::{HeadPattern, MAX_ROUTING_SOURCE_BYTES, MailClause, TermPat};
    // Canonical indentation/spacing can make a bounded source too large.
    let clauses = (0..64)
        .map(|_| format!("{{a, #{{x := \"{}\"}}}} -> self", "x".repeat(995)))
        .collect::<Vec<_>>()
        .join(";");
    assert!(clauses.len() < MAX_ROUTING_SOURCE_BYTES);
    assert!(ErlangMailTable::parse(&clauses).is_err());
    let nested = |maps: usize| {
        let mut pat = TermPat::Uint { value: 1 };
        for _ in 0..maps {
            pat = TermPat::Map {
                entries: BTreeMap::from([("k".into(), pat)]),
            };
        }
        MailClause {
            pattern: HeadPattern::Tuple {
                segments: vec![TermPat::Atom {
                    value: "metrics".into(),
                }],
                tail_wildcard: false,
                payload: BTreeMap::from([("k".into(), pat)]),
            },
            target: RouteTarget::SelfSupervisor,
        }
    };
    let table = ErlangMailTable::new(vec![nested(MAX_NEST_DEPTH - 2)]).unwrap();
    assert_eq!(
        ErlangMailTable::parse(&table.to_canonical_erlang()).unwrap(),
        table
    );
    assert!(ErlangMailTable::new(vec![nested(MAX_NEST_DEPTH - 1)]).is_err());
    let raw = serde_json::to_value(&table).unwrap();
    for pointer in [
        "/clauses/0/pattern",
        "/clauses/0/pattern/segments/0",
        "/clauses/0/target",
    ] {
        let mut bad = raw.clone();
        bad.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unexpected".into(), serde_json::json!(1));
        assert!(
            serde_json::from_value::<ErlangMailTable>(bad).is_err(),
            "{pointer}"
        );
    }
    let ignore = r#"{"clauses":[{"pattern":{"op":"tuple","segments":[{"op":"ignore","unexpected":1}]},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(ignore).is_err());
    let any = r#"{"clauses":[{"pattern":{"op":"any","bind":null,"unexpected":1},"target":{"kind":"self_supervisor"}}]}"#;
    assert!(serde_json::from_str::<ErlangMailTable>(any).is_err());
}
