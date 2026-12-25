//! What the coglets of a group cannot deal with, and what the group itself cannot:
//! handled by the policy, or raised further, and the answer brought back.
use super::{Group, Member, Policy, State, Status, find, guard::GUARDED, read};
use crate::contract::{Do, EXCEPTION, Failure, Handling, Outcome};
use crate::step::{Cx, Message, SECOND};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// An exception goes up again after this time until it is handled: whoever has it may
/// have been taken back to a state or code without it.
const REPEAT: u64 = 600 * SECOND;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Raised {
    /// As it goes up, with an id of this group and what its own caller calls the job.
    body: Value,
    source: Source,
    /// Kept while the job is open, for a member that asks once more.
    answer: Option<Value>,
    sent_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    /// The group cannot bring this one back, a member or a guarded coglet.
    Own { name: String },
    /// A member or a guarded coglet raised it as `id`, maybe about a request.
    Below {
        path: String,
        coglet: String,
        id: String,
        job: Option<u64>,
    },
}

impl Raised {
    pub(super) fn bytes(&self) -> usize {
        super::bytes(&self.body) + self.answer.as_ref().map_or(0, super::bytes)
    }
    fn job(&self) -> Option<u64> {
        match self.source {
            Source::Below { job, .. } => job,
            Source::Own { .. } => None,
        }
    }
}

/// The requests that wait for a decision.
pub(super) fn waiting(raised: &BTreeMap<String, Raised>) -> BTreeSet<u64> {
    let open = raised.values().filter(|r| r.answer.is_none());
    open.filter_map(Raised::job).collect()
}

fn refuse(cx: &mut Cx, to: &str, id: &str, code: &str, why: &str) {
    let failure = Failure {
        code: code.into(),
        message: why.into(),
        retryable: code == "resource_exhausted",
    };
    let (kind, body) = EXCEPTION.failed(id, failure);
    cx.send(to, kind, body);
}

fn answer(cx: &mut Cx, to: &str, id: &str, result: &Value) {
    let body = json!({"id": id, "result": result});
    cx.send(to, "exception.handled", body);
}

/// Whether the group has done all it may for a coglet.
fn is_lost(name: &str, m: &Member) -> bool {
    match name.starts_with(GUARDED) {
        // Before it was read, nobody knows whether it is one to guard.
        true => m.helpless && !m.path.is_empty(),
        false => m.status == Status::GivenUp,
    }
}

impl<P: Policy> Group<P> {
    /// A message about an exception, from above or from a coglet of this group.
    pub(super) fn exception(&self, state: &mut State, m: Message, cx: &mut Cx) {
        let Some(id) = m.body["id"].as_str() else {
            return cx.log(format!("{} from {} has no id", m.kind, m.from));
        };
        if m.kind == "exception.handled" {
            if self.config.raise_to.as_ref() == Some(&m.from) {
                self.handled(state, id, &m.body["result"], cx);
            }
            return;
        }
        let member = state.members.iter().find(|(_, x)| x.path == m.from);
        let member = member.map(|(name, _)| name.clone());
        if member.is_none() && !self.config.guards.contains(&m.from) {
            return cx.log(format!("ignored {} from {}", m.kind, m.from));
        }
        let same = |r: &Raised| {
            matches!(&r.source, Source::Below { coglet, id: theirs, .. }
                if *coglet == m.from_id && theirs == id)
        };
        let known = state.raised.iter().find(|(_, r)| same(r));
        let known = known.map(|(key, r)| (key.clone(), r.answer.clone()));
        if m.kind == "exception.withdrawn" {
            if let Some((key, _)) = known {
                self.withdraw(state, &key, cx);
            }
            return;
        }
        match known {
            Some((_, Some(result))) => return answer(cx, &m.from, id, &result),
            Some((_, None)) => return,
            None => {}
        }
        let mut body = m.body.clone();
        let mut job = None;
        if let (Some(name), Some(theirs)) = (&member, m.body["about"]["job"].as_str()) {
            let key = theirs.parse::<u64>().ok();
            let request = key.and_then(|key| state.requests.get(&key));
            let Some(request) = request.filter(|r| r.is_with(name)) else {
                return refuse(cx, &m.from, id, "not_found", "not a job of this coglet");
            };
            body["about"]["job"] = request.id.as_str().into();
            job = key;
        }
        let source = Source::Below {
            path: m.from.clone(),
            coglet: m.from_id.clone(),
            id: id.to_owned(),
            job,
        };
        if job.is_some() {
            let earlier = state.raised.iter_mut().find(|(_, r)| r.job() == job);
            if let Some((key, earlier)) = earlier {
                let another = matches!(&earlier.source, Source::Below { coglet, .. }
                    if *coglet != m.from_id);
                // The member that has the job now got stuck where the last one did.
                if another && earlier.body["kind"] == body["kind"] {
                    earlier.source = source;
                    if let Some(result) = &earlier.answer {
                        answer(cx, &m.from, id, result);
                    }
                    return;
                }
                let key = key.clone();
                self.withdraw(state, &key, cx);
            }
        }
        if let Some(handling) = self.config.policy.handle(&body) {
            let result = json!(Outcome::Ok(handling));
            return answer(cx, &m.from, id, &result);
        }
        if self.config.raise_to.is_none() {
            return refuse(cx, &m.from, id, "unavailable", "nobody to ask");
        }
        if state.bytes() + super::bytes(&body) > self.config.max_bytes {
            return refuse(cx, &m.from, id, "resource_exhausted", "too much is open");
        }
        raise(state, body, source);
    }

    /// The answer from above to an exception of this group.
    fn handled(&self, state: &mut State, id: &str, result: &Value, cx: &mut Cx) {
        let Some(raised) = state.raised.get_mut(id).filter(|r| r.answer.is_none()) else {
            return;
        };
        if result["error"]["retryable"] == true {
            return raised.sent_at = Some(cx.now);
        }
        match raised.source.clone() {
            Source::Own { name } => {
                state.raised.remove(id);
                let handling = serde_json::from_value::<Outcome<Handling>>(result.clone());
                let again = matches!(&handling,
                    Ok(Outcome::Ok(d)) if matches!(d.what, Do::Continue | Do::Retry));
                cx.log(format!("{name}: {result}"));
                let Some(member) = find(&name, &mut state.members, &mut state.guarded) else {
                    return;
                };
                if !again {
                    return member.left = true;
                }
                member.failures.clear();
                member.replacements.clear();
                member.tries = 0;
                member.helpless = false;
                member.status = Status::Starting;
                read(&name, member, cx);
            }
            Source::Below {
                path,
                coglet,
                id: theirs,
                job,
            } => {
                raised.answer = Some(result.clone());
                if job.is_none() {
                    state.raised.remove(id);
                }
                // Its time to do the job goes on from here.
                if let Some(request) = job.and_then(|job| state.requests.get_mut(&job)) {
                    request.given_at = cx.now;
                }
                // Another one that takes over asks again and gets it then.
                let mut ours = state.members.values().chain(state.guarded.values());
                if ours.any(|m| m.coglet == coglet) {
                    answer(cx, &path, &theirs, result);
                }
            }
        }
    }

    fn withdraw(&self, state: &mut State, id: &str, cx: &mut Cx) {
        let raised = state.raised.remove(id);
        let open = raised.is_some_and(|r| r.answer.is_none() && r.sent_at.is_some());
        if let (true, Some(to)) = (open, &self.config.raise_to) {
            cx.send(to, "exception.withdrawn", json!({"id": id}));
        }
    }

    /// Raises what is new, withdraws what is over, and repeats what nobody answered.
    pub(super) fn escalate(&self, state: &mut State, cx: &mut Cx) {
        // An answer is about one trouble only.
        for (name, member) in &mut state.members {
            member.left &= is_lost(name, member);
        }
        for member in state.guarded.values_mut() {
            member.left &= member.helpless;
        }
        let guarded = state.guarded.iter();
        let guarded = guarded.map(|(coglet, m)| (format!("{GUARDED}{coglet}"), m));
        let all = state.members.iter().map(|(name, m)| (name.clone(), m));
        let lost = all.chain(guarded);
        let lost = lost.filter(|(name, m)| is_lost(name, m) && !m.left);
        let mut lost: BTreeMap<_, _> = lost
            .map(|(name, m)| (name, (m.path.clone(), m.reason.clone())))
            .collect();
        let ours = |path: &String| {
            self.config.guards.contains(path) || state.members.values().any(|m| m.path == *path)
        };
        let over = |r: &Raised| match &r.source {
            Source::Own { name } => !lost.contains_key(name),
            Source::Below { job: Some(job), .. } => !state.requests.contains_key(job),
            Source::Below { path, .. } => !ours(path),
        };
        let over = state.raised.iter().filter(|(_, r)| over(r));
        for id in over.map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            self.withdraw(state, &id, cx);
        }
        let Some(to) = &self.config.raise_to else {
            return self.nobody(state, cx);
        };
        for raised in state.raised.values() {
            if let Source::Own { name } = &raised.source {
                lost.remove(name);
            }
        }
        for (name, (path, reason)) in lost {
            let message = format!("It keeps failing and was given up. The last time: {reason}");
            let body = json!({"about": {"coglet": path}, "kind": "fault", "message": message});
            raise(state, body, Source::Own { name });
        }
        for (id, raised) in &mut state.raised {
            let due = raised.sent_at.is_none_or(|at| cx.now >= at + REPEAT);
            if due && raised.answer.is_none() {
                raised.sent_at = Some(cx.now);
                let mut body = raised.body.clone();
                body["id"] = id.as_str().into();
                cx.send(to, "exception.raised", body);
            }
        }
    }

    /// The configuration no longer says whom to ask.
    fn nobody(&self, state: &mut State, cx: &mut Cx) {
        state.raised.retain(|_, r| {
            if r.answer.is_some() {
                return true;
            }
            if let Source::Below { path, id, .. } = &r.source {
                refuse(cx, path, id, "unavailable", "nobody to ask");
            }
            false
        });
    }
}

fn raise(state: &mut State, body: Value, source: Source) {
    let id = format!("x{}", state.next);
    state.next += 1;
    let raised = Raised {
        body,
        source,
        answer: None,
        sent_at: None,
    };
    state.raised.insert(id, raised);
}

#[cfg(test)]
mod tests;
