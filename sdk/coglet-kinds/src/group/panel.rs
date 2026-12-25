//! What a group shows of itself: who is up, what is open and what went wrong lately.
//! Whoever reads it may not be allowed to read the state, so it has no request and no
//! reason of a failure, which may quote one.
use super::{Member, State, Status};
use crate::panel::{Level, Metric, Panel};
use crate::step::SECOND;
use serde_json::{Value, json};

const HOUR: u64 = 3600 * SECOND;

fn lately(times: &[u64], now: u64) -> usize {
    let recent = |at: &&u64| now.saturating_sub(**at) < HOUR;
    times.iter().filter(recent).count()
}

fn word(m: &Member) -> &'static str {
    match m.status {
        _ if m.stopped => "stopped",
        _ if m.helpless => "given up",
        Status::Creating => "creating",
        Status::Starting => "starting",
        Status::Up => "up",
        Status::GivenUp => "given up",
    }
}

/// `panel` with the sections of a group behind what it has.
pub(crate) fn show(panel: Panel, state: &State, now: u64) -> Panel {
    let is_lost = |m: &Member| m.status == Status::GivenUp || m.helpless;
    let all = || state.members.values().chain(state.guarded.values());
    let up = state.members.values().filter(|m| m.status == Status::Up);
    let up = up.count();
    let level = match () {
        _ if all().any(is_lost) => Level::Bad,
        _ if up < state.members.len() => Level::Warn,
        _ => Level::Ok,
    };
    let unassigned = state.requests.values().filter(|r| r.member.is_none());
    let raised = state.raised.values().filter(|r| r.is_open());
    let failures: usize = all().map(|m| lately(&m.failures, now)).sum();
    let items = [
        Metric::new("up", up)
            .label("Members up")
            .max(state.members.len() as f64)
            .level(level),
        Metric::new("open", state.requests.len()).label("Open requests"),
        Metric::new("unassigned", unassigned.count()).label("Waiting for a member"),
        Metric::new("raised", raised.count()).label("Raised, no answer yet"),
        Metric::new("failures", failures).label("Failures in an hour"),
    ];
    let row = |name: &str, m: &Member, open: Value| -> Vec<Value> {
        let failures = lately(&m.failures, now);
        let replaced = lately(&m.replacements, now);
        vec![
            json!(name),
            json!(word(m)),
            open,
            json!(failures),
            json!(replaced),
        ]
    };
    let members = state.members.iter().map(|(name, m)| {
        let open = state.requests.values().filter(|r| r.is_with(name)).count();
        row(name, m, json!(open))
    });
    // One it only looks after has a path of its own, and gets no requests.
    let guarded = state.guarded.values().filter(|m| !m.path.is_empty());
    let guarded = guarded.map(|m| row(&m.path, m, Value::Null));
    let columns = ["Coglet", "State", "Requests", "Failures", "Replaced"];
    panel
        .metrics("Group", items)
        .table("Looks after", &columns, members.chain(guarded))
}
