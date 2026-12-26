//! Optimizer of T: one coglet of contract T, behind an address that speaks T too,
//! whose code is replaced when other code proves better on real requests.
//!
//! Somebody proposes a revision. Code that answers each request on its own is
//! tried beside the live coglet, on a share of the requests. Code with a history
//! or a connection to the outside is tried in place, because a second coglet would
//! not have either: the live coglet is measured, gets the new code, and is measured
//! again. A trial that fails once is over: it gets nothing more, what it has said
//! nothing about goes to the live code, and it finishes the rest if it can go on.
//! So it does after any other verdict, if it can be told to leave a request alone.
//! Whoever serves requests below it goes on too, and nobody else could tell them to stop.
//! So it is stopped only once it has heard what was taken from it.
//! Its answers are real ones: when it answers with an error, that is the answer. Only
//! `unavailable` says that nobody there could do it, so the live code gets that request.
//! So does it when the trial says that it is stuck. If the live code says so, somebody
//! has to help, and the request counts as a failure at once like those of the trial.
//!
//! A child that is a group may take its own members back to older code. Then it no longer
//! runs what it was given, so it says so, and that counts as a failure of its code.
//!
//! [`Optimizer`] keeps the books, and a [`Promotion`] decides. Restarts and
//! rollbacks are those of [`crate::group`], whose [`Group`] does all the work
//! with the live coglet and the trial.
use crate::contract::{
    CONTRACT_PATH, Contract, Declared, Failure, Handling, JUDGE, Outcome, Raised, Role, Score,
};
use crate::group::{self, Candidate, Config as GroupConfig, Group, Policy, Recovery, Simple};
use crate::group::{NOT_KEPT, Status, Trouble, Wanted};
use crate::panel::Panel;
use crate::step::{Coglet, Cx, Input, Message, PING, PONG, ReadCode, SECOND, code_json};
use coglet_guest_rust::HostError;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};

mod panel;

pub const CONFIG_PATH: &str = "/code/optimizer.json";
/// The member every request can go to.
const LIVE: &str = "live";
/// Id of the question whether a trial that is over has heard everything.
const HEARD: &str = "heard";
/// How often to ask that.
const PINGS: u32 = 5;
const MAX_WAITING: usize = 16;
/// How much code from before is remembered to go back to.
const MAX_BEFORE: usize = 8;
/// Answers a judge may owe a score before further ones are not sent to it.
const MAX_UNSCORED: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config<P> {
    /// The code to begin with. Changing it here installs it without a trial.
    pub child: String,
    /// A Judge that scores answers. Without one an answer scores 1000 and an
    /// error 0.
    #[serde(default)]
    pub judge: Option<String>,
    /// Paths that may propose code.
    pub proposers: Vec<String>,
    /// Who hears notices from the child, and every change of the live code.
    #[serde(default)]
    pub listener: Option<String>,
    /// The next one and the two after `in_place` mean the same as for a group.
    #[serde(default)]
    pub raise_to: Option<String>,
    /// Whether to try code in place. Unset, the contract decides.
    #[serde(default)]
    pub in_place: Option<bool>,
    #[serde(default = "group::a_minute")]
    pub heartbeat_us: u64,
    #[serde(default = "group::a_mebibyte")]
    pub max_bytes: usize,
    pub policy: P,
}

/// Messages of an optimizer besides those of its contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Proposal {
    #[serde(rename = "optimizer.propose")]
    Propose { id: String, revision: String },
    #[serde(rename = "optimizer.verdict")]
    Verdict {
        id: String,
        result: Outcome<Verdict>,
    },
    /// To the listener: `revision` is the live code from now on.
    #[serde(rename = "optimizer.live")]
    Live {
        id: String,
        revision: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub promoted: bool,
    pub reason: String,
    pub live: Tally,
    pub trial: Tally,
}

/// Results of one side of a trial.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub count: u64,
    /// Sum of the scores, each from 0 to 1000.
    pub score: u64,
    /// Sum of their squares.
    #[serde(default)]
    pub squares: u64,
    pub time_us: u64,
}
impl Tally {
    fn add(&mut self, score: u32, time_us: u64) {
        let score = u64::from(score.min(1000));
        self.count += 1;
        self.score += score;
        self.squares += score * score;
        self.time_us = self.time_us.saturating_add(time_us);
    }
    pub fn mean_score(&self) -> u64 {
        self.score / self.count.max(1)
    }
    pub fn mean_time_us(&self) -> u64 {
        self.time_us / self.count.max(1)
    }
    /// Variance of the mean score. It is estimated as if there were also a score of 0
    /// and one of 1000, because a few equal scores don't show that all will be equal.
    fn variance(&self) -> f64 {
        let n = self.count as f64 + 2.0;
        let mean = (self.score as f64 + 1000.0) / n;
        let mut spread = (self.squares as f64 + 1e6) / n - mean * mean;
        if spread <= 0.0 {
            // From a version without the squares. Scores can't differ more than this.
            spread = mean * (1000.0 - mean);
        }
        spread / self.count.max(1) as f64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Continue,
    Promote(String),
    Reject(String),
}

/// The decisions of an optimizer.
pub trait Promotion {
    type Recovery: Policy + Clone;
    /// How the live coglet and the trial are kept running.
    fn recovery(&self) -> &Self::Recovery;
    /// Requests out of 1000 that go to a trial beside the live coglet.
    fn share(&self) -> u64;
    /// Whether the live code has been measured often enough before a trial in place.
    fn enough(&self, live: &Tally) -> bool;
    /// `live` is `None` when the live coglet has been given up. `age` is the time
    /// since the trial began.
    fn decide(&self, live: Option<&Tally>, trial: &Tally, age: u64) -> Decision;
}

/// The policy an optimizer starts with: a trial has to be clearly better than the live
/// code. It ends as soon as its lead is certain to be larger or smaller than `margin`,
/// and code that does not get that far with its results and its time is not kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Standard {
    /// Results each side needs before anything is decided.
    pub samples: u64,
    /// In place, the live code is measured only once, before the trial, with so many
    /// results if they are more than `samples`. With few no lead is ever certain.
    pub before: u64,
    /// Results of a trial after which it is over, if they are more than `samples`.
    pub max_samples: u64,
    pub share: u64,
    /// How much higher the mean score of a trial must be. Below 0, code is kept that is
    /// certain to be at most that much worse: for code that is to be faster or cheaper,
    /// or without a judge, where scores can hardly rise.
    pub margin: i64,
    /// How certain the lead must be, in thousandths of its standard error. It is looked
    /// at after every result, so this must be more than for a single look. In a simulation
    /// with the defaults, equal code was kept in 0 to 2 of 100 trials beside the live code.
    pub certainty: u64,
    /// Longest mean time of a trial, in thousandths of that of the live code.
    pub slowdown: u64,
    pub timeout_us: u64,
    /// Set `capacity` here when the child is a group, which has its own queue.
    pub recovery: Simple,
}
impl Default for Standard {
    fn default() -> Self {
        Self {
            samples: 20,
            before: 200,
            max_samples: 500,
            share: 100,
            margin: 20,
            certainty: 3000,
            slowdown: 1500,
            timeout_us: 3 * 24 * 3600 * SECOND,
            recovery: Simple::default(),
        }
    }
}
impl Promotion for Standard {
    type Recovery = Simple;
    fn recovery(&self) -> &Simple {
        &self.recovery
    }
    fn share(&self) -> u64 {
        self.share
    }
    fn enough(&self, live: &Tally) -> bool {
        live.count >= self.before.max(self.samples).max(1)
    }
    fn decide(&self, live: Option<&Tally>, trial: &Tally, age: u64) -> Decision {
        let most = self.max_samples.max(self.samples);
        let few = |side: &Tally| side.count < self.samples.max(1);
        if few(trial) || live.is_some_and(few) {
            return if age > self.timeout_us || trial.count >= most {
                Decision::Reject("too few results in time".into())
            } else {
                Decision::Continue
            };
        }
        let score = trial.mean_score();
        let Some(live) = live else {
            let reason = format!("scores {score}, and the live code does not run");
            return if score > 0 {
                Decision::Promote(reason)
            } else {
                Decision::Reject(reason)
            };
        };
        let (time, live_time) = (trial.mean_time_us(), live.mean_time_us());
        let mean = |side: &Tally| side.score as f64 / side.count.max(1) as f64;
        let lead = mean(trial) - mean(live);
        let error = (trial.variance() + live.variance()).sqrt();
        let doubt = self.certainty as f64 / 1000.0 * error;
        let reason = format!(
            "scores {score} in {time} µs, the live code {} in {live_time} µs; \
             the lead is {lead:.0} ± {doubt:.0} and has to be {}",
            live.mean_score(),
            self.margin
        );
        let fast = u128::from(time) * 1000 <= u128::from(live_time) * u128::from(self.slowdown);
        let margin = self.margin as f64;
        if lead - doubt >= margin {
            if fast {
                Decision::Promote(reason)
            } else {
                Decision::Reject(format!("too slow: {reason}"))
            }
        } else if lead + doubt < margin {
            Decision::Reject(reason)
        } else if trial.count >= most || age > self.timeout_us {
            Decision::Reject(format!("not certain in time: {reason}"))
        } else {
            Decision::Continue
        }
    }
}

/// Sends a share of the requests to the trial and everything else to the live
/// coglet. The rest is up to the policy inside.
pub struct Split<P> {
    /// Name of the trial and its share of 1000 requests.
    trial: Option<(String, u64)>,
    /// The live coglet runs code on trial, which must not count as good yet, or
    /// its first failure would not take it back.
    unproven: bool,
    inner: P,
}
impl<P: Policy> Policy for Split<P> {
    fn pick(&self, members: &[Candidate<'_>], body: &Value, attempts: u32) -> Option<usize> {
        let free = |name: &str| {
            let i = members.iter().position(|m| m.name == name)?;
            self.inner.pick(&members[i..=i], body, attempts)?;
            Some(i)
        };
        // A request that was lost once is not risked again.
        let trial = self.trial.as_ref().filter(|(_, share)| {
            let hash = Sha256::digest(body.to_string());
            let hash = u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"));
            attempts == 0 && hash % 1000 < *share
        });
        trial
            .and_then(|(name, _)| free(name))
            .or_else(|| free(LIVE))
    }
    fn keep(&self, members: &[&str], _: &str) -> Option<usize> {
        members.iter().position(|m| *m == LIVE)
    }
    fn recover(&self, failure: &Trouble<'_>) -> Recovery {
        // The trial is over, so its code must not run again.
        if self.unproven && failure.good.is_some() {
            return Recovery::RollBack;
        }
        self.inner.recover(failure)
    }
    fn proof(&self) -> u32 {
        if self.unproven {
            u32::MAX
        } else {
            self.inner.proof()
        }
    }
    fn attempts(&self) -> u32 {
        self.inner.attempts()
    }
    fn counts(&self, member: &str) -> bool {
        member == LIVE
    }
    fn handle(&self, exception: &Raised, before: usize, now: u64) -> Option<(u64, Handling)> {
        self.inner.handle(exception, before, now)
    }
    fn patience(&self) -> u64 {
        self.inner.patience()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Proposed {
    from: String,
    id: String,
    revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// In place: the live code is measured before the change.
    Before,
    Trying,
    /// Decided; the coglet beside the live one finishes what it has.
    Draining,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Trial {
    proposed: Proposed,
    /// Its member, or `None` for a trial in place.
    beside: Option<String>,
    stage: Stage,
    began: u64,
    /// Requests given out before this do not count.
    since: u64,
    /// The live code was given up, so there is nothing to compare with.
    alone: bool,
    live: Tally,
    trial: Tally,
    /// When it was last asked whether it has heard everything, once it has nothing left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<u64>,
    /// How often it was asked. One that never answers can't hold up the next trial.
    #[serde(default)]
    pings: u32,
    /// It has, also what was taken from it, so it can be stopped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    heard: bool,
}

/// An answer the judge has not scored yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Unscored {
    of_trial: bool,
    time_us: u64,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub live: String,
    /// Code that was live before, the last at the end, without what failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    before: Vec<String>,
    /// The child the owner last configured.
    configured: String,
    trial: Option<Trial>,
    waiting: VecDeque<Proposed>,
    unscored: BTreeMap<String, Unscored>,
    next: u64,
    group: group::State,
}

pub struct Optimizer<P> {
    contract: &'static Contract,
    config: Config<P>,
}

impl<P: Promotion + DeserializeOwned> Coglet for Optimizer<P> {
    type State = State;

    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        let declared: Declared = code_json(read, CONTRACT_PATH)?;
        Ok(Self {
            contract: Contract::of(&declared).ok_or(HostError::InvalidArgument)?,
            config: code_json(read, CONFIG_PATH)?,
        })
    }

    fn handle(&self, state: &mut State, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        self.follow_owner(state, cx)?;
        let judge = |path: &str| self.config.judge.as_deref() == Some(path);
        match input {
            Input::Message(m) if m.kind == "optimizer.propose" => self.propose(state, m, cx)?,
            Input::Message(m) if judge(&m.from) && JUDGE.role(&m.kind) == Some(Role::Close) => {
                scored(state, &m.body, cx);
            }
            Input::Message(m) if m.kind == PONG && m.body["id"] == HEARD => {
                let name = state.trial.as_ref().and_then(|t| t.beside.as_ref());
                let member = name.and_then(|name| state.group.members.get(name));
                let from_trial = member.is_some_and(|x| x.path == m.from);
                if let Some(t) = state.trial.as_mut().filter(|_| from_trial) {
                    t.heard = true;
                }
            }
            Input::Message(m) if m.kind == NOT_KEPT => self.not_kept(state, &m, cx)?,
            Input::Undelivered { to, body, .. } if judge(&to) => {
                state
                    .unscored
                    .remove(body["id"].as_str().unwrap_or_default());
            }
            other => self.group(state).take(&mut state.group, other, cx),
        }
        self.count(state, cx)?;
        self.review(state, cx)?;
        self.group(state).refresh(&mut state.group, cx);
        Ok(())
    }

    fn panel(&self, state: &State, now: u64) -> Option<Panel> {
        let group = self.group(state).config;
        let panel = panel::show(state);
        Some(group::panel::show(panel, &group, &state.group, now))
    }
}

impl<P: Promotion> Optimizer<P> {
    /// The group that serves requests right now.
    fn group(&self, state: &State) -> Group<Split<P::Recovery>> {
        let member = |name: &str, revision: &str| Wanted {
            name: name.into(),
            revision: revision.into(),
        };
        let mut members = vec![member(LIVE, &state.live)];
        let (mut trial, mut unproven) = (None, false);
        if let Some(t) = &state.trial {
            let revision = &t.proposed.revision;
            match (&t.beside, t.stage) {
                (Some(name), stage) => {
                    members.push(member(name, revision));
                    let share = match stage {
                        Stage::Draining => 0,
                        _ if given_up(state) => 1000,
                        _ => self.config.policy.share(),
                    };
                    trial = Some((name.clone(), share));
                }
                (None, Stage::Trying) => {
                    members[0].revision.clone_from(revision);
                    unproven = true;
                }
                (None, _) => {}
            }
        }
        Group {
            contract: self.contract,
            config: GroupConfig {
                members,
                listener: self.config.listener.clone(),
                raise_to: self.config.raise_to.clone(),
                reports_to: None,
                digest: String::new(),
                heartbeat_us: self.config.heartbeat_us,
                idle_heartbeat_us: Some(self.config.heartbeat_us),
                open_heartbeat_us: None,
                max_bytes: self.config.max_bytes,
                guards: Vec::new(),
                policy: Split {
                    trial,
                    unproven,
                    inner: self.config.policy.recovery().clone(),
                },
            },
        }
    }

    fn follow_owner(&self, state: &mut State, cx: &mut Cx) -> Result<(), HostError> {
        let child = &self.config.child;
        if state.configured == *child {
            return Ok(());
        }
        state.configured.clone_from(child);
        if state
            .trial
            .as_ref()
            .is_some_and(|t| t.stage != Stage::Draining)
        {
            self.verdict(state, false, "the owner installed other code".into(), cx)?;
            // The code on trial did not fail, so it may finish what it has.
            self.end(state, false);
        }
        self.go_live(state, child.clone(), "the owner installed it".into(), cx)
    }

    fn go_live(
        &self,
        state: &mut State,
        revision: String,
        reason: String,
        cx: &mut Cx,
    ) -> Result<(), HostError> {
        cx.log(format!("live code is {revision}: {reason}"));
        let before = std::mem::replace(&mut state.live, revision.clone());
        state.before.push(before);
        state.before.retain(|b| !b.is_empty() && *b != revision);
        let old = state.before.len().saturating_sub(MAX_BEFORE);
        state.before.drain(..old);
        state.next += 1;
        let id = state.next.to_string();
        let Some(listener) = &self.config.listener else {
            return Ok(());
        };
        let news = Proposal::Live {
            id,
            revision,
            reason,
        };
        cx.tell(listener, &news)
    }

    /// The live code failed, so nothing goes back to it either.
    fn go_back(
        &self,
        state: &mut State,
        to: String,
        reason: String,
        cx: &mut Cx,
    ) -> Result<(), HostError> {
        let failed = state.live.clone();
        self.go_live(state, to, reason, cx)?;
        state.before.retain(|b| *b != failed);
        self.compare_anew(state, cx)
    }

    /// The child runs, but no longer with all the code it was given.
    fn not_kept(&self, state: &mut State, m: &Message, cx: &mut Cx) -> Result<(), HostError> {
        let members = &mut state.group.members;
        let Some((name, member)) = members.iter_mut().find(|(_, x)| x.path == m.from) else {
            cx.log(format!("ignored {} from {}", m.kind, m.from));
            return Ok(());
        };
        cx.log(format!("{name} does not keep {}", m.body));
        if m.body["since"].as_u64() < Some(member.chosen) {
            return Ok(()); // That was about the code before.
        }
        let code = member.want.clone();
        let is_trial = state.trial.as_ref().is_some_and(|t| {
            t.stage != Stage::Draining
                && t.proposed.revision == code
                && t.beside.as_deref().unwrap_or(LIVE) == name
        });
        if is_trial {
            member.failed = Some((code, cx.now));
            return Ok(());
        }
        let is_live = name == LIVE && code == state.live;
        // If that one has the same fault, the child says so again.
        match state.before.last().cloned().filter(|_| is_live) {
            Some(before) => {
                let reason = format!("the code after it was not kept: {}", m.body["reason"]);
                self.go_back(state, before, reason, cx)
            }
            None => Ok(()),
        }
    }

    fn propose(&self, state: &mut State, m: Message, cx: &mut Cx) -> Result<(), HostError> {
        let (Some(id), Some(revision)) = (m.body["id"].as_str(), m.body["revision"].as_str())
        else {
            cx.log(format!("proposal from {} is malformed", m.from));
            return Ok(());
        };
        let refusal = if !self.config.proposers.contains(&m.from) {
            Some(("permission_denied", false))
        } else if state.waiting.len() >= MAX_WAITING {
            Some(("resource_exhausted", true))
        } else {
            None
        };
        let current = state.trial.as_ref().filter(|t| t.stage != Stage::Draining);
        let mut known = state.waiting.iter().chain(current.map(|t| &t.proposed));
        if known.any(|p| p.from == m.from && p.id == id) {
            return Ok(());
        }
        if let Some((code, retryable)) = refusal {
            let result = Outcome::Error(Failure {
                code: code.into(),
                message: "proposal not accepted".into(),
                retryable,
            });
            let id = id.to_owned();
            return cx.tell(&m.from, &Proposal::Verdict { id, result });
        }
        state.waiting.push_back(Proposed {
            id: id.into(),
            revision: revision.into(),
            from: m.from,
        });
        Ok(())
    }

    /// Adds what the members did in this step to the trial.
    fn count(&self, state: &mut State, cx: &mut Cx) -> Result<(), HostError> {
        let served = std::mem::take(&mut state.group.served);
        let Some(trial) = state.trial.as_mut() else {
            return Ok(());
        };
        for s in served {
            let of_trial = s.code == trial.proposed.revision;
            let known = of_trial || s.code == state.live;
            if trial.stage == Stage::Draining || s.given_at < trial.since || !known {
                continue;
            }
            let time_us = cx.now - s.given_at;
            let score = match (&s.answer, &self.config.judge) {
                (Some(_), Some(_)) if state.unscored.len() >= MAX_UNSCORED => continue,
                (Some(answer), Some(judge)) => {
                    let id = state.next.to_string();
                    state.next += 1;
                    let evidence = json!({"request": s.request, "result": answer["result"]});
                    cx.send(
                        judge,
                        "judge.evidence",
                        json!({"id": id, "evidence": evidence}),
                    );
                    state.unscored.insert(id, Unscored { of_trial, time_us });
                    continue;
                }
                (Some(answer), None) if answer["result"].get("ok").is_some() => 1000,
                _ => 0,
            };
            trial.side(of_trial).add(score, time_us);
        }
        Ok(())
    }

    /// Moves the trial on, and starts the next one when there is none.
    fn review(&self, state: &mut State, cx: &mut Cx) -> Result<(), HostError> {
        if let Some(t) = &state.trial {
            let revision = &t.proposed.revision;
            let member = state.group.members.get(t.beside.as_deref().unwrap_or(LIVE));
            let running = t.beside.is_some() || t.stage == Stage::Trying;
            let failed = running
                && (state.group.rejected.contains(revision)
                    || member
                        .and_then(|m| m.failed.as_ref())
                        .is_some_and(|(code, at)| code == revision && *at >= t.since));
            if t.stage == Stage::Draining {
                let name = &t.beside.clone().unwrap_or_default();
                self.group(state).let_go(&mut state.group, name, cx);
                let member = state.group.members.get(name);
                // The live coglet may have given that code up. This one goes on with it.
                let over = member.is_none_or(|m| m.status == Status::GivenUp);
                let busy = self.group(state).is_busy(&state.group, name, cx.now);
                let path = member.map(|m| m.path.clone()).unwrap_or_default();
                let every = self.config.heartbeat_us;
                let waited = |at: u64| cx.now.saturating_sub(at) >= every;
                let deaf = t.pings >= PINGS && t.asked.is_some_and(waited);
                if over || (!busy && (t.heard || deaf || path.is_empty())) {
                    state.trial = None;
                } else if let Some(t) = &mut state.trial {
                    if busy {
                        (t.asked, t.pings, t.heard) = (None, 0, false);
                    } else if t.asked.is_none_or(waited) {
                        t.asked = Some(cx.now);
                        t.pings += 1;
                        cx.send(&path, PING, json!({"id": HEARD}));
                    }
                }
            } else if failed {
                self.verdict(state, false, "it failed".into(), cx)?;
                self.end(state, true);
            } else {
                self.weigh(state, cx)?;
            }
        }
        // The group took the live code back, or the host refused it.
        if state.group.rejected.contains(&state.live) {
            let have = state.group.members.get(LIVE).map(|m| m.want.clone());
            if let Some(have) = have.filter(|have| *have != state.live) {
                self.go_back(state, have, "the code after it failed".into(), cx)?;
            }
        }
        while state.trial.is_none() {
            let Some(proposed) = state.waiting.pop_front() else {
                break;
            };
            self.begin(state, proposed, cx)?;
        }
        Ok(())
    }

    /// The code the trial is compared with is another one now.
    fn compare_anew(&self, state: &mut State, cx: &mut Cx) -> Result<(), HostError> {
        let Some(t) = state.trial.as_mut().filter(|t| t.stage != Stage::Draining) else {
            return Ok(());
        };
        t.live = Tally::default();
        t.since = cx.now;
        let same = t.proposed.revision == state.live;
        state.unscored.retain(|_, u| u.of_trial);
        if same {
            self.verdict(state, true, "it is the live code".into(), cx)?;
            self.end(state, false);
        }
        Ok(())
    }

    fn begin(&self, state: &mut State, proposed: Proposed, cx: &mut Cx) -> Result<(), HostError> {
        let already = proposed.revision == state.live;
        let in_place = self
            .config
            .in_place
            .unwrap_or_else(|| self.contract.has_history());
        state.next += 1;
        state.trial = Some(Trial {
            proposed,
            beside: (!in_place).then(|| format!("trial-{}", state.next)),
            stage: if in_place && !given_up(state) {
                Stage::Before
            } else {
                Stage::Trying
            },
            began: cx.now,
            since: cx.now,
            alone: given_up(state),
            live: Tally::default(),
            trial: Tally::default(),
            asked: None,
            pings: 0,
            heard: false,
        });
        if already {
            self.verdict(state, true, "it is the live code".into(), cx)?;
            state.trial = None;
        }
        Ok(())
    }

    /// Asks the policy whether the results are enough, and for what.
    fn weigh(&self, state: &mut State, cx: &mut Cx) -> Result<(), HostError> {
        let alone = given_up(state);
        let Some(t) = &mut state.trial else {
            return Ok(());
        };
        let policy = &self.config.policy;
        t.alone |= alone;
        if t.stage == Stage::Before && (alone || policy.enough(&t.live)) {
            t.stage = Stage::Trying;
            t.since = cx.now;
        }
        let live = (!t.alone).then_some(&t.live);
        match policy.decide(live, &t.trial, cx.now - t.began) {
            Decision::Continue => Ok(()),
            Decision::Reject(reason) => {
                self.verdict(state, false, reason, cx)?;
                self.end(state, false);
                Ok(())
            }
            Decision::Promote(reason) => {
                let revision = t.proposed.revision.clone();
                self.verdict(state, true, reason.clone(), cx)?;
                self.go_live(state, revision, reason, cx)?;
                self.end(state, false);
                Ok(())
            }
        }
    }

    fn verdict(
        &self,
        state: &State,
        promoted: bool,
        reason: String,
        cx: &mut Cx,
    ) -> Result<(), HostError> {
        let Some(t) = &state.trial else {
            return Ok(());
        };
        let Proposed { from, id, revision } = &t.proposed;
        cx.log(format!("{revision} promoted: {promoted}: {reason}"));
        let verdict = Verdict {
            promoted,
            reason,
            live: t.live,
            trial: t.trial,
        };
        let id = id.clone();
        let result = Outcome::Ok(verdict);
        cx.tell(from, &Proposal::Verdict { id, result })
    }

    /// Ends a trial after its verdict. One beside the live coglet finishes what it began.
    fn end(&self, state: &mut State, failed: bool) {
        let nobody = given_up(state);
        state.unscored.clear();
        let Some(t) = &mut state.trial else {
            return;
        };
        let tried = t.stage == Stage::Trying;
        t.stage = Stage::Draining;
        let in_place = t.beside.is_none();
        if in_place && tried && t.proposed.revision != state.live {
            // Measured before the trial, so it is what to fall back to.
            if let Some(live) = state.group.members.get_mut(LIVE) {
                live.good = Some(state.live.clone());
            }
            // Whatever the code on trial left lying.
            let since = t.since;
            state.group.repeat(LIVE, |r| r.given_at >= since);
        }
        // Whatever it has said nothing about it may not have begun, and all of it could
        // take it a day. The code that stays does that sooner. One that can't be told to
        // leave a request alone keeps it, or two would do the same. So does one while
        // nobody else runs.
        let nobody = nobody && t.proposed.revision != state.live;
        let takes = failed || (!nobody && self.contract.cancel("", true).is_some());
        if let (Some(name), true) = (&t.beside, takes) {
            state.group.repeat(name, |r| !r.heard);
        }
        if in_place {
            state.trial = None;
        }
    }
}

impl Trial {
    fn side(&mut self, of_trial: bool) -> &mut Tally {
        if of_trial {
            &mut self.trial
        } else {
            &mut self.live
        }
    }
}

/// The live coglet does not run and will not without other code.
fn given_up(state: &State) -> bool {
    let live = state.group.members.get(LIVE);
    live.is_some_and(|m| match m.status {
        Status::GivenUp => true,
        Status::Creating => state.group.rejected.contains(&m.want),
        _ => false,
    })
}

fn scored(state: &mut State, body: &Value, cx: &mut Cx) {
    let id = body["id"].as_str().unwrap_or_default();
    let Some(answer) = state.unscored.remove(id) else {
        return;
    };
    let result = serde_json::from_value::<Outcome<Score>>(body["result"].clone());
    match (result, &mut state.trial) {
        (Ok(Outcome::Ok(s)), Some(t)) => t.side(answer.of_trial).add(s.score, answer.time_us),
        (result, _) => cx.log(format!("no score for {id}: {result:?}")),
    }
}

#[cfg(test)]
mod tests;
