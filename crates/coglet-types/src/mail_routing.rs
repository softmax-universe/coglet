//! Erlang-style destructuring mail routing tables shared by Coglet supervisors
//! (`cogletd`) and `coglet-hub`.
//!
//! Conventions follow Erlang:
//! - `lowercase` identifiers (excluding `true`/`false`) match exact literal atoms.
//! - `Capitalized` identifiers bind variables (`Rev`, `Metric`, `Msg`), with
//!   optional `: u64 | i64 | str | bool | map | list | any` type guards.
//! - `_` matches any single segment or map entry value without binding.
//! - `*` as the final tuple element matches zero or more trailing path segments.
//! - `#{key := Pattern, ...}` destructures payload maps.

mod parser;
mod send_and_diff;
pub use parser::{is_atom_ident, is_var_ident};
pub use send_and_diff::{ErlangSendTemplate, SendExpr, apply_unified_diff, unified_diff};

use crate::{Event, ProfileMap, Value, check_profile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_CLAUSES: usize = 64;
pub const MAX_TUPLE_ITEMS: usize = 16;
pub const MAX_MAP_PATTERNS: usize = 32;
pub const MAX_NEST_DEPTH: usize = 16;
pub const MAX_STRING_BYTES: usize = 4096;
pub const MAX_ROUTING_SOURCE_BYTES: usize = 64 * 1024;
pub const HUB_ROUTING_CAPABILITY: &str = "hub.routing";

/// Reserved control, owner-unicast, and private-store event domains that can
/// never be granted to or diverted into an external worker Coglet's queue.
pub const RESERVED_NONDIVERTIBLE_DOMAINS: &[&str] = &[
    "speech",
    "runtime",
    "action",
    "mail",
    "health",
    "location",
    "person",
    "media",
    "people",
    "messaging",
];

pub fn is_reserved_nondivertible_domain(domain: &str) -> bool {
    RESERVED_NONDIVERTIBLE_DOMAINS.contains(&domain)
}

pub fn is_nondivertible_kind(kind: &str) -> bool {
    kind == "action.outcome"
        || split_kind_segments(kind)
            .first()
            .is_none_or(|d| is_reserved_nondivertible_domain(d))
}

pub fn quote_json_str(s: &str) -> String {
    serde_json::to_string(s).expect("valid utf-8 string")
}

pub fn format_map_key(k: &str) -> String {
    if is_atom_ident(k) {
        k.to_owned()
    } else {
        quote_json_str(k)
    }
}

pub fn split_kind_segments(kind: &str) -> Vec<&str> {
    kind.trim_matches('/')
        .split(['/', '.'])
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum RouteTarget {
    SelfSupervisor,
    Worker(String),
}

impl RouteTarget {
    pub fn to_erlang(&self) -> String {
        match self {
            Self::SelfSupervisor => "self".to_owned(),
            Self::Worker(id) => format!("worker({})", quote_json_str(id)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardType {
    #[default]
    Any,
    Str,
    U64,
    I64,
    Bool,
    Map,
    List,
}

impl GuardType {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim() {
            "any" => Ok(Self::Any),
            "str" | "String" | "binary" => Ok(Self::Str),
            "u64" | "uint" => Ok(Self::U64),
            "i64" | "int" => Ok(Self::I64),
            "bool" | "boolean" => Ok(Self::Bool),
            "map" => Ok(Self::Map),
            "list" => Ok(Self::List),
            other => Err(format!("unknown Erlang guard type {other:?}")),
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Any => "",
            Self::Str => ": str",
            Self::U64 => ": u64",
            Self::I64 => ": i64",
            Self::Bool => ": bool",
            Self::Map => ": map",
            Self::List => ": list",
        }
    }

    pub fn check_value(self, value: &Value) -> bool {
        match self {
            Self::Any => true,
            Self::Str => matches!(value, Value::Text(_)),
            Self::U64 => {
                matches!(value, Value::Integer(n) if i128::from(*n) >= 0 && i128::from(*n) <= u64::MAX as i128)
            }
            Self::I64 => {
                matches!(value, Value::Integer(n) if i128::from(*n) >= i64::MIN as i128 && i128::from(*n) <= i64::MAX as i128)
            }
            Self::Bool => matches!(value, Value::Bool(_)),
            Self::Map => matches!(value, Value::Map(_)),
            Self::List => matches!(value, Value::Array(_)),
        }
    }

    pub fn parse_segment(self, segment: &str) -> Option<Value> {
        match self {
            Self::Any | Self::Str => Some(Value::Text(segment.to_owned())),
            Self::U64 => segment
                .parse::<u64>()
                .ok()
                .map(|n| Value::Integer(n.into())),
            Self::I64 => segment
                .parse::<i64>()
                .ok()
                .map(|n| Value::Integer(n.into())),
            Self::Bool => match segment {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            Self::Map | Self::List => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TermPat {
    // Empty struct (not unit): Serde must reject extra tagged fields.
    Ignore {},
    Atom {
        value: String,
    },
    Text {
        value: String,
    },
    Uint {
        value: u64,
    },
    Int {
        value: i64,
    },
    Bool {
        value: bool,
    },
    Var {
        name: String,
        #[serde(default)]
        guard: GuardType,
    },
    Map {
        entries: BTreeMap<String, TermPat>,
    },
}

impl TermPat {
    pub fn validate(&self, depth: usize) -> Result<(), String> {
        if depth > MAX_NEST_DEPTH {
            return Err("pattern nesting exceeds MAX_NEST_DEPTH".into());
        }
        match self {
            Self::Ignore {} | Self::Uint { .. } | Self::Bool { .. } => Ok(()),
            Self::Int { value } => {
                if *value >= 0 {
                    return Err(
                        "signed TermPat::Int must be strictly negative; non-negative uses uint"
                            .into(),
                    );
                }
                Ok(())
            }
            Self::Atom { value } => {
                if !is_atom_ident(value) {
                    return Err(format!("invalid atom identifier {value:?}"));
                }
                Ok(())
            }
            Self::Text { value } => {
                if value.len() > MAX_STRING_BYTES {
                    return Err("text literal exceeds MAX_STRING_BYTES".into());
                }
                Ok(())
            }
            Self::Var { name, .. } => {
                if !is_var_ident(name) {
                    return Err(format!("invalid variable identifier {name:?}"));
                }
                Ok(())
            }
            Self::Map { entries } => {
                if entries.len() > MAX_MAP_PATTERNS {
                    return Err("map pattern exceeds MAX_MAP_PATTERNS".into());
                }
                for (k, pat) in entries {
                    if k.is_empty() || k.len() > 64 {
                        return Err("map key length out of bounds".into());
                    }
                    pat.validate(depth + 1)?;
                }
                Ok(())
            }
        }
    }

    pub fn to_erlang(&self) -> String {
        match self {
            Self::Ignore {} => "_".to_owned(),
            Self::Atom { value } => value.clone(),
            Self::Text { value } => quote_json_str(value),
            Self::Uint { value } => value.to_string(),
            Self::Int { value } => value.to_string(),
            Self::Bool { value } => value.to_string(),
            Self::Var { name, guard } => format!("{name}{}", guard.suffix()),
            Self::Map { entries } => {
                let inner: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{} := {}", format_map_key(k), v.to_erlang()))
                    .collect();
                format!("#{{{}}}", inner.join(", "))
            }
        }
    }

    pub fn match_value(
        &self,
        val: &Value,
        bindings: &mut BTreeMap<String, Value>,
        depth: usize,
    ) -> bool {
        if depth > MAX_NEST_DEPTH {
            return false;
        }
        match self {
            Self::Ignore {} => true,
            Self::Atom { value } | Self::Text { value } => {
                matches!(val, Value::Text(s) if s == value)
            }
            Self::Uint { value } => {
                matches!(val, Value::Integer(n) if i128::from(*n) == i128::from(*value))
            }
            Self::Int { value } => {
                matches!(val, Value::Integer(n) if i128::from(*n) == i128::from(*value))
            }
            Self::Bool { value } => matches!(val, Value::Bool(b) if b == value),
            Self::Var { name, guard } => {
                if !guard.check_value(val) {
                    return false;
                }
                if let Some(prev) = bindings.get(name) {
                    prev == val
                } else {
                    bindings.insert(name.clone(), val.clone());
                    true
                }
            }
            Self::Map { entries } => {
                let Value::Map(pairs) = val else {
                    return false;
                };
                for (k, subpat) in entries {
                    let Some((_, found)) = pairs
                        .iter()
                        .find(|(mk, _)| matches!(mk, Value::Text(s) if s == k))
                    else {
                        return false;
                    };
                    if !subpat.match_value(found, bindings, depth + 1) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum HeadPattern {
    Any {
        bind: Option<String>,
    },
    Tuple {
        segments: Vec<TermPat>,
        #[serde(default)]
        tail_wildcard: bool,
        #[serde(default)]
        payload: BTreeMap<String, TermPat>,
    },
}

impl HeadPattern {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Any { bind } => {
                if let Some(v) = bind
                    && !is_var_ident(v)
                {
                    return Err(format!("invalid catch-all variable {v:?}"));
                }
                Ok(())
            }
            Self::Tuple {
                segments,
                tail_wildcard,
                payload,
            } => {
                if segments.is_empty() && !*tail_wildcard {
                    return Err("tuple pattern requires at least one segment or `*`".into());
                }
                if segments.len() > MAX_TUPLE_ITEMS {
                    return Err("tuple pattern exceeds MAX_TUPLE_ITEMS".into());
                }
                if payload.len() > MAX_MAP_PATTERNS {
                    return Err("payload map pattern exceeds MAX_MAP_PATTERNS".into());
                }
                for seg in segments {
                    if matches!(seg, TermPat::Map { .. }) {
                        return Err("payload map pattern must be the final tuple element".into());
                    }
                    if let TermPat::Text { value } = seg
                        && (value.is_empty() || value.contains(['.', '/']))
                    {
                        return Err(
                            "quoted segment pattern must be non-empty and cannot contain '.' or '/'"
                                .into(),
                        );
                    }
                    seg.validate(1)?;
                }
                for (k, pat) in payload {
                    if k.is_empty() || k.len() > 64 {
                        return Err("payload map key length out of bounds".into());
                    }
                    pat.validate(2)?;
                }
                Ok(())
            }
        }
    }

    pub fn to_erlang(&self) -> String {
        match self {
            Self::Any { bind: None } => "_".to_owned(),
            Self::Any { bind: Some(name) } => name.clone(),
            Self::Tuple {
                segments,
                tail_wildcard,
                payload,
            } => {
                let mut items: Vec<String> = segments.iter().map(TermPat::to_erlang).collect();
                if *tail_wildcard {
                    items.push("*".to_owned());
                }
                if !payload.is_empty() {
                    let entries: Vec<String> = payload
                        .iter()
                        .map(|(k, v)| format!("{} := {}", format_map_key(k), v.to_erlang()))
                        .collect();
                    items.push(format!("#{{{}}}", entries.join(", ")));
                }
                format!("{{{}}}", items.join(", "))
            }
        }
    }

    pub fn destructure(&self, kind: &str, payload: &ProfileMap) -> Option<BTreeMap<String, Value>> {
        let mut bindings = BTreeMap::new();
        match self {
            Self::Any { bind } => {
                if let Some(var) = bind {
                    let mut env = Vec::with_capacity(2);
                    env.push((Value::Text("kind".to_owned()), Value::Text(kind.to_owned())));
                    let pm: Vec<(Value, Value)> = payload
                        .iter()
                        .map(|(k, v)| (Value::Text(k.clone()), v.clone()))
                        .collect();
                    env.push((Value::Text("payload".to_owned()), Value::Map(pm)));
                    bindings.insert(var.clone(), Value::Map(env));
                }
                Some(bindings)
            }
            Self::Tuple {
                segments,
                tail_wildcard,
                payload: map_pats,
            } => {
                let actual = split_kind_segments(kind);
                if *tail_wildcard {
                    if actual.len() < segments.len() {
                        return None;
                    }
                } else if actual.len() != segments.len() {
                    return None;
                }
                for (pat, seg) in segments.iter().zip(actual.iter()) {
                    if !match_segment_pat(pat, seg, &mut bindings) {
                        return None;
                    }
                }
                for (key, pat) in map_pats {
                    let val = payload.get(key)?;
                    if !pat.match_value(val, &mut bindings, 1) {
                        return None;
                    }
                }
                Some(bindings)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailClause {
    pub pattern: HeadPattern,
    pub target: RouteTarget,
}

impl MailClause {
    pub fn validate(&self) -> Result<(), String> {
        self.pattern.validate()?;
        if let RouteTarget::Worker(id) = &self.target
            && (id.trim().is_empty() || id.len() > 128)
        {
            return Err("worker target id out of bounds".into());
        }
        Ok(())
    }

    pub fn to_erlang(&self) -> String {
        format!(
            "{} -> {}",
            self.pattern.to_erlang(),
            self.target.to_erlang()
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawErlangMailTable {
    clauses: Vec<MailClause>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawErlangMailTable")]
pub struct ErlangMailTable {
    clauses: Vec<MailClause>,
}

impl TryFrom<RawErlangMailTable> for ErlangMailTable {
    type Error = String;
    fn try_from(raw: RawErlangMailTable) -> Result<Self, Self::Error> {
        Self::new(raw.clauses)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoutingPatch {
    Replace { source: String },
    UnifiedDiff { diff: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingUpdate {
    pub base_revision: String,
    pub patch: RoutingPatch,
}

impl ErlangMailTable {
    pub fn new(clauses: Vec<MailClause>) -> Result<Self, String> {
        if clauses.is_empty() {
            return Err("mail routing table must have at least one clause".into());
        }
        if clauses.len() > MAX_CLAUSES {
            return Err(format!("mail routing table exceeds {MAX_CLAUSES} clauses"));
        }
        for clause in &clauses {
            clause.validate()?;
        }
        let table = Self { clauses };
        if table.canonical_bytes().len() > MAX_ROUTING_SOURCE_BYTES {
            return Err("canonical routing source exceeds MAX_ROUTING_SOURCE_BYTES".into());
        }
        Ok(table)
    }

    pub fn default_self() -> Self {
        Self {
            clauses: vec![MailClause {
                pattern: HeadPattern::Any {
                    bind: Some("Msg".to_owned()),
                },
                target: RouteTarget::SelfSupervisor,
            }],
        }
    }

    pub fn clauses(&self) -> &[MailClause] {
        &self.clauses
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        parser::parse_mail_table(source)
    }

    pub fn to_canonical_erlang(&self) -> String {
        let mut out = String::from("receive\n");
        for (idx, clause) in self.clauses.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&clause.to_erlang());
            if idx + 1 < self.clauses.len() {
                out.push(';');
            }
            out.push('\n');
        }
        out.push_str("end\n");
        out
    }

    /// Canonical UTF-8 routing source for caller-owned SHA-256 revisions.
    /// No digest is computed or verified in this crypto-free crate.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        self.to_canonical_erlang().into_bytes()
    }

    pub fn unified_diff_to(&self, next: &Self) -> String {
        unified_diff(&self.to_canonical_erlang(), &next.to_canonical_erlang())
    }

    /// Apply only after the owner computes `current_revision` as SHA-256 of
    /// `self.canonical_bytes()` from the same table snapshot. This method compares
    /// opaque revisions; the caller must serialize admission/installation for CAS.
    pub fn apply_update(
        &self,
        update: &RoutingUpdate,
        current_revision: &str,
    ) -> Result<Self, String> {
        if !valid_sha256_hex(&update.base_revision) {
            return Err("RoutingUpdate.base_revision must be a 64-hex SHA-256 digest".into());
        }
        if !valid_sha256_hex(current_revision) {
            return Err("current_revision must be a 64-hex SHA-256 digest".into());
        }
        if current_revision != update.base_revision {
            return Err(format!(
                "routing revision conflict: current {current_revision} != expected {}",
                update.base_revision
            ));
        }
        match &update.patch {
            RoutingPatch::Replace { source } => Self::parse(source),
            RoutingPatch::UnifiedDiff { diff } => {
                let patched = apply_unified_diff(&self.to_canonical_erlang(), diff)?;
                Self::parse(&patched)
            }
        }
    }

    /// Return a new table with any clause targeting `revoked_worker` rewritten to `self`.
    pub fn scrub_worker(&self, revoked_worker: &str) -> Self {
        self.scrub_worker_prefixes(revoked_worker, None)
    }

    /// Return a new table rewriting clauses targeting `worker` back to `self`
    /// whenever `allowed_prefixes` is `None` (full revocation) or the clause's
    /// leading literal domain atom is not permitted by `allowed_prefixes`.
    pub fn scrub_worker_prefixes(
        &self,
        worker: &str,
        allowed_prefixes: Option<&BTreeSet<String>>,
    ) -> Self {
        let clauses = self
            .clauses
            .iter()
            .map(|c| match &c.target {
                RouteTarget::Worker(id) if id == worker => {
                    let keep = allowed_prefixes.is_some_and(|prefixes| {
                        matches!(
                            &c.pattern,
                            HeadPattern::Tuple { segments, .. }
                                if matches!(
                                    segments.first(),
                                    Some(TermPat::Atom { value })
                                        if !is_reserved_nondivertible_domain(value)
                                            && prefixes.contains(value)
                                )
                        )
                    });
                    if keep {
                        c.clone()
                    } else {
                        MailClause {
                            pattern: c.pattern.clone(),
                            target: RouteTarget::SelfSupervisor,
                        }
                    }
                }
                _ => c.clone(),
            })
            .collect();
        Self { clauses }
    }

    pub fn referenced_workers(&self) -> BTreeSet<&str> {
        self.clauses
            .iter()
            .filter_map(|c| match &c.target {
                RouteTarget::SelfSupervisor => None,
                RouteTarget::Worker(id) => Some(id.as_str()),
            })
            .collect()
    }

    pub fn route_event<'a>(
        &'a self,
        event: &Event,
    ) -> Option<(&'a RouteTarget, BTreeMap<String, Value>)> {
        self.route(&event.kind, &event.payload)
    }

    pub fn route<'a>(
        &'a self,
        kind: &str,
        payload: &ProfileMap,
    ) -> Option<(&'a RouteTarget, BTreeMap<String, Value>)> {
        for clause in &self.clauses {
            if let Some(bindings) = clause.pattern.destructure(kind, payload) {
                return Some((&clause.target, bindings));
            }
        }
        None
    }

    pub fn update_to_action_args(update: &RoutingUpdate) -> ProfileMap {
        let mut args = ProfileMap::new();
        args.insert(
            "base_revision".into(),
            Value::Text(update.base_revision.clone()),
        );
        match &update.patch {
            RoutingPatch::Replace { source } => {
                args.insert("mode".into(), Value::Text("replace".into()));
                args.insert("source".into(), Value::Text(source.clone()));
            }
            RoutingPatch::UnifiedDiff { diff } => {
                args.insert("mode".into(), Value::Text("diff".into()));
                args.insert("diff".into(), Value::Text(diff.clone()));
            }
        }
        args
    }

    pub fn update_from_action_args(args: &ProfileMap) -> Result<RoutingUpdate, String> {
        for key in args.keys() {
            if !matches!(key.as_str(), "base_revision" | "mode" | "source" | "diff") {
                return Err(format!("unknown hub.routing arg key {key:?}"));
            }
        }
        if args.contains_key("source") && args.contains_key("diff") {
            return Err("hub.routing args cannot specify both 'source' and 'diff'".into());
        }
        let Some(Value::Text(base_revision)) = args.get("base_revision") else {
            return Err("hub.routing args require 64-hex text 'base_revision'".into());
        };
        if !valid_sha256_hex(base_revision) {
            return Err("invalid base_revision sha256".into());
        }
        let mode = match args.get("mode") {
            Some(Value::Text(s)) => s.as_str(),
            Some(_) => return Err("hub.routing 'mode' must be text".into()),
            None if args.contains_key("diff") => "diff",
            None if args.contains_key("source") => "replace",
            None => return Err("hub.routing args require 'source' or 'diff'".into()),
        };
        let patch = match mode {
            "replace" => {
                if args.contains_key("diff") {
                    return Err("replace mode forbids 'diff'".into());
                }
                let Some(Value::Text(source)) = args.get("source") else {
                    return Err("replace mode requires text 'source'".into());
                };
                if source.is_empty() || source.len() > MAX_ROUTING_SOURCE_BYTES {
                    return Err("routing source out of byte bounds".into());
                }
                RoutingPatch::Replace {
                    source: source.clone(),
                }
            }
            "diff" => {
                if args.contains_key("source") {
                    return Err("diff mode forbids 'source'".into());
                }
                let Some(Value::Text(diff)) = args.get("diff") else {
                    return Err("diff mode requires text 'diff'".into());
                };
                if diff.is_empty() || diff.len() > MAX_ROUTING_SOURCE_BYTES {
                    return Err("routing diff out of byte bounds".into());
                }
                RoutingPatch::UnifiedDiff { diff: diff.clone() }
            }
            other => return Err(format!("unsupported routing update mode {other:?}")),
        };
        Ok(RoutingUpdate {
            base_revision: base_revision.clone(),
            patch,
        })
    }
}

pub(crate) fn check_structured_value(v: &Value, depth: usize) -> Result<(), String> {
    check_profile(v, depth)
}

fn match_segment_pat(pat: &TermPat, seg: &str, bindings: &mut BTreeMap<String, Value>) -> bool {
    match pat {
        TermPat::Ignore {} => true,
        TermPat::Atom { value } | TermPat::Text { value } => value == seg,
        TermPat::Uint { value } => seg.parse::<u64>().ok() == Some(*value),
        TermPat::Int { value } => seg.parse::<i64>().ok() == Some(*value),
        TermPat::Bool { value } => seg.parse::<bool>().ok() == Some(*value),
        TermPat::Var { name, guard } => guard.parse_segment(seg).is_some_and(|parsed| {
            if let Some(prev) = bindings.get(name) {
                prev == &parsed
            } else {
                bindings.insert(name.clone(), parsed);
                true
            }
        }),
        TermPat::Map { .. } => false,
    }
}
