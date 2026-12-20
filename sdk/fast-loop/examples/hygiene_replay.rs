//! Offline JSONL caller of the shipped hygiene gate. See ../HYGIENE_REPLAY.md.
use coglet_fast_loop::{
    Budget,
    hygiene::{MAX_NODES, MAX_REPLY_BYTES, Recall, Refusal, ReplyDecision, Think},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
};

const MAX_INPUT_BYTES: usize = 1024 * 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024;
const MAX_RECORDS: usize = 256;
const MAX_JSON_DEPTH: usize = 24;
const MAX_OUTPUT_BYTES: usize = 128 * 1024;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    BeginThink {
        budget: u64,
    },
    ThinkingCharge {
        units: u64,
    },
    ToolProposal {
        tool: String,
        #[serde(deserialize_with = "Value::deserialize")]
        args: Value,
    },
    RecallCount {
        count: u64,
    },
    ReplyChunk {
        chunk: String,
    },
}

// A framing bound before serde allocation, not a replacement for Think's argument
// validation. Brackets inside strings (including escaped quotes) do not nest JSON.
fn bounded_nesting(line: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for byte in line.bytes() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > MAX_JSON_DEPTH {
                        return false;
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}

fn reason(r: Refusal) -> &'static str {
    match r {
        Refusal::DuplicateTool => "duplicate_tool",
        Refusal::Limit => "limit",
        Refusal::InvalidCall => "invalid_call",
        Refusal::Budget => "budget",
        Refusal::Stopped => "stopped",
    }
}

fn replay(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut records = Vec::new();
    for line in input.lines() {
        if records.len() == MAX_RECORDS {
            return Err("record_limit");
        }
        if line.len() > MAX_RECORD_BYTES {
            return Err("record_bytes");
        }
        if !bounded_nesting(line) {
            return Err("nesting_limit");
        }
        records.push(serde_json::from_str::<Record>(line).map_err(|_| "invalid_record")?);
    }
    if records.is_empty() {
        return Err("empty_input");
    }
    let mut think = None;
    let mut reply = String::new();
    let mut output = Vec::new();
    for (index, record) in records.into_iter().enumerate() {
        let (op, result) = match record {
            Record::BeginThink { budget } => {
                think = Some(Think::new(Budget::new(budget)));
                reply.clear();
                ("begin_think", Ok("begun"))
            }
            record => {
                let t = think.as_mut().ok_or("begin_required")?;
                match record {
                    Record::ThinkingCharge { units } => (
                        "thinking_charge",
                        t.charge_thinking(units).map(|()| "charged"),
                    ),
                    Record::ToolProposal { tool, args } => (
                        "tool_proposal",
                        t.admit_tool(&tool, &args).map(|()| "admitted"),
                    ),
                    Record::RecallCount { count } => {
                        // A sentinel above the gate's limit avoids count-sized allocation.
                        let count = count.min((MAX_NODES + 1) as u64) as usize;
                        let placeholders = vec![(); count];
                        (
                            "recall_count",
                            t.recall(&placeholders).map(|r| match r {
                                Recall::FoundNothing => "found_nothing",
                                Recall::Found(_) => "found",
                            }),
                        )
                    }
                    Record::ReplyChunk { chunk } => {
                        let result = if reply.len() + chunk.len() > MAX_REPLY_BYTES {
                            // Let the gate retain its refusal precedence and atomicity.
                            t.check_reply(&" ".repeat(MAX_REPLY_BYTES + 1))
                        } else {
                            let candidate = format!("{reply}{chunk}");
                            let result = t.check_reply(&candidate);
                            if result.is_ok() {
                                reply = candidate;
                            }
                            result
                        };
                        (
                            "reply_chunk",
                            result.map(|d| match d {
                                ReplyDecision::Continue => "continue",
                                ReplyDecision::Stop => "stop",
                            }),
                        )
                    }
                    Record::BeginThink { .. } => unreachable!(),
                }
            }
        };
        let t = think.as_ref().ok_or("begin_required")?;
        let (decision, refusal) = match result {
            Ok(decision) => (decision, None),
            Err(r) => ("withheld", Some(reason(r))),
        };
        let report = json!({
            "index": index, "op": op, "decision": decision, "reason": refusal,
            "used": t.used(), "calls": t.call_count(), "history_bytes": t.history_bytes(),
            "stopped": t.stopped(), "simulated_dispatches": 0,
        });
        serde_json::to_writer(&mut output, &report).map_err(|_| "output_error")?;
        output.push(b'\n');
        if output.len() > MAX_OUTPUT_BYTES {
            return Err("output_limit");
        }
    }
    Ok(output)
}

fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("usage")?;
    if args.next().is_some() {
        return Err("usage");
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| "input_io")?
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "input_io")?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("input_bytes");
    }
    let input = std::str::from_utf8(&bytes).map_err(|_| "invalid_utf8")?;
    let output = replay(input)?;
    // Nothing is published until the entire recording parses and replays.
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| "output_io")
}

fn main() {
    if let Err(code) = run() {
        eprintln!("hygiene_replay: {code}");
        std::process::exit(2);
    }
}
