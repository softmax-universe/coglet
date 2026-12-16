//! Offline caller-recording consumer. See think_queue_replay.md for the format.
use coglet_llm::think_queue::{
    Admission, Cancelled, Config, Request, StartReason, ThinkQueue, Ticket,
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::Path,
};

const MAX_BYTES: usize = 1_048_576;
const MAX_RECORDS: usize = 4_096;
type Result<T> = std::result::Result<T, String>;
type Object = Map<String, Value>;

fn object<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Object> {
    let o = v.as_object().ok_or("expected object")?;
    if o.len() != keys.len() || keys.iter().any(|k| !o.contains_key(*k)) {
        return Err(format!("expected exactly fields: {}", keys.join(", ")));
    }
    Ok(o)
}
fn text(o: &Object, k: &str) -> Result<String> {
    o[k].as_str()
        .map(str::to_owned)
        .ok_or(format!("{k}: expected string"))
}
fn uint(o: &Object, k: &str) -> Result<u64> {
    o[k].as_u64()
        .ok_or(format!("{k}: expected unsigned integer"))
}
fn size(o: &Object, k: &str) -> Result<usize> {
    usize::try_from(uint(o, k)?).map_err(|_| format!("{k}: too large"))
}
fn number(o: &Object, k: &str) -> Result<f64> {
    o[k].as_f64()
        .filter(|n| n.is_finite())
        .ok_or(format!("{k}: expected finite number"))
}
fn identifier(s: &str) -> Result<()> {
    if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
        Err("invalid local id (1..256 bytes, no control characters)".into())
    } else {
        Ok(())
    }
}

#[derive(Debug)]
enum Op {
    Submit { id: String, request: Request },
    Poll,
    Complete(String),
    Cancel(String),
}
struct Record {
    at_ms: u64,
    op: Op,
}

fn parse(v: &Value) -> Result<(Config, Vec<Record>)> {
    let root = object(v, &["version", "config", "records"])?;
    if uint(root, "version")? != 1 {
        return Err("unsupported recording version".into());
    }
    let c = object(
        &root["config"],
        &[
            "max_queue",
            "routes",
            "batch_wait_ms",
            "epsilon",
            "rethink_interval_ms",
            "recency_floor",
        ],
    )?;
    let routes = c["routes"].as_object().ok_or("routes: expected object")?;
    let cfg = Config {
        max_queue: size(c, "max_queue")?,
        routes: routes
            .iter()
            .map(|(name, slots)| {
                let slots = slots
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("route slots: expected unsigned integer")?;
                Ok((name.clone(), slots))
            })
            .collect::<Result<_>>()?,
        batch_wait_ms: uint(c, "batch_wait_ms")?,
        epsilon: number(c, "epsilon")?,
        rethink_interval_ms: uint(c, "rethink_interval_ms")?,
        recency_floor: number(c, "recency_floor")?,
    };
    let records = root["records"]
        .as_array()
        .ok_or("records: expected array")?;
    if records.is_empty() || records.len() > MAX_RECORDS {
        return Err(format!("records must contain 1..{MAX_RECORDS} entries"));
    }
    let mut previous = 0;
    let mut ids = BTreeSet::new();
    let mut parsed = Vec::with_capacity(records.len());
    for (index, value) in records.iter().enumerate() {
        let parse_record = || -> Result<Record> {
            let kind = value
                .get("op")
                .and_then(Value::as_str)
                .ok_or("missing op")?;
            let keys: &[&str] = match kind {
                "submit" => &[
                    "at_ms", "op", "id", "coglet", "route", "score", "rank", "why",
                ],
                "poll" => &["at_ms", "op"],
                "complete" | "cancel" => &["at_ms", "op", "id"],
                _ => return Err("unknown op".into()),
            };
            let o = object(value, keys)?;
            let at_ms = uint(o, "at_ms")?;
            if at_ms < previous {
                return Err("recording clock regressed".into());
            }
            let op = match kind {
                "submit" => Op::Submit {
                    id: text(o, "id")?,
                    request: Request {
                        coglet: text(o, "coglet")?,
                        route: text(o, "route")?,
                        score: number(o, "score")?,
                        rank: uint(o, "rank")?,
                        why: text(o, "why")?,
                    },
                },
                "poll" => Op::Poll,
                "complete" => Op::Complete(text(o, "id")?),
                "cancel" => Op::Cancel(text(o, "id")?),
                _ => unreachable!(),
            };
            Ok(Record { at_ms, op })
        };
        let record = parse_record().map_err(|e| format!("record {index}: {e}"))?;
        match &record.op {
            Op::Submit { id, .. } => {
                identifier(id)?;
                if !ids.insert(id.clone()) {
                    return Err(format!("record {index}: reused local id"));
                }
            }
            Op::Complete(id) | Op::Cancel(id) => identifier(id)?,
            Op::Poll => (),
        }
        previous = record.at_ms;
        parsed.push(record);
    }
    Ok((cfg, parsed))
}

struct Active {
    coglet: String,
    ticket: Option<Ticket>,
}

fn counters(q: &ThinkQueue) -> Value {
    let s = q.stats();
    json!({"submitted": s.submitted, "dropped_below_epsilon": s.dropped_below_epsilon,
        "started": s.started, "completed": s.completed, "cancelled": s.cancelled,
        "queued": s.queued, "running": s.running})
}

fn replay(input: &Value) -> Result<Value> {
    let (cfg, records) = parse(input)?;
    let mut queue = ThinkQueue::new(cfg)
        .map_err(|e| e.to_string())?
        .with_wait_telemetry();
    // Local IDs belong to the recording, not the scheduler. Only an emitted Start
    // installs a real ticket, and completion never constructs a Ticket from input.
    let mut active: BTreeMap<String, Active> = BTreeMap::new();
    let mut by_coglet: BTreeMap<String, String> = BTreeMap::new();
    let mut events = Vec::with_capacity(records.len());
    for (index, record) in records.into_iter().enumerate() {
        let at = record.at_ms;
        let apply = || -> Result<Value> {
            Ok(match record.op {
                Op::Submit { id, request } => {
                    let coglet = request.coglet.clone();
                    let admission = queue.submit(at, request).map_err(|e| e.to_string())?;
                    let (kind, effective_score) = match admission {
                        Admission::Queued { effective_score } => {
                            by_coglet.insert(coglet.clone(), id.clone());
                            active.insert(
                                id.clone(),
                                Active {
                                    coglet,
                                    ticket: None,
                                },
                            );
                            ("queued", effective_score)
                        }
                        Admission::DroppedBelowEpsilon { effective_score } => {
                            ("dropped_below_epsilon", effective_score)
                        }
                    };
                    json!({"op": "submit", "id": id, "admission": kind, "effective_score": effective_score})
                }
                Op::Poll => {
                    let starts = queue.poll(at).map_err(|e| e.to_string())?;
                    let mut output = Vec::with_capacity(starts.len());
                    for s in starts {
                        let id = by_coglet.get(&s.coglet).ok_or("start has no local id")?;
                        active
                            .get_mut(id)
                            .ok_or("start has no active request")?
                            .ticket = Some(s.ticket);
                        output.push(json!({"id": id, "ticket": s.ticket.0, "coglet": s.coglet,
                            "route": s.route, "score": s.score, "effective_score": s.effective_score,
                            "why": s.why, "waited_ms": s.waited_ms,
                            "reason": match s.reason { StartReason::Idle => "idle", StartReason::BatchWait => "batch_wait" }}));
                    }
                    json!({"op": "poll", "starts": output})
                }
                Op::Complete(id) => {
                    let a = active.get(&id).ok_or("unknown or released completion id")?;
                    let ticket = a.ticket.ok_or("completion before start")?;
                    queue.complete(at, ticket).map_err(|e| e.to_string())?;
                    by_coglet.remove(&a.coglet);
                    active.remove(&id);
                    json!({"op": "complete", "id": id, "ticket": ticket.0})
                }
                Op::Cancel(id) => {
                    let a = active
                        .get(&id)
                        .ok_or("unknown or released cancellation id")?;
                    let cancelled = queue.cancel(at, &a.coglet).map_err(|e| e.to_string())?;
                    by_coglet.remove(&a.coglet);
                    active.remove(&id);
                    json!({"op": "cancel", "id": id, "cancelled": match cancelled {
                        Cancelled::Queued => "queued", Cancelled::Running => "running" }})
                }
            })
        };
        let mut event = apply().map_err(|e| format!("record {index}: {e}"))?;
        event["index"] = json!(index);
        event["at_ms"] = json!(at);
        event["next_wake_ms"] = json!(queue.next_wake());
        event["counters"] = counters(&queue);
        events.push(event);
    }
    let telemetry = queue.wait_telemetry().ok_or("missing wait telemetry")?;
    let waits: Vec<Value> = telemetry.quantiles().into_iter().map(|q| json!({
        "route": q.route, "why": q.why, "samples": q.samples, "p50_ms": q.p50_ms, "p99_ms": q.p99_ms,
    })).collect();
    Ok(
        json!({"version": 1, "mode": "offline_think_queue_replay", "events": events,
        "counters": counters(&queue), "wait_quantiles": waits,
        "wait_telemetry": {"dropped_keys": telemetry.dropped_keys(), "evicted_samples": telemetry.evicted_samples()}}),
    )
}

fn read_input(path: &Path) -> Result<Value> {
    // Refuse special files before open, then check the opened handle as well.
    // Input paths are caller-owned local files, not a hostile filesystem boundary.
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(format!(
            "input must be a regular file of at most {MAX_BYTES} bytes"
        ));
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("input must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("input byte limit exceeded".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid recording JSON: {e}"))
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or("usage: think_queue_replay RECORDING.json")?;
    if args.next().is_some() {
        return Err("usage: think_queue_replay RECORDING.json".into());
    }
    let report = replay(&read_input(Path::new(&path))?)?;
    // Buffer the entire report before the first stdout write. Malformed input or
    // any failed SDK operation therefore cannot produce a partial-success report.
    let mut bytes = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    std::io::stdout()
        .lock()
        .write_all(&bytes)
        .map_err(|e| e.to_string())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("think_queue_replay: {error}");
        std::process::exit(1);
    }
}
