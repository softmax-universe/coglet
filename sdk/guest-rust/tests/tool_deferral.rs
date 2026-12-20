use coglet_guest_rust::tool_deferral::*;

const REV: Revision<'static> = Revision {
    catalog: "c",
    revision: "r",
};
const TOOLS: [Tool<'static>; 3] = [
    Tool {
        id: "z",
        schema: b"{ z }",
        required: false,
    },
    Tool {
        id: "a",
        schema: b"{ a }",
        required: true,
    },
    Tool {
        id: "m",
        schema: b"{ m }",
        required: false,
    },
];
fn catalog() -> Catalog<'static> {
    Catalog {
        revision: REV,
        tools: &TOOLS,
    }
}
fn history<'a>(events: &'a [Invocation<'a>]) -> History<'a> {
    History {
        revision: REV,
        start: 10,
        end: 20,
        complete: true,
        invocations: events,
    }
}
fn run(
    h: Option<History<'_>>,
    pins: &[&str],
    limits: Limits,
) -> Result<Projection<'static>, Error> {
    project(catalog(), REV, h, pins, 20, Some(20), limits)
}

#[test]
fn complete_zero_use_is_deferred_required_and_pinned_are_preserved() {
    let p = run(Some(history(&[])), &["z"], Limits::default()).unwrap();
    assert_eq!(
        p.entries,
        vec![
            Entry {
                id: "a",
                schema: Some(b"{ a }")
            },
            Entry {
                id: "m",
                schema: None
            },
            Entry {
                id: "z",
                schema: Some(b"{ z }")
            },
        ]
    );
    assert_eq!(
        (
            p.full_payload_bytes,
            p.projected_payload_bytes,
            p.omitted_schema_bytes
        ),
        (20, 15, 5)
    );
    // The helper borrows verbatim bytes, not a schema parser/reserializer.
    assert_eq!(
        p.entries[0].schema.unwrap().as_ptr(),
        TOOLS[1].schema.as_ptr()
    );
}

#[test]
fn absent_and_incomplete_history_are_not_zero_use_evidence() {
    for h in [
        None,
        Some(History {
            complete: false,
            ..history(&[])
        }),
    ] {
        let p = run(h, &[], Limits::default()).unwrap();
        assert!(p.entries.iter().all(|e| e.schema.is_some()));
        assert_eq!(p.omitted_schema_bytes, 0);
        assert_eq!(
            run(
                h,
                &[],
                Limits {
                    output_bytes: 19,
                    ..Limits::default()
                }
            ),
            Err(Error::MandatoryEntriesDoNotFit)
        );
    }
}

#[test]
fn invocation_window_is_inclusive_equal_times_replay_and_stable_order() {
    let events = [
        Invocation {
            id: "1",
            tool: "z",
            logical_time: 10,
        },
        Invocation {
            id: "2",
            tool: "m",
            logical_time: 20,
        },
        Invocation {
            id: "3",
            tool: "m",
            logical_time: 20,
        },
    ];
    let p = run(Some(history(&events)), &["m", "z"], Limits::default()).unwrap();
    assert!(p.entries.iter().all(|e| e.schema.is_some()));
    let reversed = [TOOLS[2], TOOLS[1], TOOLS[0]];
    let q = project(
        Catalog {
            tools: &reversed,
            ..catalog()
        },
        REV,
        Some(history(&events)),
        &["z", "m"],
        20,
        None,
        Limits::default(),
    )
    .unwrap();
    assert_eq!(p, q);
    assert_eq!(
        p,
        run(Some(history(&events)), &["m", "z"], Limits::default()).unwrap()
    );
    assert_eq!(catalog().tools, &TOOLS); // unchanged source
}

#[test]
fn empty_catalog_and_zero_count_bounds() {
    let c = Catalog {
        revision: REV,
        tools: &[],
    };
    let limits = Limits {
        tools: 0,
        invocations: 0,
        pins: 0,
        output_bytes: 2,
        window_ticks: 0,
        ..Limits::default()
    };
    let h = History {
        start: 20,
        ..history(&[])
    };
    let p = project(c, REV, Some(h), &[], 20, None, limits).unwrap();
    assert!(p.entries.is_empty());
    assert_eq!(p.full_payload_bytes, 2);
    assert_eq!(p.projected_payload_bytes, 2);
    assert_eq!(
        project(
            c,
            REV,
            None,
            &[],
            20,
            None,
            Limits {
                output_bytes: 1,
                ..limits
            }
        ),
        Err(Error::MandatoryEntriesDoNotFit)
    );
}

#[test]
fn exact_and_one_under_bounds() {
    // Input: catalog + expected + history revisions = 6, tools = 18,
    // explicit pin = 1, event id/tool = 2: total 27.
    let events = [Invocation {
        id: "e",
        tool: "z",
        logical_time: 20,
    }];
    let l = Limits {
        tools: 3,
        pins: 1,
        invocations: 1,
        input_bytes: 27,
        schema_bytes: 5,
        output_bytes: 15,
        window_ticks: 10,
    };
    assert!(run(Some(history(&events)), &["z"], l).is_ok());
    for bad in [
        Limits { tools: 2, ..l },
        Limits { pins: 0, ..l },
        Limits {
            invocations: 0,
            ..l
        },
        Limits {
            input_bytes: 26,
            ..l
        },
        Limits {
            schema_bytes: 4,
            ..l
        },
    ] {
        assert_eq!(
            run(Some(history(&events)), &["z"], bad),
            Err(Error::LimitExceeded)
        );
    }
    assert_eq!(
        run(
            Some(history(&events)),
            &["z"],
            Limits {
                output_bytes: 14,
                ..l
            }
        ),
        Err(Error::MandatoryEntriesDoNotFit)
    );
    assert_eq!(
        run(
            Some(history(&events)),
            &["z"],
            Limits {
                window_ticks: 9,
                ..l
            }
        ),
        Err(Error::InvalidTime)
    );
    // The full baseline can exceed output budget; only emitted payload must fit.
    assert_eq!(
        run(
            Some(history(&[])),
            &[],
            Limits {
                output_bytes: 10,
                ..Limits::default()
            }
        )
        .unwrap()
        .projected_payload_bytes,
        10
    );
}

#[test]
fn ceilings_reject_even_on_empty_inputs_without_arithmetic_wrap() {
    let d = Limits::default();
    for l in [
        Limits {
            tools: usize::MAX,
            ..d
        },
        Limits {
            invocations: usize::MAX,
            ..d
        },
        Limits {
            pins: usize::MAX,
            ..d
        },
        Limits {
            input_bytes: usize::MAX,
            ..d
        },
        Limits {
            schema_bytes: usize::MAX,
            ..d
        },
        Limits {
            output_bytes: usize::MAX,
            ..d
        },
        Limits {
            window_ticks: u64::MAX,
            ..d
        },
    ] {
        assert_eq!(run(None, &[], l), Err(Error::InvalidLimits));
    }
    let h = History {
        start: u64::MAX - 1,
        end: u64::MAX,
        ..history(&[])
    };
    assert!(project(catalog(), REV, Some(h), &[], u64::MAX, Some(u64::MAX), d).is_ok());
}

#[test]
fn duplicate_and_unknown_identities_are_atomic_errors() {
    let d = Limits::default();
    let tools = [TOOLS[0], TOOLS[0]];
    assert_eq!(
        project(
            Catalog {
                tools: &tools,
                ..catalog()
            },
            REV,
            None,
            &[],
            20,
            None,
            d
        ),
        Err(Error::DuplicateTool)
    );
    assert_eq!(run(None, &["z", "z"], d), Err(Error::DuplicatePin));
    assert_eq!(run(None, &["unknown"], d), Err(Error::UnknownTool));
    for complete in [false, true] {
        for (events, error) in [
            (
                vec![Invocation {
                    id: "e",
                    tool: "unknown",
                    logical_time: 15,
                }],
                Error::UnknownTool,
            ),
            (
                vec![
                    Invocation {
                        id: "e",
                        tool: "z",
                        logical_time: 15,
                    },
                    Invocation {
                        id: "e",
                        tool: "m",
                        logical_time: 16,
                    },
                ],
                Error::DuplicateInvocation,
            ),
        ] {
            assert_eq!(
                run(
                    Some(History {
                        complete,
                        ..history(&events)
                    }),
                    &[],
                    d
                ),
                Err(error)
            );
        }
    }
    assert!(run(Some(history(&[])), &[], d).is_ok()); // a refusal has no retained state
}

#[test]
fn revision_mismatch_rejected_including_incomplete_history() {
    let other = Revision {
        revision: "r2",
        ..REV
    };
    assert_eq!(
        project(catalog(), other, None, &[], 20, None, Limits::default()),
        Err(Error::RevisionMismatch)
    );
    for complete in [false, true] {
        assert_eq!(
            run(
                Some(History {
                    revision: other,
                    complete,
                    ..history(&[])
                }),
                &[],
                Limits::default()
            ),
            Err(Error::RevisionMismatch)
        );
    }
    let other = Revision {
        catalog: "other",
        ..REV
    };
    assert_eq!(
        run(
            Some(History {
                revision: other,
                ..history(&[])
            }),
            &[],
            Limits::default()
        ),
        Err(Error::RevisionMismatch)
    );
}

#[test]
fn invalid_history_times_never_become_zero_use() {
    let d = Limits::default();
    for h in [
        History {
            start: 21,
            ..history(&[])
        },
        History {
            end: 19,
            ..history(&[])
        },
    ] {
        assert_eq!(run(Some(h), &[], d), Err(Error::InvalidTime));
    }
    for times in [vec![9], vec![21], vec![16, 15]] {
        let events: Vec<_> = times
            .iter()
            .enumerate()
            .map(|(i, t)| Invocation {
                id: if i == 0 { "e" } else { "f" },
                tool: "m",
                logical_time: *t,
            })
            .collect();
        for complete in [false, true] {
            assert_eq!(
                run(
                    Some(History {
                        complete,
                        ..history(&events)
                    }),
                    &[],
                    d
                ),
                Err(Error::InvalidTime)
            );
        }
    }
    assert_eq!(
        project(catalog(), REV, None, &[], 20, Some(21), d),
        Err(Error::InvalidTime)
    );
}

#[test]
fn malformed_values_fail_even_if_they_would_be_deferred() {
    for id in ["", "bad\nname", &"x".repeat(257)] {
        let tools = [Tool { id, ..TOOLS[0] }];
        assert_eq!(
            project(
                Catalog {
                    tools: &tools,
                    ..catalog()
                },
                REV,
                Some(history(&[])),
                &[],
                20,
                None,
                Limits::default()
            ),
            Err(Error::InvalidIdentity)
        );
    }
    let tools = [Tool {
        schema: b"",
        ..TOOLS[0]
    }];
    assert_eq!(
        project(
            Catalog {
                tools: &tools,
                ..catalog()
            },
            REV,
            Some(history(&[])),
            &[],
            20,
            None,
            Limits::default()
        ),
        Err(Error::EmptySchema)
    );
    assert_eq!(
        run(None, &[""], Limits::default()),
        Err(Error::InvalidIdentity)
    );
    let events = [Invocation {
        id: "",
        tool: "z",
        logical_time: 15,
    }];
    assert_eq!(
        run(Some(history(&events)), &[], Limits::default()),
        Err(Error::InvalidIdentity)
    );
}

#[test]
fn exact_identity_bound_and_utf8_order() {
    let name = "x".repeat(256);
    let tools = [
        Tool {
            id: &name,
            ..TOOLS[0]
        },
        Tool {
            id: "é",
            ..TOOLS[0]
        },
        Tool {
            id: "Z",
            ..TOOLS[0]
        },
    ];
    let p = project(
        Catalog {
            tools: &tools,
            ..catalog()
        },
        REV,
        Some(history(&[])),
        &[],
        20,
        None,
        Limits::default(),
    )
    .unwrap();
    assert_eq!(
        p.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        vec!["Z", name.as_str(), "é"]
    );
}
