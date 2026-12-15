use coglet_surface_rust::catalog::tool_deferral::*;

const PIN: Pin<'static> = Pin {
    catalog_id: "granted-tools",
    revision: "r7",
};
const SCHEMA: &[u8] = b" { \"type\": \"object\", \"description\": \"exact \\u0062ytes\" } \n";
const TOOLS: [Tool<'static>; 4] = [
    Tool {
        id: "z",
        name: "unused",
        schema_json: SCHEMA,
        eligible_for_deferral: true,
    },
    Tool {
        id: "a",
        name: "used",
        schema_json: b"{}",
        eligible_for_deferral: true,
    },
    Tool {
        id: "b",
        name: "requested",
        schema_json: SCHEMA,
        eligible_for_deferral: true,
    },
    Tool {
        id: "c",
        name: "always full",
        schema_json: b"{}",
        eligible_for_deferral: false,
    },
];
const CALLS: [Invocation<'static>; 1] = [Invocation {
    invocation_id: "call-1",
    tool_id: "a",
    logical_time: 10,
}];
fn catalog() -> GrantedCatalog<'static> {
    GrantedCatalog {
        pin: PIN,
        tools: &TOOLS,
    }
}
fn history(complete: bool) -> History<'static> {
    History {
        pin: PIN,
        window_start: 0,
        window_end: 10,
        complete,
        invocations: &CALLS,
    }
}
fn run(h: History<'_>, requested: &[&str], limits: Limits) -> Result<Projection<'static>, Error> {
    project(catalog(), PIN, h, requested, 10, Some(9), limits)
}

#[test]
fn complete_unused_history_defers_and_used_or_requested_stays_full() {
    let p = run(history(true), &["b"], Limits::default()).unwrap();
    assert_eq!(
        p.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        ["a", "b", "c", "z"]
    );
    assert!(p.entries[..3].iter().all(|e| e.schema_json.is_some()));
    assert_eq!(p.entries[3].schema_json, None);
    let parsed: serde_json::Value = serde_json::from_slice(&p.encoded).unwrap();
    assert_eq!(
        parsed["tools"][3],
        serde_json::json!({"id":"z", "name":"unused"})
    );
    let empty = History {
        invocations: &[],
        ..history(true)
    };
    let p = run(empty, &[], Limits::default()).unwrap();
    assert_eq!(
        p.entries.iter().filter(|e| e.schema_json.is_none()).count(),
        3
    );
}

#[test]
fn incomplete_history_never_implies_unused() {
    for invocations in [&CALLS[..], &[][..]] {
        let p = run(
            History {
                invocations,
                ..history(false)
            },
            &[],
            Limits::default(),
        )
        .unwrap();
        assert!(p.entries.iter().all(|e| e.schema_json.is_some()));
        assert_eq!(p.omitted_encoded_bytes(), 0);
    }
    // Even incomplete input must be validated, not ignored as a permissive shortcut.
    let unknown = [Invocation {
        tool_id: "missing",
        ..CALLS[0]
    }];
    assert_eq!(
        run(
            History {
                invocations: &unknown,
                ..history(false)
            },
            &[],
            Limits::default()
        ),
        Err(Error::UnknownId)
    );
}

#[test]
fn expansion_preserves_exact_catalog_revision_and_schema_bytes() {
    let p = expand(catalog(), PIN, &["z", "b"], Limits::default()).unwrap();
    assert_eq!(p.pin, PIN);
    assert_eq!(
        p.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        ["b", "z"]
    );
    for entry in &p.entries {
        assert_eq!(entry.schema_json, Some(SCHEMA));
    }
    assert_eq!(
        p.encoded
            .windows(SCHEMA.len())
            .filter(|w| *w == SCHEMA)
            .count(),
        2
    );
    assert_eq!(p.omitted_encoded_bytes(), 0);
    assert!(
        expand(
            catalog(),
            Pin {
                revision: "r8",
                ..PIN
            },
            &["z"],
            Limits::default()
        )
        .is_err()
    );
    assert!(
        expand(
            catalog(),
            Pin {
                catalog_id: "other",
                ..PIN
            },
            &["z"],
            Limits::default()
        )
        .is_err()
    );
}

#[test]
fn unknown_duplicate_and_revision_mismatch_refuse_atomically() {
    let before = format!("{:?}{:?}", catalog(), history(true));
    let good = run(history(true), &["b"], Limits::default()).unwrap();
    for requested in [vec!["a", "missing"], vec!["b", "b"]] {
        assert!(run(history(true), &requested, Limits::default()).is_err());
        assert!(expand(catalog(), PIN, &requested, Limits::default()).is_err());
    }
    let duplicate = [TOOLS[0], TOOLS[0]];
    assert_eq!(
        expand(
            GrantedCatalog {
                tools: &duplicate,
                ..catalog()
            },
            PIN,
            &[],
            Limits::default()
        ),
        Err(Error::DuplicateId)
    );
    let duplicate_calls = [CALLS[0], CALLS[0]];
    assert_eq!(
        run(
            History {
                invocations: &duplicate_calls,
                ..history(true)
            },
            &[],
            Limits::default()
        ),
        Err(Error::DuplicateId)
    );
    let repeated_tool = [
        CALLS[0],
        Invocation {
            invocation_id: "call-2",
            ..CALLS[0]
        },
    ];
    assert!(
        run(
            History {
                invocations: &repeated_tool,
                ..history(true)
            },
            &[],
            Limits::default()
        )
        .is_ok()
    );
    for pin in [
        Pin {
            catalog_id: "other",
            ..PIN
        },
        Pin {
            revision: "wrong",
            ..PIN
        },
    ] {
        assert_eq!(
            project(
                catalog(),
                pin,
                history(true),
                &[],
                10,
                None,
                Limits::default()
            ),
            Err(Error::PinMismatch)
        );
        assert_eq!(
            run(
                History {
                    pin,
                    ..history(true)
                },
                &[],
                Limits::default()
            ),
            Err(Error::PinMismatch)
        );
    }
    for schema_json in [b"[]".as_slice(), b"{broken".as_slice(), b"\xff".as_slice()] {
        let bad = [Tool {
            schema_json,
            ..TOOLS[0]
        }];
        assert_eq!(
            expand(
                GrantedCatalog {
                    tools: &bad,
                    ..catalog()
                },
                PIN,
                &[],
                Limits::default()
            ),
            Err(Error::InvalidSchema)
        );
    }
    assert_eq!(before, format!("{:?}{:?}", catalog(), history(true)));
    assert_eq!(good, run(history(true), &["b"], Limits::default()).unwrap());
}

#[test]
fn logical_window_and_cardinality_byte_bounds_are_enforced() {
    let l = Limits::default();
    for h in [
        History {
            window_start: 11,
            ..history(true)
        },
        History {
            window_end: 9,
            ..history(true)
        },
    ] {
        assert_eq!(run(h, &[], l), Err(Error::InvalidLogicalTime));
    }
    assert_eq!(
        project(catalog(), PIN, history(true), &[], 10, Some(11), l),
        Err(Error::InvalidLogicalTime)
    );
    for times in [[9, 8], [0, 11]] {
        let calls = [
            Invocation {
                logical_time: times[0],
                ..CALLS[0]
            },
            Invocation {
                invocation_id: "second",
                logical_time: times[1],
                ..CALLS[0]
            },
        ];
        assert_eq!(
            run(
                History {
                    invocations: &calls,
                    ..history(true)
                },
                &[],
                l
            ),
            Err(Error::InvalidLogicalTime)
        );
    }
    assert_eq!(
        run(
            history(true),
            &[],
            Limits {
                window_ticks: 9,
                ..l
            }
        ),
        Err(Error::InvalidLogicalTime)
    );
    assert!(
        run(
            history(true),
            &[],
            Limits {
                window_ticks: 10,
                ..l
            }
        )
        .is_ok()
    );
    assert!(
        run(
            history(true),
            &["a", "b"],
            Limits {
                catalog_entries: 4,
                invocations: 1,
                requested_ids: 2,
                schema_bytes: SCHEMA.len(),
                ..l
            }
        )
        .is_ok()
    );
    for limits in [
        Limits {
            catalog_entries: 3,
            ..l
        },
        Limits {
            requested_ids: 1,
            ..l
        },
        Limits {
            schema_bytes: SCHEMA.len() - 1,
            ..l
        },
        Limits {
            input_bytes: 1,
            ..l
        },
        Limits {
            output_bytes: 1,
            ..l
        },
    ] {
        assert_eq!(
            run(history(true), &["a", "b"], limits),
            Err(Error::LimitExceeded)
        );
    }
    let calls = [
        CALLS[0],
        Invocation {
            invocation_id: "second",
            ..CALLS[0]
        },
    ];
    assert_eq!(
        run(
            History {
                invocations: &calls,
                ..history(true)
            },
            &[],
            Limits {
                invocations: 1,
                ..l
            }
        ),
        Err(Error::LimitExceeded)
    );
    for limits in [
        Limits {
            input_bytes: usize::MAX,
            ..l
        },
        Limits {
            output_bytes: 0,
            ..l
        },
        Limits {
            window_ticks: u64::MAX,
            ..l
        },
    ] {
        assert_eq!(run(history(true), &[], limits), Err(Error::InvalidLimits));
    }
    let full = run(history(false), &[], l).unwrap();
    assert!(
        run(
            history(false),
            &[],
            Limits {
                output_bytes: full.encoded.len(),
                ..l
            }
        )
        .is_ok()
    );
    assert_eq!(
        run(
            history(false),
            &[],
            Limits {
                output_bytes: full.encoded.len() - 1,
                ..l
            }
        ),
        Err(Error::LimitExceeded)
    );
    // Input budget counts the UTF-8 variable fields, once per supplied occurrence.
    let pin_size = PIN.catalog_id.len() + PIN.revision.len();
    let input_size = 3 * pin_size
        + TOOLS
            .iter()
            .map(|t| t.id.len() + t.name.len() + t.schema_json.len())
            .sum::<usize>()
        + CALLS[0].invocation_id.len()
        + CALLS[0].tool_id.len();
    assert!(
        run(
            history(true),
            &[],
            Limits {
                input_bytes: input_size,
                ..l
            }
        )
        .is_ok()
    );
    assert_eq!(
        run(
            history(true),
            &[],
            Limits {
                input_bytes: input_size - 1,
                ..l
            }
        ),
        Err(Error::LimitExceeded)
    );
}

#[test]
fn two_step_prompt_assembly_defers_then_expands() {
    let first = run(history(true), &[], Limits::default()).unwrap();
    let prompt1 = [b"Tools: ".as_slice(), &first.encoded].concat();
    assert!(
        String::from_utf8(prompt1)
            .unwrap()
            .contains("\"name\":\"unused\"}")
    );
    // A model/tool-search request is data only, and cannot execute anything.
    let expanded = expand(catalog(), first.pin, &["z"], Limits::default()).unwrap();
    let prompt2 = [b"Requested tool schemas: ".as_slice(), &expanded.encoded].concat();
    assert!(prompt2.windows(SCHEMA.len()).any(|w| w == SCHEMA));
    let second = run(history(true), &["z"], Limits::default()).unwrap();
    assert_eq!(second.entries.last().unwrap().schema_json, Some(SCHEMA));
    assert_eq!(first.entries.last().unwrap().schema_json, None);
}

#[test]
fn deterministic_accounting_matches_actual_encoded_bytes() {
    let p = run(history(true), &["b"], Limits::default()).unwrap();
    let full = run(history(false), &[], Limits::default()).unwrap();
    assert_eq!(p.projected_encoded_bytes, p.encoded.len());
    assert_eq!(p.full_catalog_encoded_bytes, full.encoded.len());
    assert_eq!(
        p.omitted_encoded_bytes(),
        full.encoded.len() - p.encoded.len()
    );
    assert_eq!(
        p.omitted_encoded_bytes(),
        p.entries
            .iter()
            .map(|e| e.full_encoded_bytes - e.emitted_encoded_bytes)
            .sum::<usize>()
    );
    let mut reverse = TOOLS;
    reverse.reverse();
    assert_eq!(
        p,
        project(
            GrantedCatalog {
                tools: &reverse,
                ..catalog()
            },
            PIN,
            history(true),
            &["b"],
            10,
            Some(9),
            Limits::default()
        )
        .unwrap()
    );
    let quoted = [Tool {
        id: "é",
        name: "quote\"\\☃",
        ..TOOLS[0]
    }];
    let c = GrantedCatalog {
        tools: &quoted,
        ..catalog()
    };
    let h = History {
        invocations: &[],
        ..history(true)
    };
    let p = project(c, PIN, h, &[], 10, None, Limits::default()).unwrap();
    let f = project(
        c,
        PIN,
        History {
            complete: false,
            ..h
        },
        &[],
        10,
        None,
        Limits::default(),
    )
    .unwrap();
    assert_eq!(p.full_catalog_encoded_bytes, f.encoded.len());
    assert_eq!(p.projected_encoded_bytes, p.encoded.len());
    let value: serde_json::Value = serde_json::from_slice(&p.encoded).unwrap();
    assert_eq!(value["tools"][0]["name"], quoted[0].name);
}
