//! The open requests of a group: who works on which, and what becomes of them when that
//! member fails.
use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Request {
    pub(super) from: String,
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) body: Value,
    /// Later messages about it, replayed when another member takes over.
    pub(super) follows: Vec<(String, Value)>,
    /// Member working on it, and the code that member had.
    pub(super) member: Option<(String, String)>,
    pub(super) attempts: u32,
    /// Attempts the policy does not count.
    #[serde(default)]
    pub(super) free: u32,
    /// How many exceptions of a kind the policy has answered.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) handled: BTreeMap<contract::Trouble, usize>,
    pub(crate) given_at: u64,
    /// Its member has to hear it once more: an event was dropped there that may have
    /// been about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) again: bool,
    /// Its member has said something about it since it was told, so it can work on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) heard: bool,
    /// How often its member has heard it once more.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) repeats: u32,
    /// Whether a member ever heard of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) told: bool,
    /// How often it went from one coglet to another. It has another id at each of them, so
    /// that a late answer of an earlier one ends nothing, also if it comes back there.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) moves: u32,
    /// Its member got stuck on it and needed somebody's help. That is its result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) helped: bool,
    /// Path and id of the member it was taken from, which may still work on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) had: Option<(String, String)>,
}

/// The request a member means, if that is still the one it was told about.
pub(super) fn meant(requests: &BTreeMap<u64, Request>, id: &str) -> Option<u64> {
    let key = id.split('.').next()?.parse().ok()?;
    requests.get(&key).filter(|r| r.name(key) == id)?;
    Some(key)
}

/// Whether that coglet is still a member that can hear something.
fn runs(members: &BTreeMap<String, Member>, (_, coglet): &(String, String)) -> bool {
    let up = |m: &Member| matches!(m.status, Status::Up | Status::Starting);
    members.values().any(|m| m.coglet == *coglet && up(m))
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The answer to a request that was cancelled before a member heard of it.
pub(super) fn cancelled() -> Failure {
    Failure {
        code: "cancelled".into(),
        message: "the job was cancelled before it began".into(),
        retryable: false,
    }
}

impl Request {
    pub(super) fn is_with(&self, name: &str) -> bool {
        self.member.as_ref().is_some_and(|(n, _)| n == name)
    }
    /// Whether no member has ever heard of it.
    pub(super) fn is_untold(&self) -> bool {
        self.member.is_none() && !self.told && self.attempts == 0
    }
    /// What members call it.
    pub(super) fn name(&self, key: u64) -> String {
        match self.moves {
            0 => key.to_string(),
            n => format!("{key}.{n}"),
        }
    }
    /// Sends it to a member, with all that was said about it since.
    fn give(&self, key: u64, path: &str, cx: &mut Cx) {
        let mut body = self.body.clone();
        body["id"] = self.name(key).into();
        cx.send(path, &self.kind, body);
        for (kind, body) in &self.follows {
            let mut body = body.clone();
            body["id"] = self.name(key).into();
            cx.send(path, kind, body);
        }
    }
    pub(super) fn bytes(&self) -> usize {
        let follows = self.follows.iter().map(|(_, body)| bytes(body));
        bytes(&self.body) + follows.sum::<usize>()
    }
}

impl State {
    /// Has these requests of a member handed out once more. A member that still works on
    /// one ignores the repetition.
    pub(crate) fn repeat(&mut self, name: &str, which: impl Fn(&Request) -> bool) {
        let member = self.members.get(name);
        let had = member.map(|m| (m.path.clone(), m.coglet.clone()));
        for r in self.requests.values_mut() {
            if r.is_with(name) && which(r) {
                r.member = None;
                r.had.clone_from(&had);
                r.again = false;
                r.heard = false;
                r.helped = false;
                r.repeats = 0;
                r.attempts = r.attempts.saturating_sub(1);
            }
        }
    }
}

impl<P: Policy> Group<P> {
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
    pub(super) fn hand_out(&self, state: &mut State, cx: &mut Cx) {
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
            let had = request.had.take();
            if had.as_ref().is_none_or(|(_, id)| *id != member.coglet) {
                // Two of them must not work on it.
                if let Some((path, _)) = had.filter(|had| runs(&state.members, had)) {
                    self.cancel(&request.name(*key), &path, true, cx);
                }
                request.moves += u32::from(request.told || request.attempts > 1);
            }
            request.told = true;
            request.give(*key, &member.path, cx);
        }
    }

    /// Tells a member now, and not when somebody else gets them, which requests were taken
    /// from it: nobody else may be there to get them.
    pub(crate) fn let_go(&self, state: &mut State, name: &str, cx: &mut Cx) {
        let Some(member) = state.members.get(name) else {
            return;
        };
        let its = |r: &&mut Request| r.had.as_ref().is_some_and(|(_, id)| *id == member.coglet);
        let taken = state.requests.iter_mut().filter(|(_, r)| its(r));
        for (key, request) in taken {
            request.had = None;
            if matches!(member.status, Status::Up | Status::Starting) {
                self.cancel(&request.name(*key), &member.path, true, cx);
            }
        }
    }

    /// Has a member end a request that is no longer its own.
    pub(super) fn cancel(&self, id: &str, path: &str, moved: bool, cx: &mut Cx) {
        if let Some((kind, body)) = self.contract.cancel(id, moved) {
            cx.send(path, kind, body);
        }
    }

    /// Has a member that goes on without one of its events hear again what it works on
    /// once it runs. The event may have been about any of it, and a member knows what it
    /// still has. Another one would begin anew while this one goes on.
    ///
    /// What it has said nothing about since it was told may be what it fails on, so that
    /// goes to others, and so does what it has heard as often as members may be given one
    /// request: it may be what they fail on later. The patience for it goes on meanwhile.
    pub(super) fn say_again(&self, state: &mut State, name: &str, cx: &mut Cx) {
        let limit = self.config.policy.attempts();
        let stuck = |r: &Request| !r.heard || r.repeats >= limit;
        self.take_back(state, |_, r| r.is_with(name) && stuck(r), cx);
        let have = state.members.get(name).map(|m| m.have.clone());
        for r in state.requests.values_mut() {
            let Some((_, code)) = r.member.as_ref().filter(|(n, _)| n == name) else {
                continue;
            };
            if have.as_ref() == Some(code) && !r.helped {
                state.served.push(Served {
                    code: code.clone(),
                    given_at: r.given_at,
                    request: r.body.clone(),
                    answer: None,
                });
            }
            r.again = true;
            r.heard = false;
            r.repeats += 1;
        }
    }

    /// Frees requests their member lost; answers those tried too often.
    pub(super) fn take_back(
        &self,
        state: &mut State,
        lost: impl Fn(u64, &Request) -> bool,
        cx: &mut Cx,
    ) {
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
                request.repeats = 0;
                request.had = member.map(|m| (m.path.clone(), m.coglet.clone()));
                let counted = std::mem::take(&mut request.helped);
                if !counted && member.is_none_or(|m| m.have == code) {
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
            if let Some((path, _)) = request.had.as_ref().filter(|had| runs(members, had)) {
                self.cancel(&request.name(*key), path, false, cx);
            }
            false
        });
    }
}
