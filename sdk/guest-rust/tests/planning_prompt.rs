use coglet_guest_rust::planning_prompt::*;
use serde_json::{Value, json};

fn stable(schema: &Value) -> StablePrompt<'_> {
    StablePrompt {
        identity: "helper",
        instructions: "Choose legally.",
        kit: &["wait", "inspect"],
        reply_schema: schema,
    }
}
fn tail(value: &Value) -> PromptTail<'_> {
    PromptTail {
        observations: value,
        events: value,
        goals: value,
        program: value,
    }
}
fn build(p: StablePrompt<'_>, v: &Value) -> PlanningPrompt {
    p.build(tail(v), Limits::default()).unwrap()
}

#[test]
fn stable_prefix_across_all_changing_tail_sections() {
    let schema = json!({"type": "object"});
    let p = stable(&schema);
    let empty = Value::Null;
    let before = build(p, &empty);
    for section in 0..4 {
        let change = json!({"tick": section, "timestamp": "volatile", "id": "volatile"});
        let mut t = tail(&empty);
        match section {
            0 => t.observations = &change,
            1 => t.events = &change,
            2 => t.goals = &change,
            _ => t.program = &change,
        }
        let after = p.build(t, Limits::default()).unwrap();
        assert_eq!(before.system.as_bytes(), after.system.as_bytes());
        assert_ne!(before.user, after.user);
        assert!(!after.system.contains("volatile"));
    }
}

#[test]
fn fixed_fields_empty_sections_and_canonical_kit() {
    let null = Value::Null;
    let p = StablePrompt {
        identity: "",
        instructions: "",
        kit: &[],
        reply_schema: &null,
    };
    let result = build(p, &null);
    assert_eq!(
        result.system,
        r#"{"identity":"","instructions":"","kit":[],"reply_schema":null}"#
    );
    assert_eq!(
        result.user,
        r#"{"observations":null,"events":null,"goals":null,"program":null}"#
    );
    let a = build(stable(&null), &null);
    let b = build(
        StablePrompt {
            kit: &["inspect", "wait"],
            ..stable(&null)
        },
        &null,
    );
    assert_eq!(a, b);
    assert!(a.system.contains(r#""kit":["inspect","wait"]"#));
}

#[test]
fn changed_stable_inputs_change_only_system() {
    let schema = json!({"type": "object"});
    let other_schema = json!({"type": "array"});
    let p = stable(&schema);
    let v = json!("tail");
    let before = build(p, &v);
    for changed in [
        StablePrompt {
            identity: "other",
            ..p
        },
        StablePrompt {
            instructions: "other",
            ..p
        },
        StablePrompt {
            kit: &["wait"],
            ..p
        },
        StablePrompt {
            reply_schema: &other_schema,
            ..p
        },
    ] {
        let after = build(changed, &v);
        assert_ne!(before.system, after.system);
        assert_eq!(before.user, after.user);
    }
}

#[test]
fn recursive_objects_sort_arrays_and_unicode_remain_exact() {
    let a: Value = serde_json::from_str(r#"{"é":{"z":1,"a":2},"a":[2,1],"😀":"é"}"#).unwrap();
    let b: Value = serde_json::from_str(r#"{"😀":"é","a":[2,1],"é":{"a":2,"z":1}}"#).unwrap();
    assert_eq!(build(stable(&a), &a), build(stable(&b), &b));
    let output = build(stable(&a), &a);
    assert!(
        output
            .system
            .contains(r#"{"a":[2,1],"é":{"a":2,"z":1},"😀":"é"}"#)
    );
    assert_ne!(
        build(stable(&json!("é")), &a).system,
        build(stable(&json!("é")), &a).system
    );
    let roundtrip: Value = serde_json::from_str(&output.user).unwrap();
    assert_eq!(roundtrip["program"], a);
}

#[test]
fn input_bytes_count_utf8_not_characters_and_accept_exact_boundary() {
    let null = Value::Null;
    let p = StablePrompt {
        identity: "é😀",
        instructions: "",
        kit: &[],
        reply_schema: &null,
    };
    // Six identity bytes plus five null bytes.
    let limits = Limits {
        max_input_bytes: 11,
        ..Limits::default()
    };
    assert!(p.build(tail(&null), limits).is_ok());
    assert_eq!(
        p.build(
            tail(&null),
            Limits {
                max_input_bytes: 10,
                ..limits
            }
        ),
        Err(Refusal::InputTooLarge)
    );
    let keyed = json!({"😀": "é"});
    // Five independent copies: object key+value = six bytes each.
    let p = StablePrompt {
        identity: "",
        reply_schema: &keyed,
        ..p
    };
    assert!(
        p.build(
            tail(&keyed),
            Limits {
                max_input_bytes: 30,
                ..limits
            }
        )
        .is_ok()
    );
    assert_eq!(
        p.build(
            tail(&keyed),
            Limits {
                max_input_bytes: 29,
                ..limits
            }
        ),
        Err(Refusal::InputTooLarge)
    );
}

#[test]
fn output_bound_counts_escaping_framing_and_both_messages() {
    let schema = json!({"key": "\u{0}\n\"\\😀"});
    let p = stable(&schema);
    let expected = build(p, &schema);
    let size = expected.system.len() + expected.user.len();
    assert_eq!(
        p.build(
            tail(&schema),
            Limits {
                max_output_bytes: size,
                ..Limits::default()
            }
        )
        .unwrap(),
        expected
    );
    for limit in [1, expected.system.len(), size - 1] {
        assert_eq!(
            p.build(
                tail(&schema),
                Limits {
                    max_output_bytes: limit,
                    ..Limits::default()
                }
            ),
            Err(Refusal::OutputTooLarge)
        );
    }
}

#[test]
fn malformed_verbs_duplicates_and_unsupported_numbers_refuse() {
    let null = Value::Null;
    for verb in ["", " has-space", "9start", "line\nbreak", "é", "a/b"] {
        assert_eq!(
            StablePrompt {
                kit: &[verb],
                ..stable(&null)
            }
            .build(tail(&null), Limits::default()),
            Err(Refusal::InvalidVerb)
        );
    }
    assert_eq!(
        StablePrompt {
            kit: &["wait", "inspect", "wait"],
            ..stable(&null)
        }
        .build(tail(&null), Limits::default()),
        Err(Refusal::DuplicateVerb)
    );
    for n in [json!(1.5), json!(1.0), json!(u64::MAX)] {
        assert_eq!(
            stable(&n).build(tail(&null), Limits::default()),
            Err(Refusal::UnsupportedNumber)
        );
        for i in 0..4 {
            let mut t = tail(&null);
            match i {
                0 => t.observations = &n,
                1 => t.events = &n,
                2 => t.goals = &n,
                _ => t.program = &n,
            }
            assert_eq!(
                stable(&null).build(t, Limits::default()),
                Err(Refusal::UnsupportedNumber)
            );
        }
    }
    for n in [json!(i64::MIN), json!(i64::MAX)] {
        assert!(stable(&n).build(tail(&n), Limits::default()).is_ok());
    }
    // Rust str/Value cannot represent malformed UTF-8, cyclic JSON or NaN.
    assert!(serde_json::from_slice::<Value>(b"\"\xff\"").is_err());
    assert!(serde_json::from_str::<Value>("NaN").is_err());
}

#[test]
fn depth_nodes_and_kit_limits_are_inclusive() {
    let null = Value::Null;
    let p = StablePrompt {
        identity: "",
        instructions: "",
        kit: &[],
        reply_schema: &null,
    };
    assert!(
        p.build(
            tail(&null),
            Limits {
                max_nodes: 7,
                max_depth: 1,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    assert_eq!(
        p.build(
            tail(&null),
            Limits {
                max_nodes: 6,
                ..Limits::default()
            }
        ),
        Err(Refusal::TooManyNodes)
    );
    let nested = json!([null]);
    assert_eq!(
        p.build(
            tail(&nested),
            Limits {
                max_depth: 1,
                ..Limits::default()
            }
        ),
        Err(Refusal::TooDeep)
    );
    assert!(
        p.build(
            tail(&nested),
            Limits {
                max_depth: 2,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    let mut deep = Value::Null;
    for _ in 0..64 {
        deep = json!([deep]);
    }
    assert_eq!(
        p.build(tail(&deep), Limits::default()),
        Err(Refusal::TooDeep)
    );
    assert_eq!(
        stable(&null).build(
            tail(&null),
            Limits {
                max_kit_verbs: 1,
                ..Limits::default()
            }
        ),
        Err(Refusal::TooManyVerbs)
    );
    assert!(
        stable(&null)
            .build(
                tail(&null),
                Limits {
                    max_kit_verbs: 2,
                    ..Limits::default()
                }
            )
            .is_ok()
    );
}

#[test]
fn invalid_limits_cannot_disable_hard_caps_or_overflow() {
    let null = Value::Null;
    let d = Limits::default();
    for limits in [
        Limits {
            max_input_bytes: 0,
            ..d
        },
        Limits {
            max_output_bytes: 0,
            ..d
        },
        Limits { max_nodes: 0, ..d },
        Limits { max_depth: 0, ..d },
        Limits {
            max_kit_verbs: 0,
            ..d
        },
        Limits {
            max_input_bytes: usize::MAX,
            ..d
        },
        Limits {
            max_output_bytes: usize::MAX,
            ..d
        },
        Limits {
            max_nodes: usize::MAX,
            ..d
        },
        Limits {
            max_depth: usize::MAX,
            ..d
        },
        Limits {
            max_kit_verbs: usize::MAX,
            ..d
        },
    ] {
        assert_eq!(
            stable(&null).build(tail(&null), limits),
            Err(Refusal::InvalidLimits)
        );
    }
}

#[test]
fn failure_does_not_mutate_inputs_or_prior_output_and_retry_is_identical() {
    let schema = json!({"type": "object"});
    let v = json!({"events": ["a", "b"], "program": "unchanged"});
    let schema_copy = schema.clone();
    let v_copy = v.clone();
    let kit = vec!["wait", "inspect"];
    let kit_copy = kit.clone();
    let p = StablePrompt {
        kit: &kit,
        ..stable(&schema)
    };
    let before = build(p, &v);
    let saved = before.clone();
    for limits in [
        Limits {
            max_output_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_input_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_nodes: 1,
            ..Limits::default()
        },
    ] {
        assert!(p.build(tail(&v), limits).is_err());
        assert_eq!(before, saved);
        assert_eq!(schema, schema_copy);
        assert_eq!(v, v_copy);
        assert_eq!(kit, kit_copy);
        assert_eq!(build(p, &v), before);
    }
}
