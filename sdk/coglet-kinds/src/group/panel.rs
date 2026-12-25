//! What a group shows of itself: who is up, what is open and what went wrong lately.
//! Whoever reads it may not be allowed to read the state, so it has no request and no
//! reason of a failure, which may quote one.
use super::guard::GUARDED;
use super::{Config, Member, State, Status};
use crate::panel::{Level, Metric, Panel};
use crate::step::SECOND;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HOUR: u64 = 3600 * SECOND;

pub(super) fn is_recent(at: u64, now: u64) -> bool {
    now.saturating_sub(at) < HOUR
}

fn lately(times: &[u64], now: u64) -> usize {
    times.iter().filter(|at| is_recent(**at, now)).count()
}

/// How a coglet is, and whether somebody should look at it.
fn word(m: &Member, state: &State) -> (&'static str, Level) {
    match m.status {
        _ if m.stopped => ("stopped", Level::Ok),
        // Whoever was asked wants it that way.
        Status::GivenUp | Status::Starting if m.left => ("left down", Level::Ok),
        Status::GivenUp => ("given up", Level::Bad),
        Status::Creating if state.rejected.contains(&m.want) => ("refused", Level::Bad),
        Status::Creating => ("creating", Level::Warn),
        Status::Starting if m.helpless => ("given up", Level::Bad),
        Status::Starting => ("starting", Level::Warn),
        Status::Up if m.helpless => ("on probation", Level::Warn),
        Status::Up => ("up", Level::Ok),
    }
}

fn worst(levels: impl Iterator<Item = Level>) -> Level {
    levels.fold(Level::Ok, |worst, level| match (worst, level) {
        (Level::Bad, _) | (_, Level::Bad) => Level::Bad,
        (Level::Warn, _) | (_, Level::Warn) => Level::Warn,
        _ => Level::Ok,
    })
}

/// `panel` with the sections of a group behind what it has.
pub(crate) fn show<P>(panel: Panel, config: &Config<P>, state: &State, now: u64) -> Panel {
    // Every wake pays for this, so it goes over the requests once.
    let mut load: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unassigned = 0;
    for request in state.requests.values() {
        match &request.member {
            Some((name, _)) => *load.entry(name).or_default() += 1,
            None => unassigned += 1,
        }
    }
    // Older code kept a guarded coglet among the members.
    let members = state.members.iter();
    let members: Vec<_> = members
        .filter(|(name, _)| !name.starts_with(GUARDED))
        .map(|(name, m)| (name.as_str(), Some(m)))
        .collect();
    // One it only looks after goes by its path. It may be gone or never have been there.
    let known: BTreeMap<&str, &Member> = state
        .guarded
        .values()
        .map(|m| (m.path.as_str(), m))
        .collect();
    let guards = config.guards.iter();
    let guards: Vec<_> = guards
        .map(|path| (path.as_str(), known.get(path.as_str()).copied()))
        .collect();

    let look = |m: Option<&Member>| m.map_or(("not found", Level::Warn), |m| word(m, state));
    let up = |name: &'static str, label: &str, all: &[(&str, Option<&Member>)]| {
        let is_up = |m: &Option<&Member>| m.is_some_and(|m| m.status == Status::Up && !m.stopped);
        let up = all.iter().filter(|(_, m)| is_up(m)).count();
        Metric::new(name, up)
            .label(label)
            .max(all.len() as f64)
            .level(worst(all.iter().map(|(_, m)| look(*m).1)))
    };
    let mut items = Vec::new();
    if !members.is_empty() || guards.is_empty() {
        items.push(up("up", "Members up", &members));
    }
    items.push(Metric::new("open", state.requests.len()).label("Open requests"));
    if !guards.is_empty() {
        items.push(up("guarded", "Guarded coglets up", &guards));
    }
    // Nobody else hears of code that the owner installed and that does not run.
    let refused = |revision: &String| state.rejected.contains(revision);
    let refused = config.members.iter().filter(|w| refused(&w.revision));
    let refused = refused.count();
    if refused > 0 {
        let refused = Metric::new("refused", refused).label("Members whose new code was refused");
        items.push(refused.level(Level::Warn));
    }
    let raised = state.raised.values().filter(|r| r.is_asked()).count();
    items.extend([
        Metric::new("unassigned", unassigned).label("Waiting for a member"),
        Metric::new("raised", raised).label("Raised, no answer yet"),
        Metric::new("failures", lately(&state.faults, now)).label("Failures in an hour"),
    ]);

    let rows = members.iter().map(|(name, m)| (*name, *m, true));
    let rows = rows.chain(guards.iter().map(|(path, m)| (*path, *m, false)));
    let rows = rows.map(|(name, m, is_member)| -> Vec<Value> {
        // One that is only guarded gets no requests.
        let open = is_member.then(|| load.get(name).copied().unwrap_or(0));
        vec![
            json!(name),
            json!(look(m).0),
            json!(open),
            json!(m.map(|m| lately(&m.failures, now))),
            json!(m.map(|m| lately(&m.replacements, now))),
        ]
    });
    let columns = ["Coglet", "State", "Requests", "Failures", "Replaced"];
    panel
        .metrics("Group", items)
        .table("Looks after", &columns, rows)
}
