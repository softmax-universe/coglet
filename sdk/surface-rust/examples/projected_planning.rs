//! Offline only: cargo run --locked -p coglet-surface-rust --example projected_planning
use coglet_surface_rust::catalog::tool_deferral as d;
use coglet_surface_rust::projected_planning::{Limits, Stable, Volatile, assemble};

fn main() {
    let pin = d::Pin {
        catalog_id: "example",
        revision: "1",
    };
    let tools = [
        d::Tool {
            id: "read",
            name: "read",
            schema_json: br#"{"type":"object"}"#,
            eligible_for_deferral: false,
        },
        d::Tool {
            id: "edit",
            name: "edit",
            schema_json: br#"{"type":"object","required":["text"]}"#,
            eligible_for_deferral: true,
        },
    ];
    // Caller supplies an already authorized catalog and explicit logical history.
    // These assertions do not authenticate, grant, revoke or invoke anything.
    let catalog = d::GrantedCatalog { pin, tools: &tools };
    let projection = d::project(
        catalog,
        pin,
        d::History {
            pin,
            window_start: 0,
            window_end: 10,
            complete: true,
            invocations: &[],
        },
        &[],
        10,
        None,
        d::Limits::default(),
    )
    .unwrap();
    let stable = Stable {
        identity: "offline planner",
        instructions: "Plan only. Expand deferred tools explicitly before use.",
        reply_schema_json: br#"{"type":"object"}"#,
    };
    let first = assemble(
        &projection,
        stable,
        Volatile {
            observations: "one",
            events: "",
            goals: "inspect",
            program: "",
        },
        Limits::default(),
    )
    .unwrap();
    let second = assemble(
        &projection,
        stable,
        Volatile {
            observations: "two",
            events: "tick",
            goals: "inspect",
            program: "",
        },
        Limits::default(),
    )
    .unwrap();
    assert_eq!(first.system.as_bytes(), second.system.as_bytes());
    // An explicit local lookup supplies full schema; no execution is attempted.
    let expanded = d::expand(catalog, pin, &["edit"], d::Limits::default()).unwrap();
    assert!(expanded.entries[0].schema_json.is_some());
    // Pass these two strings as input only through ordinary gateway admission.
    // Freshness, legality, grants, effect and schema checks remain required.
    println!("{}", serde_json::to_string(&first).unwrap());
}
