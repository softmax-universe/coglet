//! Bounded offline metadata projection of one explicit frozen archive.
//! Not a guest capability, trace-store query, authorization check, or live API.
use anyhow::{Result, anyhow, ensure};
use coglet_runtime::{Runtime, digest};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_STEPS: usize = 4096;
const MAX_ITEMS: usize = 65536;
const MAX_NAME_BYTES: usize = 128;

#[derive(clap::Args, Debug, Default)]
pub struct Query {
    /// Inclusive trace-local step (zero based)
    #[arg(long, default_value_t = 0)]
    pub start_step: u64,
    /// Exclusive trace-local step; defaults to the end of this archive
    #[arg(long)]
    pub end_step: Option<u64>,
    /// Exact event kind membership in a step (AND with --host-op)
    #[arg(long)]
    pub event_kind: Option<String>,
    /// Exact host call operation membership in a step
    #[arg(long)]
    pub host_op: Option<String>,
    /// Opaque continuation bound to exact file bytes and filters; limit may change
    #[arg(long)]
    pub cursor: Option<String>,
    /// Maximum number of step rows, 1..100 (default 50)
    #[arg(long, default_value = "50")]
    pub limit: Option<u64>,
}

fn names(record: &Value, array: &str, field: &str) -> Vec<String> {
    record[array]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item[field].as_str().unwrap().to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Validate the COMPLETE archive before projecting any metadata. All diagnostics
/// from the archive parser/importer are suppressed: they can contain private data.
/// The returned value is fully buffered and size checked before the CLI prints it.
pub fn query_file(path: &Path, query: &Query) -> Result<Value> {
    let limit = query.limit.unwrap_or(50);
    ensure!((1..=100).contains(&limit), "limit must be 1..100");
    for filter in [&query.event_kind, &query.host_op].into_iter().flatten() {
        ensure!(
            !filter.is_empty() && filter.len() <= MAX_NAME_BYTES,
            "filter must be 1..128 bytes"
        );
    }
    ensure!(
        query.cursor.as_ref().is_none_or(|s| s.len() <= 85),
        "invalid cursor"
    );
    let raw =
        crate::read(path, MAX_INPUT_BYTES).map_err(|_| anyhow!("cannot read bounded trace"))?;
    let trace: Value = serde_json::from_slice(&raw).map_err(|_| anyhow!("invalid trace JSON"))?;
    let records = trace["records"]
        .as_array()
        .ok_or_else(|| anyhow!("invalid trace records"))?;
    ensure!(records.len() <= MAX_STEPS, "trace exceeds 4096 steps");
    // Bound projection and import input complexity before semantic validation.
    // Nested payloads/snapshots remain subject to the finite raw-byte ceiling.
    let mut items = 0usize;
    for record in records {
        for (array, field) in [("events", "kind"), ("calls", "op")] {
            let entries = record[array]
                .as_array()
                .ok_or_else(|| anyhow!("invalid metadata array"))?;
            items = items
                .checked_add(entries.len())
                .ok_or_else(|| anyhow!("metadata overflow"))?;
            ensure!(items <= MAX_ITEMS, "trace exceeds 65536 metadata items");
            for entry in entries {
                let name = entry[field]
                    .as_str()
                    .ok_or_else(|| anyhow!("invalid metadata name"))?;
                ensure!(
                    name.len() <= MAX_NAME_BYTES,
                    "metadata name exceeds 128 bytes"
                );
            }
        }
    }
    Runtime::import_trace(&trace).map_err(|_| anyhow!("invalid trace archive"))?;
    let end = query.end_step.unwrap_or(records.len() as u64);
    ensure!(
        query.start_step <= end && end <= records.len() as u64,
        "invalid step range"
    );
    let binding = digest(&serde_json::to_vec(&json!([
        digest(&raw),
        query.start_step,
        end,
        query.event_kind,
        query.host_op
    ]))?);
    let position = match &query.cursor {
        None => query.start_step,
        Some(cursor) => {
            let (pin, index) = cursor
                .split_once(':')
                .ok_or_else(|| anyhow!("invalid cursor"))?;
            let index: u64 = index.parse().map_err(|_| anyhow!("invalid cursor"))?;
            ensure!(
                pin == binding
                    && index.to_string() == cursor[65..]
                    && index > query.start_step
                    && index <= end,
                "cursor does not match query"
            );
            index
        }
    };
    let mut matching_count = 0u64;
    let mut rows = Vec::new();
    let mut more = false;
    let mut next = position;
    for record in &records[query.start_step as usize..end as usize] {
        let events = names(record, "events", "kind");
        let ops = names(record, "calls", "op");
        if query
            .event_kind
            .as_ref()
            .is_some_and(|k| !events.contains(k))
            || query.host_op.as_ref().is_some_and(|k| !ops.contains(k))
        {
            continue;
        }
        matching_count += 1;
        let step = record["step"].as_u64().unwrap();
        if step < position {
            continue;
        }
        if rows.len() == limit as usize {
            more = true;
            continue;
        }
        next = step + 1;
        rows.push(json!({"step":step, "logical_time":record["logical_time"],
            "status":record["status"], "event_kinds":events, "host_ops":ops}));
    }
    let result = json!({"rows":rows, "matching_count":matching_count,
        "next_cursor":if more { Some(format!("{binding}:{next}")) } else { None }});
    ensure!(
        serde_json::to_vec(&result)?.len() <= MAX_OUTPUT_BYTES,
        "query output exceeds 256 KiB; use a smaller limit"
    );
    Ok(result)
}
