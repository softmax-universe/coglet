use coglet_surface_rust::tool_overhead::*;

const WINDOW: Window = Window {
    start_inclusive: 10,
    end_exclusive: 20,
};
const TOOLS: [Tool<'static>; 2] = [
    Tool {
        tool_id: "b:v1",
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
fn report(requests: &[Request<'_>]) -> Result<Report, Error> {
    ToolOverhead::report("session:1", "tokenizer:v1", requests, WINDOW)
}

#[test]
fn tool_overhead_valid_reference_vectors() {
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
    let mut used = request("r1", 10);
    used.invocations = &calls;
    let data = [
        request("before", 9),
        used,
        request("r2", 19),
        request("after", 20),
    ];
    let got = report(&data).unwrap();
    assert_eq!((got.validated_requests, got.selected_requests), (4, 2));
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
                tool_id: "b:v1".into(),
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
    // Later use never erases overhead on an earlier request.
    let mut later = request("later", 19);
    later.invocations = &calls;
    let got = report(&[request("earlier", 10), later]).unwrap();
    assert_eq!(got.tools[0].counts.unused_supplied_schema_tokens, 12);
    assert_eq!(got.tools[0].counts.invocations, 2);
}

#[test]
fn tool_overhead_empty_window_and_catalog() {
    let got = report(&[request("r", 20)]).unwrap();
    assert_eq!(got.selected_requests, 0);
    assert!(got.tools.is_empty());
    assert_eq!(got.totals, Totals::default());
    let mut empty = request("empty", 10);
    empty.tools = &[];
    let got = report(&[empty]).unwrap();
    assert_eq!(got.selected_requests, 1);
    assert!(got.tools.is_empty());
    assert_eq!(got.totals, Totals::default());
    assert_eq!(report(&[]), Err(Error::EmptyObservation));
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
            ToolOverhead::report("s", "b", &[empty], window),
            Err(Error::InvalidWindow)
        );
    }
}

#[test]
fn tool_overhead_invalid_input_outside_window() {
    let good = request("good", 10);
    let mut bad = request("bad", 20);
    bad.catalog_complete = false;
    assert_eq!(report(&[good, bad]), Err(Error::IncompleteObservation));
    bad.catalog_complete = true;
    bad.invocations_complete = false;
    assert_eq!(report(&[good, bad]), Err(Error::IncompleteObservation));
    bad.invocations_complete = true;
    bad.request_id = "good";
    assert_eq!(report(&[good, bad]), Err(Error::DuplicateRequest));
    bad.request_id = "bad";
    bad.time = 9;
    assert_eq!(report(&[good, bad]), Err(Error::RegressedTime));
    bad.time = 20;
    let changed = [Tool {
        tool_id: "a:v1",
        schema_tokens: 13,
    }];
    bad.tools = &changed;
    assert_eq!(report(&[good, bad]), Err(Error::InconsistentTokenCount));
    let duplicate = [TOOLS[0], TOOLS[0]];
    bad.tools = &duplicate;
    assert_eq!(report(&[good, bad]), Err(Error::DuplicateTool));
    bad.tools = &TOOLS;
    let missing = [Invocation {
        invocation_id: "i",
        tool_id: "missing",
    }];
    bad.invocations = &missing;
    assert_eq!(report(&[good, bad]), Err(Error::MissingCatalogTool));
    let calls = [Invocation {
        invocation_id: "i",
        tool_id: "a:v1",
    }; 2];
    bad.invocations = &calls;
    assert_eq!(report(&[good, bad]), Err(Error::DuplicateInvocation));
    bad.invocations = &calls[..1];
    let mut first = good;
    first.invocations = &calls[..1];
    assert_eq!(report(&[first, bad]), Err(Error::DuplicateInvocation));
    // Validation also precedes the selected window.
    bad.time = 9;
    bad.invocations = &missing;
    assert_eq!(report(&[bad, good]), Err(Error::MissingCatalogTool));
}

#[test]
fn tool_overhead_identities_and_numeric_bounds() {
    for id in ["", "with space", "é", "a\n", &"x".repeat(129)] {
        let mut bad = request(id, 30);
        assert_eq!(report(&[bad]), Err(Error::InvalidIdentity));
        bad.request_id = "r";
        assert_eq!(
            ToolOverhead::report(id, "b", &[bad], WINDOW),
            Err(Error::InvalidIdentity)
        );
        assert_eq!(
            ToolOverhead::report("s", id, &[bad], WINDOW),
            Err(Error::InvalidIdentity)
        );
        let tools = [Tool {
            tool_id: id,
            schema_tokens: 0,
        }];
        bad.tools = &tools;
        assert_eq!(report(&[bad]), Err(Error::InvalidIdentity));
        let calls = [Invocation {
            invocation_id: id,
            tool_id: "a:v1",
        }];
        bad.tools = &TOOLS;
        bad.invocations = &calls;
        assert_eq!(report(&[bad]), Err(Error::InvalidIdentity));
        let calls = [Invocation {
            invocation_id: "i",
            tool_id: id,
        }];
        bad.invocations = &calls;
        assert_eq!(report(&[bad]), Err(Error::InvalidIdentity));
    }
    let mut bad = request("r", MAX_TIME + 1);
    assert_eq!(report(&[bad]), Err(Error::LimitExceeded));
    bad.time = 30;
    let tools = [Tool {
        tool_id: "a",
        schema_tokens: MAX_TOKENS + 1,
    }];
    bad.tools = &tools;
    assert_eq!(report(&[bad]), Err(Error::LimitExceeded));
    let id = "x".repeat(MAX_ID_BYTES);
    let tools = [Tool {
        tool_id: &id,
        schema_tokens: MAX_TOKENS,
    }];
    bad.tools = &tools;
    bad.time = MAX_TIME - 1;
    let got = ToolOverhead::report(
        "s",
        "b",
        &[bad],
        Window {
            start_inclusive: 0,
            end_exclusive: MAX_TIME,
        },
    )
    .unwrap();
    assert_eq!(got.totals.unused_supplied_schema_tokens, MAX_TOKENS);
}

#[test]
fn tool_overhead_limits() {
    let ids: Vec<_> = (0..=MAX_REQUESTS).map(|i| format!("r{i}")).collect();
    let data: Vec<_> = ids
        .iter()
        .map(|id| Request {
            tools: &[],
            ..request(id, 30)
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
    let mut r = request("r", 30);
    r.tools = &tools[..MAX_TOOLS];
    assert!(report(&[r]).is_ok());
    r.tools = &tools;
    assert_eq!(report(&[r]), Err(Error::LimitExceeded));
    r.tools = &TOOLS;
    let ids: Vec<_> = (0..=MAX_INVOCATIONS).map(|i| format!("i{i}")).collect();
    let calls: Vec<_> = ids
        .iter()
        .map(|id| Invocation {
            invocation_id: id,
            tool_id: "a:v1",
        })
        .collect();
    r.invocations = &calls[..MAX_INVOCATIONS];
    assert!(report(&[r]).is_ok());
    r.invocations = &calls;
    assert_eq!(report(&[r]), Err(Error::LimitExceeded));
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
    let make = |n| {
        tools[..n]
            .chunks(MAX_TOOLS)
            .zip(&names)
            .map(|(tools, id)| Request {
                tools,
                ..request(id, 30)
            })
            .collect::<Vec<_>>()
    };
    assert!(report(&make(MAX_IDENTITIES)).is_ok());
    assert_eq!(report(&make(MAX_IDENTITIES + 1)), Err(Error::LimitExceeded));
}

#[test]
fn tool_overhead_atomic_refusal_and_replay() {
    let data = [request("first", 10), request("second", 19)];
    let saved = data;
    let got = report(&data).unwrap();
    for _ in 0..10 {
        assert_eq!(report(&data).unwrap(), got);
    }
    let mut invalid = data;
    invalid[1].invocations_complete = false;
    assert_eq!(report(&invalid), Err(Error::IncompleteObservation));
    assert_eq!(data, saved);
    assert_eq!(report(&data).unwrap(), got);
    // Caller may publish only on Ok; refusal leaves a previously published result intact.
    let mut published = got.clone();
    if let Ok(next) = report(&invalid) {
        published = next;
    }
    assert_eq!(published, got);
    let mut reversed = TOOLS;
    reversed.reverse();
    let reordered = data.map(|r| Request {
        tools: &reversed,
        ..r
    });
    assert_eq!(report(&reordered).unwrap(), got);
}
