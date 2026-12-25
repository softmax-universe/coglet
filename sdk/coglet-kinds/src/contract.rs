//! The message contracts that are the coglet types.
//!
//! Every body is an object with an `id` chosen by the sender. A request is
//! identified by (sender path, id): repeating one that is still open changes
//! nothing, and every request gets exactly one closing message. Stream items are
//! the exception: nobody answers them, they may arrive twice with the same `id`,
//! and `stream` says which of them belong together. That shape is all a composite
//! needs to stand in for a leaf without knowing its payloads.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where a coglet's code tree declares its type.
pub const CONTRACT_PATH: &str = "/code/contract.json";

/// Contents of [`CONTRACT_PATH`]. Changed messages are a new version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    pub contract: String,
    pub version: u64,
}

/// What a message does to the request it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Caller to coglet: starts a request.
    Open,
    /// Caller to coglet: about a request that is already open.
    Follow,
    /// Caller to coglet: one item of a stream; gets no answer.
    Feed,
    /// Coglet to caller: news about an open request.
    Interim,
    /// Coglet to caller: the one answer, `{id, result}`.
    Close,
    /// Coglet to its listener: not about any request.
    Notice,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Contract {
    pub name: &'static str,
    pub version: u64,
    pub messages: &'static [(&'static str, Role)],
}

pub const ROUTER: Contract = Contract {
    name: "router",
    version: 1,
    messages: &[("route.ask", Role::Open), ("route.target", Role::Close)],
};
pub const INTERFACE: Contract = Contract {
    name: "interface",
    version: 1,
    messages: &[
        ("interface.deliver", Role::Open),
        ("interface.delivered", Role::Close),
        ("interface.received", Role::Notice),
    ],
};
pub const WORKER: Contract = Contract {
    name: "worker",
    version: 1,
    messages: &[
        ("worker.job", Role::Open),
        ("worker.steer", Role::Follow),
        ("worker.cancel", Role::Follow),
        ("worker.progress", Role::Interim),
        ("worker.done", Role::Close),
    ],
};
pub const STORE: Contract = Contract {
    name: "store",
    version: 1,
    messages: &[("store.ask", Role::Open), ("store.answer", Role::Close)],
};
pub const JUDGE: Contract = Contract {
    name: "judge",
    version: 1,
    messages: &[("judge.evidence", Role::Open), ("judge.score", Role::Close)],
};
pub const AGGREGATOR: Contract = Contract {
    name: "aggregator",
    version: 1,
    messages: &[
        ("aggregate.item", Role::Feed),
        ("aggregate.ask", Role::Open),
        ("aggregate.answer", Role::Close),
        ("aggregate.summary", Role::Notice),
    ],
};
/// What a coglet says to its supervisor when something comes up that it cannot deal
/// with. Every type may speak it besides its own contract, so no coglet declares it.
/// The supervisor handles an exception or raises it to its own, and the one on top asks
/// a person. Whoever raised it repeats it until the answer comes, and goes on then.
pub const EXCEPTION: Contract = Contract {
    name: "exception",
    version: 1,
    messages: &[
        ("exception.raised", Role::Open),
        ("exception.withdrawn", Role::Follow),
        ("exception.handled", Role::Close),
    ],
};
pub const CONTRACTS: [&Contract; 6] = [&ROUTER, &INTERFACE, &WORKER, &STORE, &JUDGE, &AGGREGATOR];

impl Contract {
    pub fn of(declared: &Declared) -> Option<&'static Contract> {
        CONTRACTS
            .into_iter()
            .find(|c| c.name == declared.contract && c.version == declared.version)
    }
    pub fn role(&self, kind: &str) -> Option<Role> {
        self.messages
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, r)| *r)
    }
    /// Whether a second coglet cannot stand in for one that ran for a while: it
    /// keeps data between requests, or holds a connection to the outside.
    pub fn has_history(&self) -> bool {
        matches!(self.name, "store" | "aggregator" | "interface")
    }
    /// The message that has a coglet end a request before it is done, for the contracts
    /// that have one. `moved` says that it is no longer that of this coglet.
    pub fn cancel(&self, id: &str, moved: bool) -> Option<(&'static str, Value)> {
        let mut body = json!({"id": id});
        if moved {
            body["moved"] = true.into();
        }
        (self.name == "worker").then_some(("worker.cancel", body))
    }
    /// What becomes of a message about a request when a coglet hands it on to the member
    /// that has the request. One that moved from there moved away from all its members.
    pub fn hand_on(&self, kind: &str, body: &mut Value) {
        if self.name == "worker" && kind == "worker.cancel" && body["moved"] == true {
            body["away"] = true.into();
        }
    }
    /// The closing message for a request nobody could complete.
    pub fn failed(&self, id: &str, failure: Failure) -> (&'static str, Value) {
        let (kind, _) = self
            .messages
            .iter()
            .find(|(_, r)| *r == Role::Close)
            .expect("every contract closes its requests");
        (
            kind,
            json!({"id": id, "result": Outcome::<Value>::Error(failure)}),
        )
    }
}

/// `retryable` is true only where the effect certainly did not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome<T> {
    Ok(T),
    Error(Failure),
}

/// Picks who should get an item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Router {
    #[serde(rename = "route.ask")]
    Ask { id: String, item: Value },
    #[serde(rename = "route.target")]
    Target { id: String, result: Outcome<String> },
}

/// Connects the outside world. `channel` names a conversation, feed or repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Interface {
    #[serde(rename = "interface.deliver")]
    Deliver {
        id: String,
        channel: String,
        content: Value,
    },
    #[serde(rename = "interface.delivered")]
    Delivered { id: String, result: Outcome<Value> },
    #[serde(rename = "interface.received")]
    Received {
        id: String,
        channel: String,
        content: Value,
    },
}

/// Does a job. A lane speaks this contract too.
///
/// A job may be said again while it is open, if something may have got lost. What was
/// said about it since then follows once more, in the same order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Worker {
    #[serde(rename = "worker.job")]
    Job { id: String, spec: Value },
    #[serde(rename = "worker.steer")]
    Steer { id: String, message: Value },
    #[serde(rename = "worker.cancel")]
    Cancel {
        id: String,
        /// It is no job of this member any more: another one has it, or it is answered. What both would use, such as a session that
        /// belongs to the job, stays as it is. The job is answered all the same if it is open, as
        /// whoever stands in between may wait for that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        moved: bool,
        /// With `moved`: nobody beside this member has it either, because a coglet further
        /// up gave it to others. They don't share what belongs to the job here, so a
        /// session of it has to stop.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        away: bool,
    },
    #[serde(rename = "worker.progress")]
    Progress { id: String, update: Value },
    #[serde(rename = "worker.done")]
    Done { id: String, result: Outcome<Value> },
}

/// Answers questions from what it keeps. `query` may also store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Store {
    #[serde(rename = "store.ask")]
    Ask { id: String, query: Value },
    #[serde(rename = "store.answer")]
    Answer { id: String, result: Outcome<Value> },
}

/// Scores evidence from 0 to 1000. Integers, so every replay agrees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    pub score: u32,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Judge {
    #[serde(rename = "judge.evidence")]
    Evidence { id: String, evidence: Value },
    #[serde(rename = "judge.score")]
    Score { id: String, result: Outcome<Score> },
}

/// Condenses streams. It takes items in and sends a summary to its listener
/// whenever its own code decides to; it also answers with the summary so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Aggregator {
    #[serde(rename = "aggregate.item")]
    Item {
        id: String,
        stream: String,
        item: Value,
    },
    #[serde(rename = "aggregate.ask")]
    Ask { id: String, stream: String },
    #[serde(rename = "aggregate.answer")]
    Answer {
        id: String,
        result: Outcome<Condensed>,
    },
    #[serde(rename = "aggregate.summary")]
    Summary {
        id: String,
        stream: String,
        summary: Condensed,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum Exception {
    #[serde(rename = "exception.raised")]
    Raised(Raised),
    /// The cause is gone, so nobody has to answer any more.
    #[serde(rename = "exception.withdrawn")]
    Withdrawn { id: String },
    #[serde(rename = "exception.handled")]
    Handled {
        id: String,
        result: Outcome<Handling>,
    },
}

/// Something a coglet cannot deal with. A job it is about stays open meanwhile. The id
/// names one question of this coglet; whoever asks another one takes another id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Raised {
    pub id: String,
    pub about: About,
    /// Who calls the job so. Without it, that is the receiver of this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    pub kind: Trouble,
    /// What happened, for people.
    pub message: String,
    /// What would help, such as the name of a permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// Answers to choose from, for `say` of the decision, and the one to prefer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried: Option<String>,
    /// When it may work by itself, in microseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    /// The id of a request, as the receiver knows it, or else `caller`.
    Job(String),
    /// The path of a coglet.
    Coglet(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    /// A person has to allow something.
    Permission,
    /// A login, key or right is missing.
    Access,
    /// Tokens, sessions, money or time are used up.
    Limit,
    /// Something has to be decided.
    Question,
    /// It tried and cannot get further.
    Stuck,
    /// A service does not work.
    Outage,
    /// A coglet keeps failing.
    Fault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handling {
    #[serde(rename = "do")]
    pub what: Do,
    /// For whoever goes on with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub say: Option<String>,
    /// Who decided.
    pub by: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    /// Go on from here.
    Continue,
    /// Try the same once more.
    Retry,
    /// End it as failed. A coglet stays down until it gets other code or somebody
    /// starts it.
    GiveUp,
}

/// `items` is how many stream items the content stands for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condensed {
    pub items: u64,
    pub content: Value,
}
