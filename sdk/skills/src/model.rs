//! Skill identity, record and statistics model. Integers only (no floats), bounded, canonical JSON.

use std::collections::BTreeSet;

use coglet_actors::parse_json_rejecting_duplicate_keys;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const MAX_RECORD_BYTES: usize = 16 * 1024;
pub const MAX_STATS_BYTES: usize = 1024;
pub const MAX_TITLE_BYTES: usize = 96;
pub const MAX_DESCRIPTION_BYTES: usize = 384;
pub const MAX_TAGS: usize = 16;
pub const MAX_PARAMS_SCHEMA_BYTES: usize = 2048;
pub const MAX_INLINE_PAYLOAD_BYTES: usize = 6 * 1024;
pub const MAX_DEPS: usize = 8;
pub const MAX_PATH_BYTES: usize = 120;
pub const LOCAL_PREFIX: &str = "local";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    InvalidPath(String),
    InvalidRecord(String),
    TooLarge(&'static str),
    Json(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath(m) => write!(f, "invalid skill path: {m}"),
            Self::InvalidRecord(m) => write!(f, "invalid skill record: {m}"),
            Self::TooLarge(what) => write!(f, "{what} exceeds its byte ceiling"),
            Self::Json(m) => write!(f, "json: {m}"),
        }
    }
}

impl std::error::Error for ModelError {}

fn seg_ok(seg: &str, max: usize) -> bool {
    let b = seg.as_bytes();
    !b.is_empty()
        && b.len() <= max
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// `^[a-z][a-z0-9_-]{0,31}(/[a-z][a-z0-9_-]{0,63}){1,2}$`, <= 120 bytes, first segment != `local`.
pub fn validate_canonical_path(path: &str) -> Result<(), ModelError> {
    let bad = |m: &str| Err(ModelError::InvalidPath(format!("{m}: `{path}`")));
    if path.len() > MAX_PATH_BYTES {
        return bad("too long");
    }
    let segs: Vec<&str> = path.split('/').collect();
    if !(2..=3).contains(&segs.len()) {
        return bad("needs 2..=3 segments");
    }
    if segs[0] == LOCAL_PREFIX {
        return bad("first segment may not be `local`");
    }
    if !seg_ok(segs[0], 32) || !segs[1..].iter().all(|s| seg_ok(s, 64)) {
        return bad("segment charset/length");
    }
    Ok(())
}

/// A canonical path, optionally under the `local/` override namespace.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SkillPath {
    local: bool,
    canonical: String,
}

impl SkillPath {
    pub fn parse(raw: &str) -> Result<Self, ModelError> {
        if let Some(rest) = raw.strip_prefix("local/") {
            validate_canonical_path(rest)?;
            return Ok(Self {
                local: true,
                canonical: rest.to_owned(),
            });
        }
        validate_canonical_path(raw)?;
        Ok(Self {
            local: false,
            canonical: raw.to_owned(),
        })
    }

    pub fn canonical(canonical: &str) -> Result<Self, ModelError> {
        validate_canonical_path(canonical)?;
        Ok(Self {
            local: false,
            canonical: canonical.to_owned(),
        })
    }

    pub fn is_local(&self) -> bool {
        self.local
    }

    pub fn canonical_path(&self) -> &str {
        &self.canonical
    }

    pub fn category(&self) -> &str {
        self.canonical.split('/').next().unwrap_or_default()
    }

    /// Full address (`local/<canonical>` or `<canonical>`).
    pub fn full(&self) -> String {
        if self.local {
            format!("local/{}", self.canonical)
        } else {
            self.canonical.clone()
        }
    }

    pub fn as_local(&self) -> Self {
        Self {
            local: true,
            canonical: self.canonical.clone(),
        }
    }

    pub fn as_base(&self) -> Self {
        Self {
            local: false,
            canonical: self.canonical.clone(),
        }
    }

    pub fn record_file(&self) -> String {
        if self.local {
            format!("local/{}.json", self.canonical)
        } else {
            format!("skills/{}.json", self.canonical)
        }
    }

    pub fn stats_file(&self) -> String {
        format!("stats/{}.json", self.full())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillKind {
    Script,
    Recipe,
    Habit,
    Data,
}

impl SkillKind {
    pub fn is_inert(self) -> bool {
        !matches!(self, Self::Script)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillStatus {
    Active,
    Degraded,
    Quarantined,
    Stale,
    Deprecated,
}

impl SkillStatus {
    /// Visible to search/read (deprecated and quarantined skills are hidden).
    pub fn is_live(self) -> bool {
        matches!(self, Self::Active | Self::Degraded | Self::Stale)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeProfile {
    #[serde(default)]
    pub adapter_kinds: Vec<String>,
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub domain_tags: Vec<String>,
    #[serde(default)]
    pub negative_exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillOrigin {
    Pack {
        pack_id: String,
    },
    Factory {
        proposal_id: String,
        legacy_id: Option<String>,
    },
    Local,
    User,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillRecord {
    /// Full address (`<canonical>` or `local/<canonical>`).
    pub path: String,
    pub canonical_path: String,
    pub category: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub kind: SkillKind,
    pub params_schema: serde_json::Value,
    #[serde(default)]
    pub scope: ScopeProfile,
    #[serde(default)]
    pub optional_ops: Vec<String>,
    #[serde(default)]
    pub deps: Vec<String>,
    pub origin: SkillOrigin,
    pub status: SkillStatus,
    pub revision: u64,
    #[serde(default)]
    pub code_sha256: Option<String>,
    #[serde(default)]
    pub runtime_target: Option<String>,
    #[serde(default)]
    pub inline_payload: Option<String>,
}

fn is_sha256_tag(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

impl SkillRecord {
    pub fn skill_path(&self) -> Result<SkillPath, ModelError> {
        SkillPath::parse(&self.path)
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        let bad = |m: &str| Err(ModelError::InvalidRecord(format!("{}: {m}", self.path)));
        let sp = SkillPath::parse(&self.path)?;
        if sp.canonical_path() != self.canonical_path {
            return bad("canonical_path disagrees with path");
        }
        if sp.category() != self.category {
            return bad("category must be segment 0 of canonical_path");
        }
        if self.title.is_empty() || self.title.len() > MAX_TITLE_BYTES {
            return bad("title length");
        }
        if self.description.len() > MAX_DESCRIPTION_BYTES {
            return bad("description length");
        }
        if self.tags.len() > MAX_TAGS {
            return bad("too many tags");
        }
        if self.revision == 0 {
            return bad("revision must be >= 1");
        }
        if !self.params_schema.is_object()
            || self.params_schema.get("type").and_then(|t| t.as_str()) != Some("object")
        {
            return bad("params_schema must be {\"type\":\"object\",...}");
        }
        let schema_len = serde_json::to_vec(&self.params_schema)
            .map_err(|e| ModelError::Json(e.to_string()))?
            .len();
        if schema_len > MAX_PARAMS_SCHEMA_BYTES {
            return Err(ModelError::TooLarge("params_schema"));
        }
        if self.deps.len() > MAX_DEPS {
            return bad("too many deps");
        }
        let mut seen = BTreeSet::new();
        for d in &self.deps {
            if d.starts_with("local/") {
                return bad("deps may not use the local/ namespace");
            }
            validate_canonical_path(d)?;
            if !seen.insert(d.as_str()) {
                return bad("duplicate dep");
            }
            if *d == self.canonical_path {
                return bad("self dependency");
            }
        }
        match self.kind {
            SkillKind::Script => {
                if !self.code_sha256.as_deref().is_some_and(is_sha256_tag) {
                    return bad("Script requires code_sha256 = sha256:<64 lowercase hex>");
                }
                if self.inline_payload.is_some() {
                    return bad("Script may not carry inline_payload");
                }
            }
            _ => {
                if self.code_sha256.is_some() {
                    return bad("inert kinds may not carry code_sha256");
                }
                if self
                    .inline_payload
                    .as_ref()
                    .is_some_and(|p| p.len() > MAX_INLINE_PAYLOAD_BYTES)
                {
                    return Err(ModelError::TooLarge("inline_payload"));
                }
            }
        }
        if self.encode()?.len() > MAX_RECORD_BYTES {
            return Err(ModelError::TooLarge("skill record"));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, ModelError> {
        serde_json::to_vec(self).map_err(|e| ModelError::Json(e.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ModelError> {
        let rec: Self = decode_json(bytes, MAX_RECORD_BYTES, "skill record")?;
        rec.validate()?;
        Ok(rec)
    }
}

/// Duplicate-key-rejecting, size-bounded JSON decode into `T`.
pub fn decode_json<T: DeserializeOwned>(
    bytes: &[u8],
    max: usize,
    what: &'static str,
) -> Result<T, ModelError> {
    if bytes.len() > max {
        return Err(ModelError::TooLarge(what));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| ModelError::Json(e.to_string()))?;
    let value =
        parse_json_rejecting_duplicate_keys(text).map_err(|e| ModelError::Json(e.to_string()))?;
    serde_json::from_value(value).map_err(|e| ModelError::Json(e.to_string()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Quarantined,
    Stale,
}

/// Integer-only per-skill statistics (`stats/<path>.json`, <= 1 KiB).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillStats {
    pub path: String,
    pub revision: u64,
    pub search_hits: u64,
    pub read_count: u64,
    pub run_count: u64,
    pub lifetime_runs: u64,
    pub last_used_step: u64,
    pub successes: u64,
    pub failures: u64,
    pub aborts: u64,
    pub consecutive_failures: u32,
    pub consecutive_successes: u32,
    pub total_score_permille: i64,
    pub weight_ppm: i64,
    pub success_rate_permille: u32,
    pub avg_duration_ms: u64,
    pub last_error_kind: Option<String>,
    pub last_episode: u64,
    pub last_call_seq: u64,
    pub health: HealthStatus,
}

impl SkillStats {
    pub fn new(path: &str, revision: u64) -> Self {
        Self {
            path: path.to_owned(),
            revision,
            search_hits: 0,
            read_count: 0,
            run_count: 0,
            lifetime_runs: 0,
            last_used_step: 0,
            successes: 0,
            failures: 0,
            aborts: 0,
            consecutive_failures: 0,
            consecutive_successes: 0,
            total_score_permille: 0,
            weight_ppm: 0,
            success_rate_permille: 0,
            avg_duration_ms: 0,
            last_error_kind: None,
            last_episode: 0,
            last_call_seq: 0,
            health: HealthStatus::Healthy,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ModelError> {
        let bytes = serde_json::to_vec(self).map_err(|e| ModelError::Json(e.to_string()))?;
        if bytes.len() > MAX_STATS_BYTES {
            return Err(ModelError::TooLarge("skill stats"));
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ModelError> {
        decode_json(bytes, MAX_STATS_BYTES, "skill stats")
    }
}
