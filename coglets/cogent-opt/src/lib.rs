//! `cogent-opt`: built-in optimizer coglet for a Cogent (`/user/<handle>/cogent/<name>/cogent-opt`).
//!
//! Actively simplifies, improves turn success, and reduces latency across all cogent
//! integrations by aggregating observations (`observer`), diagnosing & scheduling upstream
//! Forge work + answering Baby Bear self-diagnostic queries (`optimizer`), auto-applying
//! reversible local coglet patches with fault rollback (`patcher`), and logging structured
//! `GrowthEntry` records (`journal`) for self-audit and `cogent.softmax.com`.
pub mod journal;
pub mod native;
pub mod observer;
pub mod optimizer;
pub mod patcher;
pub mod state;

use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_kinds::step::{Coglet, Cx, Input, ReadCode, code_json};
use observer::AuditDigest;
use serde::Deserialize;
use state::{GrowthEntry, SETTINGS_PATH, Settings, State, TurnRecord};

#[derive(Debug, Clone)]
pub struct CogentOpt {
    pub settings: Settings,
    native_snapshot: Option<Vec<u8>>,
}

#[derive(Debug, Deserialize)]
struct PatchRequest {
    target: String,
    revision: String,
    summary: String,
}

#[derive(Debug, Deserialize)]
struct HelperAsk {
    id: String,
    text: String,
}

impl Coglet for CogentOpt {
    type State = State;

    fn open(read: &mut ReadCode<'_>) -> Result<Self, HostError> {
        let settings: Settings = code_json(read, SETTINGS_PATH)?;
        let native_snapshot = read(native::PATH).ok().flatten();
        Ok(Self {
            settings,
            native_snapshot,
        })
    }

    fn handle(&self, state: &mut Self::State, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        native::ingest(state, self.native_snapshot.as_deref(), cx.now);
        match input {
            Input::Fault(fault) => {
                let rolled = patcher::on_fault(&self.settings, state, cx, &fault);
                if !rolled {
                    journal::record(
                        state,
                        cx,
                        GrowthEntry {
                            ts_ms: cx.now / 1_000,
                            kind: "digest".into(),
                            axis: "success".into(),
                            summary: format!("Observed fault on coglet {}", fault.coglet),
                            target: Some(fault.coglet),
                            lane: None,
                            dedup_key: None,
                            metrics: state.metrics_history.back().copied(),
                        },
                    );
                }
            }
            Input::Outcome { tag, result } => {
                let _ = patcher::on_outcome(state, cx, &tag, result);
            }
            Input::Timer(_) => {
<<<<<<< 2db4659c39d1b96f408b8fb5dbb1e7e73d6549a7
                native::coverage(state, cx);
                let digest = AuditDigest::fresh(&state.observations, cx.now);
                let point = digest.metric_point(cx.now / 1_000, state.simplifications_applied);
                state.push_metric(point);
                patcher::verify_patches(&self.settings, state, cx, point);
=======
                let digest = AuditDigest::recent(
                    &state.observations,
                    cx.now,
                    self.settings.audit_interval_us,
                );
                let point = digest.available_point(cx.now / 1_000, state.simplifications_applied);
                if let Some(point) = point {
                    state.push_metric(point);
                    patcher::verify_patches(&self.settings, state, cx, point);
                }
>>>>>>> 5bbccc0a801aa98734e1340c2294d0c5a3f65259
                let findings = optimizer::diagnose(&digest);
                let _ = optimizer::schedule_findings(&self.settings, state, cx, &findings);
                let summary = if point.is_none() {
                    digest.unavailable_summary()
                } else {
                    format!(
                        "Audit: {} turns, {}% success, p50 {}ms, {} findings",
                        digest.turns,
                        digest.success_pct,
                        digest.p50_ms,
                        findings.len()
                    )
                };
                // Emit a coverage transition immediately, then one heartbeat
                // every twelve audit intervals instead of identical empty digests.
                let previous = state
                    .recent_journal
                    .iter()
                    .rev()
                    .find(|e| e.kind == "digest" || e.kind == "coverage");
                let emit = point.is_some()
                    || previous.is_none_or(|e| {
                        e.summary != summary
                            || (cx.now / 1_000).saturating_sub(e.ts_ms)
                                >= self.settings.audit_interval_us.saturating_mul(12) / 1_000
                    });
                if emit {
                    journal::record(
                        state,
                        cx,
                        GrowthEntry {
                            ts_ms: cx.now / 1_000,
                            kind: if point.is_some() {
                                "digest"
                            } else {
                                "coverage"
                            }
                            .into(),
                            axis: "meta".into(),
                            summary,
                            target: None,
                            lane: None,
                            dedup_key: None,
                            metrics: point,
                        },
                    );
                }
                cx.timer("audit", self.settings.audit_interval_us);
                state.audit_timer_armed = true;
                return Ok(());
            }
            Input::Message(msg) => match msg.kind.as_str() {
                "cogent_opt.observe" => {
                    if !self.settings.may_observe(&msg.from) {
                        journal::record(
                            state,
                            cx,
                            GrowthEntry {
                                ts_ms: cx.now / 1_000,
                                kind: "audit_denied".into(),
                                axis: "meta".into(),
                                summary: "Ignored unauthorized cogent_opt.observe sender".into(),
                                target: None,
                                lane: None,
                                dedup_key: None,
                                metrics: None,
                            },
                        );
                        return Ok(());
                    }
                    if let Ok(rec) = serde_json::from_value::<TurnRecord>(msg.body) {
                        state.push_observation(rec);
                    }
                }
                "cogent_opt.audit_summary" => {
                    if self.settings.may_observe(&msg.from) {
                        native::summary(&self.settings, state, cx, msg.body);
                    }
                }
                "cogent_opt.patch" => {
                    if !self.settings.may_propose(&msg.from) {
                        journal::record(
                            state,
                            cx,
                            GrowthEntry {
                                ts_ms: cx.now / 1_000,
                                kind: "audit_denied".into(),
                                axis: "meta".into(),
                                summary: "Ignored unauthorized cogent_opt.patch sender".into(),
                                target: None,
                                lane: None,
                                dedup_key: None,
                                metrics: None,
                            },
                        );
                        return Ok(());
                    }
                    if let Ok(req) = serde_json::from_value::<PatchRequest>(msg.body) {
<<<<<<< 2db4659c39d1b96f408b8fb5dbb1e7e73d6549a7
                        let digest = AuditDigest::fresh(&state.observations, cx.now);
                        let baseline = (digest.turns > 0).then(|| {
                            digest.metric_point(cx.now / 1_000, state.simplifications_applied)
                        });
=======
                        let digest = AuditDigest::recent(
                            &state.observations,
                            cx.now,
                            self.settings.audit_interval_us,
                        );
                        let baseline =
                            digest.available_point(cx.now / 1_000, state.simplifications_applied);
>>>>>>> 5bbccc0a801aa98734e1340c2294d0c5a3f65259
                        let _ = patcher::request_patch(
                            &self.settings,
                            state,
                            cx,
                            &req.target,
                            &req.revision,
                            &req.summary,
                            baseline,
                        );
                    }
                }
                "helper.ask" | "cogent_opt.ask" => {
                    if msg.from != self.settings.parent {
                        return Ok(());
                    }
                    if let Ok(ask) = serde_json::from_value::<HelperAsk>(msg.body) {
                        optimizer::answer_question(
                            &self.settings,
                            state,
                            cx,
                            &msg.from,
                            &ask.id,
                            &ask.text,
                        );
                    }
                }
                _ => {}
            },
            Input::Undelivered { .. } | Input::Event { .. } => {}
        }
        if !state.audit_timer_armed {
            cx.timer("audit", self.settings.audit_interval_us);
            state.audit_timer_armed = true;
        }
        Ok(())
    }
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    coglet_kinds::run::<CogentOpt, H>(ctx, events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use coglet_kinds::contract::Failure;
    use coglet_kinds::manage::{Fault, Info};
    use coglet_kinds::step::{Effect, Message};
    use serde_json::json;
    use state::{PatchStatus, ToolError};

    pub(super) fn test_settings() -> Settings {
        Settings {
            parent: "/user/alice/cogent/babybear".into(),
            self_id: Some("coglet:self".into()),
            athena_helper: "/user/alice/cogent/babybear/athena".into(),
            proposers: vec!["/user/alice/lanes/cogent-opt".into()],
            observers: vec!["/user/alice/cogent/babybear/observer".into()],
            allowed_targets: vec!["coglet:child-a".into()],
            allowed_lanes: vec![],
            max_open_per_lane: 2,
            rollback_cooldown_us: 3_600_000_000,
            verify_window_us: 60_000_000,
            audit_interval_us: 300_000_000,
        }
    }

    fn msg(from: &str, kind: &str, body: serde_json::Value) -> Input {
        Input::Message(Message {
            from: from.into(),
            from_id: "coglet:sender".into(),
            kind: kind.into(),
            body,
        })
    }

    #[test]
    fn unauthorized_senders_and_self_patch_are_rejected() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(10_000);

        opt.handle(
            &mut st,
            msg(
                "/user/stranger/cogent",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-2", "summary": "bad"}),
            ),
            &mut cx,
        )
        .unwrap();
        assert!(st.pending_reads.is_empty());

        // Self-patch refused even from parent.
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:self", "revision": "rev-2", "summary": "self"}),
            ),
            &mut cx,
        )
        .unwrap();
        assert!(st.pending_reads.is_empty());
    }

    #[test]
    fn async_patch_and_fault_rollback_with_cooldown() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(1_000_000);

        // 1. Propose patch -> emits Manage::Read
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-2", "summary": "Tighten prompt"}),
            ),
            &mut cx,
        )
        .unwrap();
        assert_eq!(st.pending_reads.len(), 1);
        let read_tag = st.pending_reads.keys().next().unwrap().clone();
        assert!(matches!(
            &cx.effects[0],
            Effect::Call { capability, .. } if capability == "coglet.read"
        ));

        // 2. Read outcome arrives -> emits Manage::SetCode with CAS expected = rev-1
        let mut cx = Cx::at(2_000_000);
        let info = serde_json::to_value(Info {
            coglet: "coglet:child-a".into(),
            path: "/user/alice/cogent/babybear/child-a".into(),
            revision: "rev-1".into(),
            state: "running".into(),
        })
        .unwrap();
        opt.handle(
            &mut st,
            Input::Outcome {
                tag: read_tag,
                result: Ok(info),
            },
            &mut cx,
        )
        .unwrap();
        assert_eq!(
            st.active_patches["coglet:child-a"].status,
            PatchStatus::Applied
        );
        assert!(matches!(
            &cx.effects[0],
            Effect::Call { capability, args, .. }
                if capability == "coglet.set_code" && args["expected"] == "rev-1" && args["revision"] == "rev-2"
        ));

        // 3. Target faults on rev-2 -> auto-rolls back with SetCode + Redeliver + Start
        let mut cx = Cx::at(3_000_000);
        opt.handle(
            &mut st,
            Input::Fault(Fault {
                coglet: "coglet:child-a".into(),
                revision: "rev-2".into(),
                reason: "trap".into(),
                event_id: "ev-99".into(),
                fault_id: "f-1".into(),
            }),
            &mut cx,
        )
        .unwrap();
        assert_eq!(
            st.active_patches["coglet:child-a"].status,
            PatchStatus::RolledBack
        );
        let caps: Vec<&str> = cx
            .effects
            .iter()
            .filter_map(|e| match e {
                Effect::Call { capability, .. } => Some(capability.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            caps,
            vec!["coglet.set_code", "coglet.redeliver", "coglet.start"]
        );

        // 4. Cooldown blocks immediate re-patch.
        let mut cx = Cx::at(4_000_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-3", "summary": "retry"}),
            ),
            &mut cx,
        )
        .unwrap();
        assert!(st.pending_reads.is_empty());
    }

    #[test]
    fn rejected_set_code_is_marked_failed_and_never_verified() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(1_000_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-2", "summary": "test"}),
            ),
            &mut cx,
        )
        .unwrap();
        let read_tag = st.pending_reads.keys().next().unwrap().clone();
        let info = serde_json::to_value(Info {
            coglet: "coglet:child-a".into(),
            path: "/user/alice/cogent/babybear/child-a".into(),
            revision: "rev-1".into(),
            state: "running".into(),
        })
        .unwrap();
        opt.handle(
            &mut st,
            Input::Outcome {
                tag: read_tag,
                result: Ok(info),
            },
            &mut cx,
        )
        .unwrap();
        let set_tag = st.active_patches["coglet:child-a"].set_tag.clone().unwrap();
        opt.handle(
            &mut st,
            Input::Outcome {
                tag: set_tag,
                result: Err(Failure {
                    code: "conflict".into(),
                    message: "stale".into(),
                    retryable: false,
                }),
            },
            &mut cx,
        )
        .unwrap();
        assert_eq!(
            st.active_patches["coglet:child-a"].status,
            PatchStatus::Failed
        );

        // Even after verify_window_us elapses, Failed is never promoted to Verified.
        let mut cx = Cx::at(500_000_000);
        opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
            .unwrap();
        assert_eq!(
            st.active_patches["coglet:child-a"].status,
            PatchStatus::Failed
        );
    }

    #[test]
    fn three_axis_audit_schedules_with_cap_and_answers_helper_ask() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(10_000_000);

        for i in 0..3 {
            let rec = TurnRecord {
                at_us: 1_000_000 + i,
                route: "computer".into(),
                outcome: "done".into(),
                ms: 4_200,
                prep_ms: 1_515,
                cogent_sync: Some("late".into()),
                tool_errors: vec![ToolError {
                    tool: "browser.batch".into(),
                    error: "permission_denied".into(),
                }],
                reply_class: "blocked_action".into(),
                heard_shape: if i == 0 {
                    "punct_only".into()
                } else {
                    "normal".into()
                },
                prompt_bytes: 14_000,
                model_rounds: 4,
            };
            opt.handle(
                &mut st,
                msg(
                    "/user/alice/cogent/babybear",
                    "cogent_opt.observe",
                    serde_json::to_value(rec).unwrap(),
                ),
                &mut cx,
            )
            .unwrap();
        }

        // Interactive helper.ask -> helper.answer <= 2048 bytes with echoed id
        let mut cx = Cx::at(20_000_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "helper.ask",
                json!({"id": "ask-42", "text": "fix that"}),
            ),
            &mut cx,
        )
        .unwrap();

        let answer = cx.effects.iter().find_map(|e| match e {
            Effect::Send(s) if s.kind == "helper.answer" => Some(s),
            _ => None,
        });
        let answer = answer.expect("expected helper.answer");
        assert_eq!(answer.to, "/user/alice/cogent/babybear");
        assert_eq!(answer.body["id"], "ask-42");
        assert!(answer.body["text"].as_str().unwrap().len() <= optimizer::MAX_HELPER_ANSWER_BYTES);
        assert!(st.scheduled_cards.len() >= 3);
        assert!(st.open_cards_for_lane("softmax-app") <= 2);
        // Self-logging emitted structured GrowthEntry JSON via Cx::log
        assert!(cx.effects.iter().any(|e| matches!(e, Effect::Log(_))));
    }

    #[test]
    fn journal_scrubs_pii() {
        let scrubbed = journal::scrub_summary(
            "Failed on https://private.example.com/x for alice@example.com with sk-secret123",
        );
        assert!(!scrubbed.contains("private.example.com"));
        assert!(!scrubbed.contains("alice@example.com"));
        assert!(!scrubbed.contains("sk-secret123"));
    }

    #[test]
    fn audit_timer_arms_on_first_activity_and_rearms_on_fire() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(1_000_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear/observer",
                "cogent_opt.observe",
                json!({"at_us": 1_000_000, "route": "chat", "outcome": "ok", "ms": 200}),
            ),
            &mut cx,
        )
        .unwrap();
        assert!(st.audit_timer_armed);
        assert!(cx.effects.iter().any(|e| matches!(
            e,
            Effect::Timer { name, at } if name == "audit" && *at == 301_000_000
        )));

        // Firing the timer must re-arm it for the next interval.
        let mut cx = Cx::at(301_000_000);
        opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
            .unwrap();
        assert!(cx.effects.iter().any(|e| matches!(
            e,
            Effect::Timer { name, at } if name == "audit" && *at == 601_000_000
        )));
    }

    #[test]
    fn overlapping_patch_to_same_target_is_rejected_while_in_flight() {
        let opt = CogentOpt {
            settings: test_settings(),
            native_snapshot: None,
        };
        let mut st = State::default();
        let mut cx = Cx::at(1_000_000);

        // First proposal starts a pending Manage::Read.
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-2", "summary": "first"}),
            ),
            &mut cx,
        )
        .unwrap();
        assert_eq!(st.pending_reads.len(), 1);

        // Second proposal while pending_read is in flight must be rejected.
        let mut cx2 = Cx::at(1_500_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-3", "summary": "overlap"}),
            ),
            &mut cx2,
        )
        .unwrap();
        assert_eq!(st.pending_reads.len(), 1);
        assert!(
            cx2.effects
                .iter()
                .all(|e| !matches!(e, Effect::Call { .. }))
        );

        // Complete Read + SetCode so patch is in PatchStatus::Applied (unverified).
        let read_tag = st.pending_reads.keys().next().unwrap().clone();
        let info = serde_json::to_value(Info {
            coglet: "coglet:child-a".into(),
            path: "/user/alice/cogent/babybear/child-a".into(),
            revision: "rev-1".into(),
            state: "running".into(),
        })
        .unwrap();
        let mut cx3 = Cx::at(2_000_000);
        opt.handle(
            &mut st,
            Input::Outcome {
                tag: read_tag,
                result: Ok(info),
            },
            &mut cx3,
        )
        .unwrap();
        let set_tag = st.active_patches["coglet:child-a"].set_tag.clone().unwrap();
        opt.handle(
            &mut st,
            Input::Outcome {
                tag: set_tag,
                result: Ok(json!({"ok": true})),
            },
            &mut cx3,
        )
        .unwrap();
        assert_eq!(
            st.active_patches["coglet:child-a"].status,
            PatchStatus::Applied
        );

        // Proposal while unverified Applied patch is soaking must also be rejected.
        let mut cx4 = Cx::at(3_000_000);
        opt.handle(
            &mut st,
            msg(
                "/user/alice/cogent/babybear",
                "cogent_opt.patch",
                json!({"target": "coglet:child-a", "revision": "rev-3", "summary": "overlap2"}),
            ),
            &mut cx4,
        )
        .unwrap();
        assert_eq!(st.active_patches["coglet:child-a"].new_revision, "rev-2");
        assert!(
            cx4.effects
                .iter()
                .all(|e| !matches!(e, Effect::Call { .. }))
        );
    }
}

#[cfg(test)]
mod coverage_tests;
