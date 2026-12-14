use coglet_types::{
    Event, MAX_DEPTH, ProfileMap, Value,
    mail_routing::{
        ErlangMailTable, ErlangSendTemplate, MAX_NEST_DEPTH, RouteTarget, RoutingPatch,
        RoutingUpdate, apply_unified_diff, is_nondivertible_kind, is_reserved_nondivertible_domain,
        sha256_hex, unified_diff,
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

#[test]
fn sha256_matches_nist_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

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
            t1.revision_sha256()
        ))
        .is_err()
    );

    // `update_from_action_args` rejects extra keys or contradictory `source` + `diff`.
    let mut bad_args = ProfileMap::new();
    bad_args.insert("base_revision".into(), Value::Text(t1.revision_sha256()));
    bad_args.insert("source".into(), Value::Text("Msg -> self".into()));
    bad_args.insert("diff".into(), Value::Text(git_u0_diff.into()));
    assert!(ErlangMailTable::update_from_action_args(&bad_args).is_err());

    let mut extra_args = ErlangMailTable::update_to_action_args(&RoutingUpdate {
        base_revision: t1.revision_sha256(),
        patch: RoutingPatch::Replace {
            source: "Msg -> self".into(),
        },
    });
    extra_args.insert("unexpected".into(), Value::Bool(true));
    assert!(ErlangMailTable::update_from_action_args(&extra_args).is_err());
}
