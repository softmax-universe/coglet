use coglet_surface_rust::catalog::tool_deferral as d;
use coglet_surface_rust::projected_planning::*;
use serde_json::{Value, json};

const PIN: d::Pin<'static> = d::Pin {
    catalog_id: "local",
    revision: "1",
};
const TOOLS: [d::Tool<'static>; 3] = [
    d::Tool {
        id: "z",
        name: "unused",
        schema_json: br#"{"secret_schema":"only full"}"#,
        eligible_for_deferral: true,
    },
    d::Tool {
        id: "a",
        name: "used",
        schema_json: br#"{ "z":0, "a":{} }"#,
        eligible_for_deferral: true,
    },
    d::Tool {
        id: "b",
        name: "required",
        schema_json: b"{}",
        eligible_for_deferral: false,
    },
];
fn catalog() -> d::GrantedCatalog<'static> {
    d::GrantedCatalog {
        pin: PIN,
        tools: &TOOLS,
    }
}
fn projection(complete: bool, requested: &[&str]) -> d::Projection<'static> {
    d::project(
        catalog(),
        PIN,
        d::History {
            pin: PIN,
            window_start: 0,
            window_end: 10,
            complete,
            invocations: &[d::Invocation {
                invocation_id: "i",
                tool_id: "a",
                logical_time: 10,
            }],
        },
        requested,
        10,
        None,
        d::Limits::default(),
    )
    .unwrap()
}
fn stable() -> Stable<'static> {
    Stable {
        identity: "planner",
        instructions: "do not invoke stubs",
        reply_schema_json: br#"{"type":"object"}"#,
    }
}
fn tail() -> Volatile<'static> {
    Volatile {
        observations: "seen",
        events: "event",
        goals: "goal",
        program: "code",
    }
}
fn request(p: &d::Projection<'_>) -> PlanningRequest {
    assemble(p, stable(), tail(), Limits::default()).unwrap()
}

#[test]
fn full_deferred_and_explicit_expansion() {
    let p = projection(true, &[]);
    let r = request(&p);
    let s: Value = serde_json::from_str(&r.system).unwrap();
    assert_eq!(
        s["catalog"]["tools"],
        json!([
            {"id":"a","name":"used","schema":{"a":{},"z":0}},
            {"id":"b","name":"required","schema":{}},
            {"id":"z","name":"unused"}
        ])
    );
    assert!(!r.system.contains("secret_schema"));
    assert_eq!(
        serde_json::from_str::<Value>(&request(&projection(true, &["z"])).system).unwrap()["catalog"]
            ["tools"][2]["schema"],
        json!({"secret_schema":"only full"})
    );
    let expanded = d::expand(catalog(), PIN, &["z"], d::Limits::default()).unwrap();
    assert_eq!(
        expanded.entries[0].schema_json.unwrap(),
        TOOLS[0].schema_json
    );
    assert!(d::expand(catalog(), PIN, &["unknown"], d::Limits::default()).is_err());
}

#[test]
fn no_history_and_unknown_history_retain_full_catalog() {
    let full = request(&projection(false, &[]));
    assert!(full.system.contains("secret_schema"));
    let p = d::project(
        catalog(),
        PIN,
        d::History {
            pin: PIN,
            window_start: 0,
            window_end: 0,
            complete: false,
            invocations: &[],
        },
        &[],
        0,
        None,
        d::Limits::default(),
    )
    .unwrap();
    assert_eq!(request(&p).system, full.system);
    let p = d::project(
        catalog(),
        PIN,
        d::History {
            pin: PIN,
            window_start: 0,
            window_end: 0,
            complete: true,
            invocations: &[],
        },
        &[],
        0,
        None,
        d::Limits::default(),
    )
    .unwrap();
    assert!(!request(&p).system.contains("secret_schema"));
    assert!(
        d::project(
            catalog(),
            PIN,
            d::History {
                pin: PIN,
                window_start: 0,
                window_end: 0,
                complete: false,
                invocations: &[d::Invocation {
                    invocation_id: "i",
                    tool_id: "unknown",
                    logical_time: 0
                }]
            },
            &[],
            0,
            None,
            d::Limits::default()
        )
        .is_err()
    );
}

#[test]
fn exact_gateway_shape_and_prefix_stability_replay() {
    let p = projection(true, &[]);
    let original = p.clone();
    let r = request(&p);
    assert_eq!(
        r.system,
        r#"{"identity":"planner","instructions":"do not invoke stubs","reply_schema":{"type":"object"},"catalog":{"pin":{"catalog_id":"local","revision":"1"},"tools":[{"id":"a","name":"used","schema":{"a":{},"z":0}},{"id":"b","name":"required","schema":{}},{"id":"z","name":"unused"}]}}"#
    );
    assert_eq!(
        r.user,
        r#"{"observations":"seen","events":"event","goals":"goal","program":"code"}"#
    );
    let wire = serde_json::to_value(&r).unwrap();
    assert_eq!(wire.as_object().unwrap().len(), 2);
    assert!(wire["system"].is_string() && wire["user"].is_string());
    // Existing ABI envelope carries the exact gateway input map unchanged.
    let envelope = json!({"id":"11111111111111111111111111111111",
        "correlation_id":"22222222222222222222222222222222",
        "capability":"llm.complete", "model":"local", "input":wire});
    coglet_surface_rust::catalog::validate_rule("abi:llm-request", &envelope).unwrap();
    for volatile in [
        Volatile {
            observations: "new",
            ..tail()
        },
        Volatile {
            events: "new",
            ..tail()
        },
        Volatile {
            goals: "new",
            ..tail()
        },
        Volatile {
            program: "new",
            ..tail()
        },
    ] {
        let changed = assemble(&p, stable(), volatile, Limits::default()).unwrap();
        assert_eq!(changed.system.as_bytes(), r.system.as_bytes());
        assert_ne!(changed.user, r.user);
    }
    assert_eq!(request(&p), r);
    assert_eq!(p, original);
    assert_eq!(catalog().tools, &TOOLS);
}

#[test]
fn canonical_order_exact_unicode_and_untrusted_projection_cache() {
    let mut p = projection(false, &[]);
    let expected = request(&p);
    p.entries.reverse();
    p.encoded = b"not trusted JSON".to_vec();
    p.projected_encoded_bytes = usize::MAX;
    p.full_catalog_encoded_bytes = 0;
    assert_eq!(request(&p), expected);
    p.entries[0].schema_json = Some(br#"{"a":{},"z":0}"#);
    let nfc = assemble(
        &p,
        Stable {
            identity: "é",
            ..stable()
        },
        tail(),
        Limits::default(),
    )
    .unwrap();
    let nfd = assemble(
        &p,
        Stable {
            identity: "e\u{301}",
            ..stable()
        },
        tail(),
        Limits::default(),
    )
    .unwrap();
    assert_ne!(nfc.system, nfd.system);
    assert!(nfc.system.contains('é'));
    let escaped = assemble(
        &p,
        stable(),
        Volatile {
            events: "\"\\\n🦀",
            ..tail()
        },
        Limits::default(),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&escaped.user).unwrap()["events"],
        "\"\\\n🦀"
    );
}

#[test]
fn duplicates_invalid_and_refusal_are_atomic() {
    let mut p = projection(true, &[]);
    p.entries.push(p.entries[0].clone());
    assert_eq!(
        assemble(&p, stable(), tail(), Limits::default()),
        Err(Error::DuplicateId)
    );
    p.entries.pop();
    p.entries[1].name = p.entries[0].name;
    assert_eq!(
        assemble(&p, stable(), tail(), Limits::default()),
        Err(Error::DuplicateName)
    );
    p.entries[1].name = "required";
    for bad in [b"[]".as_slice(), b"{", b"{\"x\":\"\xff\"}"] {
        p.entries[0].schema_json = Some(bad);
        assert_eq!(
            assemble(&p, stable(), tail(), Limits::default()),
            Err(Error::InvalidSchema)
        );
    }
    p.entries[0].schema_json = Some(b"{}");
    p.entries[0].id = "\n";
    assert_eq!(
        assemble(&p, stable(), tail(), Limits::default()),
        Err(Error::InvalidIdentity)
    );
}

#[test]
fn literal_raw_marker_survives_projection_expansion_and_assembly() {
    let bytes = br#"{"$serde_json::private::RawValue":"literal","properties":{"$serde_json::private::Number":{"type":"string"}}}"#;
    let tools = [d::Tool {
        id: "literal",
        name: "literal",
        schema_json: bytes,
        eligible_for_deferral: true,
    }];
    let catalog = d::GrantedCatalog {
        pin: PIN,
        tools: &tools,
    };
    let p = d::project(
        catalog,
        PIN,
        d::History {
            pin: PIN,
            window_start: 0,
            window_end: 0,
            complete: false,
            invocations: &[],
        },
        &[],
        0,
        None,
        d::Limits::default(),
    )
    .unwrap();
    let expanded = d::expand(catalog, PIN, &["literal"], d::Limits::default()).unwrap();
    assert_eq!(expanded.entries[0].schema_json, Some(bytes.as_slice()));
    assert_eq!(request(&p), request(&expanded));
    assert!(
        request(&p)
            .system
            .contains(std::str::from_utf8(bytes).unwrap())
    );
}

#[test]
fn canonical_schemas_preserve_exact_numeric_constraints() {
    let mut p = projection(false, &[]);
    p.entries[0].schema_json = Some(br#"{"maximum":0.123456789012345678901}"#);
    let stable = Stable {
        reply_schema_json: br#"{"const":18446744073709551617}"#,
        ..stable()
    };
    let r = assemble(&p, stable, tail(), Limits::default()).unwrap();
    assert!(r.system.contains(r#""const":18446744073709551617"#));
    assert!(r.system.contains(r#""maximum":0.123456789012345678901"#));
    let literal =
        br#"{"const":{"$serde_json::private::Number":"123"},"enum":[true,null,-0,1e999]}"#;
    let r = assemble(
        &p,
        Stable {
            reply_schema_json: literal,
            ..stable
        },
        tail(),
        Limits::default(),
    )
    .unwrap();
    assert!(
        r.system
            .contains(r#""const":{"$serde_json::private::Number":"123"}"#)
    );
    assert!(r.system.contains(r#""enum":[true,null,-0,1e999]"#));
}

#[test]
fn byte_count_depth_and_aggregate_output_limits() {
    let p = projection(false, &[]);
    let r = request(&p);
    let len = r.system.len() + r.user.len();
    assert_eq!(
        assemble(
            &p,
            stable(),
            tail(),
            Limits {
                output_bytes: len,
                ..Limits::default()
            }
        )
        .unwrap(),
        r
    );
    assert_eq!(
        assemble(
            &p,
            stable(),
            tail(),
            Limits {
                output_bytes: len - 1,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded)
    );
    for limits in [
        Limits {
            catalog_entries: 2,
            ..Limits::default()
        },
        Limits {
            input_bytes: 1,
            ..Limits::default()
        },
        Limits {
            schema_bytes: 1,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            assemble(&p, stable(), tail(), limits),
            Err(Error::LimitExceeded)
        );
    }
    for limits in [
        Limits {
            input_bytes: 0,
            ..Limits::default()
        },
        Limits {
            json_depth: 65,
            ..Limits::default()
        },
        Limits {
            output_bytes: usize::MAX,
            ..Limits::default()
        },
    ] {
        assert_eq!(
            assemble(&p, stable(), tail(), limits),
            Err(Error::InvalidLimits)
        );
    }
    let s = Stable {
        reply_schema_json: br#"{"a":{"b":{}}}"#,
        ..stable()
    };
    assert_eq!(
        assemble(
            &p,
            s,
            tail(),
            Limits {
                json_depth: 2,
                ..Limits::default()
            }
        ),
        Err(Error::LimitExceeded)
    );
    assert!(
        assemble(
            &p,
            s,
            tail(),
            Limits {
                json_depth: 3,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    let quoted = Stable {
        reply_schema_json: br#"{"a":"[[[{{{\""}"#,
        ..stable()
    };
    assert!(
        assemble(
            &projection(true, &[]),
            quoted,
            tail(),
            Limits {
                json_depth: 2,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    let huge = "🦀".repeat(Limits::default().input_bytes / 4 + 1);
    assert_eq!(
        assemble(
            &p,
            stable(),
            Volatile {
                observations: &huge,
                ..tail()
            },
            Limits::default()
        ),
        Err(Error::LimitExceeded)
    );
}
