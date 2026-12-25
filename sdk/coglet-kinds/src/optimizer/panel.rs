//! What an optimizer shows of itself: the trial that runs, and its group. Revisions
//! are shown, the reasons of a verdict are not: they go to whoever proposed the code.
use super::{Stage, State, Tally, given_up};
use crate::panel::{Level, Metric, Panel};
use serde_json::{Value, json};

/// Characters of a revision.
const SHORT: usize = 12;

fn short(revision: &str) -> String {
    let digits = revision.rsplit(':').next().unwrap_or_default();
    match digits {
        "" => "none yet".into(),
        _ => digits.chars().take(SHORT).collect(),
    }
}

/// The optimizer's own sections. Those of its group go behind them.
pub(super) fn show(state: &State) -> Panel {
    let stage = state.trial.as_ref().map_or("no trial", |t| match t.stage {
        Stage::Before => "measuring the live code",
        Stage::Trying => "trying new code",
        Stage::Draining => "ending a trial",
    });
    let lost = given_up(state);
    let items = [
        Metric::new("stage", stage)
            .label("Now")
            .level(if lost { Level::Bad } else { Level::Ok }),
        Metric::new("waiting", state.waiting.len()).label("Proposals waiting"),
        Metric::new("unscored", state.unscored.len()).label("Answers without a score"),
    ];
    let live = short(&state.live);
    let panel = Panel::new().metrics("Optimizer", items);
    // Once it is decided, the live code may be the one that was on trial.
    let trial = state.trial.as_ref().filter(|t| t.stage != Stage::Draining);
    match trial {
        None => panel.facts("Code", [("Live", live)]),
        Some(t) => {
            let row = |side: &str, code: String, tally: &Tally| -> Vec<Value> {
                let (score, ms) = match tally.count {
                    0 => (Value::Null, Value::Null),
                    _ => (
                        json!(tally.mean_score()),
                        json!((tally.mean_time_us() as f64 / 100.0).round() / 10.0),
                    ),
                };
                vec![json!(side), json!(code), json!(tally.count), score, ms]
            };
            let rows = [
                row("live", live, &t.live),
                row("trial", short(&t.proposed.revision), &t.trial),
            ];
            let columns = ["Side", "Code", "Results", "Mean score", "Mean time, ms"];
            panel.table("Trial", &columns, rows)
        }
    }
}
