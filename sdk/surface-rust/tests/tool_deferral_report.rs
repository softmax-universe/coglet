use coglet_surface_rust::catalog::tool_deferral::*;

const PIN: Pin<'static> = Pin {
    catalog_id: "tools",
    revision: "v1",
};
const TOOLS: [Tool<'static>; 3] = [
    Tool {
        id: "z",
        name: "unused skill",
        schema_json: br#"{ "description": "exact bytes", "type": "object" }"#,
        eligible_for_deferral: true,
    },
    Tool {
        id: "a",
        name: "used tool",
        schema_json: b"{}",
        eligible_for_deferral: true,
    },
    Tool {
        id: "b",
        name: "required tool",
        schema_json: b"{}",
        eligible_for_deferral: false,
    },
];
const CALLS: [Invocation<'static>; 2] = [
    Invocation {
        invocation_id: "call1",
        tool_id: "a",
        logical_time: 5,
    },
    Invocation {
        invocation_id: "call2",
        tool_id: "a",
        logical_time: 10,
    },
];
fn catalog() -> GrantedCatalog<'static> {
    GrantedCatalog {
        pin: PIN,
        tools: &TOOLS,
    }
}
fn history() -> History<'static> {
    History {
        pin: PIN,
        window_start: 5,
        window_end: 10,
        complete: true,
        invocations: &CALLS,
    }
}
// Synthetic offline counting units, explicitly not a provider tokenizer.
fn count(bytes: &[u8]) -> u64 {
    bytes.len() as u64
}
fn report(h: History<'_>, requested: &[&str]) -> (Projection<'static>, DeferralReport<'static>) {
    project_with_report(
        catalog(),
        PIN,
        h,
        requested,
        10,
        Some(9),
        Limits::default(),
        "test-byte-units:v1",
        count,
    )
    .unwrap()
}

#[test]
fn history_counts_and_defer_load_costs_are_ledger_serializable() {
    let (projection, ledger) = report(history(), &[]);
    assert_eq!(
        ledger.tools.iter().map(|r| r.id).collect::<Vec<_>>(),
        ["a", "b", "z"]
    );
    assert_eq!(ledger.tools[0].observed_invocations, 2);
    assert_eq!(ledger.tools[0].unused_in_window, Some(false));
    assert_eq!(ledger.tools[0].saved_entry_tokens, 0);
    assert_eq!(ledger.tools[1].unused_in_window, Some(true));
    assert!(!ledger.tools[1].deferred);
    let unused = &ledger.tools[2];
    assert_eq!(unused.observed_invocations, 0);
    assert_eq!(unused.unused_in_window, Some(true));
    assert!(unused.deferred);
    assert!(unused.saved_entry_tokens > 0);
    assert_eq!(
        ledger.saved_prefix_tokens,
        projection.omitted_encoded_bytes() as i64
    );
    assert_eq!(
        ledger.full_prefix_tokens,
        projection.full_catalog_encoded_bytes as u64
    );
    assert_eq!(
        ledger.emitted_prefix_tokens,
        projection.encoded.len() as u64
    );
    assert_eq!(ledger.measured_provider_savings, None);
    let json = serde_json::to_value(&ledger).unwrap();
    assert_eq!(json["pin"]["revision"], "v1");
    assert_eq!(
        json["tools"][2]["saved_entry_tokens"],
        unused.saved_entry_tokens
    );
    assert_eq!(json["window_start"], 5);
    assert_eq!(json["window_end"], 10);
    assert_eq!(json["token_count_basis"], "test-byte-units:v1");
    let loaded = expand(catalog(), PIN, &["z"], Limits::default()).unwrap();
    assert_eq!(loaded.entries[0].schema_json, Some(TOOLS[0].schema_json));
    let (requested, after_load) = report(history(), &["z"]);
    assert_eq!(
        requested.entries[2].schema_json,
        loaded.entries[0].schema_json
    );
    assert_eq!(after_load.tools[2].observed_invocations, 0);
    assert!(!after_load.tools[2].deferred);
    assert_eq!(after_load.tools[2].saved_entry_tokens, 0);
    assert_eq!(after_load.saved_prefix_tokens, 0);
    // A separately appended load is charged separately, not silently netted away.
    let net = ledger.saved_prefix_tokens - count(&loaded.encoded) as i64;
    assert!(net < ledger.saved_prefix_tokens);
}

#[test]
fn zero_invocation_report_distinguishes_complete_from_unknown() {
    for complete in [true, false] {
        let (projection, ledger) = report(
            History {
                invocations: &[],
                complete,
                ..history()
            },
            &[],
        );
        assert!(ledger.tools.iter().all(|r| r.observed_invocations == 0));
        assert!(
            ledger
                .tools
                .iter()
                .all(|r| r.unused_in_window == complete.then_some(true))
        );
        assert_eq!(
            ledger.tools.iter().filter(|r| r.deferred).count(),
            if complete { 2 } else { 0 }
        );
        assert_eq!(
            ledger.saved_prefix_tokens,
            projection.omitted_encoded_bytes() as i64
        );
        assert_eq!(ledger.history_complete, complete);
    }
}

#[test]
fn report_is_observational_and_replays_exact_prompt_bytes() {
    use std::hash::{Hash, Hasher};
    fn hash(bytes: &[u8]) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish()
    }
    // This SDK-local replay checks prompt hash identity, not runtime/Wasm state.
    let before = format!("{:?}{:?}", catalog(), history());
    let plain = project(
        catalog(),
        PIN,
        history(),
        &[],
        10,
        Some(9),
        Limits::default(),
    )
    .unwrap();
    let (observed, ledger) = report(history(), &[]);
    assert_eq!(plain, observed);
    assert_eq!(hash(&plain.encoded), hash(&observed.encoded));
    let mut reversed = TOOLS;
    reversed.reverse();
    let replay = project_with_report(
        GrantedCatalog {
            tools: &reversed,
            ..catalog()
        },
        PIN,
        history(),
        &[],
        10,
        Some(9),
        Limits::default(),
        "test-byte-units:v1",
        count,
    )
    .unwrap();
    assert_eq!(observed, replay.0);
    assert_eq!(
        serde_json::to_vec(&ledger).unwrap(),
        serde_json::to_vec(&replay.1).unwrap()
    );
    assert_eq!(before, format!("{:?}{:?}", catalog(), history()));
}

#[test]
fn tokenizer_boundaries_and_negative_savings_are_not_hidden() {
    // Deliberately non-additive synthetic counts: fewer bytes need not imply
    // fewer tokens. Exact whole-section counts are distinct from isolated rows.
    let (_, ledger) = project_with_report(
        catalog(),
        PIN,
        history(),
        &[],
        10,
        None,
        Limits::default(),
        "synthetic-boundaries",
        |b| {
            if b.windows(12).any(|w| w == b"exact bytes\"") {
                1
            } else {
                10
            }
        },
    )
    .unwrap();
    assert_eq!(ledger.saved_prefix_tokens, -9);
    assert_eq!(ledger.tools[2].saved_entry_tokens, -9);
    let (_, nonadditive) = project_with_report(
        catalog(),
        PIN,
        history(),
        &[],
        10,
        None,
        Limits::default(),
        "synthetic-nonadditive",
        |b| {
            if b.starts_with(b"{\"pin\"") {
                7
            } else {
                count(b)
            }
        },
    )
    .unwrap();
    assert_eq!(nonadditive.saved_prefix_tokens, 0);
    assert!(nonadditive.tools[2].saved_entry_tokens > 0);
}

#[test]
fn refusals_validate_before_counting_and_never_return_partial_reports() {
    let bad_call = [Invocation {
        tool_id: "missing",
        ..CALLS[0]
    }];
    for h in [
        History {
            invocations: &bad_call,
            ..history()
        },
        History {
            window_end: 9,
            ..history()
        },
        History {
            pin: Pin {
                revision: "wrong",
                ..PIN
            },
            ..history()
        },
    ] {
        assert!(
            project_with_report(
                catalog(),
                PIN,
                h,
                &[],
                10,
                None,
                Limits::default(),
                "test",
                |_| panic!("invalid input reached counter")
            )
            .is_err()
        );
    }
    for basis in ["", "control\n"] {
        assert!(
            project_with_report(
                catalog(),
                PIN,
                history(),
                &[],
                10,
                None,
                Limits::default(),
                basis,
                |_| panic!("invalid basis reached counter")
            )
            .is_err()
        );
    }
    assert_eq!(
        project_with_report(
            catalog(),
            PIN,
            history(),
            &[],
            10,
            None,
            Limits::default(),
            &"x".repeat(257),
            count
        ),
        Err(Error::LimitExceeded)
    );
    for tokens in [MAX_PREFIX_TOKENS + 1, u64::MAX] {
        assert_eq!(
            project_with_report(
                catalog(),
                PIN,
                history(),
                &[],
                10,
                None,
                Limits::default(),
                "test",
                |_| tokens
            ),
            Err(Error::InvalidTokenCount)
        );
    }
    let (_, zero) = project_with_report(
        catalog(),
        PIN,
        history(),
        &[],
        10,
        None,
        Limits::default(),
        "zero",
        |_| 0,
    )
    .unwrap();
    assert_eq!(zero.saved_prefix_tokens, 0);
    let empty = GrantedCatalog {
        tools: &[],
        ..catalog()
    };
    let (_, empty_report) = project_with_report(
        empty,
        PIN,
        History {
            invocations: &[],
            ..history()
        },
        &[],
        10,
        None,
        Limits::default(),
        "test",
        count,
    )
    .unwrap();
    assert!(empty_report.tools.is_empty());
    assert_eq!(empty_report.saved_prefix_tokens, 0);
}
