//! Offline, bounded consumer of `diary::plan_compaction`; see diary_compaction.md.
use coglet_memory::diary::{self, Batch, Diary, Policy, Record, Trace};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DIARY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TRANSCRIPT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BATCH_BYTES: usize = 64 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptBatch {
    pub run_id: String,
    pub seq: u64,
    pub cost: u32,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutPolicy {
    pub runs_kept: usize,
    pub budget: u64,
    pub diary_lines: usize,
}

impl From<CutPolicy> for Policy {
    fn from(p: CutPolicy) -> Self {
        Self {
            runs_kept: p.runs_kept,
            budget: p.budget,
            diary_lines: p.diary_lines,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub version: u32,
    pub cut: usize,
    pub summarized_runs: Vec<String>,
    pub summarized_batches: usize,
    pub retained_runs: usize,
    pub retained_cost: u64,
    /// None means no whole run could be summarized. No summary is generated.
    pub summarizer_prompt: Option<String>,
    pub retained_tail: Vec<TranscriptBatch>,
    /// Canonical `diary::Trace` JSONL, not a newly defined trace protocol.
    pub frozen_trace: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Plan {
        diary_snapshot: String,
        own: String,
        step: u64,
        transcript: Vec<TranscriptBatch>,
        policy: CutPolicy,
    },
    Replay {
        diary_snapshot: String,
        own: String,
        step: u64,
        transcript: Vec<TranscriptBatch>,
        policy: CutPolicy,
        artifact: Artifact,
    },
}

fn fail(error: impl std::fmt::Debug) -> String {
    format!("diary compaction refused: {error:?}")
}

fn validate(
    snapshot: &str,
    own: &str,
    transcript: &[TranscriptBatch],
    policy: CutPolicy,
) -> Result<(Diary, Vec<Batch>), String> {
    if snapshot.len() > MAX_DIARY_BYTES {
        return Err(fail("diary byte limit"));
    }
    if own.is_empty() || own.len() > diary::MAX_ID_BYTES || own.chars().any(char::is_control) {
        return Err(fail("invalid own coglet"));
    }
    if policy.runs_kept == 0
        || policy.runs_kept > diary::MAX_BATCHES
        || policy.diary_lines > diary::RECENT_ENTRIES
    {
        return Err(fail("policy count limit"));
    }
    if transcript.len() > diary::MAX_BATCHES {
        return Err(fail("batch count limit"));
    }
    let mut total = 0usize;
    for (i, batch) in transcript.iter().enumerate() {
        total = total
            .checked_add(batch.text.len())
            .ok_or_else(|| fail("byte overflow"))?;
        if batch.text.len() > MAX_BATCH_BYTES || total > MAX_TRANSCRIPT_BYTES {
            return Err(fail("transcript byte limit"));
        }
        if i > 0 && transcript[i - 1].run_id == batch.run_id && transcript[i - 1].seq >= batch.seq {
            return Err(fail("batch sequence must increase within a run"));
        }
    }
    let diary = Diary::parse(snapshot.as_bytes()).map_err(fail)?;
    let batches: Vec<_> = transcript
        .iter()
        .map(|b| Batch {
            run_id: b.run_id.clone(),
            seq: b.seq,
            cost: b.cost,
            text: b.text.clone(),
        })
        .collect();
    // Also validates every run ID and rejects interleaving, even on no-op plans.
    diary::select_cut(&batches, policy.runs_kept, policy.budget).map_err(fail)?;
    Ok((diary, batches))
}

fn build(
    diary: &Diary,
    own: &str,
    step: u64,
    transcript: &[TranscriptBatch],
    batches: &[Batch],
    policy: CutPolicy,
) -> Result<Artifact, String> {
    let plan = diary::plan_compaction(batches, own, diary, policy.into()).map_err(fail)?;
    let mut trace = Trace::new();
    let (cut, summarized_runs, prompt) = if let Some(plan) = plan {
        trace.record_compaction(step, &plan).map_err(fail)?;
        (plan.cut, plan.summarized_runs, Some(plan.prompt))
    } else {
        (0, Vec::new(), None)
    };
    let tail = &transcript[cut..];
    let retained_runs = tail
        .iter()
        .enumerate()
        .filter(|(i, b)| *i == 0 || tail[*i - 1].run_id != b.run_id)
        .count();
    Ok(Artifact {
        version: 1,
        cut,
        summarized_runs,
        summarized_batches: cut,
        retained_runs,
        retained_cost: tail.iter().map(|b| u64::from(b.cost)).sum(),
        summarizer_prompt: prompt,
        retained_tail: tail.to_vec(),
        frozen_trace: String::from_utf8(trace.freeze()).map_err(fail)?,
    })
}

fn replay(
    diary: &Diary,
    own: &str,
    step: u64,
    transcript: &[TranscriptBatch],
    batches: &[Batch],
    policy: CutPolicy,
    artifact: &Artifact,
) -> Result<Artifact, String> {
    // Thaw canonical bytes and verify the full supplied snapshot before trusting a range.
    let trace = Trace::thaw(artifact.frozen_trace.as_bytes()).map_err(fail)?;
    trace.replay(diary).map_err(fail)?;
    let frozen_diary = match trace.records() {
        [] if artifact.cut == 0 => Diary::new(),
        [
            Record::Compaction {
                step: s,
                cut,
                diary: boundary,
            },
        ] if *s == step && *cut == artifact.cut as u64 => {
            if boundary.count > diary::RECENT_ENTRIES as u64 {
                return Err(fail("frozen diary count limit"));
            }
            let end = boundary
                .first
                .checked_add(boundary.count)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| fail("frozen diary range overflow"))?;
            // Replan using the original diary prefix, not the live recent tail. The
            // expected artifact comparison below also checks policy/range agreement.
            let entries = diary
                .entries()
                .get(..end)
                .ok_or_else(|| fail("frozen diary range"))?;
            let mut bytes = Vec::new();
            for entry in entries {
                bytes.extend(serde_json::to_vec(entry).map_err(fail)?);
                bytes.push(b'\n');
            }
            Diary::parse(&bytes).map_err(fail)?
        }
        _ => {
            return Err(fail(
                "expected one compaction boundary or an empty no-op trace",
            ));
        }
    };
    let expected = build(&frozen_diary, own, step, transcript, batches, policy)?;
    if &expected != artifact {
        return Err(fail(
            "artifact does not match frozen boundary and supplied transcript/policy",
        ));
    }
    Ok(expected)
}

/// Produce the complete canonical artifact in memory. Errors never yield report bytes.
pub fn process(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(fail("input byte limit"));
    }
    let request: Request = serde_json::from_slice(input).map_err(fail)?;
    let artifact = match request {
        Request::Plan {
            diary_snapshot,
            own,
            step,
            transcript,
            policy,
        } => {
            let (diary, batches) = validate(&diary_snapshot, &own, &transcript, policy)?;
            build(&diary, &own, step, &transcript, &batches, policy)?
        }
        Request::Replay {
            diary_snapshot,
            own,
            step,
            transcript,
            policy,
            artifact,
        } => {
            let (diary, batches) = validate(&diary_snapshot, &own, &transcript, policy)?;
            replay(&diary, &own, step, &transcript, &batches, policy, &artifact)?
        }
    };
    let mut output = serde_json::to_vec(&artifact).map_err(fail)?;
    output.push(b'\n');
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(fail("output byte limit"));
    }
    Ok(output)
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or_else(|| "usage: diary_compaction REQUEST.json".to_string())?;
    if args.next().is_some() {
        return Err("usage: diary_compaction REQUEST.json".into());
    }
    let file = std::fs::File::open(path).map_err(fail)?;
    let mut input = Vec::new();
    file.take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(fail)?;
    let output = process(&input)?;
    std::io::stdout().lock().write_all(&output).map_err(fail)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
