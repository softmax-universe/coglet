//! 3-axis diagnosis (success, latency, simplification), Forge lane scheduling,
//! and interactive `helper.ask` / `helper.answer` Q&A for Baby Bear.
use crate::journal;
use crate::observer::AuditDigest;
use crate::state::{GrowthEntry, PatchStatus, ScheduledWork, Settings, State, clamp_str};
use coglet_kinds::step::Cx;
use serde_json::json;

pub const MAX_HELPER_ANSWER_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub dedup_key: String,
    pub lane: String,
    pub axis: String,
    pub title: String,
    pub summary: String,
}

pub fn diagnose(digest: &AuditDigest) -> Vec<Finding> {
    let mut findings = Vec::new();
    if digest.turns == 0 {
        return findings;
    }

    // 1. Success axis: recurring tool errors (>= 2 occurrences)
    for ((route, tool, error), count) in &digest.tool_error_counts {
        if *count >= 2 {
            let lane = route_to_lane(route, tool);
            findings.push(Finding {
                dedup_key: format!("cogent-opt:{lane}:{tool}:{error}"),
                lane: lane.to_owned(),
                axis: "reliability".into(),
                title: format!("Fix recurring {tool} ({error}) failures"),
                summary: format!("{tool} failed {count} times with {error} on route {route}"),
            });
        }
    }

    if digest.unavailable_replies >= 1 {
        findings.push(Finding {
            dedup_key: "cogent-opt:cogora-dev:probe-unavailable-reply".into(),
            lane: "cogora-dev".into(),
            axis: "reliability".into(),
            title: "Prevent literal UNAVAILABLE replies from probe history pollution".into(),
            summary: format!(
                "Observed {} literal UNAVAILABLE replies in recent window",
                digest.unavailable_replies
            ),
        });
    }

    // 2. Latency axis
    if digest.turns >= 3 && digest.p50_ms > 3_000 {
        findings.push(Finding {
            dedup_key: "cogent-opt:coglet:high-turn-p50".into(),
            lane: "coglet".into(),
            axis: "latency".into(),
            title: "Reduce turn latency (p50 > 3000ms)".into(),
            summary: format!(
                "p50 {}ms, p95 {}ms, p50 prep {}ms over {} turns",
                digest.p50_ms, digest.p95_ms, digest.p50_prep_ms, digest.turns
            ),
        });
    }

    if digest.cogent_late >= 2 {
        findings.push(Finding {
            dedup_key: "cogent-opt:softmax-app:cogent-late".into(),
            lane: "softmax-app".into(),
            axis: "latency".into(),
            title: "Reduce Cogora catch_up latency (cogent:late)".into(),
            summary: format!(
                "Cogora catch_up timed out (cogent:late) on {} of {} turns (p50 prep {}ms)",
                digest.cogent_late, digest.turns, digest.p50_prep_ms
            ),
        });
    }

    if digest.slow_minecraft_turns >= 2 {
        findings.push(Finding {
            dedup_key: "cogent-opt:craftmax:slow-cancelled-turns".into(),
            lane: "craftmax".into(),
            axis: "latency".into(),
            title: "Reduce CraftMax turn ack latency and cancellations".into(),
            summary: format!(
                "{} CraftMax turns exceeded 5s or were cancelled",
                digest.slow_minecraft_turns
            ),
        });
    }

    // 3. Simplification axis
    if digest.punct_only_turns >= 1 {
        findings.push(Finding {
            dedup_key: "cogent-opt:softmax-app:punct-only-asr".into(),
            lane: "softmax-app".into(),
            axis: "simplification".into(),
            title: "Drop punctuation-only ASR transcripts before invoking LLM".into(),
            summary: format!(
                "{} punctuation-only voice transcripts reached the planner",
                digest.punct_only_turns
            ),
        });
    }

    if digest.bloated_prompt_turns >= 3 || digest.high_round_turns >= 3 {
        findings.push(Finding {
            dedup_key: "cogent-opt:coglet:prompt-round-simplification".into(),
            lane: "coglet".into(),
            axis: "simplification".into(),
            title: "Simplify bloated planner prompts and multi-round tool loops".into(),
            summary: format!(
                "{} turns exceeded 12 KiB prompt and {} turns exceeded 3 model rounds",
                digest.bloated_prompt_turns, digest.high_round_turns
            ),
        });
    }

    findings
}

fn route_to_lane(route: &str, tool: &str) -> &'static str {
    if route == "minecraft" {
        return "craftmax";
    }
    if tool.starts_with("browser.") || tool.starts_with("chrome") {
        return "chromelet";
    }
    if tool.starts_with("web.") {
        return "softmax-app";
    }
    "coglet"
}

/// Schedules new findings onto owning Forge lanes via `settings.athena_helper`,
/// enforcing `allowed_lanes`, `dedup_key`, and `max_open_per_lane`.
pub fn schedule_findings(
    settings: &Settings,
    state: &mut State,
    cx: &mut Cx,
    findings: &[Finding],
) -> Vec<Finding> {
    let mut filed = Vec::new();
    for f in findings {
        if !settings.may_schedule_lane(&f.lane) {
            continue;
        }
        if state.scheduled_cards.contains_key(&f.dedup_key) {
            continue;
        }
        if state.open_cards_for_lane(&f.lane) >= settings.max_open_per_lane {
            continue;
        }
        let body = json!({
            "action": "add_lane_work",
            "lane": f.lane,
            "dedup_key": f.dedup_key,
            "title": f.title,
            "description": format!(
                "Detected by cogent-opt ({} axis): {}. Synthetic summary only; verify on origin/main before editing.",
                f.axis, f.summary
            ),
        });
        cx.send(&settings.athena_helper, "cogent_opt.schedule", body);
        state.insert_scheduled(ScheduledWork {
            dedup_key: f.dedup_key.clone(),
            lane: f.lane.clone(),
            title: f.title.clone(),
            axis: f.axis.clone(),
            filed_at_us: cx.now,
            open: true,
        });
        journal::record(
            state,
            cx,
            GrowthEntry {
                ts_ms: cx.now / 1_000,
                kind: "forge_scheduled".into(),
                axis: f.axis.clone(),
                status: Some("scheduled".into()),
                summary: format!("Scheduled on {}: {}", f.lane, f.title),
                target: None,
                lane: Some(f.lane.clone()),
                dedup_key: Some(f.dedup_key.clone()),
                metrics: state.metrics_history.back().copied(),
            },
        );
        filed.push(f.clone());
    }
    filed
}

/// Answers interactive self-diagnostic questions from Baby Bear (`helper.ask` -> `helper.answer`).
pub fn answer_question(
    settings: &Settings,
    state: &mut State,
    cx: &mut Cx,
    reply_to: &str,
    ask_id: &str,
    question: &str,
) {
    let digest = AuditDigest::recent(&state.observations, cx.now, settings.audit_interval_us);
    let q = question.to_ascii_lowercase();
    let text = if digest.turns == 0 {
        digest.unavailable_summary()
    } else if q.contains("fix") {
        let findings = diagnose(&digest);
        let filed = schedule_findings(settings, state, cx, &findings);
        if filed.is_empty() {
            format!(
                "Checked {} recent turns ({}% success, p50 {}ms). No new unscheduled issues found.",
                digest.turns, digest.success_pct, digest.p50_ms
            )
        } else {
            let names: Vec<String> = filed
                .iter()
                .map(|f| format!("{} ({})", f.title, f.lane))
                .collect();
            format!(
                "Scheduled {} repair/optimization item(s): {}.",
                filed.len(),
                names.join("; ")
            )
        }
    } else if q.contains("slow") || q.contains("latency") {
        format!(
            "Over {} recent turns: p50 {}ms, p95 {}ms, p50 prep {}ms, cogent:late {}, slow Minecraft {}.",
            digest.turns,
            digest.p50_ms,
            digest.p95_ms,
            digest.p50_prep_ms,
            digest.cogent_late,
            digest.slow_minecraft_turns
        )
    } else if q.contains("fail") || q.contains("wrong") || q.contains("error") {
        let top: Vec<String> = digest
            .tool_error_counts
            .iter()
            .take(3)
            .map(|((route, tool, err), n)| format!("{tool}:{err} on {route} ({n}x)"))
            .collect();
        if top.is_empty() && digest.cancelled == 0 {
            format!(
                "No recent tool failures across {} turns ({}% success).",
                digest.turns, digest.success_pct
            )
        } else {
            format!(
                "Across {} turns ({}% success, {} cancelled): {}.",
                digest.turns,
                digest.success_pct,
                digest.cancelled,
                if top.is_empty() {
                    "cancellations only".into()
                } else {
                    top.join(", ")
                }
            )
        }
    } else {
        let verified = state
            .active_patches
            .values()
            .filter(|p| p.status == PatchStatus::Verified)
            .count();
        let rolled = state
            .active_patches
            .values()
            .filter(|p| p.status == PatchStatus::RolledBack)
            .count();
        let open = state.scheduled_cards.values().filter(|w| w.open).count();
        format!(
            "Cogent health over {} turns: {}% success, p50 {}ms (p95 {}ms). Local patches: {} verified, {} rolled back. Open Forge cards: {}.",
            digest.turns, digest.success_pct, digest.p50_ms, digest.p95_ms, verified, rolled, open
        )
    };

    let bounded = clamp_str(&text, MAX_HELPER_ANSWER_BYTES);
    cx.send(
        reply_to,
        "helper.answer",
        json!({ "id": ask_id, "text": bounded }),
    );
    journal::record(
        state,
        cx,
        GrowthEntry {
            ts_ms: cx.now / 1_000,
            kind: "answer".into(),
            axis: "meta".into(),
            status: None,
            summary: format!("Answered self-diagnostic query ({} turns)", digest.turns),
            target: None,
            lane: None,
            dedup_key: None,
            metrics: digest.available_point(cx.now / 1_000, state.simplifications_applied),
        },
    );
}
