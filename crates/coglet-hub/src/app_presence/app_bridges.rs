//! The connected App Bridges (`planner: true` domains) in one planner turn.
use super::{
    bridge::Bridge,
    desktop_call::{self, Answer},
};
use coglet_llm::computer::bridges::{
    BridgeSummary, Bridges, ForegroundBridgeInfo, SkillReader, answered, failed,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use tokio::{runtime::Handle, sync::Notify};

/// The most a bridge's tool can put in front of the model.
const MAX_RESULT: usize = 65_536;

pub(super) struct Turn {
    bridge: Arc<Bridge>,
    turn: String,
    deadline: Instant,
    stopped: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    /// The domain that serves each tool.
    routes: BTreeMap<String, String>,
    /// A domain that left a call unanswered gets no more of them in this turn.
    unanswered: BTreeSet<String>,
}
impl Turn {
    /// The bridges as they are now, and what the planner is told about them. `target`
    /// is the domain of the turn: a bridge's own when its app is in front.
    pub(super) fn new(
        bridge: Arc<Bridge>,
        target: &str,
        turn: &str,
        deadline: Instant,
        stopped: Arc<AtomicBool>,
        stop_notify: Arc<Notify>,
    ) -> (Self, Bridges) {
        let mut offered = Bridges::default();
        let mut routes = BTreeMap::new();
        for peer in bridge.planner_domains() {
            let name = peer.place.map_or_else(
                || super::domain_badge(&peer.domain).label,
                |place| place.name,
            );
            if peer.domain == target {
                offered.foreground_bridge = Some(ForegroundBridgeInfo {
                    domain: peer.domain.clone(),
                    name: name.clone(),
                    tool_prefix: peer.prefix.clone(),
                });
            }
            for entry in peer.catalog {
                if let Some(cap) = entry["name"].as_str() {
                    routes.insert(cap.to_owned(), peer.domain.clone());
                    offered.external_catalog.push(entry);
                }
            }
            offered.available_bridges.push(BridgeSummary {
                skill_paths: peer
                    .skills
                    .iter()
                    .map(|skill| format!("{}/{}", peer.domain, skill.id))
                    .collect(),
                domain: peer.domain,
                name,
                tool_prefix: peer.prefix,
            });
        }
        let turn = Self {
            bridge,
            turn: turn.to_owned(),
            deadline,
            stopped,
            stop_notify,
            routes,
            unanswered: BTreeSet::new(),
        };
        (turn, offered)
    }
    pub(super) fn skill_reader(&self, runtime: Handle) -> SkillReader {
        let (bridge, stopped) = (self.bridge.clone(), self.stopped.clone());
        Box::new(move |domain, id| {
            if stopped.load(Ordering::Acquire) {
                return Err("turn cancelled".into());
            }
            runtime.block_on(bridge.read_resource(domain, "skills.read", id))
        })
    }
    pub(super) fn serves(&self, cap: &str) -> bool {
        self.routes.contains_key(cap)
    }
    /// A bridge that fails ends its call, not the turn.
    pub(super) async fn call(&mut self, cap: &str, args: Value) -> Result<Value, String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("turn cancelled".into());
        }
        let Some(domain) = self.routes.get(cap) else {
            return Ok(failed("unavailable"));
        };
        let mut unanswered = self.unanswered.contains(domain);
        let answer = desktop_call::dispatch(
            &self.bridge,
            domain,
            cap,
            json!({"kind":"tool_call","capability":cap,"arguments":args}),
            &self.turn,
            self.deadline,
            &self.stopped,
            &self.stop_notify,
            false,
            &mut unanswered,
        )
        .await;
        if unanswered {
            self.unanswered.insert(domain.clone());
        }
        Ok(match answer {
            Ok(Answer::Sent(mut frame)) if frame["kind"] == "tool_result" => {
                let result = answered(frame["result"].take());
                if result.to_string().len() > MAX_RESULT {
                    failed("too_large")
                } else {
                    result
                }
            }
            Ok(Answer::Sent(_)) => failed("invalid_reply"),
            Ok(Answer::Host(code)) => failed(code),
            Err(_) if self.stopped.load(Ordering::Acquire) => return Err("turn cancelled".into()),
            Err(_) => failed("unavailable"),
        })
    }
}
