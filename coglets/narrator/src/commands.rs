//! Closed command wire and pure application over the existing `coglet-memory` diary SDK.
//! Nothing here narrates, cuts or plans itself: those algorithms stay in `sdk/memory`.
use coglet_guest_rust::HostError;
use coglet_memory::diary::Compaction;
use coglet_memory::diary::{
    Batch, Diary, DiaryInjection, Error, Outcome, Policy, RECENT_ENTRIES, RUNS_KEPT, RunCompletion,
    Trace, plan_compaction,
};
use serde::{Deserialize, Serialize};

pub const CONTRACT_VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u32,
    pub command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// A run finished: append its deterministic first-person entry.
    RunCompletion {
        run_id: String,
        coglet: String,
        outcome: Outcome,
        at_ms: u64,
        facts: Vec<String>,
    },
    /// A session starts: freeze the newest `lines` diary entries as an injection.
    SessionStart { lines: usize },
    /// Plan a whole-run compaction of `own`'s transcript and freeze its request bytes.
    Compact {
        own: String,
        #[serde(default)]
        runs_kept: Option<usize>,
        #[serde(default)]
        budget: Option<u64>,
        #[serde(default)]
        diary_lines: Option<usize>,
        batches: Vec<BatchWire>,
    },
    /// Explicit opt-in: plan exactly like `compact`, then stage one `llm.complete` request
    /// carrying the SDK prompt. Handled by `summarization`, never by `apply`.
    Summarize(SummarizeSpec),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummarizeSpec {
    pub own: String,
    /// The only sender whose `llm.reply` may complete this request (the host gateway).
    pub llm_sender: String,
    /// Routing model name; the host keeps keys, attribution, budget and authority.
    pub route: String,
    #[serde(default)]
    pub runs_kept: Option<usize>,
    #[serde(default)]
    pub budget: Option<u64>,
    #[serde(default)]
    pub diary_lines: Option<usize>,
    pub batches: Vec<BatchWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchWire {
    run_id: String,
    seq: u64,
    cost: u32,
    text: String,
}

/// Output file bodies; serialized once, never rewritten.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Output<'a> {
    DiaryInjection {
        step: u64,
        diary: &'a DiaryInjection,
        text: &'a str,
    },
    CompactionRequest {
        step: u64,
        cut: u64,
        summarized_runs: &'a [String],
        diary: &'a DiaryInjection,
        prompt: &'a str,
    },
    NoCompaction {
        step: u64,
    },
}

fn refuse(error: Error) -> HostError {
    match error {
        Error::Limit(_) => HostError::ResourceExhausted,
        _ => HostError::InvalidArgument,
    }
}

fn bytes(output: &Output<'_>) -> Result<Vec<u8>, HostError> {
    serde_json::to_vec(output).map_err(|_| HostError::InvalidArgument)
}

/// Apply one command at inbox position `step` (the trace step). Returns an output body
/// for commands that hand bytes to the host runner.
pub fn apply(
    step: u64,
    command: Command,
    diary: &mut Diary,
    trace: &mut Trace,
) -> Result<Option<Vec<u8>>, HostError> {
    match command {
        Command::RunCompletion {
            run_id,
            coglet,
            outcome,
            at_ms,
            facts,
        } => {
            diary
                .record_run(&RunCompletion {
                    run_id,
                    coglet,
                    outcome,
                    at_ms,
                    facts,
                })
                .map_err(refuse)?;
            Ok(None)
        }
        Command::SessionStart { lines } => {
            let text = trace.inject_diary(step, diary, lines).map_err(refuse)?;
            let Some(coglet_memory::diary::Record::DiaryInjection {
                diary: recorded, ..
            }) = trace.records().last()
            else {
                return Err(HostError::InvalidArgument);
            };
            bytes(&Output::DiaryInjection {
                step,
                diary: recorded,
                text: &text,
            })
            .map(Some)
        }
        Command::Compact {
            own,
            runs_kept,
            budget,
            diary_lines,
            batches,
        } => {
            let Some(plan) = plan(&own, runs_kept, budget, diary_lines, batches, diary)? else {
                return bytes(&Output::NoCompaction { step }).map(Some);
            };
            trace.record_compaction(step, &plan).map_err(refuse)?;
            bytes(&Output::CompactionRequest {
                step,
                cut: plan.cut as u64,
                summarized_runs: &plan.summarized_runs,
                diary: &plan.diary,
                prompt: &plan.prompt,
            })
            .map(Some)
        }
        // Staging a model request needs the host and ledger: see `summarization::stage`.
        Command::Summarize(_) => Err(HostError::InvalidArgument),
    }
}

pub(crate) fn no_compaction(step: u64) -> Result<Vec<u8>, HostError> {
    bytes(&Output::NoCompaction { step })
}

/// Whole-run planning shared by `compact` and `summarize`; the algorithm is the SDK's.
pub(crate) fn plan(
    own: &str,
    runs_kept: Option<usize>,
    budget: Option<u64>,
    diary_lines: Option<usize>,
    batches: Vec<BatchWire>,
    diary: &Diary,
) -> Result<Option<Compaction>, HostError> {
    let batches: Vec<Batch> = batches
        .into_iter()
        .map(|b| Batch {
            run_id: b.run_id,
            seq: b.seq,
            cost: b.cost,
            text: b.text,
        })
        .collect();
    let policy = Policy {
        runs_kept: runs_kept.unwrap_or(RUNS_KEPT),
        budget: budget.unwrap_or(u64::MAX),
        diary_lines: diary_lines.unwrap_or(RECENT_ENTRIES),
    };
    plan_compaction(&batches, own, diary, policy).map_err(refuse)
}
