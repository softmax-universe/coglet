//! Immutable `/code/settings.json` configuration and strictly bounded `/data/state.json`.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const SETTINGS_PATH: &str = "/code/settings.json";
pub const MAX_OBSERVATIONS: usize = 128;
pub const MAX_ACTIVE_PATCHES: usize = 64;
pub const MAX_PENDING_READS: usize = 64;
pub const MAX_SCHEDULED_CARDS: usize = 128;
pub const MAX_METRICS_HISTORY: usize = 64;
pub const MAX_JOURNAL_ENTRIES: usize = 64;
pub const MAX_FIELD_BYTES: usize = 256;
pub const DEFAULT_ROLLBACK_COOLDOWN_US: u64 = 3_600_000_000;
pub const DEFAULT_VERIFY_WINDOW_US: u64 = 300_000_000;
pub const DEFAULT_AUDIT_INTERVAL_US: u64 = 300_000_000;
pub const DEFAULT_HEARTBEAT_INTERVAL_US: u64 = 86_400_000_000;

fn default_max_open_per_lane() -> usize {
    2
}
fn default_rollback_cooldown_us() -> u64 {
    DEFAULT_ROLLBACK_COOLDOWN_US
}
fn default_verify_window_us() -> u64 {
    DEFAULT_VERIFY_WINDOW_US
}
fn default_audit_interval_us() -> u64 {
    DEFAULT_AUDIT_INTERVAL_US
}
fn default_heartbeat_interval_us() -> u64 {
    DEFAULT_HEARTBEAT_INTERVAL_US
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Parent cogent path (e.g. `/user/alice/cogent/babybear`).
    pub parent: String,
    /// Optional own coglet ID so self-patching is explicitly refused.
    #[serde(default)]
    pub self_id: Option<String>,
    /// Helper path used to schedule work onto Forge lanes (e.g. `/user/alice/cogent/babybear/athena`).
    pub athena_helper: String,
    /// Additional authorized senders for `cogent_opt.patch` besides `parent`.
    #[serde(default)]
    pub proposers: Vec<String>,
    /// Additional authorized senders for `cogent_opt.observe` besides `parent`.
    #[serde(default)]
    pub observers: Vec<String>,
    /// Coglet IDs owned by `cogent-opt` that `patcher` is allowed to patch.
    #[serde(default)]
    pub allowed_targets: Vec<String>,
    /// Forge lanes this optimizer may file onto. Empty means all lanes are allowed.
    #[serde(default)]
    pub allowed_lanes: Vec<String>,
    #[serde(default = "default_max_open_per_lane")]
    pub max_open_per_lane: usize,
    #[serde(default = "default_rollback_cooldown_us")]
    pub rollback_cooldown_us: u64,
    #[serde(default = "default_verify_window_us")]
    pub verify_window_us: u64,
    #[serde(default = "default_audit_interval_us")]
    pub audit_interval_us: u64,
    #[serde(default = "default_heartbeat_interval_us")]
    pub heartbeat_interval_us: u64,
}

impl Settings {
    pub fn may_propose(&self, from: &str) -> bool {
        from == self.parent || self.proposers.iter().any(|p| p == from)
    }

    pub fn may_observe(&self, from: &str) -> bool {
        from == self.parent || self.observers.iter().any(|o| o == from)
    }

    pub fn may_patch_target(&self, target: &str) -> bool {
        if self.self_id.as_deref() == Some(target) {
            return false;
        }
        self.allowed_targets.iter().any(|t| t == target)
    }

    pub fn may_schedule_lane(&self, lane: &str) -> bool {
        self.allowed_lanes.is_empty() || self.allowed_lanes.iter().any(|l| l == lane)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolError {
    pub tool: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnRecord {
    #[serde(default)]
    pub at_us: u64,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub prep_ms: u64,
    #[serde(default)]
    pub cogent_sync: Option<String>,
    #[serde(default)]
    pub tool_errors: Vec<ToolError>,
    #[serde(default)]
    pub reply_class: String,
    #[serde(default)]
    pub heard_shape: String,
    #[serde(default)]
    pub prompt_bytes: u64,
    #[serde(default)]
    pub model_rounds: u32,
}

impl TurnRecord {
    pub fn bounded(mut self) -> Self {
        self.route = clamp_str(&self.route, MAX_FIELD_BYTES);
        self.outcome = clamp_str(&self.outcome, 64);
        self.cogent_sync = self.cogent_sync.map(|s| clamp_str(&s, 64));
        self.reply_class = clamp_str(&self.reply_class, 64);
        self.heard_shape = clamp_str(&self.heard_shape, 64);
        self.tool_errors.truncate(16);
        for te in &mut self.tool_errors {
            te.tool = clamp_str(&te.tool, 64);
            te.error = clamp_str(&te.error, 64);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchStatus {
    Applied,
    Verified,
    RolledBack,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivePatch {
    pub target: String,
    pub previous_revision: String,
    pub new_revision: String,
    pub summary: String,
    pub status: PatchStatus,
    pub applied_at_us: u64,
    pub cooldown_until_us: u64,
    pub set_tag: Option<String>,
    pub baseline: Option<MetricPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingPatch {
    pub target: String,
    pub new_revision: String,
    pub summary: String,
    pub requested_at_us: u64,
    pub baseline: Option<MetricPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledWork {
    pub dedup_key: String,
    pub lane: String,
    pub title: String,
    pub axis: String,
    pub filed_at_us: u64,
    pub open: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetricPoint {
    pub ts_ms: u64,
    pub turns: u32,
    pub success_pct: u8,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub simplifications: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrowthEntry {
    pub ts_ms: u64,
    pub kind: String,
    pub axis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricPoint>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub native: crate::native::Coverage,
    #[serde(default)]
    pub next_tag: u64,
    #[serde(default)]
    pub observations: VecDeque<TurnRecord>,
    #[serde(default)]
    pub active_patches: BTreeMap<String, ActivePatch>,
    #[serde(default)]
    pub pending_reads: BTreeMap<String, PendingPatch>,
    #[serde(default)]
    pub scheduled_cards: BTreeMap<String, ScheduledWork>,
    #[serde(default)]
    pub metrics_history: VecDeque<MetricPoint>,
    #[serde(default)]
    pub recent_journal: VecDeque<GrowthEntry>,
    #[serde(default)]
    pub simplifications_applied: u32,
    #[serde(default)]
    pub audit_timer_armed: bool,
}

impl State {
    pub fn alloc_tag(&mut self, prefix: &str) -> String {
        self.next_tag = self.next_tag.wrapping_add(1);
        format!("{prefix}:{}", self.next_tag)
    }

    pub fn push_observation(&mut self, rec: TurnRecord) {
        if self.observations.len() >= MAX_OBSERVATIONS {
            self.observations.pop_front();
        }
        self.observations.push_back(rec.bounded());
    }

    pub fn insert_pending_read(&mut self, tag: String, pending: PendingPatch) {
        if self.pending_reads.len() >= MAX_PENDING_READS
            && !self.pending_reads.contains_key(&tag)
            && let Some(oldest) = self
                .pending_reads
                .iter()
                .min_by_key(|(_, v)| v.requested_at_us)
                .map(|(k, _)| k.clone())
        {
            self.pending_reads.remove(&oldest);
        }
        self.pending_reads.insert(tag, pending);
    }

    pub fn insert_active_patch(&mut self, target: String, patch: ActivePatch) {
        if self.active_patches.len() >= MAX_ACTIVE_PATCHES
            && !self.active_patches.contains_key(&target)
            && let Some(oldest) = self
                .active_patches
                .iter()
                .min_by_key(|(_, v)| v.applied_at_us)
                .map(|(k, _)| k.clone())
        {
            self.active_patches.remove(&oldest);
        }
        self.active_patches.insert(target, patch);
    }

    pub fn insert_scheduled(&mut self, work: ScheduledWork) {
        if self.scheduled_cards.len() >= MAX_SCHEDULED_CARDS
            && !self.scheduled_cards.contains_key(&work.dedup_key)
            && let Some(oldest) = self
                .scheduled_cards
                .iter()
                .min_by_key(|(_, v)| v.filed_at_us)
                .map(|(k, _)| k.clone())
        {
            self.scheduled_cards.remove(&oldest);
        }
        self.scheduled_cards.insert(work.dedup_key.clone(), work);
    }

    pub fn push_metric(&mut self, point: MetricPoint) {
        if self.metrics_history.len() >= MAX_METRICS_HISTORY {
            self.metrics_history.pop_front();
        }
        self.metrics_history.push_back(point);
    }

    pub fn push_journal(&mut self, entry: GrowthEntry) {
        if self.recent_journal.len() >= MAX_JOURNAL_ENTRIES {
            self.recent_journal.pop_front();
        }
        self.recent_journal.push_back(entry);
    }

    pub fn open_cards_for_lane(&self, lane: &str) -> usize {
        self.scheduled_cards
            .values()
            .filter(|w| w.open && w.lane == lane)
            .count()
    }
}

pub fn clamp_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}
