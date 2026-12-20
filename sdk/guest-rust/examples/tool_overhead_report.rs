//! Offline caller-export ingestion; no provider, tokenizer, or ambient history.
//!
//! Run: cargo run --locked -p coglet-guest-rust --example tool_overhead_report --
//! sdk/guest-rust/tests/fixtures/tool_overhead_recording.json
//!
//! Usage: tool_overhead_report <recording.json|-> [--window START END]
//! Input is one strict JSON object (at most 8 MiB); see the recorded fixture.
//! All fields, including completeness claims and the half-open logical window,
//! are required. The optional window override selects accounting, not validation:
//! every supplied request is validated. Library limits also apply to the export.
//! Output is one deterministic JSON object on stdout, or an error on stderr with
//! nonzero exit and no report. Counts and completeness are caller claims, not
//! authenticated provenance. Unused supplied schemas are NOT provider savings.

use coglet_guest_rust::tool_overhead::{self as overhead, ToolOverhead};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, Read, Write};

const MAX_RECORDING_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    scope_id: String,
    token_count_basis: String,
    window: LogicalWindow,
    requests: Vec<RecordedRequest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogicalWindow {
    start_inclusive: u64,
    end_exclusive: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedRequest {
    request_id: String,
    time: u64,
    catalog_complete: bool,
    invocations_complete: bool,
    tools: Vec<RecordedTool>,
    invocations: Vec<RecordedInvocation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedTool {
    tool_id: String,
    schema_tokens: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedInvocation {
    invocation_id: String,
    tool_id: String,
}

fn counts(t: overhead::Totals) -> Value {
    json!({
        "exposures": t.exposures,
        "invocations": t.invocations,
        "requests_with_invocation": t.requests_with_invocation,
        "unused_exposures": t.unused_exposures,
        "supplied_schema_tokens": t.supplied_schema_tokens,
        "unused_supplied_schema_tokens": t.unused_supplied_schema_tokens,
    })
}

fn read_recording(reader: impl Read) -> Result<Recording, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_RECORDING_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read recording")?;
    if bytes.len() as u64 > MAX_RECORDING_BYTES {
        return Err("recording exceeds 8 MiB limit".into());
    }
    // Do not echo input fragments, identities, or paths in errors.
    serde_json::from_slice(&bytes).map_err(|_| "invalid recording JSON or fields".into())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 1 && !(args.len() == 4 && args[1] == "--window") {
        return Err("usage: tool_overhead_report <recording.json|-> [--window START END]".into());
    }
    let recording = if args[0] == "-" {
        read_recording(io::stdin().lock())?
    } else {
        read_recording(std::fs::File::open(&args[0]).map_err(|_| "cannot open recording")?)?
    };
    let window = if args.len() == 4 {
        overhead::Window {
            start_inclusive: args[2].parse().map_err(|_| "invalid window start")?,
            end_exclusive: args[3].parse().map_err(|_| "invalid window end")?,
        }
    } else {
        overhead::Window {
            start_inclusive: recording.window.start_inclusive,
            end_exclusive: recording.window.end_exclusive,
        }
    };
    // Keep owned backing storage alive while using the existing borrowed API.
    let tools: Vec<Vec<_>> = recording
        .requests
        .iter()
        .map(|r| {
            r.tools
                .iter()
                .map(|t| overhead::Tool {
                    tool_id: &t.tool_id,
                    schema_tokens: t.schema_tokens,
                })
                .collect()
        })
        .collect();
    let invocations: Vec<Vec<_>> = recording
        .requests
        .iter()
        .map(|r| {
            r.invocations
                .iter()
                .map(|i| overhead::Invocation {
                    invocation_id: &i.invocation_id,
                    tool_id: &i.tool_id,
                })
                .collect()
        })
        .collect();
    let requests: Vec<_> = recording
        .requests
        .iter()
        .enumerate()
        .map(|(n, r)| overhead::Request {
            request_id: &r.request_id,
            time: r.time,
            catalog_complete: r.catalog_complete,
            invocations_complete: r.invocations_complete,
            tools: &tools[n],
            invocations: &invocations[n],
        })
        .collect();
    let report = ToolOverhead::report(
        &recording.scope_id,
        &recording.token_count_basis,
        &requests,
        window,
    )
    .map_err(|e| e.to_string())?;
    let output = json!({
        "scope_id": report.scope_id,
        "token_count_basis": report.token_count_basis,
        "window": {"start_inclusive": report.window.start_inclusive,
                   "end_exclusive": report.window.end_exclusive},
        "completeness": {"catalog_complete": true, "invocations_complete": true},
        "validated_requests": report.validated_requests,
        "selected_requests": report.selected_requests,
        "accounting_basis": report.accounting_basis,
        "measured_provider_savings": report.measured_provider_savings,
        "tools": report.tools.iter().map(|t| json!({
            "tool_id": t.tool_id, "schema_tokens": t.schema_tokens,
            "counts": counts(t.counts),
        })).collect::<Vec<_>>(),
        "totals": counts(report.totals),
    });
    let mut bytes = serde_json::to_vec(&output).map_err(|_| "cannot serialize report")?;
    bytes.push(b'\n');
    io::stdout()
        .lock()
        .write_all(&bytes)
        .map_err(|_| "cannot write report".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
