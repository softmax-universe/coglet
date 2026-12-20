//! Level 1.3 — `MemoryCoglet`: scoped working & corpus lookup memory, runtime-stamped role visibility,
//! duplicate-key JSON rejection, and fail-closed `!held_out_anchor` pop-quiz import.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::actor::{
    Actor, ActorException, CogAddr, Effects, Event, EventPayload, LineageCtx, RoleTag, StepContext,
};

pub type RecordId = String;
pub type QueryId = String;
pub type Tag = String;

/// Domain-neutral external corpus revision (e.g., 40-hex Git `CommitSha` in `AthenaLane`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CorpusRev(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordScope {
    EphemeralRunNote {
        ttl_steps: u64,
    },
    ImportedCorpus {
        rev: CorpusRev,
        allowed_roles: BTreeSet<RoleTag>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryWrite {
    pub lineage: LineageCtx,
    pub record: RecordId,
    pub text: String,
    pub tags: Vec<Tag>,
    pub supersedes: Option<RecordId>,
    pub scope: RecordScope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub lineage: LineageCtx,
    pub query_id: QueryId,
    pub text: String,
    pub required_tags: Vec<Tag>,
    pub limit: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryHit {
    pub record: RecordId,
    pub owner: Option<CogAddr>,
    pub text: String,
    pub tags: Vec<Tag>,
    pub score: u32,
    pub scope: RecordScope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum MemoryError {
    #[error("role {caller_role:?} denied access: {reason}")]
    RoleDenied {
        caller_role: Option<RoleTag>,
        reason: String,
    },
    #[error("duplicate JSON key `{0}` rejected")]
    DuplicateJsonKey(String),
    #[error("invalid JSON: {0}")]
    InvalidJson(String),
    #[error("validation failed: {0}")]
    ValidationFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryIn {
    Write(MemoryWrite),
    Query(MemoryQuery),
    BootSync {
        rev: CorpusRev,
        corpus_entries: Vec<MemoryWrite>,
        pop_quiz_jsonl: Option<String>,
    },
    NotifyCorpusUpdated {
        rev: CorpusRev,
        source_changed: bool,
        corpus_entries: Vec<MemoryWrite>,
        pop_quiz_jsonl: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryOut {
    Written {
        record: RecordId,
    },
    Result {
        query_id: QueryId,
        hits: Vec<MemoryHit>,
    },
    Synced {
        rev: CorpusRev,
        imported_count: usize,
    },
    Rejected {
        error: MemoryError,
    },
}

/// Parses JSON into `serde_json::Value` while failing closed on any duplicate object key at any depth.
pub fn parse_json_rejecting_duplicate_keys(raw: &str) -> Result<serde_json::Value, MemoryError> {
    let mut de = serde_json::Deserializer::from_str(raw);
    let value = UniqueKeyValueSeed.deserialize(&mut de).map_err(|err| {
        let msg = err.to_string();
        if let Some(rest) = msg.strip_prefix("DUPLICATE_KEY:") {
            let key = rest.split('\0').next().unwrap_or(rest);
            MemoryError::DuplicateJsonKey(key.to_owned())
        } else {
            MemoryError::InvalidJson(msg)
        }
    })?;
    de.end()
        .map_err(|e| MemoryError::InvalidJson(e.to_string()))?;
    Ok(value)
}

struct UniqueKeyValueSeed;

impl<'de> DeserializeSeed<'de> for UniqueKeyValueSeed {
    type Value = serde_json::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(UniqueKeyVisitor)
    }
}

struct UniqueKeyVisitor;

impl<'de> Visitor<'de> for UniqueKeyVisitor {
    type Value = serde_json::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        serde_json::Number::from_f64(v)
            .map(serde_json::Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(serde_json::Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(serde_json::Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(elem) = seq.next_element_seed(UniqueKeyValueSeed)? {
            out.push(elem);
        }
        Ok(serde_json::Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut obj = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if obj.contains_key(&key) {
                return Err(de::Error::custom(format!("DUPLICATE_KEY:{key}\0")));
            }
            let val = map.next_value_seed(UniqueKeyValueSeed)?;
            obj.insert(key, val);
        }
        Ok(serde_json::Value::Object(obj))
    }
}

/// Parses `.repopt/pop-quiz.jsonl` rejecting duplicate keys and fail-closed filtering out `held_out_anchor` rows.
pub fn import_pop_quiz_jsonl(
    jsonl: &str,
    rev: &CorpusRev,
    allowed_roles: &BTreeSet<RoleTag>,
) -> Result<Vec<MemoryWrite>, MemoryError> {
    let mut out = Vec::new();
    for (idx, line) in jsonl.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val = parse_json_rejecting_duplicate_keys(trimmed)?;
        let Some(obj) = val.as_object() else {
            return Err(MemoryError::ValidationFailed(format!(
                "pop-quiz line {} is not a JSON object",
                idx + 1
            )));
        };
        match obj.get("held_out_anchor") {
            None | Some(serde_json::Value::Bool(false)) => {}
            Some(serde_json::Value::Bool(true)) => continue,
            Some(other) => {
                return Err(MemoryError::ValidationFailed(format!(
                    "pop-quiz line {} has non-boolean held_out_anchor: {other}",
                    idx + 1
                )));
            }
        }
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("pop-quiz-{}", idx + 1));
        let text = obj
            .get("lesson")
            .or_else(|| obj.get("question"))
            .or_else(|| obj.get("summary"))
            .and_then(|v| v.as_str())
            .unwrap_or(trimmed)
            .chars()
            .take(4096)
            .collect::<String>();
        let mut tags = vec!["pop_quiz".to_owned()];
        if let Some(arr) = obj.get("tags").and_then(|v| v.as_array()) {
            for item in arr.iter().filter_map(|v| v.as_str()) {
                if is_valid_tag(item) && tags.len() < 16 && !tags.iter().any(|t| t == item) {
                    tags.push(item.to_owned());
                }
            }
        }
        out.push(MemoryWrite {
            lineage: LineageCtx::default(),
            record: id,
            text,
            tags,
            supersedes: None,
            scope: RecordScope::ImportedCorpus {
                rev: rev.clone(),
                allowed_roles: allowed_roles.clone(),
            },
        });
    }
    Ok(out)
}

fn is_valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 32
        && tag
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

#[derive(Clone, Debug)]
struct StoredRecord {
    owner: Option<CogAddr>,
    write: MemoryWrite,
    created_step: u64,
}

/// Shared working-note & external-corpus lookup memory enforcing runtime-stamped `Event.sender.role`.
#[derive(Clone, Debug, Default)]
pub struct MemoryCoglet {
    ephemeral: BTreeMap<(Option<CogAddr>, RecordId), StoredRecord>,
    corpus: BTreeMap<RecordId, StoredRecord>,
    active_corpus_rev: Option<CorpusRev>,
    pop_quiz_visible_roles: BTreeSet<RoleTag>,
}

impl MemoryCoglet {
    pub fn new() -> Self {
        Self {
            ephemeral: BTreeMap::new(),
            corpus: BTreeMap::new(),
            active_corpus_rev: None,
            pop_quiz_visible_roles: BTreeSet::from([
                RoleTag::Operator,
                RoleTag::Steward,
                RoleTag::Coordinator,
                RoleTag::Builder,
                RoleTag::Verifier,
                RoleTag::Replenisher,
                RoleTag::Judge,
            ]),
        }
    }

    pub fn active_corpus_rev(&self) -> Option<&CorpusRev> {
        self.active_corpus_rev.as_ref()
    }

    fn validate_write(write: &MemoryWrite) -> Result<(), MemoryError> {
        let char_len = write.text.chars().count();
        if write.record.trim().is_empty() || char_len == 0 || char_len > 4096 {
            return Err(MemoryError::ValidationFailed(
                "record id must be non-empty and text must be 1..=4096 chars".into(),
            ));
        }
        if write.tags.is_empty()
            || write.tags.len() > 16
            || !write.tags.iter().all(|t| is_valid_tag(t))
        {
            return Err(MemoryError::ValidationFailed(
                "tags must contain 1..=16 entries matching ^[a-z0-9_-]{1,32}$".into(),
            ));
        }
        Ok(())
    }

    fn is_corpus_sync_authorized(role: Option<RoleTag>) -> bool {
        matches!(
            role,
            Some(RoleTag::Operator | RoleTag::Steward | RoleTag::Coordinator)
        )
    }

    fn expire_stale_notes(&mut self, current_step: u64) {
        self.ephemeral.retain(|_, rec| match rec.write.scope {
            RecordScope::EphemeralRunNote { ttl_steps } => {
                current_step < rec.created_step.saturating_add(ttl_steps)
            }
            RecordScope::ImportedCorpus { .. } => true,
        });
    }

    fn sync_corpus(
        &mut self,
        rev: CorpusRev,
        entries: Vec<MemoryWrite>,
        pop_quiz_jsonl: Option<&str>,
        step: u64,
    ) -> Result<usize, MemoryError> {
        let mut staged = Vec::with_capacity(entries.len());
        for entry in entries {
            Self::validate_write(&entry)?;
            staged.push(entry);
        }
        if let Some(jsonl) = pop_quiz_jsonl {
            let imported = import_pop_quiz_jsonl(jsonl, &rev, &self.pop_quiz_visible_roles)?;
            staged.extend(imported);
        }
        self.corpus.clear();
        let count = staged.len();
        for write in staged {
            self.corpus.insert(
                write.record.clone(),
                StoredRecord {
                    owner: None,
                    write,
                    created_step: step,
                },
            );
        }
        self.active_corpus_rev = Some(rev);
        Ok(count)
    }

    fn execute_query(
        &self,
        caller_role: Option<RoleTag>,
        query: &MemoryQuery,
    ) -> Result<Vec<MemoryHit>, MemoryError> {
        if query.limit == 0 || query.limit > 16 {
            return Err(MemoryError::ValidationFailed(
                "MemoryQuery.limit must be within 1..=16".into(),
            ));
        }
        let terms: Vec<String> = query
            .text
            .split_whitespace()
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let mut hits = Vec::new();
        let mut denied_matches = 0usize;

        for rec in self.ephemeral.values().chain(self.corpus.values()) {
            if !query
                .required_tags
                .iter()
                .all(|req| rec.write.tags.iter().any(|t| t == req))
            {
                continue;
            }
            if let RecordScope::ImportedCorpus { allowed_roles, .. } = &rec.write.scope {
                let allowed = caller_role
                    .map(|r| allowed_roles.contains(&r))
                    .unwrap_or(false);
                if !allowed {
                    denied_matches += 1;
                    continue;
                }
            }
            let lower_text = rec.write.text.to_ascii_lowercase();
            let mut score = 1u32;
            for term in &terms {
                if lower_text.contains(term) {
                    score += 4;
                }
                if rec.write.tags.iter().any(|t| t.contains(term)) {
                    score += 6;
                }
            }
            if !terms.is_empty() && score == 1 {
                continue;
            }
            hits.push(MemoryHit {
                record: rec.write.record.clone(),
                owner: rec.owner.clone(),
                text: rec.write.text.clone(),
                tags: rec.write.tags.clone(),
                score,
                scope: rec.write.scope.clone(),
            });
        }

        if hits.is_empty() && denied_matches > 0 {
            return Err(MemoryError::RoleDenied {
                caller_role,
                reason: "matching ImportedCorpus records disallow caller role".into(),
            });
        }

        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.record.cmp(&b.record)));
        hits.truncate(usize::from(query.limit.min(16)));
        Ok(hits)
    }
}

impl Actor for MemoryCoglet {
    type In = MemoryIn;
    type Out = MemoryOut;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        let mut outputs = Vec::new();
        for ev in events {
            self.expire_stale_notes(ev.step);
            let caller_role = ev.sender.as_ref().map(|s| s.role);
            let caller_addr = ev.sender.as_ref().map(|s| s.addr.clone());

            let EventPayload::Msg(msg) = &ev.payload else {
                continue;
            };
            match msg {
                MemoryIn::Write(write) => {
                    if let Err(error) = Self::validate_write(write) {
                        outputs.push(MemoryOut::Rejected { error });
                        continue;
                    }
                    match &write.scope {
                        RecordScope::EphemeralRunNote { .. } => {
                            if let Some(old_id) = &write.supersedes {
                                self.ephemeral
                                    .remove(&(caller_addr.clone(), old_id.clone()));
                            }
                            let id = write.record.clone();
                            self.ephemeral.insert(
                                (caller_addr.clone(), id.clone()),
                                StoredRecord {
                                    owner: caller_addr,
                                    write: write.clone(),
                                    created_step: ctx.step(),
                                },
                            );
                            outputs.push(MemoryOut::Written { record: id });
                        }
                        RecordScope::ImportedCorpus { .. } => {
                            if !Self::is_corpus_sync_authorized(caller_role) {
                                outputs.push(MemoryOut::Rejected {
                                    error: MemoryError::RoleDenied {
                                        caller_role,
                                        reason: "ImportedCorpus write requires Operator/Steward/Coordinator role".into(),
                                    },
                                });
                                continue;
                            }
                            let id = write.record.clone();
                            self.corpus.insert(
                                id.clone(),
                                StoredRecord {
                                    owner: None,
                                    write: write.clone(),
                                    created_step: ctx.step(),
                                },
                            );
                            outputs.push(MemoryOut::Written { record: id });
                        }
                    }
                }
                MemoryIn::Query(query) => match self.execute_query(caller_role, query) {
                    Ok(hits) => outputs.push(MemoryOut::Result {
                        query_id: query.query_id.clone(),
                        hits,
                    }),
                    Err(error) => outputs.push(MemoryOut::Rejected { error }),
                },
                MemoryIn::BootSync {
                    rev,
                    corpus_entries,
                    pop_quiz_jsonl,
                } => {
                    if ev.sender.is_some() && !Self::is_corpus_sync_authorized(caller_role) {
                        outputs.push(MemoryOut::Rejected {
                            error: MemoryError::RoleDenied {
                                caller_role,
                                reason: "BootSync denied for non-coordinator sender".into(),
                            },
                        });
                        continue;
                    }
                    match self.sync_corpus(
                        rev.clone(),
                        corpus_entries.clone(),
                        pop_quiz_jsonl.as_deref(),
                        ctx.step(),
                    ) {
                        Ok(imported_count) => outputs.push(MemoryOut::Synced {
                            rev: rev.clone(),
                            imported_count,
                        }),
                        Err(error) => outputs.push(MemoryOut::Rejected { error }),
                    }
                }
                MemoryIn::NotifyCorpusUpdated {
                    rev,
                    source_changed,
                    corpus_entries,
                    pop_quiz_jsonl,
                } => {
                    if !*source_changed {
                        continue;
                    }
                    if ev.sender.is_some() && !Self::is_corpus_sync_authorized(caller_role) {
                        outputs.push(MemoryOut::Rejected {
                            error: MemoryError::RoleDenied {
                                caller_role,
                                reason: "NotifyCorpusUpdated denied for non-coordinator sender"
                                    .into(),
                            },
                        });
                        continue;
                    }
                    match self.sync_corpus(
                        rev.clone(),
                        corpus_entries.clone(),
                        pop_quiz_jsonl.as_deref(),
                        ctx.step(),
                    ) {
                        Ok(imported_count) => outputs.push(MemoryOut::Synced {
                            rev: rev.clone(),
                            imported_count,
                        }),
                        Err(error) => outputs.push(MemoryOut::Rejected { error }),
                    }
                }
            }
        }
        Ok(Effects::with_outputs(outputs))
    }
}
