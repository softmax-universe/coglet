//! Host-only, outbound AIDE 1.0.0 adapter. No guest networking or subprocesses.
//! Pure Boundary runs identically during live transport and offline replay.
//! Reconnect is explicit: callers restore sequence/offset and refetch state;
//! actions are never automatically retried after an ambiguous disconnect.
pub mod contract;
pub mod transport;

use contract::Contract;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid AIDE contract or frame")]
    Invalid,
    #[error("AIDE capability not granted")]
    Denied,
    #[error("AIDE transport unavailable")]
    Unavailable,
    #[error("AIDE router admission failed")]
    Admission,
}
pub type Result<T> = std::result::Result<T, Error>;

/// Trusted host configuration. Wire fields never create grants or select targets.
#[derive(Clone)]
pub struct Grants {
    pub target: String,
    pub frontend_id: String,
    pub session_id: String,
    pub scope: Value,
    pub inbound: BTreeSet<String>,
    pub outbound: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "params", rename_all = "snake_case")]
pub enum Inbound {
    Chat(Value),
    Surface(Value),
    Cancel(Value),
    Input(Value),
    ReadWork(Value),
    FrontendClosed(Value),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouterEvent {
    pub source: String,
    pub seq: u64,
    pub correlation_id: String,
    pub kind: String,
    pub payload: Inbound,
}
impl RouterEvent {
    /// Admission still uses the router's existing authenticated host policy seam.
    pub fn admit(&self, store: &mut crate::Store, target: &str, offset: u64) -> Result<u64> {
        store
            .admit_events(
                &self.source,
                target,
                offset,
                &[serde_json::to_value(self).map_err(|_| Error::Invalid)?],
            )
            .map_err(|_| Error::Admission)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    SendMessage { record: Value },
    AskUser { id: String, prompt: String },
    DisplayView { id: String, data: Value },
    WorkRecord { change: Value },
}

pub struct Boundary {
    contract: Contract,
    grants: Grants,
    seq: u64,
    bound: bool,
}
impl Boundary {
    /// `seq` is the last admitted sequence, restored by the host on reconnect.
    pub fn new(grants: Grants, seq: u64) -> Result<Self> {
        if grants.target.is_empty() || grants.session_id.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            contract: Contract::pinned()?,
            grants,
            seq,
            bound: false,
        })
    }
    pub fn target(&self) -> &str {
        &self.grants.target
    }
    pub fn bind(&mut self, frame: &Value) -> Result<()> {
        if self.bound {
            return Err(Error::Invalid);
        }
        self.contract.validate("backend_binding", frame)?;
        self.bound = true;
        Ok(())
    }
    pub fn receive(&mut self, frame: &Value) -> Result<RouterEvent> {
        if !self.bound {
            return Err(Error::Invalid);
        }
        if frame["frontend_id"] != self.grants.frontend_id {
            return Err(Error::Denied);
        }
        let (name, kind, payload) = if frame["message"]["method"] == "frontend.closed" {
            if !self.grants.inbound.contains("frontend.closed") {
                return Err(Error::Denied);
            }
            (
                "backend_frontend_closed".to_owned(),
                "frontend.closed".to_owned(),
                Inbound::FrontendClosed(frame.clone()),
            )
        } else {
            if frame["frontend_id"] != self.grants.frontend_id {
                return Err(Error::Denied);
            }
            let m = &frame["message"];
            let method = m["method"].as_str().unwrap_or("reply");
            if !self.grants.inbound.contains(method) {
                return Err(Error::Denied);
            }
            let p = &m["params"];
            if p.get("session_id")
                .is_some_and(|s| s != &self.grants.session_id)
                || p.get("scope").is_some_and(|s| s != &self.grants.scope)
            {
                return Err(Error::Denied);
            }
            let payload = match method {
                "chat.send" => Inbound::Chat(p.clone()),
                "surface.event" => Inbound::Surface(p.clone()),
                "chat.cancel" | "task.cancel" => Inbound::Cancel(p.clone()),
                "input.respond" | "clarification.response" => Inbound::Input(p.clone()),
                "state.get" | "state.list" => Inbound::ReadWork(p.clone()),
                _ => return Err(Error::Invalid),
            };
            let name = format!("backend_{}", method.replace('.', "_"));
            (name, method.to_owned(), payload)
        };
        self.contract.validate(&name, frame)?;
        let seq = self.seq.checked_add(1).ok_or(Error::Invalid)?;
        let source = format!("aide:{}", self.grants.frontend_id);
        let id = frame["message"]["id"].as_str().unwrap_or("notice");
        // Structured tuple avoids collisions between frontend/method/request namespaces.
        let correlation_id = json!([source, kind, id, seq]).to_string();
        self.seq = seq;
        Ok(RouterEvent {
            source,
            seq,
            correlation_id,
            kind,
            payload,
        })
    }
    pub fn send(&self, action: &Action) -> Result<Value> {
        if !self.bound {
            return Err(Error::Invalid);
        }
        let (method, params, id) = match action {
            Action::SendMessage { record } => {
                if record["session_id"] != self.grants.session_id {
                    return Err(Error::Denied);
                }
                ("chat.message", record.clone(), None)
            }
            Action::AskUser { id, prompt } => (
                "clarification.request",
                json!({
                    "prompt":prompt,"session_id":self.grants.session_id,"scope":self.grants.scope
                }),
                Some(id),
            ),
            Action::DisplayView { id, data } => (
                "surface.act",
                json!({
                    "scope":self.grants.scope,"data":data
                }),
                Some(id),
            ),
            Action::WorkRecord { change } => ("state.changed", change.clone(), None),
        };
        if !self.grants.outbound.contains(method) {
            return Err(Error::Denied);
        }
        if params.get("scope").is_some_and(|s| s != &self.grants.scope) {
            return Err(Error::Denied);
        }
        let mut message = json!({"jsonrpc":"2.0","method":method,"params":params});
        if let Some(id) = id {
            message["id"] = json!(id);
        }
        let frame = json!({"frontend_id":self.grants.frontend_id,"message":message});
        self.contract
            .validate(&format!("backend_{}", method.replace('.', "_")), &frame)?;
        Ok(frame)
    }
}

/// Frozen, caller-supplied inputs only: no clock, RNG, sockets or spawned tasks.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", content = "value", rename_all = "snake_case")]
pub enum ReplayStep {
    Binding(Value),
    Inbound(Value),
    Outbound(Action),
}
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    pub events: Vec<RouterEvent>,
    pub frames: Vec<Value>,
}
pub fn replay(boundary: &mut Boundary, steps: &[ReplayStep]) -> Result<Replay> {
    let mut result = Replay {
        events: vec![],
        frames: vec![],
    };
    for step in steps {
        match step {
            ReplayStep::Binding(v) => boundary.bind(v)?,
            ReplayStep::Inbound(v) => result.events.push(boundary.receive(v)?),
            ReplayStep::Outbound(a) => result.frames.push(boundary.send(a)?),
        }
    }
    Ok(result)
}
