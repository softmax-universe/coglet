//! How often a group asks its members whether they still take steps.
use super::{BEAT, Config, Group, Member, Policy, State, Status, raise};
use crate::step::Cx;

impl<P: Policy> Group<P> {
    /// How long to wait for the next beat.
    pub(super) fn pace(&self, state: &State, now: u64) -> u64 {
        let Config {
            heartbeat_us: busy,
            idle_heartbeat_us: idle,
            open_heartbeat_us: open,
            ..
        } = self.config;
        let well = |m: &Member| match m.status {
            Status::Up => m.unanswered == 0,
            Status::GivenUp => true,
            Status::Creating | Status::Starting => false,
        };
        // Beats have to prove a guarded coglet's code and find out when it is free.
        let guarded_well = |m: &Member| {
            m.stopped
                || m.left
                || (m.status == Status::Up && well(m) && m.good.as_ref() == Some(&m.have))
        };
        let quiet = !state.active
            && state.items.is_empty()
            && state.stopping.is_empty()
            && state.members.values().all(well)
            && state.guarded.values().all(guarded_well);
        if !quiet {
            return busy;
        }
        // A request that takes too long is taken back on a beat.
        let waiting = raise::waiting(state);
        let given = state.requests.iter().filter(|(k, _)| !waiting.contains(k));
        let given = given.map(|(_, r)| r).filter(|r| r.member.is_some());
        let patience = self.config.policy.patience().saturating_add(1);
        let late = given.map(|r| r.given_at.saturating_add(patience)).min();
        // So is an answer that was put off given on one.
        let next = late.into_iter().chain(raise::next_answer(state)).min();
        let next = next.map_or(u64::MAX, |at| at.saturating_sub(now));
        let has_work = state.requests.values().any(|r| r.member.is_some());
        let open = open.filter(|_| has_work).unwrap_or(u64::MAX);
        let idle = idle.unwrap_or(busy.saturating_mul(10));
        idle.min(open).min(next).max(busy)
    }
}

pub(super) fn next_beat(state: &mut State, wait: u64, cx: &mut Cx) {
    state.next_beat = cx.now.saturating_add(wait);
    cx.timer(BEAT, wait);
}
