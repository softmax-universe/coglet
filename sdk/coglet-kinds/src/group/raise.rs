//! What the coglets of a group cannot deal with, and what the group itself cannot:
//! handled by the policy, or raised further, and the answer brought back.
use super::{
    Group, Member, Policy, Served, State, Status, find, guard::GUARDED, read, requests::meant,
};
use crate::contract::{self, About, Do, EXCEPTION, Failure, Handling, Outcome, Trouble};
use crate::step::{Cx, Message, SECOND};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// An exception goes up again after this time until it is handled: whoever has it may
/// have been taken back to a state or code without it.
const REPEAT: u64 = 600 * SECOND;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Raised {
    /// As it goes up, with an id of this group, and with the job as its own caller
    /// calls it.
    body: Value,
    source: Source,
    /// Kept while the job is open, for a member that asks once more.
    answer: Option<Value>,
    /// To whom it went last, and when.
    sent: Option<(String, u64)>,
    /// Identity evidence present before the first send. Never learned from an answer
    /// or filled in when replaying a path-only record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<Binding>,
    /// Last binding probe, separate from `sent`: probing is not sending the
    /// question and must not turn an unsent question into a legacy record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding_probe: Option<(String, u64)>,
    /// The answer of the policy. It stays here after it was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ours: Option<Ours>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Binding {
    route: String,
    coglet: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Ours {
    /// When the member asked first.
    since: u64,
    /// When to give it.
    at: u64,
    result: Value,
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
        super::bytes(&self.body)
            + self.answer.as_ref().map_or(0, super::bytes)
            + self
                .ours
                .as_ref()
                .map_or(0, |ours| super::bytes(&ours.result))
    }
    fn is_about_a_request(&self) -> bool {
        matches!(self.source, Source::Below { job: Some(_), .. })
    }
    fn is_open(&self) -> bool {
        self.answer.is_none()
    }
    /// Whether somebody above has to answer it, and not the policy after a while.
    pub(super) fn is_asked(&self) -> bool {
        self.is_open() && self.ours.is_none()
    }
    /// Whether it asks the same. The rest may differ from one time to the next.
    fn asks(&self, body: &Value) -> bool {
        ["about", "caller", "kind", "message", "needs", "options"]
            .iter()
            .all(|key| self.body[*key] == body[*key])
    }
}

/// Whether the coglet is the member that has the request.
fn has(state: &State, coglet: &str, job: u64) -> bool {
    let with = state.requests.get(&job).and_then(|r| r.member.as_ref());
    let member = with.and_then(|(name, _)| state.members.get(name));
    member.is_some_and(|m| m.coglet == coglet)
}

/// The requests whose member waits for a decision.
pub(super) fn waiting(state: &State) -> BTreeSet<u64> {
    let open = state.raised.values().filter(|r| r.is_open());
    let jobs = open.filter_map(|r| match &r.source {
        Source::Below {
            coglet,
            job: Some(job),
            ..
        } => has(state, coglet, *job).then_some(*job),
        _ => None,
    });
    jobs.collect()
}

/// When the next answer of the policy is to be given.
pub(super) fn next_answer(state: &State) -> Option<u64> {
    let open = state.raised.values().filter(|r| r.is_open());
    open.filter_map(|r| Some(r.ours.as_ref()?.at)).min()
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

/// Counts a request as one its member couldn't do. Its end may come much later, or it is
/// done only because somebody helped, and whoever compares code would see just the others.
fn needs_help(state: &mut State, job: Option<u64>) {
    let Some(request) = job.and_then(|job| state.requests.get_mut(&job)) else {
        return;
    };
    let Some((name, code)) = request.member.as_ref().filter(|_| !request.helped) else {
        return;
    };
    if state.members.get(name).is_some_and(|m| m.have == *code) {
        state.served.push(Served {
            code: code.clone(),
            given_at: request.given_at,
            request: request.body.clone(),
            answer: None,
        });
        request.helped = true;
    }
}

impl<P: Policy> Group<P> {
    /// Bind only questions never yet sent, using the host-attested response to
    /// our health probe at the configured supervisor route. No historical upgrade.
    pub(super) fn bind_unsent(&self, state: &mut State, m: &Message) {
        if m.kind == crate::step::PONG
            && m.body["id"] == "group.raise_binding"
            && self.config.raise_to.as_ref() == Some(&m.from)
            && !m.from_id.is_empty()
        {
            for raised in state.raised.values_mut().filter(|r| {
                r.sent.is_none() || r.binding.as_ref().is_some_and(|b| b.route != m.from)
            }) {
                raised.binding = Some(Binding {
                    route: m.from.clone(),
                    coglet: m.from_id.clone(),
                });
            }
        }
    }

    /// A message about an exception, from above or from a coglet of this group.
    pub(super) fn exception(&self, state: &mut State, m: Message, cx: &mut Cx) {
        let Some(id) = m.body["id"].as_str() else {
            return cx.log(format!("{} from {} has no id", m.kind, m.from));
        };
        if m.kind == "exception.handled" {
            return self.handled(state, &m, id, &m.body["result"], cx);
        }
        let member = state
            .members
            .iter()
            .find(|(_, x)| !x.coglet.is_empty() && x.coglet == m.from_id);
        let member = member.map(|(name, _)| name.clone());
        if member.is_none() && !self.config.guards.contains(&m.from) {
            return cx.log(format!("ignored {} from {}", m.kind, m.from));
        }
        let known = state.raised.iter().find(|(_, r)| {
            matches!(&r.source, Source::Below { coglet, id: theirs, .. }
                if *coglet == m.from_id && theirs == id)
        });
        let known = known.map(|(key, r)| (key.clone(), r.clone()));
        if m.kind == "exception.withdrawn" {
            if let Some((key, _)) = known {
                self.withdraw(state, &key, cx);
            }
            return;
        }
        let read = serde_json::from_value::<contract::Raised>(m.body.clone());
        let read = match read {
            Ok(read) => read,
            Err(e) => return refuse(cx, &m.from, id, "invalid_argument", &e.to_string()),
        };
        let mut body = m.body.clone();
        let mut job = None;
        if let (About::Job(theirs), None) = (&read.about, &read.caller) {
            if let Some(name) = &member {
                let key = meant(&state.requests, theirs);
                let request = key.and_then(|key| state.requests.get(&key));
                if request.is_some_and(|r| r.member.is_none()) {
                    // It was taken from it and may come back, so that is no answer yet.
                    return cx.log(format!("{} from {name} about waiting work", m.kind));
                }
                let Some(request) = request.filter(|r| r.is_with(name)) else {
                    return refuse(cx, &m.from, id, "not_found", "not a job of this coglet");
                };
                body["about"]["job"] = request.id.as_str().into();
                body["caller"] = request.from.as_str().into();
                job = key;
            } else {
                // The jobs of a guarded coglet are none of this group.
                body["caller"] = m.from.as_str().into();
            }
        }
        let mut since = cx.now;
        if let Some((key, known)) = known {
            if matches!(known.source, Source::Below { job: of, .. } if of != job) {
                // It could not tell which of the two an answer is for.
                let why = "the id of an exception about something else";
                return refuse(cx, &m.from, id, "invalid_argument", why);
            }
            let put_off = known.ours.as_ref().filter(|_| known.is_open());
            if let Some(ours) = put_off {
                // Decided anew, as the rest may differ, but the pause does not begin again,
                // or a member that says it differently each time would wait for ever.
                since = ours.since;
            } else if known.asks(&body) {
                if let Some(result) = &known.answer {
                    answer(cx, &m.from, id, result);
                }
                return;
            }
            self.withdraw(state, &key, cx);
        }
        let source = Source::Below {
            path: m.from.clone(),
            coglet: m.from_id.clone(),
            id: id.to_owned(),
            job,
        };
        // Those of members that had the job before.
        let earlier = state.raised.iter().filter(|(_, r)| {
            matches!(&r.source, Source::Below { coglet, job: Some(of), .. }
                if job == Some(*of) && *coglet != m.from_id)
        });
        let earlier: Vec<_> = earlier
            // The policy decides anew each time, or tries would never be used up.
            .map(|(key, r)| {
                let same = r.asks(&body) && (r.is_open() || r.ours.is_none());
                (key.clone(), same, r.is_open())
            })
            .collect();
        let same = earlier.iter().find(|(_, same, _)| *same);
        if let Some(raised) = same.and_then(|(key, ..)| state.raised.get_mut(key)) {
            // It got stuck where the last one did.
            raised.source = source;
            let ours = raised.ours.is_some();
            if let Some(result) = &raised.answer {
                answer(cx, &m.from, id, result);
            }
            if read.kind == Trouble::Stuck && !ours {
                needs_help(state, job);
            }
            return;
        }
        for (key, ..) in earlier.iter().filter(|(.., open)| *open) {
            self.withdraw(state, key, cx);
        }
        let request = job.and_then(|job| state.requests.get(&job));
        let ours = request.and_then(|request| {
            let given = request.handled.get(&read.kind).copied().unwrap_or(0);
            // Later ones don't count, or two that are said again and again would push each
            // other to the longer pause.
            let due = state.raised.values().filter(|r| {
                let of = matches!(&r.source, Source::Below { job: of, .. } if *of == job);
                let earlier = r.ours.as_ref().is_some_and(|ours| ours.since <= since);
                of && r.is_open() && earlier && r.body["kind"] == body["kind"]
            });
            let before = given + due.count();
            let (at, handling) = self.config.policy.handle(&read, before, since)?;
            let result = json!(Outcome::Ok(handling));
            Some(Ours { since, at, result })
        });
        if let (Some(name), Some(key), Trouble::Stuck) = (&member, job, read.kind)
            && ours.is_none()
            && self.is_open_to_others(state, name)
        {
            // It can't do it, also not with new tries. Another member may, with tries of its
            // own, so no need to ask anybody.
            if let Some(request) = state.requests.get_mut(&key) {
                request.handled.remove(&Trouble::Stuck);
            }
            return self.take_back(state, |k, _| k == key, cx);
        }
        if ours.is_none() && self.config.raise_to.is_none() {
            return refuse(cx, &m.from, id, "unavailable", "nobody to ask");
        }
        if state.bytes() + super::bytes(&body) > self.config.max_bytes {
            return refuse(cx, &m.from, id, "resource_exhausted", "too much is open");
        }
        if read.kind == Trouble::Stuck && ours.is_none() {
            needs_help(state, job);
        }
        raise(state, body, source, ours);
    }

    /// Gives an answer to the coglet that raised it, if it still has use for it.
    fn give(state: &mut State, id: &str, result: &Value, cx: &mut Cx) {
        let Some(Source::Below {
            path,
            coglet,
            id: theirs,
            job,
        }) = state.raised.get(id).map(|r| r.source.clone())
        else {
            return;
        };
        // One that lost the job has none, and another one that takes over asks again.
        let member = state
            .members
            .values()
            .chain(state.guarded.values())
            .find(|m| !m.coglet.is_empty() && m.coglet == coglet);
        let route = member.map(|m| m.path.clone());
        let has = route.is_some() && job.is_none_or(|job| has(state, &coglet, job));
        let kind = |r: &Raised| serde_json::from_value(r.body["kind"].clone()).ok();
        let ours = state.raised.get(id).filter(|r| r.ours.is_some());
        let ours = ours.and_then(kind);
        match state.raised.get_mut(id) {
            Some(raised) if job.is_some() && result.get("ok").is_some() => {
                raised.answer = Some(result.clone());
            }
            _ => drop(state.raised.remove(id)),
        }
        if !has {
            return;
        }
        // Its time to do the job goes on from here.
        if let Some(request) = job.and_then(|job| state.requests.get_mut(&job)) {
            request.given_at = cx.now;
            if let Some(kind) = ours {
                *request.handled.entry(kind).or_default() += 1;
            }
        }
        answer(cx, route.as_deref().unwrap_or(&path), &theirs, result);
    }

    /// The answer to an exception of this group from whoever it was sent to.
    fn handled(&self, state: &mut State, message: &Message, id: &str, result: &Value, cx: &mut Cx) {
        let raised = state.raised.get(id).filter(|r| r.is_open());
        let Some(raised) = raised else {
            return;
        };
        let Some(binding) = &raised.binding else {
            return cx.log(format!("legacy_binding_missing: {id}"));
        };
        let raised = Some(raised).filter(|r| {
            !binding.coglet.is_empty()
                && binding.coglet == message.from_id
                && r.sent.as_ref().is_some_and(|(to, _)| *to == binding.route)
                && self.config.raise_to.as_ref() == Some(&binding.route)
        });
        let Some(source) = raised.map(|r| r.source.clone()) else {
            return;
        };
        if let Source::Below { coglet, .. } = &source {
            let known = state
                .members
                .values()
                .chain(state.guarded.values())
                .any(|m| !m.coglet.is_empty() && m.coglet == *coglet);
            if !known {
                return cx.log(format!("source_binding_missing: {id}"));
            }
        }
        let decided = match serde_json::from_value::<Outcome<Handling>>(result.clone()) {
            Ok(Outcome::Ok(handling)) => Some(handling.what),
            Ok(Outcome::Error(f)) if !f.retryable => None,
            // Asked again after a while.
            _ => return cx.log(format!("no answer to {id}: {result}")),
        };
        match (source, decided) {
            // There may be somebody to ask later.
            (Source::Own { name }, None) => cx.log(format!("{name}: {result}")),
            (Source::Own { name }, Some(what)) => {
                state.raised.remove(id);
                cx.log(format!("{name}: {result}"));
                let Some(member) = find(&name, &mut state.members, &mut state.guarded) else {
                    return;
                };
                if what == Do::GiveUp {
                    member.left = true;
                    // Nobody starts a member that was given up.
                    member.rests = member.status == Status::GivenUp;
                    return;
                }
                member.failures.clear();
                member.replacements.clear();
                member.tries = 0;
                member.helpless = false;
                member.status = Status::Starting;
                read(&name, member, cx);
            }
            (Source::Below { .. }, _) => Self::give(state, id, result, cx),
        }
    }

    fn withdraw(&self, state: &mut State, id: &str, cx: &mut Cx) {
        let open = state.raised.remove(id).filter(Raised::is_open);
        if let Some((to, _)) = open.and_then(|r| r.sent) {
            cx.send(&to, "exception.withdrawn", json!({"id": id}));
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
        let ours = |path: &String, coglet: &String| {
            let mut guarded = state.guarded.values();
            let mut members = state.members.values();
            members.any(|m| m.coglet == *coglet)
                || (guarded.any(|m| m.coglet == *coglet) && self.config.guards.contains(path))
        };
        let over = |r: &Raised| match &r.source {
            Source::Own { name } => !lost.contains_key(name),
            Source::Below { job: Some(job), .. } => !state.requests.contains_key(job),
            Source::Below { path, coglet, .. } => !ours(path, coglet),
        };
        let over = state.raised.iter().filter(|(_, r)| over(r));
        for id in over.map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            self.withdraw(state, &id, cx);
        }
        let due = state.raised.iter().filter(|(_, r)| r.is_open());
        let due = due.filter_map(|(id, r)| {
            let ours = r.ours.as_ref()?;
            (ours.at <= cx.now).then(|| (id.clone(), ours.result.clone()))
        });
        for (id, result) in due.collect::<Vec<_>>() {
            Self::give(state, &id, &result, cx);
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
            raise(state, body, Source::Own { name }, None);
        }
        // Members are bound by host Create/Read outcomes; guarded peers by
        // host-attested messages at configured guard routes. Snapshot only evidence
        // already present when this question is first sent, never on a replay.
        let binding = state
            .members
            .values()
            .chain(state.guarded.values())
            .find(|m| m.path == *to && !m.coglet.is_empty())
            .map(|m| Binding {
                route: to.clone(),
                coglet: m.coglet.clone(),
            });
        for (id, raised) in &mut state.raised {
            let last = raised.sent.as_ref();
            let elsewhere = last.filter(|(at, _)| at != to);
            let due = last.is_none_or(|(_, at)| cx.now >= at + REPEAT) || elsewhere.is_some();
            if !due || !raised.is_open() || raised.ours.is_some() {
                continue;
            }
            if (raised.sent.is_none() && raised.binding.is_none())
                || raised.binding.as_ref().is_some_and(|b| b.route != *to)
            {
                if let Some(binding) = &binding {
                    raised.binding = Some(binding.clone());
                } else {
                    let due = raised.binding_probe.as_ref().is_none_or(|(route, at)| {
                        route != to || cx.now.saturating_sub(*at) >= REPEAT
                    });
                    if due {
                        // Health-send failures are surfaced immediately, without
                        // step's ordinary-message backoff. Persist before sending
                        // so Undelivered (and restart) cannot spin another probe.
                        raised.binding_probe = Some((to.clone(), cx.now));
                        cx.send(to, crate::step::PING, json!({"id": "group.raise_binding"}));
                    }
                    continue;
                }
            }
            if let Some((old, _)) = elsewhere {
                cx.send(old, "exception.withdrawn", json!({"id": id}));
            }
            if raised.binding.is_none() {
                cx.log(format!("legacy_binding_missing: {id}"));
            }
            raised.sent = Some((to.clone(), cx.now));
            let mut body = raised.body.clone();
            body["id"] = id.as_str().into();
            // What a coglet below says of others is not taken for a job of `to`.
            if raised.is_about_a_request() && body["caller"] == to.as_str() {
                body.as_object_mut().expect("read above").remove("caller");
            }
            cx.send(to, "exception.raised", body);
        }
    }

    /// The configuration no longer says whom to ask.
    fn nobody(&self, state: &mut State, cx: &mut Cx) {
        let open = state
            .raised
            .iter()
            .filter(|(_, r)| r.is_open() && r.ours.is_none());
        for id in open.map(|(id, _)| id.clone()).collect::<Vec<_>>() {
            if let Source::Below { path, id, .. } = &state.raised[&id].source {
                refuse(cx, path, id, "unavailable", "nobody to ask");
            }
            self.withdraw(state, &id, cx);
        }
    }
}

fn raise(state: &mut State, body: Value, source: Source, ours: Option<Ours>) {
    let id = format!("x{}", state.next);
    state.next += 1;
    let raised = Raised {
        body,
        source,
        answer: None,
        sent: None,
        binding: None,
        binding_probe: None,
        ours,
    };
    state.raised.insert(id, raised);
}

#[cfg(test)]
mod tests;
