//! Group of T: members that all speak contract T, behind one address that
//! speaks T too. It hands requests to members, passes their answers back, and
//! restarts, rolls back or replaces a member that fails.
//!
//! [`Group`] keeps the books. Every choice is made by a [`Policy`], and the
//! settings of both come from `/code/group.json`. To change a decision, install
//! new code or a new file on the running group.
use crate::contract::{CONTRACT_PATH, Contract, Declared, Failure, Role};
use crate::manage::{Fault, Info, Manage};
use crate::step::{Coglet, Cx, Input, Message, PING, PONG, ReadCode, SECOND, code_json};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const CONFIG_PATH: &str = "/code/group.json";
/// Longest wait between two tries to bring a member back.
const MAX_BACKOFF: u64 = 64 * SECOND;
const BEAT: &str = "beat";
const LOOK: &str = "look:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config<P> {
    pub members: Vec<Wanted>,
    /// Who hears notices from members and reports of members given up.
    #[serde(default)]
    pub listener: Option<String>,
    /// How often members are asked whether they still take steps.
    #[serde(default = "a_minute")]
    pub heartbeat_us: u64,
    /// Open requests are saved, and read back on every wake. Beyond this many
    /// bytes of them, new ones are refused.
    #[serde(default = "a_mebibyte")]
    pub max_bytes: usize,
    pub policy: P,
}
fn a_mebibyte() -> usize {
    1024 * 1024
}
fn a_minute() -> u64 {
    60 * SECOND
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    pub name: String,
    pub revision: String,
}

/// The decisions of a group.
pub trait Policy: DeserializeOwned {
    /// The member that gets a request, or `None` to keep it waiting.
    fn pick(&self, members: &[Candidate<'_>], body: &Value) -> Option<usize>;
    /// The member that keeps a stream. The answer must not change while the
    /// members stay the same, because the stream's running state lives there.
    /// This one moves as few streams as possible when members come and go.
    fn keep(&self, members: &[&str], stream: &str) -> Option<usize> {
        (0..members.len()).max_by_key(|i| Sha256::digest([members[*i], stream].join("\0")))
    }
    fn recover(&self, failure: &Trouble<'_>) -> Recovery;
    /// Requests a member must complete before its code counts as good.
    fn proof(&self) -> u32;
    /// Members that may be given one request before the caller hears it failed.
    fn attempts(&self) -> u32;
    /// How long a member may keep a request before it counts as an attempt.
    fn patience(&self) -> u64;
}

pub struct Candidate<'a> {
    pub name: &'a str,
    pub open_requests: usize,
}

pub struct Trouble<'a> {
    pub fault: &'a Fault,
    /// The last code this member proved, if it is not the code that failed.
    pub good: Option<&'a str>,
    /// Failures of this very event so far, this one included.
    pub event_failures: usize,
    /// Failures and replacements of this member, this one included, by time.
    pub failures: &'a [u64],
    pub replacements: &'a [u64],
    pub now: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Same code, same event.
    Restart,
    /// The last good code on the current state, same event.
    RollBack,
    /// Same code, without the event that fails.
    DropEvent,
    /// A new member with fresh state.
    Replace,
    /// Leave it stopped and tell the listener.
    GiveUp,
}

/// The policy a group starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Simple {
    /// Requests one member may work on at a time. Above 1, dropping an event
    /// costs every request of that member an attempt: the host does not say
    /// which of them the event was about.
    pub capacity: usize,
    pub proof: u32,
    pub attempts: u32,
    /// An event that fails this often is dropped.
    pub event_failures: usize,
    /// A member that fails more often than this within the window is replaced.
    pub failures: usize,
    /// A member replaced this often within the window is given up.
    pub replacements: usize,
    pub window_us: u64,
    pub patience_us: u64,
}
impl Default for Simple {
    fn default() -> Self {
        Self {
            capacity: 1,
            proof: 1,
            attempts: 3,
            event_failures: 2,
            failures: 8,
            replacements: 2,
            window_us: 600 * SECOND,
            patience_us: 24 * 3600 * SECOND,
        }
    }
}
impl Policy for Simple {
    fn pick(&self, members: &[Candidate<'_>], _: &Value) -> Option<usize> {
        (0..members.len())
            .filter(|i| members[*i].open_requests < self.capacity)
            .min_by_key(|i| members[*i].open_requests)
    }
    fn recover(&self, t: &Trouble<'_>) -> Recovery {
        let recent = |times: &[u64]| {
            times
                .iter()
                .filter(|at| t.now - **at < self.window_us)
                .count()
        };
        if t.good.is_some() {
            Recovery::RollBack
        } else if recent(t.failures) > self.failures {
            if recent(t.replacements) < self.replacements {
                Recovery::Replace
            } else {
                Recovery::GiveUp
            }
        } else if t.event_failures >= self.event_failures {
            Recovery::DropEvent
        } else {
            Recovery::Restart
        }
    }
    fn proof(&self) -> u32 {
        self.proof
    }
    fn attempts(&self) -> u32 {
        self.attempts
    }
    fn patience(&self) -> u64 {
        self.patience_us
    }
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
    failures: Vec<u64>,
    replacements: Vec<u64>,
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
    given_at: u64,
}

impl Request {
    fn is_with(&self, name: &str) -> bool {
        self.member.as_ref().is_some_and(|(n, _)| n == name)
    }
    fn bytes(&self) -> usize {
        let follows = self.follows.iter().map(|(_, body)| bytes(body));
        bytes(&self.body) + follows.sum::<usize>()
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub members: BTreeMap<String, Member>,
    /// Open requests, oldest first. The key is the id members see.
    requests: BTreeMap<u64, Request>,
    /// Stream items whose member has no address yet, as (kind, body).
    items: Vec<(String, Value)>,
    next: u64,
    /// Revisions that failed or were refused; not installed again.
    pub rejected: BTreeSet<String>,
    /// Coglets that are no longer members, until the host has stopped them.
    stopping: BTreeSet<String>,
    next_beat: u64,
}

impl State {
    fn bytes(&self) -> usize {
        let items = self.items.iter().map(|(_, body)| bytes(body));
        self.requests.values().map(Request::bytes).sum::<usize>() + items.sum::<usize>()
    }
}

pub struct Group<P> {
    contract: &'static Contract,
    config: Config<P>,
}

impl<P: Policy> Coglet for Group<P> {
    type State = State;

    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        let declared: Declared = code_json(read, CONTRACT_PATH)?;
        Ok(Self {
            contract: Contract::of(&declared).ok_or(HostError::InvalidArgument)?,
            config: code_json(read, CONFIG_PATH)?,
        })
    }

    fn handle(&self, state: &mut State, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        self.follow_config(state, cx);
        // Also when the wake for the last beat was lost with a dropped event.
        if state.next_beat == 0 || cx.now >= state.next_beat + self.config.heartbeat_us {
            self.next_beat(state, cx);
        }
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
            Input::Undelivered {
                to,
                kind,
                body,
                failure,
            } => {
                cx.log(format!("{kind} to {to} not delivered: {}", failure.message));
                let member = state.members.iter().find(|(_, m)| m.path == to);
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
        self.hand_out(state, cx);
        Ok(())
    }
}

impl<P: Policy> Group<P> {
    /// Brings the members in line with the installed configuration.
    fn follow_config(&self, state: &mut State, cx: &mut Cx) {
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
            cx.send(&request.from, &m.kind, body);
            if role == Some(Role::Close) {
                let request = state.requests.remove(&key).expect("found above");
                if request.member.is_some_and(|(_, code)| code == member.have) {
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
                    given_at: 0,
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
                    cx.send(&state.members[&name].path, &kind, body);
                }
                _ => state.items.push((kind, body)),
            }
        }
        let streams = self.contract.messages.iter().any(|(_, r)| *r == Role::Feed);
        let mut load: BTreeMap<&str, usize> = BTreeMap::new();
        for (name, _) in state.requests.values().filter_map(|r| r.member.as_ref()) {
            *load.entry(name).or_default() += 1;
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
                self.config.policy.pick(&candidates, &request.body)
            };
            let Some(i) = chosen else {
                continue;
            };
            candidates[i].open_requests += 1;
            let member = &state.members[candidates[i].name];
            request.member = Some((candidates[i].name.into(), member.have.clone()));
            request.attempts += 1;
            request.given_at = cx.now;
            let mut body = request.body.clone();
            body["id"] = key.to_string().into();
            cx.send(&member.path, &request.kind, body);
            for (kind, body) in &request.follows {
                cx.send(&member.path, kind, body.clone());
            }
        }
    }

    /// Frees requests their member lost; answers those tried too often.
    fn take_back(&self, state: &mut State, lost: impl Fn(u64, &Request) -> bool, cx: &mut Cx) {
        state.requests.retain(|key, request| {
            if !lost(*key, request) {
                return true;
            }
            request.member = None;
            if request.attempts < self.config.policy.attempts() {
                return true;
            }
            let failure = Failure {
                code: "unavailable".into(),
                message: format!("{} members failed on this request", request.attempts),
                retryable: false,
            };
            let (kind, body) = self.contract.failed(&request.id, failure);
            cx.send(&request.from, kind, body);
            false
        });
    }

    fn fault(&self, state: &mut State, fault: Fault, cx: &mut Cx) {
        let found = state
            .members
            .iter_mut()
            .find(|(_, m)| m.coglet == fault.coglet);
        let Some((name, member)) = found else {
            return cx.log(format!("fault of {}, not a member", fault.coglet));
        };
        let name = name.clone();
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
        let excess = member.failures.len().saturating_sub(32);
        member.failures.drain(..excess);
        member.have.clone_from(&fault.revision);
        member.proved = 0;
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
        match recovery {
            Recovery::RollBack => {
                if let Some(good) = member.good.clone() {
                    state.rejected.insert(fault.revision);
                    member.want = good;
                }
                member.owed = Some(Owed::new(event_id, true));
                resume(&name, member, cx);
            }
            Recovery::Restart => {
                member.owed = Some(Owed::new(event_id, true));
                resume(&name, member, cx);
            }
            Recovery::DropEvent => {
                member.owed = Some(Owed::new(event_id, false));
                resume(&name, member, cx);
                self.take_back(state, |_, r| r.is_with(&name), cx);
            }
            Recovery::Replace => {
                stop(&mut state.stopping, coglet, cx);
                member.replacements.push(cx.now);
                *member = Member {
                    host_name: format!("{name}-{}", state.next),
                    want: member.good.clone().unwrap_or_else(|| member.want.clone()),
                    good: member.good.take(),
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
                if let Some(listener) = &self.config.listener {
                    let body = serde_json::json!({"id": name, "reason": fault.reason});
                    cx.send(listener, "group.gave_up", body);
                }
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
        let Some(member) = state.members.get_mut(name) else {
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
            ("create" | "start" | "code" | "read" | "keep", Err(f)) => {
                cx.log(format!("{step} {name}: {}", f.message));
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
        let Some(member) = state.members.get_mut(name) else {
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

    fn next_beat(&self, state: &mut State, cx: &mut Cx) {
        state.next_beat = cx.now + self.config.heartbeat_us;
        cx.timer(BEAT, self.config.heartbeat_us);
    }

    fn beat(&self, state: &mut State, cx: &mut Cx) {
        self.next_beat(state, cx);
        for coglet in std::mem::take(&mut state.stopping) {
            stop(&mut state.stopping, coglet, cx);
        }
        let patience = self.config.policy.patience();
        let now = cx.now;
        let late = |_, r: &Request| r.member.is_some() && now - r.given_at > patience;
        self.take_back(state, late, cx);
        let mut stuck = Vec::new();
        for (name, member) in &mut state.members {
            member.unanswered += 1;
            if member.unanswered > 2 {
                member.unanswered = 0;
                stuck.push(name.clone());
            } else if member.status == Status::Up {
                cx.send(&member.path, PING, serde_json::json!({"id": BEAT}));
            }
        }
        for name in stuck {
            cx.log(format!("{name} is silent"));
            self.look(state, &name, cx);
        }
    }
}

fn bytes(body: &Value) -> usize {
    body.to_string().len()
}

fn tag(step: &str, name: &str, about: &str) -> String {
    serde_json::json!([step, name, about]).to_string()
}

fn settle(member: &mut Member, event_id: &str) {
    if let Some(owed) = member.owed.as_mut().filter(|o| o.event_id == event_id) {
        owed.settled = true;
    }
}

/// Stops a coglet that is no longer a member; every beat repeats it until done.
fn stop(stopping: &mut BTreeSet<String>, coglet: String, cx: &mut Cx) {
    if !coglet.is_empty() {
        let request = Manage::Stop {
            coglet: coglet.clone(),
        };
        cx.manage(tag("stop", "", &coglet), request);
        stopping.insert(coglet);
    }
}

fn info(v: &Value) -> Option<Info> {
    serde_json::from_value(v.clone()).ok()
}

/// The host will never accept this code, so trying again is pointless.
fn refused(f: &Failure) -> bool {
    matches!(
        f.code.as_str(),
        "invalid_argument" | "not_found" | "permission_denied"
    )
}

fn retry(name: &str, member: &mut Member, cx: &mut Cx) {
    if member.status == Status::Up {
        member.status = Status::Starting;
    }
    let wait = SECOND << member.tries.min(6);
    member.tries += 1;
    cx.timer(format!("{LOOK}{name}"), wait.min(MAX_BACKOFF));
}

fn create(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("create", name, ""),
        Manage::Create {
            name: member.host_name.clone(),
            revision: member.want.clone(),
        },
    );
}

/// Everything a stopped member needs to run again: the code it should have, a
/// decision about the event that failed, and a start. The host does them in order.
fn resume(name: &str, member: &Member, cx: &mut Cx) {
    let coglet = member.coglet.clone();
    if member.have != member.want {
        set_code(name, member, cx);
    }
    if let Some(owed) = member.owed.clone().filter(|o| !o.settled) {
        let (coglet, event_id) = (coglet.clone(), owed.event_id);
        let tag = tag("keep", name, &event_id);
        let request = if owed.keep {
            Manage::Redeliver { coglet, event_id }
        } else {
            Manage::Drop { coglet, event_id }
        };
        cx.manage(tag, request);
    }
    cx.manage(tag("start", name, ""), Manage::Start { coglet });
}

fn read(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("read", name, ""),
        Manage::Read {
            coglet: member.coglet.clone(),
        },
    );
}

fn set_code(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("code", name, &member.want),
        Manage::SetCode {
            coglet: member.coglet.clone(),
            revision: member.want.clone(),
            expected: member.have.clone(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::WORKER;
    use crate::step::Effect;
    use serde_json::json;

    fn group() -> Group<Simple> {
        let config = json!({"members": [{"name": "a", "revision": "r"}, {"name": "b", "revision": "r"}],
            "policy": {}});
        Group {
            contract: &WORKER,
            config: serde_json::from_value(config).unwrap(),
        }
    }
    fn feed(state: &mut State, input: Input) -> Vec<Effect> {
        let mut cx = Cx::at(SECOND);
        group().handle(state, input, &mut cx).unwrap();
        cx.effects
    }
    fn message(from: &str, kind: &str, body: Value) -> Input {
        Input::Message(Message {
            from: from.into(),
            from_id: String::new(),
            kind: kind.into(),
            body,
        })
    }
    fn done(tag: &str, result: Value) -> Input {
        let (step, name) = tag.split_once(':').unwrap();
        Input::Outcome {
            tag: super::tag(step, name, ""),
            result: Ok(result),
        }
    }
    /// What was sent to coglets, as (path, kind, body).
    fn sent(effects: Vec<Effect>) -> Vec<(String, String, Value)> {
        effects
            .into_iter()
            .filter_map(|e| match e {
                Effect::Send(s) => Some((s.to, s.kind, s.body)),
                _ => None,
            })
            .collect()
    }
    fn info(name: &str, state: &str) -> Value {
        json!({"coglet": name, "path": format!("/{name}"), "revision": "r", "state": state})
    }
    fn up() -> State {
        let mut state = State::default();
        for name in ["a", "b"] {
            feed(
                &mut state,
                done(&format!("create:{name}"), info(name, "stopped")),
            );
            feed(&mut state, done(&format!("start:{name}"), json!({})));
        }
        state
    }

    #[test]
    fn steering_follows_a_request_to_its_next_member() {
        let mut state = up();
        let job = json!({"id": "x", "spec": 1});
        let first = sent(feed(&mut state, message("/me", "worker.job", job)));
        assert_eq!(
            first,
            [(
                "/a".into(),
                "worker.job".into(),
                json!({"id": "0", "spec": 1})
            )]
        );
        let steer = message("/me", "worker.steer", json!({"id": "x", "message": "left"}));
        let steered = ("worker.steer".into(), json!({"id": "0", "message": "left"}));
        assert_eq!(
            sent(feed(&mut state, steer)),
            [("/a".into(), steered.0, steered.1)]
        );
        // Nobody else can steer it, and only its member can answer it.
        let other = message(
            "/you",
            "worker.steer",
            json!({"id": "x", "message": "right"}),
        );
        assert!(sent(feed(&mut state, other)).is_empty());
        let forged = json!({"id": "0", "result": {"ok": 1}});
        assert!(sent(feed(&mut state, message("/b", "worker.done", forged))).is_empty());

        let lost = Input::Undelivered {
            to: "/a".into(),
            kind: "worker.job".into(),
            body: json!({"id": "0"}),
            failure: Failure {
                code: "internal".into(),
                message: "unknown".into(),
                retryable: false,
            },
        };
        let kinds: Vec<_> = sent(feed(&mut state, lost))
            .into_iter()
            .map(|m| (m.0, m.1))
            .collect();
        let expect = |k: &str| ("/b".to_owned(), k.to_owned());
        assert_eq!(kinds, [expect("worker.job"), expect("worker.steer")]);
    }

    #[test]
    fn a_silent_member_is_looked_at() {
        let mut state = up();
        for _ in 0..2 {
            let pings = sent(feed(&mut state, Input::Timer(BEAT.into())));
            assert_eq!(pings.len(), 2);
            feed(&mut state, message("/b", PONG, json!({"id": BEAT})));
        }
        feed(&mut state, Input::Timer(BEAT.into()));
        assert_eq!(state.members["a"].status, Status::Starting);
        assert_eq!(state.members["b"].status, Status::Up);
        // A fault nobody reported yet is not restarted blindly.
        feed(&mut state, done("read:a", info("a", "faulted")));
        assert_eq!(state.members["a"].status, Status::Starting);
        let effects = feed(&mut state, done("read:a", info("a", "stopped")));
        assert!(
            effects.iter().any(
                |e| matches!(e, Effect::Call { capability, .. } if capability == "coglet.start")
            )
        );
    }

    #[test]
    fn a_failed_host_request_is_tried_again() {
        let mut state = State::default();
        feed(&mut state, Input::Timer(BEAT.into()));
        let failure = Failure {
            code: "unavailable".into(),
            message: String::new(),
            retryable: true,
        };
        let failed = Input::Outcome {
            tag: tag("create", "a", ""),
            result: Err(failure),
        };
        let effects = feed(&mut state, failed);
        let Some(Effect::Timer { name, .. }) = effects.last() else {
            panic!("no timer in {effects:?}");
        };
        let again = feed(&mut state, Input::Timer(name.clone()));
        assert!(again.iter().any(
            |e| matches!(e, Effect::Call { capability, .. } if capability == "coglet.create")
        ));
    }

    /// The requests made of the host, as (capability, args).
    fn asked(effects: &[Effect]) -> Vec<(String, Value)> {
        let call = |e: &Effect| match e {
            Effect::Call {
                capability, args, ..
            } => Some((capability.clone(), args.clone())),
            _ => None,
        };
        effects.iter().filter_map(call).collect()
    }
    fn failure(code: &str) -> Failure {
        Failure {
            code: code.into(),
            message: String::new(),
            retryable: code == "unavailable",
        }
    }

    #[test]
    fn a_start_that_fails_after_the_event_was_settled_is_repeated() {
        let mut state = up();
        let fault = Fault {
            coglet: "a".into(),
            revision: "r".into(),
            reason: "trap".into(),
            event_id: "e1".into(),
            fault_id: "f1".into(),
        };
        let effects = feed(&mut state, Input::Fault(fault.clone()));
        let names =
            |effects: &[Effect]| asked(effects).into_iter().map(|a| a.0).collect::<Vec<_>>();
        assert_eq!(names(&effects), ["coglet.redeliver", "coglet.start"]);
        assert!(asked(&feed(&mut state, Input::Fault(fault))).is_empty());
        let settled = Input::Outcome {
            tag: tag("keep", "a", "e1"),
            result: Ok(json!({})),
        };
        feed(&mut state, settled);
        let failed = Input::Outcome {
            tag: tag("start", "a", ""),
            result: Err(failure("unavailable")),
        };
        feed(&mut state, failed);
        feed(&mut state, Input::Timer("look:a".into()));
        let effects = feed(&mut state, done("read:a", info("a", "faulted")));
        assert_eq!(names(&effects), ["coglet.start"]);
    }

    #[test]
    fn a_late_refusal_is_about_the_code_it_names() {
        let mut state = up();
        let mut group = group();
        for revision in ["r2", "r3"] {
            group.config.members[0].revision = revision.into();
            let mut cx = Cx::at(SECOND);
            let other = Input::Timer("other".into());
            group.handle(&mut state, other, &mut cx).unwrap();
            assert_eq!(asked(&cx.effects)[0].1["revision"], revision);
        }
        let refused = Input::Outcome {
            tag: tag("code", "a", "r2"),
            result: Err(failure("invalid_argument")),
        };
        group
            .handle(&mut state, refused, &mut Cx::at(SECOND))
            .unwrap();
        assert_eq!(state.members["a"].want, "r3");
        // The configuration no longer names r2, so there is nothing to remember.
        assert!(!state.rejected.contains("r3"));
    }

    #[test]
    fn requests_beyond_the_limit_are_refused() {
        let mut state = State::default();
        let big = "x".repeat(600_000);
        for id in ["1", "2"] {
            let job = json!({"id": id, "spec": big});
            let effects = feed(&mut state, message("/me", "worker.job", job));
            let answers = sent(effects);
            assert_eq!(answers.is_empty(), id == "1");
            if let Some((to, _, body)) = answers.first() {
                assert_eq!((to.as_str(), &body["id"]), ("/me", &json!("2")));
                assert_eq!(body["result"]["error"]["code"], "resource_exhausted");
            }
        }
    }
}
