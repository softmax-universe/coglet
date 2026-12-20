//! Caller-owned values only; also builds for wasm32-wasip1.
use coglet_guest_rust::tool_deferral::{Catalog, History, Limits, Revision, Tool, project};

fn main() {
    let revision = Revision {
        catalog: "local",
        revision: "v1",
    };
    let tools = [
        Tool {
            id: "search",
            schema: b"{\"type\":\"object\"}",
            required: false,
        },
        Tool {
            id: "stop",
            schema: b"{\"type\":\"object\"}",
            required: true,
        },
    ];
    let catalog = Catalog {
        revision,
        tools: &tools,
    };
    // Complete means the caller has all events for this revision and window.
    // Missing pages/history must instead use None or complete: false.
    let history = History {
        revision,
        start: 100,
        end: 200,
        complete: true,
        invocations: &[],
    };
    let view = project(
        catalog,
        revision,
        Some(history),
        &[],
        200,
        Some(199),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(view.entries[0].id, "search");
    assert_eq!(view.entries[0].schema, None);
    assert_eq!(view.entries[1].schema, Some(tools[1].schema));
    // An explicit pin restores the supplied schema, not a loader/provider call.
    let expanded = project(
        catalog,
        revision,
        Some(history),
        &["search"],
        200,
        Some(200),
        Limits::default(),
    )
    .unwrap();
    assert!(expanded.entries.iter().all(|entry| entry.schema.is_some()));
    // Neither result authorizes any execution or disclosure.
}
