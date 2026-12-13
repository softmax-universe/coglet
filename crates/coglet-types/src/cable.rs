//! Declarative cable routing tables, hub registration, and Erlang-style
//! destructuring/structuring message patterns shared by guests and runtime.
//!
//! By default a Coglet's inbound event queue (`stdin`) starts with a single
//! catch-all rule (`* -> Supervisor`). The supervisor may update its internal
//! [`CableRouteTable`] to split prefixes across workers (for example `/sys/*`
//! to `Supervisor` and `/metrics/*` to `Worker("metrics")`) or hand `*` to a
//! worker while keeping the runtime's supervisor interrupt port pinned to the
//! supervisor.

use crate::{Event, ProfileMap, Value, check_profile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_WORKERS: usize = 16;
pub const MAX_ROUTE_RULES: usize = 64;
pub const MAX_PATTERN_SEGMENTS: usize = 16;
pub const MAX_PATTERN_FIELDS: usize = 32;
pub const MAX_SUBSCRIPTIONS: usize = 64;
pub const MAX_CAPABILITIES: usize = 64;
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;

/// Transactional guest path where a supervisor stages its internal cable routing table.
pub const CABLE_ROUTES_PATH: &str = "/data/runtime/cable-routes.json";
/// Transactional guest path where a supervisor stages its local router hub registration.
pub const HUB_REGISTRATION_PATH: &str = "/data/runtime/hub-registration.json";

pub fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_nonblank(s: &str, max_len: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max_len
}

/// Internal recipient of a routed message inside one Coglet.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "role", content = "id", rename_all = "snake_case")]
pub enum MailTarget {
    Supervisor,
    Worker(String),
}

impl MailTarget {
    pub fn worker(id: impl Into<String>) -> Result<Self, String> {
        let id = id.into();
        if !valid_ident(&id) {
            return Err(format!("invalid worker id {id:?}"));
        }
        Ok(Self::Worker(id))
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Supervisor => Ok(()),
            Self::Worker(id) if valid_ident(id) => Ok(()),
            Self::Worker(id) => Err(format!("invalid worker id {id:?}")),
        }
    }
}

/// Scalar/structural wire guard checked during both runtime routing and guest destructuring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireType {
    #[default]
    Any,
    Text,
    Uint,
    Int,
    Bool,
    Map,
    Array,
}

impl WireType {
    pub fn matches_value(self, v: &Value) -> bool {
        match (self, v) {
            (Self::Any, _) => true,
            (Self::Text, Value::Text(_)) => true,
            (Self::Uint, Value::Integer(i)) => u64::try_from(*i).is_ok(),
            (Self::Int, Value::Integer(i)) => i64::try_from(*i).is_ok(),
            (Self::Bool, Value::Bool(_)) => true,
            (Self::Map, Value::Map(_)) => true,
            (Self::Array, Value::Array(_)) => true,
            _ => false,
        }
    }

    pub fn parse_segment(self, seg: &str) -> Option<Value> {
        match self {
            Self::Any | Self::Text => Some(Value::Text(seg.to_owned())),
            Self::Uint => seg.parse::<u64>().ok().map(|n| Value::Integer(n.into())),
            Self::Int => seg.parse::<i64>().ok().map(|n| Value::Integer(n.into())),
            Self::Bool => match seg {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            Self::Map | Self::Array => None,
        }
    }
}

/// Constant value guard in head position (analogous to Erlang atom/literal tuple matching).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum LiteralGuard {
    Text(String),
    Uint(u64),
    Int(i64),
    Bool(bool),
    Null,
}

impl LiteralGuard {
    pub fn to_profile_value(&self) -> Value {
        match self {
            Self::Text(s) => Value::Text(s.clone()),
            Self::Uint(n) => Value::Integer((*n).into()),
            Self::Int(n) => Value::Integer((*n).into()),
            Self::Bool(b) => Value::Bool(*b),
            Self::Null => Value::Null,
        }
    }

    pub fn matches(&self, v: &Value) -> bool {
        match (self, v) {
            (Self::Text(expected), Value::Text(actual)) => expected == actual,
            (Self::Uint(expected), Value::Integer(actual)) => {
                u64::try_from(*actual).ok() == Some(*expected)
            }
            (Self::Int(expected), Value::Integer(actual)) => {
                i64::try_from(*actual).ok() == Some(*expected)
            }
            (Self::Bool(expected), Value::Bool(actual)) => expected == actual,
            (Self::Null, Value::Null) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathSegment {
    Exact {
        value: String,
    },
    Ignore,
    Bind {
        name: String,
        #[serde(default)]
        wire_type: WireType,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FieldClause {
    Ignore,
    Bind {
        var: String,
        #[serde(default)]
        wire_type: WireType,
    },
    Literal {
        guard: LiteralGuard,
    },
}

/// Extracted variables produced by destructuring an inbound event against a [`MailPattern`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MailBindings(pub BTreeMap<String, Value>);

impl MailBindings {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    pub fn extract<T: CableValue>(&self, name: &str) -> Result<T, String> {
        let value = self
            .0
            .get(name)
            .ok_or_else(|| format!("missing bound variable {name:?}"))?;
        T::from_profile_value(value)
    }
}

pub fn split_address(address: &str) -> Vec<&str> {
    address
        .trim_matches('/')
        .split(['/', '.'])
        .filter(|seg| !seg.is_empty())
        .collect()
}

/// Declarative Erlang-style destructuring pattern over event path (`kind`) and payload map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailPattern {
    pub segments: Vec<PathSegment>,
    #[serde(default)]
    pub tail_wildcard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_bind: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, FieldClause>,
}

impl MailPattern {
    pub fn catch_all() -> Self {
        Self {
            segments: Vec::new(),
            tail_wildcard: true,
            tail_bind: None,
            fields: BTreeMap::new(),
        }
    }

    /// Parse a path pattern such as `"*"`, `"/sys/*"`, `"system.patch"`,
    /// `"/metrics/{metric}"`, `"/shard/{id: u64}/item/{key: String}"`, or `"/log/{*rest}"`.
    pub fn parse_path(template: &str) -> Result<Self, String> {
        let trimmed = template.trim();
        if trimmed.is_empty() || trimmed.len() > 256 {
            return Err("invalid mail pattern path length".into());
        }
        if trimmed == "*" {
            return Ok(Self::catch_all());
        }
        let raw_segments = split_address(trimmed);
        if raw_segments.is_empty() || raw_segments.len() > MAX_PATTERN_SEGMENTS {
            return Err("mail pattern segment count out of bounds".into());
        }
        let mut segments = Vec::new();
        let mut tail_wildcard = false;
        let mut tail_bind = None;
        let mut bound_names = BTreeSet::new();

        for (idx, seg) in raw_segments.iter().enumerate() {
            let is_last = idx + 1 == raw_segments.len();
            if *seg == "*" {
                if !is_last {
                    return Err("wildcard '*' is only permitted as the trailing segment".into());
                }
                tail_wildcard = true;
                break;
            }
            if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let inner = inner.trim();
                if let Some(rest_var) = inner.strip_prefix('*') {
                    if !is_last {
                        return Err("tail capture '{*var}' must be the trailing segment".into());
                    }
                    let rest_var = rest_var.trim();
                    if !valid_ident(rest_var) || !bound_names.insert(rest_var.to_owned()) {
                        return Err(format!("invalid or duplicate tail binding {rest_var:?}"));
                    }
                    tail_wildcard = true;
                    tail_bind = Some(rest_var.to_owned());
                    break;
                }
                let (name, wire_type) = parse_typed_var(inner)?;
                if !bound_names.insert(name.clone()) {
                    return Err(format!("duplicate path binding {name:?}"));
                }
                segments.push(PathSegment::Bind { name, wire_type });
            } else if *seg == "_" {
                segments.push(PathSegment::Ignore);
            } else {
                if !valid_nonblank(seg, 64) || seg.contains(['{', '}']) {
                    return Err(format!("invalid exact path segment {seg:?}"));
                }
                segments.push(PathSegment::Exact {
                    value: (*seg).to_owned(),
                });
            }
        }

        let pat = Self {
            segments,
            tail_wildcard,
            tail_bind,
            fields: BTreeMap::new(),
        };
        pat.validate()?;
        Ok(pat)
    }

    pub fn with_field_bind(
        mut self,
        key: impl Into<String>,
        var: impl Into<String>,
        wire_type: WireType,
    ) -> Result<Self, String> {
        self.fields.insert(
            key.into(),
            FieldClause::Bind {
                var: var.into(),
                wire_type,
            },
        );
        self.validate()?;
        Ok(self)
    }

    pub fn with_field_literal(
        mut self,
        key: impl Into<String>,
        guard: LiteralGuard,
    ) -> Result<Self, String> {
        self.fields
            .insert(key.into(), FieldClause::Literal { guard });
        self.validate()?;
        Ok(self)
    }

    pub fn with_field_ignore(mut self, key: impl Into<String>) -> Result<Self, String> {
        self.fields.insert(key.into(), FieldClause::Ignore);
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.segments.len() > MAX_PATTERN_SEGMENTS {
            return Err("pattern exceeds segment limit".into());
        }
        if self.fields.len() > MAX_PATTERN_FIELDS {
            return Err("pattern exceeds field limit".into());
        }
        if self.segments.is_empty() && !self.tail_wildcard {
            return Err("empty path pattern requires tail_wildcard".into());
        }
        if self.tail_bind.is_some() && !self.tail_wildcard {
            return Err("tail_bind requires tail_wildcard".into());
        }
        let mut vars = BTreeSet::new();
        for seg in &self.segments {
            match seg {
                PathSegment::Exact { value } => {
                    if !valid_nonblank(value, 64) || value.contains(['/', '.', '*']) {
                        return Err(format!("invalid exact segment {value:?}"));
                    }
                }
                PathSegment::Ignore => {}
                PathSegment::Bind { name, wire_type } => {
                    if !valid_ident(name) || !vars.insert(name.as_str()) {
                        return Err(format!("invalid or duplicate bound variable {name:?}"));
                    }
                    if matches!(wire_type, WireType::Map | WireType::Array) {
                        return Err("path segment bind must be scalar".into());
                    }
                }
            }
        }
        if let Some(tail) = &self.tail_bind
            && (!valid_ident(tail) || !vars.insert(tail.as_str()))
        {
            return Err(format!("invalid or duplicate tail variable {tail:?}"));
        }
        for (key, clause) in &self.fields {
            if !valid_nonblank(key, 64) {
                return Err(format!("invalid payload key {key:?}"));
            }
            if let FieldClause::Bind { var, .. } = clause
                && (!valid_ident(var) || !vars.insert(var.as_str()))
            {
                return Err(format!("invalid or duplicate payload variable {var:?}"));
            }
        }
        Ok(())
    }

    pub fn destructure_event(&self, event: &Event) -> Option<MailBindings> {
        self.destructure(&event.kind, &event.payload)
    }

    pub fn destructure(&self, kind: &str, payload: &ProfileMap) -> Option<MailBindings> {
        let actual = split_address(kind);
        if self.tail_wildcard {
            if actual.len() < self.segments.len() {
                return None;
            }
        } else if actual.len() != self.segments.len() {
            return None;
        }

        let mut out = BTreeMap::new();
        for (pat, seg) in self.segments.iter().zip(actual.iter()) {
            match pat {
                PathSegment::Exact { value } => {
                    if value != seg {
                        return None;
                    }
                }
                PathSegment::Ignore => {}
                PathSegment::Bind { name, wire_type } => {
                    let parsed = wire_type.parse_segment(seg)?;
                    out.insert(name.clone(), parsed);
                }
            }
        }
        if let Some(tail_var) = &self.tail_bind {
            let tail = actual[self.segments.len()..].join("/");
            out.insert(tail_var.clone(), Value::Text(tail));
        }

        for (key, clause) in &self.fields {
            let value = payload.get(key)?;
            match clause {
                FieldClause::Ignore => {}
                FieldClause::Literal { guard } => {
                    if !guard.matches(value) {
                        return None;
                    }
                }
                FieldClause::Bind { var, wire_type } => {
                    if !wire_type.matches_value(value) {
                        return None;
                    }
                    out.insert(var.clone(), value.clone());
                }
            }
        }
        Some(MailBindings(out))
    }
}

fn parse_typed_var(spec: &str) -> Result<(String, WireType), String> {
    if let Some((name, ty)) = spec.split_once(':') {
        let name = name.trim();
        let wire_type = match ty.trim() {
            "String" | "str" | "text" => WireType::Text,
            "u64" | "u32" | "usize" | "uint" => WireType::Uint,
            "i64" | "i32" | "int" => WireType::Int,
            "bool" => WireType::Bool,
            "Value" | "any" => WireType::Any,
            other => return Err(format!("unsupported path wire type {other:?}")),
        };
        if !valid_ident(name) {
            return Err(format!("invalid variable identifier {name:?}"));
        }
        Ok((name.to_owned(), wire_type))
    } else {
        if !valid_ident(spec) {
            return Err(format!("invalid variable identifier {spec:?}"));
        }
        Ok((spec.to_owned(), WireType::Text))
    }
}

/// Format an outbound event/capability path template safely without segment injection.
pub fn format_structured_path(template: &str, args: &[(&str, String)]) -> Result<String, String> {
    let mut rendered = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        rendered.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let close = after_open
            .find('}')
            .ok_or_else(|| "unclosed '{' in outbound path template".to_owned())?;
        let spec = after_open[..close].trim();
        let var_name = spec.split(':').next().unwrap_or("").trim();
        let (_, val) = args
            .iter()
            .find(|(k, _)| *k == var_name)
            .ok_or_else(|| format!("missing outbound path variable {var_name:?}"))?;
        if val.is_empty() || val.len() > 64 || val.contains(['/', '.', '*', '{', '}']) {
            return Err(format!("invalid outbound path segment value {val:?}"));
        }
        rendered.push_str(val);
        rest = &after_open[close + 1..];
    }
    if rest.contains('}') {
        return Err("unmatched '}' in outbound path template".into());
    }
    rendered.push_str(rest);
    if rendered.is_empty() || rendered.len() > 256 {
        return Err("formatted outbound path out of bounds".into());
    }
    Ok(rendered)
}

/// Bidirectional typed conversion between Rust types and deterministic profile CBOR values.
pub trait CableValue: Sized {
    fn wire_type() -> WireType {
        WireType::Any
    }
    fn to_profile_value(&self) -> Result<Value, String>;
    fn from_profile_value(value: &Value) -> Result<Self, String>;
}

impl CableValue for String {
    fn wire_type() -> WireType {
        WireType::Text
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Text(self.clone()))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Text(s) => Ok(s.clone()),
            _ => Err("expected text value".into()),
        }
    }
}

impl CableValue for bool {
    fn wire_type() -> WireType {
        WireType::Bool
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Bool(*self))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Bool(b) => Ok(*b),
            _ => Err("expected bool value".into()),
        }
    }
}

impl CableValue for u64 {
    fn wire_type() -> WireType {
        WireType::Uint
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Integer((*self).into()))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Integer(i) => u64::try_from(*i).map_err(|_| "expected u64 value".into()),
            _ => Err("expected u64 integer".into()),
        }
    }
}

impl CableValue for u32 {
    fn wire_type() -> WireType {
        WireType::Uint
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Integer(u64::from(*self).into()))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        let v = u64::from_profile_value(value)?;
        u32::try_from(v).map_err(|_| "u32 out of range".into())
    }
}

impl CableValue for i64 {
    fn wire_type() -> WireType {
        WireType::Int
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Integer((*self).into()))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Integer(i) => i64::try_from(*i).map_err(|_| "expected i64 value".into()),
            _ => Err("expected i64 integer".into()),
        }
    }
}

impl CableValue for i32 {
    fn wire_type() -> WireType {
        WireType::Int
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        Ok(Value::Integer(i64::from(*self).into()))
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        let v = i64::from_profile_value(value)?;
        i32::try_from(v).map_err(|_| "i32 out of range".into())
    }
}

impl CableValue for Value {
    fn to_profile_value(&self) -> Result<Value, String> {
        check_profile(self, 0)?;
        Ok(self.clone())
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        check_profile(value, 0)?;
        Ok(value.clone())
    }
}

impl CableValue for ProfileMap {
    fn wire_type() -> WireType {
        WireType::Map
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        let entries = self
            .iter()
            .map(|(k, v)| (Value::Text(k.clone()), v.clone()))
            .collect();
        let val = Value::Map(entries);
        check_profile(&val, 0)?;
        Ok(val)
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        check_profile(value, 0)?;
        let Value::Map(entries) = value else {
            return Err("expected map value".into());
        };
        let mut map = BTreeMap::new();
        for (k, v) in entries {
            let Value::Text(key) = k else {
                return Err("map key is not text".into());
            };
            map.insert(key.clone(), v.clone());
        }
        Ok(map)
    }
}

impl<T: CableValue> CableValue for Vec<T> {
    fn wire_type() -> WireType {
        WireType::Array
    }
    fn to_profile_value(&self) -> Result<Value, String> {
        let items: Result<Vec<Value>, String> =
            self.iter().map(CableValue::to_profile_value).collect();
        let val = Value::Array(items?);
        check_profile(&val, 0)?;
        Ok(val)
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        let Value::Array(items) = value else {
            return Err("expected array value".into());
        };
        items.iter().map(T::from_profile_value).collect()
    }
}

impl<T: CableValue> CableValue for Option<T> {
    fn to_profile_value(&self) -> Result<Value, String> {
        match self {
            Some(v) => v.to_profile_value(),
            None => Ok(Value::Null),
        }
    }
    fn from_profile_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Null => Ok(None),
            other => T::from_profile_value(other).map(Some),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteRule {
    pub pattern: MailPattern,
    pub target: MailTarget,
}

impl RouteRule {
    pub fn new(pattern: MailPattern, target: MailTarget) -> Result<Self, String> {
        pattern.validate()?;
        target.validate()?;
        Ok(Self { pattern, target })
    }
}

/// Ordered first-match-wins routing table on a Coglet's inbound event cable (`stdin`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CableRouteTable {
    pub rules: Vec<RouteRule>,
}

impl Default for CableRouteTable {
    fn default() -> Self {
        Self::default_supervisor()
    }
}

impl CableRouteTable {
    /// Default startup cable configuration: `* -> Supervisor`.
    pub fn default_supervisor() -> Self {
        Self {
            rules: vec![RouteRule {
                pattern: MailPattern::catch_all(),
                target: MailTarget::Supervisor,
            }],
        }
    }

    /// Hand all inbound traffic (`*`) directly to a single worker thread.
    pub fn handoff_all(worker_id: impl Into<String>) -> Result<Self, String> {
        let target = MailTarget::worker(worker_id)?;
        Ok(Self {
            rules: vec![RouteRule {
                pattern: MailPattern::catch_all(),
                target,
            }],
        })
    }

    pub fn new(rules: Vec<RouteRule>) -> Result<Self, String> {
        let table = Self { rules };
        table.validate()?;
        Ok(table)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rules.is_empty() || self.rules.len() > MAX_ROUTE_RULES {
            return Err("cable route table must have 1..=64 rules".into());
        }
        for rule in &self.rules {
            rule.pattern.validate()?;
            rule.target.validate()?;
        }
        Ok(())
    }

    pub fn referenced_workers(&self) -> BTreeSet<&str> {
        self.rules
            .iter()
            .filter_map(|r| match &r.target {
                MailTarget::Supervisor => None,
                MailTarget::Worker(id) => Some(id.as_str()),
            })
            .collect()
    }

    pub fn route<'a>(&'a self, event: &Event) -> Option<(&'a MailTarget, MailBindings)> {
        for rule in &self.rules {
            if let Some(bindings) = rule.pattern.destructure_event(event) {
                return Some((&rule.target, bindings));
            }
        }
        None
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err("encoded cable route table exceeds byte limit".into());
        }
        Ok(bytes)
    }

    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.is_empty() || raw.len() > MAX_CONFIG_BYTES {
            return Err("cable route table bytes out of bounds".into());
        }
        let table: Self = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        table.validate()?;
        Ok(table)
    }
}

/// How a Coglet's supervisor declares its address, subscriptions, and outbound needs to its local hub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HubRegistration {
    pub coglet_id: String,
    pub hub_address: String,
    pub subscribes: Vec<String>,
    pub needs: Vec<String>,
    #[serde(default)]
    pub owns: Vec<String>,
}

impl HubRegistration {
    pub fn validate(&self) -> Result<(), String> {
        if !valid_nonblank(&self.coglet_id, 256) {
            return Err("invalid coglet_id in hub registration".into());
        }
        if !valid_nonblank(&self.hub_address, 256) {
            return Err("invalid hub_address in hub registration".into());
        }
        check_unique_list(&self.subscribes, MAX_SUBSCRIPTIONS, "subscribes")?;
        for sub in &self.subscribes {
            MailPattern::parse_path(sub)?;
        }
        check_unique_list(&self.needs, MAX_CAPABILITIES, "needs")?;
        check_unique_list(&self.owns, MAX_CAPABILITIES, "owns")?;
        Ok(())
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err("encoded hub registration exceeds byte limit".into());
        }
        Ok(bytes)
    }

    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.is_empty() || raw.len() > MAX_CONFIG_BYTES {
            return Err("hub registration bytes out of bounds".into());
        }
        let reg: Self = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        reg.validate()?;
        Ok(reg)
    }
}

fn check_unique_list(items: &[String], limit: usize, field: &str) -> Result<(), String> {
    if items.len() > limit {
        return Err(format!("{field} exceeds limit {limit}"));
    }
    let mut seen = BTreeSet::new();
    for item in items {
        if !valid_nonblank(item, 128) || !seen.insert(item.as_str()) {
            return Err(format!("invalid or duplicate entry in {field}: {item:?}"));
        }
    }
    Ok(())
}
