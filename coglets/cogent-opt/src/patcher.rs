//! Async revision-based local coglet patcher with automatic fault rollback and cooldown.
use crate::journal;
use crate::state::{
    ActivePatch, GrowthEntry, MetricPoint, PatchStatus, PendingPatch, Settings, State, clamp_str,
};
use coglet_kinds::contract::Failure;
use coglet_kinds::manage::{Fault, Info, Manage};
use coglet_kinds::step::Cx;
use serde_json::Value;

pub fn request_patch(
    settings: &Settings,
    state: &mut State,
    cx: &mut Cx,
    target: &str,
    new_revision: &str,
    summary: &str,
    baseline: Option<MetricPoint>,
) -> Result<String, &'static str> {
    if !settings.may_patch_target(target) {
        return Err("target_not_allowed");
    }
    if new_revision.is_empty() || new_revision.len() > 256 {
        return Err("invalid_revision");
    }
    if let Some(existing) = state.active_patches.get(target)
        && cx.now < existing.cooldown_until_us
    {
        return Err("cooldown_active");
    }
    if state.pending_reads.values().any(|p| p.target == target)
        || state
            .active_patches
            .get(target)
            .is_some_and(|p| p.status == PatchStatus::Applied)
    {
        return Err("patch_in_flight");
    }
    let tag = state.alloc_tag("read");
    state.insert_pending_read(
        tag.clone(),
        PendingPatch {
            target: clamp_str(target, 128),
            new_revision: clamp_str(new_revision, 256),
            summary: clamp_str(summary, 240),
            requested_at_us: cx.now,
            baseline,
        },
    );
    cx.manage(
        tag.clone(),
        Manage::Read {
            coglet: target.to_owned(),
        },
    );
    Ok(tag)
}

pub fn on_outcome(
    state: &mut State,
    cx: &mut Cx,
    tag: &str,
    result: Result<Value, Failure>,
) -> bool {
    if let Some(pending) = state.pending_reads.remove(tag) {
        let Ok(val) = result else {
            journal::record(
                state,
                cx,
                GrowthEntry {
                    ts_ms: cx.now / 1_000,
                    kind: "patch_failed".into(),
                    axis: "meta".into(),
                    status: None,
                    summary: format!(
                        "Could not read current revision before patching: {}",
                        pending.summary
                    ),
                    target: Some(pending.target),
                    lane: None,
                    dedup_key: None,
                    metrics: pending.baseline,
                },
            );
            return true;
        };
        let Ok(info) = serde_json::from_value::<Info>(val) else {
            return true;
        };
        let set_tag = state.alloc_tag("set");
        let prev_rev = info.revision;
        cx.manage(
            set_tag.clone(),
            Manage::SetCode {
                coglet: pending.target.clone(),
                revision: pending.new_revision.clone(),
                expected: prev_rev.clone(),
            },
        );
        state.insert_active_patch(
            pending.target.clone(),
            ActivePatch {
                target: pending.target.clone(),
                previous_revision: prev_rev,
                new_revision: pending.new_revision,
                summary: pending.summary.clone(),
                status: PatchStatus::Applied,
                applied_at_us: cx.now,
                cooldown_until_us: 0,
                set_tag: Some(set_tag),
                baseline: pending.baseline,
            },
        );
        journal::record(
            state,
            cx,
            GrowthEntry {
                ts_ms: cx.now / 1_000,
                kind: "patch_applied".into(),
                axis: "simplification".into(),
                status: Some("applied".into()),
                summary: pending.summary,
                target: Some(pending.target),
                lane: None,
                dedup_key: None,
                metrics: pending.baseline,
            },
        );
        return true;
    }

    if tag.starts_with("set:") {
        let matched = state
            .active_patches
            .iter()
            .find(|(_, p)| p.set_tag.as_deref() == Some(tag))
            .map(|(k, _)| k.clone());
        if let Some(target) = matched {
            if result.is_err() {
                if let Some(patch) = state.active_patches.get_mut(&target) {
                    patch.status = PatchStatus::Failed;
                    patch.set_tag = None;
                    let summary = format!("Patch rejected by host CAS: {}", patch.summary);
                    let metrics = patch.baseline;
                    journal::record(
                        state,
                        cx,
                        GrowthEntry {
                            ts_ms: cx.now / 1_000,
                            kind: "patch_failed".into(),
                            axis: "meta".into(),
                            status: None,
                            summary,
                            target: Some(target),
                            lane: None,
                            dedup_key: None,
                            metrics,
                        },
                    );
                }
            } else if let Some(patch) = state.active_patches.get_mut(&target) {
                patch.set_tag = None;
                // The independent sample window starts only after host acknowledgement.
                patch.applied_at_us = cx.now;
            }
            return true;
        }
    }

    false
}

pub fn on_fault(settings: &Settings, state: &mut State, cx: &mut Cx, fault: &Fault) -> bool {
    let should_rollback = state
        .active_patches
        .get(&fault.coglet)
        .is_some_and(|p| p.status == PatchStatus::Applied && p.new_revision == fault.revision);
    if !should_rollback {
        return false;
    }

    let (prev, expected, summary, metrics) = {
        let patch = state.active_patches.get_mut(&fault.coglet).unwrap();
        patch.status = PatchStatus::RolledBack;
        patch.cooldown_until_us = cx.now.saturating_add(settings.rollback_cooldown_us);
        patch.set_tag = None;
        (
            patch.previous_revision.clone(),
            patch.new_revision.clone(),
            patch.summary.clone(),
            patch.baseline,
        )
    };

    let set_tag = state.alloc_tag("rollback_set");
    let redeliver_tag = state.alloc_tag("rollback_redeliver");
    let start_tag = state.alloc_tag("rollback_start");
    cx.manage(
        set_tag,
        Manage::SetCode {
            coglet: fault.coglet.clone(),
            revision: prev,
            expected,
        },
    );
    cx.manage(
        redeliver_tag,
        Manage::Redeliver {
            coglet: fault.coglet.clone(),
            event_id: fault.event_id.clone(),
        },
    );
    cx.manage(
        start_tag,
        Manage::Start {
            coglet: fault.coglet.clone(),
        },
    );

    journal::record(
        state,
        cx,
        GrowthEntry {
            ts_ms: cx.now / 1_000,
            kind: "patch_rolled_back".into(),
            axis: "reliability".into(),
            status: Some("rolled_back".into()),
            summary: format!("Rolled back after fault: {summary}"),
            target: Some(fault.coglet.clone()),
            lane: None,
            dedup_key: None,
            metrics,
        },
    );
    true
}

pub fn verify_patches(
    settings: &Settings,
    state: &mut State,
    cx: &mut Cx,
    current_metrics: MetricPoint,
) {
    let mut to_verify: Vec<(String, String, MetricPoint)> = Vec::new();
    for (target, patch) in &mut state.active_patches {
        if patch.status == PatchStatus::Applied
            && patch.set_tag.is_none()
            && cx.now.saturating_sub(patch.applied_at_us) >= settings.verify_window_us
        {
            // Never reuse the baseline or an overlapping aggregate as proof.
            // There is no target/revision attribution in TurnRecord yet, so
            // this proves only a sampled, fault-free cogent window, not causality.
            let samples: std::collections::VecDeque<_> = state
                .observations
                .iter()
                .filter(|r| r.at_us > patch.applied_at_us && r.at_us <= cx.now)
                .cloned()
                .collect();
            let first = samples.iter().map(|r| r.at_us).min();
            let last = samples.iter().map(|r| r.at_us).max();
            if !matches!((first, last), (Some(first), Some(last))
                if last.saturating_sub(first) >= settings.verify_window_us
                    && cx.now.saturating_sub(last) <= settings.audit_interval_us.saturating_mul(2))
            {
                continue;
            }
            let metrics = crate::observer::AuditDigest::from_observations(&samples)
                .metric_point(cx.now / 1_000, current_metrics.simplifications);
            patch.status = PatchStatus::Verified;
            to_verify.push((target.clone(), patch.summary.clone(), metrics));
        }
    }
    for (target, summary, mut metrics) in to_verify {
        state.simplifications_applied = state.simplifications_applied.saturating_add(1);
        metrics.simplifications = state.simplifications_applied;
        journal::record(
            state,
            cx,
            GrowthEntry {
                ts_ms: cx.now / 1_000,
                kind: "patch_verified".into(),
                axis: "simplification".into(),
                status: Some("verified".into()),
                summary: format!("Verified fault-free: {summary}"),
                target: Some(target),
                lane: None,
                dedup_key: None,
                metrics: Some(metrics),
            },
        );
    }
}
