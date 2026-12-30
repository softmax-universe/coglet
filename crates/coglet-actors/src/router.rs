//! Level 2.1 — `Router`: authenticated address routing (zero guest patch authority),
//! `OperatorAdapter`-only `Presence` `CheckIn` gate, and hop-capped cycle-checked `CellMail`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::actor::{
    Actor, ActorException, AdapterId, Alarm, AlarmKind, AlarmSeverity, AuthenticatedSender,
    CogAddr, CorrId, Effects, Event, EventPayload, RoleTag, SessionId, StepContext,
};

/// Source compatibility for embeddings using the old observation name.
pub type PresenceMode = ObservationMode;

pub const MAX_CELL_MAIL_HOPS: u8 = 2;
pub type MailId = String;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// Whether an operator is watching progress, independent of cogent presence.
pub enum ObservationMode {
    Present {
        observer_session: SessionId,
        since_ms: u64,
    },
    Absent {
        last_seen_ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoutedMsg {
    pub to: CogAddr,
    pub correlation_id: Option<CorrId>,
    pub topic: String,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveredMsg {
    pub from: Option<AuthenticatedSender>,
    pub to: CogAddr,
    pub correlation_id: Option<CorrId>,
    pub topic: String,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMail {
    pub mail_id: MailId,
    pub to: CogAddr,
    pub root_lineage_id: String,
    pub hop_count: u8,
    pub priority: i32,
    pub contract_refs: Vec<String>,
    pub brief: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedCellMail {
    pub from: AuthenticatedSender,
    pub mail: CellMail,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckInItem {
    pub source: Option<CogAddr>,
    pub logical_time: u64,
    pub summary: String,
}

/// Guest-facing router messages: intentionally contains ZERO `Coglet::patch` variants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RouterIn {
    RegisterLocal {
        addr: CogAddr,
    },
    UnregisterLocal {
        addr: CogAddr,
    },
    RegisterPeerPrefix {
        addr_prefix: String,
        peer_hub: String,
    },
    SetPresence(ObservationMode),
    FlushCheckIn,
    Deliver(RoutedMsg),
    ReportProgress {
        stuck: bool,
        is_human_ask: bool,
        summary: String,
    },
    SendCellMail(CellMail),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RouterOut {
    LocalDeliver(DeliveredMsg),
    PeerForward {
        peer_hub: String,
        msg: DeliveredMsg,
    },
    Undelivered {
        return_to: Option<CogAddr>,
        target: CogAddr,
        correlation_id: Option<CorrId>,
        reason: String,
    },
    LiveStream {
        source: Option<CogAddr>,
        stuck: bool,
        is_human_ask: bool,
        summary: String,
    },
    CheckInDigest {
        items: Vec<CheckInItem>,
        dropped_count: usize,
    },
    DeliverCellMail(VerifiedCellMail),
    EscalateMailLoop {
        from: Option<CogAddr>,
        mail: CellMail,
        reason: String,
    },
    UnauthorizedPresenceAttempt {
        sender: Option<AuthenticatedSender>,
    },
}

#[derive(Clone, Debug)]
pub struct Router {
    operator_adapter_id: AdapterId,
    observation: ObservationMode,
    local_endpoints: BTreeSet<CogAddr>,
    peer_prefixes: BTreeMap<String, String>,
    check_in_buffer: VecDeque<CheckInItem>,
    dropped_check_ins: usize,
    max_check_in_buffer: usize,
    seen_mail_ids: BTreeSet<MailId>,
    lineage_visited_scopes: BTreeMap<String, BTreeSet<String>>,
    pair_mail_counts: BTreeMap<(String, String), u32>,
    max_mails_per_pair: u32,
}

impl Default for Router {
    fn default() -> Self {
        Self::new("operator")
    }
}

impl Router {
    pub fn new(operator_adapter_id: impl Into<String>) -> Self {
        Self {
            operator_adapter_id: operator_adapter_id.into(),
            observation: ObservationMode::Absent { last_seen_ms: 0 },
            local_endpoints: BTreeSet::new(),
            peer_prefixes: BTreeMap::new(),
            check_in_buffer: VecDeque::new(),
            dropped_check_ins: 0,
            max_check_in_buffer: 128,
            seen_mail_ids: BTreeSet::new(),
            lineage_visited_scopes: BTreeMap::new(),
            pair_mail_counts: BTreeMap::new(),
            max_mails_per_pair: 8,
        }
    }

    pub fn with_max_mails_per_pair(mut self, limit: u32) -> Self {
        self.max_mails_per_pair = limit.max(1);
        self
    }

    pub fn observation(&self) -> &ObservationMode {
        &self.observation
    }

    /// Compatibility accessor; this is operator observation, not cogent attention.
    pub fn presence(&self) -> &ObservationMode {
        self.observation()
    }

    pub fn register_local(&mut self, addr: CogAddr) {
        self.local_endpoints.insert(addr);
    }

    fn scope_prefix(addr: &CogAddr) -> String {
        // Extracts `cog://<hub>/<domain>` so intra-lane paths identify their owning lane/scope.
        let raw = addr.as_str();
        if let Some(rest) = raw.strip_prefix("cog://") {
            let mut parts = rest.split('/');
            if let (Some(hub), Some(domain)) = (parts.next(), parts.next()) {
                return format!("cog://{hub}/{domain}");
            }
        }
        raw.to_owned()
    }

    fn drain_check_in(&mut self) -> Option<RouterOut> {
        if self.check_in_buffer.is_empty() && self.dropped_check_ins == 0 {
            return None;
        }
        let items: Vec<CheckInItem> = self.check_in_buffer.drain(..).collect();
        let dropped_count = self.dropped_check_ins;
        self.dropped_check_ins = 0;
        Some(RouterOut::CheckInDigest {
            items,
            dropped_count,
        })
    }

    fn apply_observation_change(&mut self, next: ObservationMode, outputs: &mut Vec<RouterOut>) {
        let became_present = matches!(next, ObservationMode::Present { .. });
        self.observation = next;
        if became_present && let Some(digest) = self.drain_check_in() {
            outputs.push(digest);
        }
    }

    fn route_message(
        &self,
        sender: Option<AuthenticatedSender>,
        msg: RoutedMsg,
        outputs: &mut Vec<RouterOut>,
    ) {
        if self.local_endpoints.contains(&msg.to) {
            outputs.push(RouterOut::LocalDeliver(DeliveredMsg {
                from: sender,
                to: msg.to,
                correlation_id: msg.correlation_id,
                topic: msg.topic,
                payload: msg.payload,
            }));
            return;
        }
        if let Some((_, peer_hub)) = self
            .peer_prefixes
            .iter()
            .filter(|(prefix, _)| msg.to.as_str().starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
        {
            outputs.push(RouterOut::PeerForward {
                peer_hub: peer_hub.clone(),
                msg: DeliveredMsg {
                    from: sender,
                    to: msg.to,
                    correlation_id: msg.correlation_id,
                    topic: msg.topic,
                    payload: msg.payload,
                },
            });
            return;
        }
        outputs.push(RouterOut::Undelivered {
            return_to: sender.map(|s| s.addr),
            target: msg.to,
            correlation_id: msg.correlation_id,
            reason: "unknown target CogAddr".into(),
        });
    }

    fn handle_cell_mail(
        &mut self,
        sender: Option<AuthenticatedSender>,
        mut mail: CellMail,
        outputs: &mut Vec<RouterOut>,
    ) {
        let Some(from) = sender else {
            outputs.push(RouterOut::EscalateMailLoop {
                from: None,
                mail,
                reason: "CellMail requires runtime-stamped AuthenticatedSender".into(),
            });
            return;
        };

        if !self.seen_mail_ids.insert(mail.mail_id.clone()) {
            // Idempotent dedup across peered routers.
            return;
        }

        mail.hop_count = mail.hop_count.saturating_add(1);
        if mail.hop_count > MAX_CELL_MAIL_HOPS {
            outputs.push(RouterOut::EscalateMailLoop {
                from: Some(from.addr),
                mail,
                reason: format!("hop_count exceeds MAX_CELL_MAIL_HOPS ({MAX_CELL_MAIL_HOPS})"),
            });
            return;
        }

        let src_scope = Self::scope_prefix(&from.addr);
        let dst_scope = Self::scope_prefix(&mail.to);
        let visited = self
            .lineage_visited_scopes
            .entry(mail.root_lineage_id.clone())
            .or_default();
        visited.insert(src_scope.clone());
        if !visited.insert(dst_scope.clone()) {
            let reason = format!(
                "root_lineage_id `{}` cycle detected targeting `{dst_scope}`",
                mail.root_lineage_id
            );
            outputs.push(RouterOut::EscalateMailLoop {
                from: Some(from.addr),
                mail,
                reason,
            });
            return;
        }

        let count = self
            .pair_mail_counts
            .entry((src_scope, dst_scope))
            .or_insert(0);
        *count = count.saturating_add(1);
        if *count > self.max_mails_per_pair {
            outputs.push(RouterOut::EscalateMailLoop {
                from: Some(from.addr),
                mail,
                reason: "per-pair CellMail rate limit exceeded".into(),
            });
            return;
        }

        outputs.push(RouterOut::DeliverCellMail(VerifiedCellMail { from, mail }));
    }
}

impl Actor for Router {
    type In = RouterIn;
    type Out = RouterOut;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        let mut fx = Effects::new();
        for ev in events {
            match &ev.payload {
                EventPayload::AdapterEvent {
                    adapter,
                    event_name,
                    payload,
                    ..
                } if *adapter == self.operator_adapter_id => {
                    if event_name == "presence.set" {
                        if let Ok(mode) = serde_json::from_value::<ObservationMode>(payload.clone())
                        {
                            self.apply_observation_change(mode, &mut fx.outputs);
                        }
                    } else if event_name == "presence.flush"
                        && let Some(digest) = self.drain_check_in()
                    {
                        fx.outputs.push(digest);
                    }
                }
                EventPayload::Msg(msg) => match msg {
                    RouterIn::RegisterLocal { addr } => {
                        self.local_endpoints.insert(addr.clone());
                    }
                    RouterIn::UnregisterLocal { addr } => {
                        self.local_endpoints.remove(addr);
                    }
                    RouterIn::RegisterPeerPrefix {
                        addr_prefix,
                        peer_hub,
                    } => {
                        self.peer_prefixes
                            .insert(addr_prefix.clone(), peer_hub.clone());
                    }
                    RouterIn::SetPresence(mode) => {
                        let is_operator = ev
                            .sender
                            .as_ref()
                            .map(|s| s.role == RoleTag::Operator)
                            .unwrap_or(false);
                        if !is_operator {
                            fx.alarms.push(Alarm {
                                source: ctx.addr().clone(),
                                severity: AlarmSeverity::Warning,
                                kind: AlarmKind::GrantDenied,
                                summary: "non-Operator attempted SetPresence".into(),
                            });
                            fx.outputs.push(RouterOut::UnauthorizedPresenceAttempt {
                                sender: ev.sender.clone(),
                            });
                        } else {
                            self.apply_observation_change(mode.clone(), &mut fx.outputs);
                        }
                    }
                    RouterIn::FlushCheckIn => {
                        let is_operator = ev
                            .sender
                            .as_ref()
                            .map(|s| s.role == RoleTag::Operator)
                            .unwrap_or(false);
                        if !is_operator {
                            fx.outputs.push(RouterOut::UnauthorizedPresenceAttempt {
                                sender: ev.sender.clone(),
                            });
                        } else if let Some(digest) = self.drain_check_in() {
                            fx.outputs.push(digest);
                        }
                    }
                    RouterIn::Deliver(routed) => {
                        self.route_message(ev.sender.clone(), routed.clone(), &mut fx.outputs);
                    }
                    RouterIn::ReportProgress {
                        stuck,
                        is_human_ask,
                        summary,
                    } => {
                        let src = ev.sender.as_ref().map(|s| s.addr.clone());
                        if matches!(self.observation, ObservationMode::Present { .. })
                            || *stuck
                            || *is_human_ask
                        {
                            fx.outputs.push(RouterOut::LiveStream {
                                source: src,
                                stuck: *stuck,
                                is_human_ask: *is_human_ask,
                                summary: summary.clone(),
                            });
                        } else {
                            if self.check_in_buffer.len() >= self.max_check_in_buffer {
                                self.check_in_buffer.pop_front();
                                self.dropped_check_ins += 1;
                            }
                            self.check_in_buffer.push_back(CheckInItem {
                                source: src,
                                logical_time: ev.logical_time,
                                summary: summary.clone(),
                            });
                        }
                    }
                    RouterIn::SendCellMail(mail) => {
                        self.handle_cell_mail(ev.sender.clone(), mail.clone(), &mut fx.outputs);
                    }
                },
                _ => {}
            }
        }
        Ok(fx)
    }
}
