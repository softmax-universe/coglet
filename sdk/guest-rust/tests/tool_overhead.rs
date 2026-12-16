use coglet_guest_rust::tool_overhead::*;

const WINDOW: Window = Window {
    start_inclusive: 10,
    end_exclusive: 20,
};
const TOOLS: [Tool<'static>; 2] = [
    Tool {
        tool_id: "z:v1",
        schema_tokens: 7,
    },
    Tool {
        tool_id: "a:v1",
        schema_tokens: 12,
    },
];
fn request(id: &str, time: u64) -> Request<'_> {
    Request {
        request_id: id,
        time,
        catalog_complete: true,
        invocations_complete: true,
        tools: &TOOLS,
        invocations: &[],
    }
}
fn report(data: &[Request<'_>]) -> Result<Report, Error> {
    ToolOverhead::report("session:1", "tokenizer:v1", data, WINDOW)
}

#[test]
fn unused_supplied_counts_are_not_provider_savings() {
    let calls = [
        Invocation {
            invocation_id: "i1",
            tool_id: "a:v1",
        },
        Invocation {
            invocation_id: "i2",
            tool_id: "a:v1",
        },
    ];
    let data = [
        request("before", 9),
        request("unused", 10),
        Request {
            invocations: &calls,
            ..request("used", 19)
        },
        request("after", 20),
    ];
    let got = report(&data).unwrap();
    assert_eq!((got.validated_requests, got.selected_requests), (4, 2));
    assert_eq!(got.scope_id, "session:1");
    assert_eq!(got.token_count_basis, "tokenizer:v1");
    assert_eq!(got.window, WINDOW);
    assert_eq!(got.accounting_basis, "caller_supplied_schema_token_counts");
    assert_eq!(got.measured_provider_savings, None);
    assert_eq!(
        got.tools,
        vec![
            ToolRow {
                tool_id: "a:v1".into(),
                schema_tokens: 12,
                counts: Totals {
                    exposures: 2,
                    invocations: 2,
                    requests_with_invocation: 1,
                    unused_exposures: 1,
                    supplied_schema_tokens: 24,
                    unused_supplied_schema_tokens: 12
                }
            },
            ToolRow {
                tool_id: "z:v1".into(),
                schema_tokens: 7,
                counts: Totals {
                    exposures: 2,
                    invocations: 0,
                    requests_with_invocation: 0,
                    unused_exposures: 2,
                    supplied_schema_tokens: 14,
                    unused_supplied_schema_tokens: 14
                }
            },
        ]
    );
    assert_eq!(
        got.totals,
        Totals {
            exposures: 4,
            invocations: 2,
            requests_with_invocation: 1,
            unused_exposures: 3,
            supplied_schema_tokens: 38,
            unused_supplied_schema_tokens: 26
        }
    );
}

#[test]
fn unknown_history_not_zero() {
    for (catalog_complete, invocations_complete) in [(false, true), (true, false), (false, false)] {
        let unknown = Request {
            catalog_complete,
            invocations_complete,
            ..request("r", 10)
        };
        assert_eq!(report(&[unknown]), Err(Error::IncompleteObservation));
    }
    assert_eq!(report(&[]), Err(Error::EmptyObservation));
    let empty = Request {
        tools: &[],
        ..request("empty", 10)
    };
    assert_eq!(report(&[empty]).unwrap().totals, Totals::default());
    let outside = report(&[request("outside", 20)]).unwrap();
    assert_eq!(outside.selected_requests, 0);
    assert!(outside.tools.is_empty());
    assert_eq!(outside.totals, Totals::default());
}

#[test]
fn duplicate_invocation_refused() {
    let calls = [Invocation {
        invocation_id: "same",
        tool_id: "a:v1",
    }; 2];
    assert_eq!(
        report(&[Request {
            invocations: &calls,
            ..request("r", 10)
        }]),
        Err(Error::DuplicateInvocation)
    );
    let first = Request {
        invocations: &calls[..1],
        ..request("first", 10)
    };
    let later = Request {
        invocations: &calls[..1],
        ..request("later", 20)
    };
    assert_eq!(report(&[first, later]), Err(Error::DuplicateInvocation));
}

#[test]
fn outside_window_validated() {
    // Independently probe both sides, after an otherwise valid selected report.
    for time in [9, 20] {
        let mut bad = request("bad", time);
        let good = request("good", 10);
        let check = |bad, error| {
            let data = if time == 9 { [bad, good] } else { [good, bad] };
            assert_eq!(report(&data), Err(error));
        };
        bad.catalog_complete = false;
        check(bad, Error::IncompleteObservation);
        bad.catalog_complete = true;
        bad.invocations_complete = false;
        check(bad, Error::IncompleteObservation);
        bad.invocations_complete = true;
        bad.request_id = "good";
        check(bad, Error::DuplicateRequest);
        bad.request_id = "bad";
        let inconsistent = [Tool {
            tool_id: "a:v1",
            schema_tokens: 13,
        }];
        bad.tools = &inconsistent;
        check(bad, Error::InconsistentTokenCount);
        let duplicate = [TOOLS[0]; 2];
        bad.tools = &duplicate;
        check(bad, Error::DuplicateTool);
        bad.tools = &TOOLS;
        let missing = [Invocation {
            invocation_id: "i",
            tool_id: "unknown",
        }];
        bad.invocations = &missing;
        check(bad, Error::MissingCatalogTool);
        bad.invocations = &[];
        bad.request_id = "not valid";
        check(bad, Error::InvalidIdentity);
    }
    assert_eq!(
        report(&[request("first", 11), request("second", 10)]),
        Err(Error::RegressedTime)
    );
}

#[test]
fn count_overflow_refused() {
    // Finite input limits keep valid aggregate sums below u64::MAX. Oversized
    // supplied counts are rejected, not saturated, including outside the window.
    for count in [MAX_TOKENS + 1, u64::MAX] {
        let tools = [Tool {
            tool_id: "huge",
            schema_tokens: count,
        }];
        for time in [9, 10, 20] {
            assert_eq!(
                report(&[Request {
                    tools: &tools,
                    ..request("r", time)
                }]),
                Err(Error::LimitExceeded)
            );
        }
    }
    let tools = [
        Tool {
            tool_id: "max",
            schema_tokens: MAX_TOKENS,
        },
        Tool {
            tool_id: "zero",
            schema_tokens: 0,
        },
    ];
    let got = report(&[Request {
        tools: &tools,
        ..request("r", 10)
    }])
    .unwrap();
    assert_eq!(got.totals.unused_supplied_schema_tokens, MAX_TOKENS);
}

#[test]
fn identities_times_and_window_bounds() {
    for id in [
        "",
        "white space",
        "é",
        "newline\n",
        &"x".repeat(MAX_ID_BYTES + 1),
    ] {
        assert_eq!(
            ToolOverhead::report(id, "t", &[request("r", 10)], WINDOW),
            Err(Error::InvalidIdentity)
        );
        assert_eq!(
            ToolOverhead::report("s", id, &[request("r", 10)], WINDOW),
            Err(Error::InvalidIdentity)
        );
        assert_eq!(report(&[request(id, 10)]), Err(Error::InvalidIdentity));
        let tools = [Tool {
            tool_id: id,
            schema_tokens: 0,
        }];
        assert_eq!(
            report(&[Request {
                tools: &tools,
                ..request("r", 10)
            }]),
            Err(Error::InvalidIdentity)
        );
        for call in [
            Invocation {
                invocation_id: id,
                tool_id: "a:v1",
            },
            Invocation {
                invocation_id: "i",
                tool_id: id,
            },
        ] {
            assert_eq!(
                report(&[Request {
                    invocations: &[call],
                    ..request("r", 10)
                }]),
                Err(Error::InvalidIdentity)
            );
        }
    }
    assert_eq!(
        report(&[request("r", MAX_TIME + 1)]),
        Err(Error::LimitExceeded)
    );
    for window in [
        Window {
            start_inclusive: 10,
            end_exclusive: 10,
        },
        Window {
            start_inclusive: 20,
            end_exclusive: 10,
        },
        Window {
            start_inclusive: 0,
            end_exclusive: MAX_TIME + 1,
        },
    ] {
        assert_eq!(
            ToolOverhead::report("s", "t", &[request("r", 10)], window),
            Err(Error::InvalidWindow)
        );
    }
    let id = "x".repeat(MAX_ID_BYTES);
    let got = ToolOverhead::report(
        &id,
        "T_.:-0",
        &[request(&id, MAX_TIME - 1)],
        Window {
            start_inclusive: 0,
            end_exclusive: MAX_TIME,
        },
    )
    .unwrap();
    assert_eq!(got.selected_requests, 1);
    // Equal logical times are legal; input order need not be strictly increasing.
    assert!(report(&[request("a", 10), request("b", 10)]).is_ok());
}

#[test]
fn resource_limits_refuse_whole_operation() {
    let ids: Vec<_> = (0..=MAX_REQUESTS).map(|i| format!("r{i}")).collect();
    let data: Vec<_> = ids
        .iter()
        .map(|id| Request {
            tools: &[],
            ..request(id, 20)
        })
        .collect();
    assert!(report(&data[..MAX_REQUESTS]).is_ok());
    assert_eq!(report(&data), Err(Error::LimitExceeded));
    let ids: Vec<_> = (0..=MAX_TOOLS).map(|i| format!("t{i}")).collect();
    let tools: Vec<_> = ids
        .iter()
        .map(|id| Tool {
            tool_id: id,
            schema_tokens: MAX_TOKENS,
        })
        .collect();
    assert!(
        report(&[Request {
            tools: &tools[..MAX_TOOLS],
            ..request("r", 10)
        }])
        .is_ok()
    );
    assert_eq!(
        report(&[Request {
            tools: &tools,
            ..request("r", 20)
        }]),
        Err(Error::LimitExceeded)
    );
    let ids: Vec<_> = (0..=MAX_INVOCATIONS).map(|i| format!("i{i}")).collect();
    let calls: Vec<_> = ids
        .iter()
        .map(|id| Invocation {
            invocation_id: id,
            tool_id: "a:v1",
        })
        .collect();
    assert_eq!(
        report(&[Request {
            invocations: &calls[..MAX_INVOCATIONS],
            ..request("r", 10)
        }])
        .unwrap()
        .totals
        .invocations,
        MAX_INVOCATIONS as u64
    );
    assert_eq!(
        report(&[Request {
            invocations: &calls,
            ..request("r", 20)
        }]),
        Err(Error::LimitExceeded)
    );
    let ids: Vec<_> = (0..=MAX_IDENTITIES).map(|i| format!("t{i}")).collect();
    let tools: Vec<_> = ids
        .iter()
        .map(|id| Tool {
            tool_id: id,
            schema_tokens: 1,
        })
        .collect();
    let names: Vec<_> = (0..tools.len().div_ceil(MAX_TOOLS))
        .map(|i| format!("r{i}"))
        .collect();
    let observation = |n| {
        tools[..n]
            .chunks(MAX_TOOLS)
            .zip(&names)
            .map(|(tools, id)| Request {
                tools,
                ..request(id, 20)
            })
            .collect::<Vec<_>>()
    };
    assert!(report(&observation(MAX_IDENTITIES)).is_ok());
    assert_eq!(
        report(&observation(MAX_IDENTITIES + 1)),
        Err(Error::LimitExceeded)
    );
}

#[test]
fn replay_identical() {
    let data = [request("a", 10), request("b", 19)];
    let saved = data;
    let expected = report(&data).unwrap();
    for _ in 0..10 {
        assert_eq!(report(&data), Ok(expected.clone()));
    }
    let mut reordered = TOOLS;
    reordered.reverse();
    assert_eq!(
        report(&data.map(|r| Request {
            tools: &reordered,
            ..r
        })),
        Ok(expected.clone())
    );
    let invalid = [
        data[0],
        Request {
            invocations_complete: false,
            ..data[1]
        },
    ];
    let mut published = expected.clone();
    if let Ok(next) = report(&invalid) {
        published = next;
    }
    assert_eq!(report(&invalid), Err(Error::IncompleteObservation));
    assert_eq!(published, expected);
    assert_eq!(data, saved);
    assert_eq!(report(&data), Ok(expected));
}
