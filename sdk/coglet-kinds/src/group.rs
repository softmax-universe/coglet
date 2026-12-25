//! Group of T: members that all speak contract T, behind one address that
//! speaks T too. It hands requests to members, passes their answers back, and
//! restarts, rolls back or replaces a member that fails.
//!
//! [`Group`] keeps the books. Every choice is made by a [`Policy`], and the
//! settings of both come from `/code/group.json`. To change a decision, install
//! new code or a new file on the running group.
//!
//! A group can also guard coglets that are no members, such as the one that owns
//! the group. The host reports the faults of a guarded coglet to the group, and the
//! group brings it back by the same policy, so neither of the two is a single point
//! of failure. It never replaces a guarded coglet, which would lose its address, and
//! it leaves one alone that somebody stopped.
use crate::contract::{self, CONTRACT_PATH, Contract, Declared, EXCEPTION, Failure, Role};
use crate::manage::Fault;
use crate::step::{Coglet, Cx, Input, Message, PING, PONG, ReadCode, SECOND, code_json};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod guard;
use guard::{GUARDED, find, guard, one_or_many};
mod host;
use host::{create, info, read, refused, resume, retry, set_code, settle, stop};
mod raise;
use raise::Raised;
mod policy;
pub use policy::{Candidate, Policy, Recovery, Simple, Trouble};

pub const CONFIG_PATH: &str = "/code/group.json";
/// Longest wait between two tries to bring a member back.
const MAX_BACKOFF: u64 = 64 * SECOND;
const BEAT: &str = "beat";
const LOOK: &str = "look:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config<P> {
    pub members: Vec<Wanted>,
    /// Who hears notices from members.
    #[serde(default)]
    pub listener: Option<String>,
    /// Who gets exceptions that the policy does not handle, and those of the group
    /// itself: a member it gave up, or a guarded coglet it cannot bring back. Members
    /// and guarded coglets raise theirs to the group. Without it they hear that there is
    /// nobody to ask. It should be none of these: nobody would hear that it is down.
    #[serde(default)]
    pub raise_to: Option<String>,
    /// How often members are asked whether they still take steps.
    #[serde(default = "a_minute")]
    pub heartbeat_us: u64,
    /// The same once everybody has answered, nothing is to repair and no member got
    /// work since the last beat, because every question costs both sides steps. The host reports a member that
    /// fails by itself, so beats only find one that is silent. A new configuration, new
    /// code of the guarded coglet and a member somebody stopped are noticed on a beat,
    /// too. A group that has to notice these sooner, or whose requests should not wait
    /// so long for a silent member, may want this as short as `heartbeat_us`. Ten times
    /// that if left out; a smaller value counts as `heartbeat_us`. With more than an hour
    /// an exception can be forgotten above before it is repeated.
    #[serde(default)]
    pub idle_heartbeat_us: Option<u64>,
    /// Open requests are saved, and read back on every wake. Beyond this many
    /// bytes of them, new ones are refused.
    #[serde(default = "a_mebibyte")]
    pub max_bytes: usize,
    /// Paths of coglets to bring back when they fail, or the path of the only one.
    /// The host must have made this group their owner. One that failed before it was
    /// added here is not brought back: make the group its owner afterwards, or start it.
    #[serde(default, deserialize_with = "one_or_many")]
    pub guards: Vec<String>,
    pub policy: P,
}
pub(crate) fn a_mebibyte() -> usize {
    1024 * 1024
}
pub(crate) fn a_minute() -> u64 {
    60 * SECOND
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    pub name: String,
    pub revision: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Creating,
    /// Being started, rolled back or repaired; gets no new requests.
    Starting,
    Up,
    GivenUp,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub status: Status,
    /// Name given to the host; replacements get a new one.
    pub host_name: String,
    pub coglet: String,
    pub path: String,
    /// The code it should run, the code the host last said it runs, and the
    /// last code that proved itself.
    pub want: String,
    pub have: String,
    pub good: Option<String>,
    proved: u32,
    tries: u32,
    unanswered: u32,
    /// Last fault: its id, its event and how often that event failed.
    fault: Option<(String, String, usize)>,
    /// What to do with the event of that fault, until the member runs again.
    owed: Option<Owed>,
    /// The code that failed last, and when. A replacement keeps it.
    pub(crate) failed: Option<(String, u64)>,
    failures: Vec<u64>,
    replacements: Vec<u64>,
    /// Only of a guarded coglet: somebody stopped it, so it is not asked anything.
    #[serde(default)]
    stopped: bool,
    /// Only of a guarded coglet: it fails more often than the policy allows.
    #[serde(default)]
    helpless: bool,
    /// Whoever was asked said to leave it as it is.
    #[serde(default)]
    left: bool,
    /// It has been down since then. Until that is seen, it may still run because this
    /// group started it.
    #[serde(default)]
    rests: bool,
    /// Why it failed last.
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Owed {
    event_id: String,
    keep: bool,
    settled: bool,
}

impl Owed {
    fn new(event_id: String, keep: bool) -> Self {
        Self {
            event_id,
            keep,
            settled: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Request {
    from: String,
    id: String,
    kind: String,
    body: Value,
    /// Later messages about it, replayed when another member takes over.
    follows: Vec<(String, Value)>,
    /// Member working on it, and the code that member had.
    member: Option<(String, String)>,
    attempts: u32,
    /// Attempts the policy does not count.
    #[serde(default)]
    free: u32,
    /// How many exceptions of a kind the policy has answered.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    handled: BTreeMap<contract::Trouble, usize>,
    given_at: u64,
    /// Its member has to hear it once more: an event was dropped there that may have
    /// been about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    again: bool,
    /// Its member has said something about it since it was told, so it can work on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    heard: bool,
    /// Path and id of the member it was taken from, if that one may still work on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    had: Option<(String, String)>,
}

impl Request {
    fn is_with(&self, name: &str) -> bool {
        self.member.as_ref().is_some_and(|(n, _)| n == name)
    }
    /// Sends it to a member, with all that was said about it since.
    fn give(&self, key: u64, path: &str, cx: &mut Cx) {
        let mut body = self.body.clone();
        body["id"] = key.to_string().into();
        cx.send(path, &self.kind, body);
        for (kind, body) in &self.follows {
            cx.send(path, kind, body.clone());
        }
    }
    fn bytes(&self) -> usize {
        let follows = self.follows.iter().map(|(_, body)| bytes(body));
        bytes(&self.body) + follows.sum::<usize>()
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub members: BTreeMap<String, Member>,
    /// The guarded coglets by id. Not among the members, because code that knows
    /// only one of them would take the others for members to stop.
    #[serde(default)]
    guarded: BTreeMap<String, Member>,
    /// Open requests, oldest first. The key is the id members see.
    requests: BTreeMap<u64, Request>,
    /// Stream items whose member has no address yet, as (kind, body).
    items: Vec<(String, Value)>,
    next: u64,
    /// Exceptions of members and of the group itself, by the id they are raised under.
    #[serde(default)]
    raised: BTreeMap<String, Raised>,
    /// Revisions that failed or were refused; not installed again.
    pub rejected: BTreeSet<String>,
    /// Coglets that are no longer members, until the host has stopped them.
    stopping: BTreeSet<String>,
    next_beat: u64,
    /// Whether a member got work since the last beat.
    #[serde(default)]
    active: bool,
    /// What members did with requests in this step.
    #[serde(skip)]
    pub(crate) served: Vec<Served>,
}

/// A request a member answered or lost.
#[derive(Debug, PartialEq)]
pub(crate) struct Served {
    /// The code it had when it got the request. If that changed since, an answer
    /// says nothing about either code and is left out.
    pub code: String,
    pub given_at: u64,
    pub request: Value,
    pub answer: Option<Value>,
}

impl State {
    /// Has the requests this member got since then handed out once more. A member
    /// that still works on one ignores the repetition.
    pub(crate) fn repeat(&mut self, name: &str, since: u64) {
        for r in self.requests.values_mut() {
            if r.is_with(name) && r.given_at >= since {
                r.member = None;
                r.again = false;
                r.attempts = r.attempts.saturating_sub(1);
            }
        }
    }
    fn bytes(&self) -> usize {
        let items = self.items.iter().map(|(_, body)| bytes(body));
        let raised = self.raised.values().map(Raised::bytes);
        self.requests.values().map(Request::bytes).sum::<usize>()
            + items.sum::<usize>()
            + raised.sum::<usize>()
    }
}

pub struct Group<P> {
    pub(crate) contract: &'static Contract,
    pub(crate) config: Config<P>,
}

impl<P: Policy + DeserializeOwned> Coglet for Group<P> {
    type State = State;

    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        let declared: Declared = code_json(read, CONTRACT_PATH)?;
        Ok(Self {
            contract: Contract::of(&declared).ok_or(HostError::InvalidArgument)?,
            config: code_json(read, CONFIG_PATH)?,
        })
    }

    fn handle(&self, state: &mut State, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        self.take(state, input, cx);
        Ok(())
    }
}

impl<P: Policy> Group<P> {
    /// Whether a member still works on something. One that waits for a decision does,
    /// but not for longer than it may work.
    pub(crate) fn is_busy(&self, state: &State, name: &str, now: u64) -> bool {
        let waiting = raise::waiting(state);
        let late = |at: u64| now.saturating_sub(at) > self.config.policy.patience();
        let mut its = state.requests.iter().filter(|(_, r)| r.is_with(name));
        its.any(|(key, r)| !waiting.contains(key) || !late(r.given_at))
    }

    pub(crate) fn take(&self, state: &mut State, input: Input, cx: &mut Cx) {
        let asked = |state: &State| {
            let mut members = state.members.values().chain(state.guarded.values());
            members.any(|m| m.status == Status::Up && m.unanswered > 0)
        };
        let waited = asked(state);
        self.follow_config(state, cx);
        match input {
            Input::Message(m) => self.message(state, m, cx),
            Input::Fault(fault) => self.fault(state, fault, cx),
            Input::Outcome { tag, result } => {
                if let Ok(tag) = serde_json::from_str::<[String; 3]>(&tag) {
                    let [step, name, about] = tag.each_ref().map(String::as_str);
                    self.outcome(state, (step, name, about), result, cx);
                }
            }
            Input::Timer(name) if name == BEAT => self.beat(state, cx),
            Input::Timer(name) => {
                if let Some(name) = name.strip_prefix(LOOK) {
                    self.look(state, name, cx);
                }
            }
            // The adapters belong to the members.
            Input::Event { kind, .. } => cx.log(format!("ignored event {kind}")),
            Input::Undelivered {
                to,
                kind,
                body,
                failure,
            } => {
                cx.log(format!("{kind} to {to} not delivered: {}", failure.message));
                // An exception is repeated until it is handled.
                let member = state.members.iter().find(|(_, m)| m.path == to);
                let member = member.filter(|_| EXCEPTION.role(&kind).is_none());
                if let Some(name) = member.map(|(name, _)| name.clone()) {
                    self.look(state, &name, cx);
                    if self.contract.role(&kind) == Some(Role::Feed) {
                        state.items.push((kind, body));
                    } else if let Some(key) =
                        body["id"].as_str().and_then(|id| id.parse::<u64>().ok())
                    {
                        self.take_back(state, |k, r| k == key && r.is_with(&name), cx);
                    }
                }
            }
        }
        self.escalate(state, cx);
        self.hand_out(state, cx);
        // Work or trouble that came between two idle beats.
        let wait = self.pace(state, cx.now);
        // The last answer to a beat puts off the next one, which was to come soon in
        // case somebody is silent.
        let all_answered = waited && !asked(state) && wait > self.config.heartbeat_us;
        if all_answered || state.next_beat > cx.now.saturating_add(wait) {
            next_beat(state, wait, cx);
        }
    }

    /// Applies a configuration that changed since the last input.
    pub(crate) fn refresh(&self, state: &mut State, cx: &mut Cx) {
        self.follow_config(state, cx);
        self.hand_out(state, cx);
    }

    /// Brings the members in line with the installed configuration.
    fn follow_config(&self, state: &mut State, cx: &mut Cx) {
        // Also when the wake for the last beat was lost with a dropped event.
        let busy = self.config.heartbeat_us;
        if state.next_beat == 0 || cx.now >= state.next_beat.saturating_add(busy) {
            next_beat(state, busy, cx);
        }
        if let Some(only) = state.members.remove(GUARDED) {
            state.guarded.insert(only.coglet.clone(), only);
        }
        let guards = &self.config.guards;
        state
            .guarded
            .retain(|_, m| m.path.is_empty() || guards.contains(&m.path));
        let wanted: BTreeSet<_> = self.config.members.iter().map(|w| &w.name).collect();
        let gone: Vec<_> = state
            .members
            .keys()
            .filter(|n| !wanted.contains(n))
            .cloned()
            .collect();
        for name in gone {
            let member = state.members.remove(&name).expect("listed above");
            stop(&mut state.stopping, member.coglet, cx);
            self.take_back(state, |_, r| r.is_with(&name), cx);
        }
        // A refused revision gets another chance once the owner took it out.
        let members = &self.config.members;
        state
            .rejected
            .retain(|r| members.iter().any(|w| w.revision == *r));
        for w in members {
            let Some(member) = state.members.get_mut(&w.name) else {
                let member = Member {
                    host_name: w.name.clone(),
                    want: w.revision.clone(),
                    ..Member::default()
                };
                create(&w.name, &member, cx);
                state.members.insert(w.name.clone(), member);
                continue;
            };
            if member.want != w.revision && !state.rejected.contains(&w.revision) {
                member.want.clone_from(&w.revision);
                if member.status == Status::GivenUp {
                    member.status = Status::Starting;
                    member.failures.clear();
                    member.replacements.clear();
                    read(&w.name, member, cx);
                } else if member.status == Status::Up {
                    set_code(&w.name, member, cx);
                }
            }
        }
    }

    fn message(&self, state: &mut State, m: Message, cx: &mut Cx) {
        if self.config.guards.contains(&m.from) {
            let member = guard(state, &m.from_id, &m.from);
            if m.kind == PONG {
                member.unanswered = 0;
                // It answers no requests of this group, so living has to prove its
                // code. The first pong can still be from the code before, and what
                // code it has is not known before it was read.
                if !member.have.is_empty() && member.status != Status::GivenUp {
                    member.proved += 1;
                }
                if member.proved > self.config.policy.proof() {
                    member.good = Some(member.have.clone());
                    member.helpless = false;
                }
                return;
            }
        }
        if EXCEPTION.role(&m.kind).is_some() {
            return self.exception(state, m, cx);
        }
        // A guarded coglet may ask for work like any other caller.
        let member = state.members.iter_mut().find(|(_, x)| x.path == m.from);
        if m.kind == PONG {
            if let Some((_, member)) = member {
                member.unanswered = 0;
            }
            return;
        }
        let role = self.contract.role(&m.kind);
        let Some(id) = m.body["id"].as_str().map(str::to_owned) else {
            return cx.log(format!("{} from {} has no id", m.kind, m.from));
        };
        if let Some((name, member)) = member {
            if role == Some(Role::Notice) {
                if let Some(listener) = &self.config.listener {
                    cx.send(listener, &m.kind, m.body);
                }
                return;
            }
            let key = id.parse::<u64>().unwrap_or(u64::MAX);
            let request = state
                .requests
                .get(&key)
                .filter(|r| r.is_with(name) && matches!(role, Some(Role::Interim | Role::Close)));
            let Some(request) = request else {
                return cx.log(format!("{} from {name} matches no request", m.kind));
            };
            let mut body = m.body;
            body["id"] = request.id.as_str().into();
            let answer = (role == Some(Role::Close)).then(|| body.clone());
            cx.send(&request.from, &m.kind, body);
            if let Some(request) = state.requests.get_mut(&key) {
                request.heard = true;
            }
            if role == Some(Role::Close) {
                let request = state.requests.remove(&key).expect("found above");
                let code = request.member.map(|(_, code)| code);
                if let Some(code) = code.filter(|code| *code == member.have) {
                    state.served.push(Served {
                        code,
                        given_at: request.given_at,
                        request: request.body,
                        answer,
                    });
                    member.proved += 1;
                    if member.proved >= self.config.policy.proof() {
                        member.good = Some(member.have.clone());
                    }
                }
            }
            return;
        }
        let full = state.bytes() + bytes(&m.body) > self.config.max_bytes;
        let open = state
            .requests
            .iter_mut()
            .find(|(_, r)| r.from == m.from && r.id == id);
        match (role, open) {
            (Some(Role::Open), None) if full => {
                let failure = Failure {
                    code: "resource_exhausted".into(),
                    message: "too many open requests".into(),
                    retryable: true,
                };
                let (kind, body) = self.contract.failed(&id, failure);
                cx.send(&m.from, kind, body);
            }
            (Some(Role::Feed), _) => state.items.push((m.kind, m.body)),
            (Some(Role::Open), None) => {
                let request = Request {
                    from: m.from,
                    id,
                    kind: m.kind,
                    body: m.body,
                    follows: Vec::new(),
                    member: None,
                    attempts: 0,
                    free: 0,
                    handled: BTreeMap::new(),
                    given_at: 0,
                    again: false,
                    heard: false,
                    had: None,
                };
                state.requests.insert(state.next, request);
                state.next += 1;
            }
            (Some(Role::Open), Some(_)) => {}
            (Some(Role::Follow), Some((key, request))) => {
                let mut body = m.body;
                body["id"] = key.to_string().into();
                if let Some((name, _)) = &request.member {
                    cx.send(&state.members[name].path, &m.kind, body.clone());
                }
                if full {
                    cx.log(format!("{} will not be repeated to another member", m.kind));
                } else {
                    request.follows.push((m.kind, body));
                }
            }
            _ => cx.log(format!("ignored {} from {}", m.kind, m.from)),
        }
    }

    /// The member that keeps the stream a message is about, if it is about one.
    fn keeper(&self, members: &BTreeMap<String, Member>, body: &Value) -> Option<String> {
        let names: Vec<_> = members
            .iter()
            .filter(|(_, m)| m.status != Status::GivenUp)
            .map(|(name, _)| name.as_str())
            .collect();
        let i = self.config.policy.keep(&names, body["stream"].as_str()?)?;
        Some(names[i].to_owned())
    }

    /// Gives stream items and waiting requests to members, oldest first.
    fn hand_out(&self, state: &mut State, cx: &mut Cx) {
        for (kind, body) in std::mem::take(&mut state.items) {
            match self.keeper(&state.members, &body) {
                Some(name) if !state.members[&name].path.is_empty() => {
                    state.active = true;
                    cx.send(&state.members[&name].path, &kind, body);
                }
                _ => state.items.push((kind, body)),
            }
        }
        let streams = self.contract.messages.iter().any(|(_, r)| *r == Role::Feed);
        let waiting = raise::waiting(state);
        let mut load: BTreeMap<&str, usize> = BTreeMap::new();
        // One that waits for a decision keeps nobody busy.
        for (_, r) in state.requests.iter().filter(|(k, _)| !waiting.contains(k)) {
            if let Some((name, _)) = &r.member {
                *load.entry(name).or_default() += 1;
            }
        }
        let mut candidates: Vec<_> = state
            .members
            .iter()
            .filter(|(_, m)| m.status == Status::Up)
            .map(|(name, _)| Candidate {
                name,
                open_requests: load.get(name.as_str()).copied().unwrap_or(0),
            })
            .collect();
        for (key, request) in state.requests.iter_mut().filter(|(_, r)| r.again) {
            let with = request.member.as_ref();
            let member = with.and_then(|(name, _)| state.members.get(name));
            if let Some(member) = member.filter(|m| m.status == Status::Up) {
                state.active = true;
                request.again = false;
                request.given_at = cx.now;
                request.give(*key, &member.path, cx);
            }
        }
        for (key, request) in state
            .requests
            .iter_mut()
            .filter(|(_, r)| r.member.is_none())
        {
            let chosen = if streams {
                let keeper = self.keeper(&state.members, &request.body);
                candidates
                    .iter()
                    .position(|c| keeper.as_deref() == Some(c.name))
            } else {
                self.config
                    .policy
                    .pick(&candidates, &request.body, request.attempts)
            };
            let Some(i) = chosen else {
                continue;
            };
            candidates[i].open_requests += 1;
            state.active = true;
            let member = &state.members[candidates[i].name];
            request.member = Some((candidates[i].name.into(), member.have.clone()));
            request.attempts += 1;
            request.given_at = cx.now;
            // Two of them must not work on it.
            let had = request.had.take().filter(|(_, id)| *id != member.coglet);
            if let Some((path, _)) = had {
                self.cancel(*key, &path, true, cx);
            }
            request.give(*key, &member.path, cx);
        }
    }

    /// Has a member end a request that is no longer its own.
    fn cancel(&self, key: u64, path: &str, moved: bool, cx: &mut Cx) {
        if let Some((kind, body)) = self.contract.cancel(&key.to_string(), moved) {
            cx.send(path, kind, body);
        }
    }

    /// Has a member that goes on without one of its events hear again what it works on
    /// once it runs. The event may have been about any of it, and a member knows what it
    /// still has. Another one would begin anew while this one goes on.
    ///
    /// What it has said nothing about since it was told may be what it fails on, so that
    /// goes to others.
    fn say_again(&self, state: &mut State, name: &str, cx: &mut Cx) {
        self.take_back(state, |_, r| r.is_with(name) && !r.heard, cx);
        let have = state.members.get(name).map(|m| m.have.clone());
        for r in state.requests.values_mut() {
            let Some((_, code)) = r.member.as_ref().filter(|(n, _)| n == name) else {
                continue;
            };
            if have.as_ref() == Some(code) {
                state.served.push(Served {
                    code: code.clone(),
                    given_at: r.given_at,
                    request: r.body.clone(),
                    answer: None,
                });
            }
            r.again = true;
            r.heard = false;
        }
    }

    /// Frees requests their member lost; answers those tried too often.
    fn take_back(&self, state: &mut State, lost: impl Fn(u64, &Request) -> bool, cx: &mut Cx) {
        let (served, members) = (&mut state.served, &state.members);
        state.requests.retain(|key, request| {
            if !lost(*key, request) {
                return true;
            }
            if let Some((name, code)) = request.member.take() {
                request.free += u32::from(!self.config.policy.counts(&name));
                // As for answers. A replacement has no code yet.
                let member = members.get(&name).filter(|m| !m.have.is_empty());
                request.again = false;
                request.heard = false;
                request.had = member
                    .filter(|m| matches!(m.status, Status::Up | Status::Starting))
                    .map(|m| (m.path.clone(), m.coglet.clone()));
                if member.is_none_or(|m| m.have == code) {
                    served.push(Served {
                        code,
                        given_at: request.given_at,
                        request: request.body.clone(),
                        answer: None,
                    });
                }
            }
            if request.attempts < self.config.policy.attempts() + request.free {
                return true;
            }
            let failure = Failure {
                code: "unavailable".into(),
                message: format!("{} members failed on this request", request.attempts),
                retryable: false,
            };
            let (kind, body) = self.contract.failed(&request.id, failure);
            cx.send(&request.from, kind, body);
            if let Some((path, _)) = &request.had {
                self.cancel(*key, path, false, cx);
            }
            false
        });
    }

    fn fault(&self, state: &mut State, fault: Fault, cx: &mut Cx) {
        let mut members = state.members.iter();
        let name = members.find(|(_, m)| m.coglet == fault.coglet);
        let name = name.map(|(name, _)| name.clone());
        let guarded = name.is_none();
        if guarded && !state.guarded.contains_key(&fault.coglet) {
            if self.config.guards.is_empty() || state.stopping.contains(&fault.coglet) {
                return cx.log(format!("fault of {}, not a member", fault.coglet));
            }
            // A coglet to guard can fail before it ever sent anything. Its path shows
            // whether it is one, and is not known before it was read.
            guard(state, &fault.coglet, "");
        }
        let name = name.unwrap_or_else(|| format!("{GUARDED}{}", fault.coglet));
        let member = find(&name, &mut state.members, &mut state.guarded);
        let member = member.expect("found or added above");
        let event_failures = match &member.fault {
            Some((id, _, _)) if *id == fault.fault_id => return,
            Some((_, event, n)) if *event == fault.event_id => n + 1,
            _ => 1,
        };
        member.fault = Some((
            fault.fault_id.clone(),
            fault.event_id.clone(),
            event_failures,
        ));
        member.failures.push(cx.now);
        member.failed = Some((fault.revision.clone(), cx.now));
        // After it was seen down somebody else started it.
        member.left &= !member.rests && member.have == fault.revision;
        member.rests = member.left;
        member.reason = fault.reason.chars().take(500).collect();
        let excess = member.failures.len().saturating_sub(32);
        member.failures.drain(..excess);
        member.have.clone_from(&fault.revision);
        member.proved = 0;
        if guarded {
            // Its code is its owner's business until that code fails.
            member.want.clone_from(&fault.revision);
        }
        let recovery = self.config.policy.recover(&Trouble {
            fault: &fault,
            good: member.good.as_deref().filter(|g| *g != fault.revision),
            event_failures,
            failures: &member.failures,
            replacements: &member.replacements,
            now: cx.now,
        });
        cx.log(format!("{name} failed: {}: {recovery:?}", fault.reason));
        let Fault {
            coglet, event_id, ..
        } = fault;
        member.status = Status::Starting;
        // Somebody may have stopped or repaired the guarded coglet since.
        let bring_back = if guarded { read } else { resume };
        match recovery {
            Recovery::Replace | Recovery::GiveUp if guarded => {
                // There is no other one to turn to. Try once every heartbeat.
                member.helpless = true;
                member.owed = Some(Owed::new(event_id, false));
            }
            Recovery::RollBack => {
                if let Some(good) = member.good.clone() {
                    state.rejected.insert(fault.revision);
                    member.want = good;
                }
                member.owed = Some(Owed::new(event_id, true));
                bring_back(&name, member, cx);
            }
            Recovery::Restart => {
                member.owed = Some(Owed::new(event_id, true));
                bring_back(&name, member, cx);
            }
            Recovery::DropEvent => {
                member.owed = Some(Owed::new(event_id, false));
                bring_back(&name, member, cx);
                self.say_again(state, &name, cx);
            }
            Recovery::Replace => {
                stop(&mut state.stopping, coglet, cx);
                member.replacements.push(cx.now);
                *member = Member {
                    host_name: format!("{name}-{}", state.next),
                    want: member.good.clone().unwrap_or_else(|| member.want.clone()),
                    good: member.good.take(),
                    failed: member.failed.take(),
                    replacements: std::mem::take(&mut member.replacements),
                    ..Member::default()
                };
                state.next += 1;
                create(&name, member, cx);
                self.take_back(state, |_, r| r.is_with(&name), cx);
            }
            Recovery::GiveUp => {
                member.status = Status::GivenUp;
                // Its requests go elsewhere, so new code starts without the event.
                member.owed = Some(Owed::new(event_id, false));
                self.take_back(state, |_, r| r.is_with(&name), cx);
            }
        }
    }

    fn outcome(
        &self,
        state: &mut State,
        (step, name, about): (&str, &str, &str),
        result: Result<Value, Failure>,
        cx: &mut Cx,
    ) {
        if step == "stop" {
            if result.map_or_else(|f| refused(&f), |_| true) {
                state.stopping.remove(about);
            }
            return;
        }
        let guarded = name.starts_with(GUARDED);
        let Some(member) = find(name, &mut state.members, &mut state.guarded) else {
            // Taken out of the configuration while it was being created.
            if let ("create", Some(coglet)) = (step, result.ok().and_then(|v| info(&v))) {
                stop(&mut state.stopping, coglet.coglet, cx);
            }
            return;
        };
        match (step, result) {
            ("create", Ok(v)) if member.status == Status::Creating => {
                let Some(info) = info(&v) else {
                    return retry(name, member, cx);
                };
                member.coglet = info.coglet;
                member.path = info.path;
                member.have = info.revision;
                member.status = Status::Starting;
                resume(name, member, cx);
            }
            ("read", Ok(v)) => {
                let Some(info) = info(&v).filter(|i| i.coglet == member.coglet) else {
                    return;
                };
                if guarded {
                    if !self.config.guards.contains(&info.path) {
                        // The late report of a former member led here.
                        state.guarded.remove(&info.coglet);
                        return;
                    }
                    member.path = info.path;
                    member.stopped = info.state == "stopped";
                    if member.stopped {
                        member.helpless = false;
                        member.unanswered = 0;
                    }
                    member.status = Status::Starting;
                    if info.state != "faulted" {
                        member.status = Status::Up;
                        member.owed = None;
                    }
                    let changed = member.have != info.revision;
                    let is_down = member.status == Status::Starting;
                    if member.left && !changed && (is_down || !member.rests) {
                        member.rests |= is_down;
                        return;
                    }
                    if member.left {
                        // Somebody took care of it.
                        (member.left, member.helpless) = (false, false);
                    }
                    if changed {
                        member.proved = 0;
                    }
                    if changed || member.owed.is_none() {
                        member.want.clone_from(&info.revision);
                    }
                }
                member.have = info.revision;
                if member.status != Status::Starting {
                    return;
                }
                // The report of a new fault names the event to deal with first.
                // If none comes, a start makes the host report the next one.
                if info.state == "faulted" && member.owed.is_none() && member.tries < 3 {
                    return retry(name, member, cx);
                }
                resume(name, member, cx);
            }
            ("start", Ok(_)) if member.status == Status::Starting => {
                member.status = Status::Up;
                member.tries = 0;
                member.unanswered = 0;
                member.owed = None;
                if member.have != member.want {
                    set_code(name, member, cx);
                }
            }
            ("code", Ok(v)) => {
                member.have = v["revision"].as_str().unwrap_or(&member.want).to_owned();
                member.proved = 0;
            }
            ("keep", Ok(_)) => settle(member, about),
            ("code", Err(f)) if refused(&f) => {
                cx.log(format!("{name} refused {about}: {}", f.message));
                state.rejected.insert(about.to_owned());
                if member.good.as_deref() == Some(about) {
                    member.good = None;
                }
                if member.want == about {
                    member.want.clone_from(&member.have);
                }
                if member.status != Status::GivenUp {
                    member.status = Status::Starting;
                    read(name, member, cx);
                }
            }
            ("read", Err(f)) if guarded && refused(&f) => {
                if member.path.is_empty() || f.code == "not_found" {
                    // Gone, or never one to guard. If there is another one at the
                    // path, the next beat finds it.
                    let coglet = member.coglet.clone();
                    state.guarded.remove(&coglet);
                } else {
                    // Somebody else owns it. Every beat asks again.
                    member.status = Status::GivenUp;
                }
            }
            ("create" | "start" | "code" | "read" | "keep", Err(f)) => {
                cx.log(format!("{step} {name}: {}", f.message));
                if step == "create" && refused(&f) {
                    state.rejected.insert(member.want.clone());
                }
                if step == "keep" && refused(&f) {
                    settle(member, about); // The host no longer holds the event.
                }
                if member.status != Status::GivenUp {
                    retry(name, member, cx);
                }
            }
            _ => {}
        }
    }

    /// Finds out from the host how a member is doing and brings it back.
    fn look(&self, state: &mut State, name: &str, cx: &mut Cx) {
        let Some(member) = find(name, &mut state.members, &mut state.guarded) else {
            return;
        };
        match member.status {
            Status::GivenUp => {}
            Status::Creating => create(name, member, cx),
            Status::Up | Status::Starting => {
                member.status = Status::Starting;
                read(name, member, cx);
            }
        }
    }

    /// How long to wait for the next beat.
    fn pace(&self, state: &State, now: u64) -> u64 {
        let Config {
            heartbeat_us: busy,
            idle_heartbeat_us: idle,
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
        idle.unwrap_or(busy.saturating_mul(10)).min(next).max(busy)
    }

    fn beat(&self, state: &mut State, cx: &mut Cx) {
        for coglet in std::mem::take(&mut state.stopping) {
            stop(&mut state.stopping, coglet, cx);
        }
        let patience = self.config.policy.patience();
        let now = cx.now;
        let waiting = raise::waiting(state);
        let late = |key, r: &Request| {
            r.member.is_some() && now - r.given_at > patience && !waiting.contains(&key)
        };
        self.take_back(state, late, cx);
        let mut stuck = Vec::new();
        let ping = |path: &str, cx: &mut Cx| cx.send(path, PING, serde_json::json!({"id": BEAT}));
        let mut ask = |name: String, member: &mut Member, cx: &mut Cx| {
            member.unanswered += 1;
            if member.unanswered > 2 {
                member.unanswered = 0;
                stuck.push(name);
            } else if member.status == Status::Up {
                ping(&member.path, cx);
            }
        };
        for (name, member) in &mut state.members {
            ask(name.clone(), member, cx);
        }
        // The answer of one that has said nothing yet tells which coglet it is. One that
        // may not be read can be gone, with another one in its place.
        for path in &self.config.guards {
            let here = |m: &Member| m.path == *path && m.status != Status::GivenUp;
            if !state.guarded.values().any(here) {
                ping(path, cx);
            }
        }
        for (coglet, member) in &mut state.guarded {
            let name = format!("{GUARDED}{coglet}");
            read(&name, member, cx);
            if !member.stopped && !(member.left && member.rests) {
                ask(name, member, cx);
            }
        }
        for name in stuck {
            cx.log(format!("{name} is silent"));
            self.look(state, &name, cx);
        }
        state.active = false;
        next_beat(state, self.pace(state, cx.now), cx);
    }
}

fn next_beat(state: &mut State, wait: u64, cx: &mut Cx) {
    state.next_beat = cx.now.saturating_add(wait);
    cx.timer(BEAT, wait);
}

fn bytes(body: &Value) -> usize {
    body.to_string().len()
}

#[cfg(test)]
mod tests;
