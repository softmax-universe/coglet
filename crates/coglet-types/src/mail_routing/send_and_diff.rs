use super::{
    MAX_MAP_PATTERNS, MAX_NEST_DEPTH, MAX_ROUTING_SOURCE_BYTES, MAX_STRING_BYTES, MAX_TUPLE_ITEMS,
    check_structured_value,
    parser::{
        is_atom_ident, is_var_ident, parse_key_name, parse_quoted_string, split_once_top_level,
        split_top_level, strip_comments, strip_optional_single_dot,
    },
};
use crate::{ProfileMap, Value, validate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendExpr {
    Atom(String),
    Text(String),
    Uint(u64),
    Int(i64),
    Bool(bool),
    Var(String),
    Map(BTreeMap<String, SendExpr>),
}

impl SendExpr {
    pub fn validate(&self, depth: usize) -> Result<(), String> {
        if depth > MAX_NEST_DEPTH {
            return Err("outbound expression nesting exceeds MAX_NEST_DEPTH".into());
        }
        match self {
            Self::Atom(s) => {
                if !is_atom_ident(s) {
                    return Err(format!("invalid outbound atom {s:?}"));
                }
                Ok(())
            }
            Self::Text(s) => {
                if s.len() > MAX_STRING_BYTES {
                    return Err("outbound string exceeds MAX_STRING_BYTES".into());
                }
                Ok(())
            }
            Self::Uint(_) | Self::Bool(_) => Ok(()),
            Self::Int(n) => {
                if *n >= 0 {
                    return Err(
                        "signed SendExpr::Int must be negative; non-negative uses Uint".into(),
                    );
                }
                Ok(())
            }
            Self::Var(v) => {
                if !is_var_ident(v) {
                    return Err(format!("invalid outbound variable {v:?}"));
                }
                Ok(())
            }
            Self::Map(entries) => {
                if entries.len() > MAX_MAP_PATTERNS {
                    return Err("outbound map exceeds MAX_MAP_PATTERNS".into());
                }
                for (k, expr) in entries {
                    if k.is_empty() || k.len() > 64 {
                        return Err("outbound map key length out of bounds".into());
                    }
                    expr.validate(depth + 1)?;
                }
                Ok(())
            }
        }
    }

    pub fn eval(&self, bindings: &BTreeMap<String, Value>, depth: usize) -> Result<Value, String> {
        if depth > MAX_NEST_DEPTH {
            return Err("outbound expression nesting exceeds MAX_NEST_DEPTH".into());
        }
        match self {
            Self::Atom(s) | Self::Text(s) => Ok(Value::Text(s.clone())),
            Self::Uint(n) => Ok(Value::Integer((*n).into())),
            Self::Int(n) => Ok(Value::Integer((*n).into())),
            Self::Bool(b) => Ok(Value::Bool(*b)),
            Self::Var(name) => {
                let val = bindings
                    .get(name)
                    .ok_or_else(|| format!("missing structuring variable {name:?}"))?;
                check_structured_value(val, depth)?;
                Ok(val.clone())
            }
            Self::Map(entries) => {
                let mut out = Vec::with_capacity(entries.len());
                for (k, expr) in entries {
                    out.push((Value::Text(k.clone()), expr.eval(bindings, depth + 1)?));
                }
                let val = Value::Map(out);
                check_structured_value(&val, depth)?;
                Ok(val)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawErlangSendTemplate {
    segments: Vec<SendExpr>,
    #[serde(default)]
    payload: BTreeMap<String, SendExpr>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawErlangSendTemplate")]
pub struct ErlangSendTemplate {
    segments: Vec<SendExpr>,
    payload: BTreeMap<String, SendExpr>,
}

impl TryFrom<RawErlangSendTemplate> for ErlangSendTemplate {
    type Error = String;
    fn try_from(raw: RawErlangSendTemplate) -> Result<Self, Self::Error> {
        Self::new(raw.segments, raw.payload)
    }
}

impl ErlangSendTemplate {
    pub fn new(
        segments: Vec<SendExpr>,
        payload: BTreeMap<String, SendExpr>,
    ) -> Result<Self, String> {
        if segments.is_empty() || segments.len() > MAX_TUPLE_ITEMS {
            return Err("outbound send template requires 1..=MAX_TUPLE_ITEMS segments".into());
        }
        if payload.len() > MAX_MAP_PATTERNS {
            return Err("outbound send template payload exceeds MAX_MAP_PATTERNS".into());
        }
        for seg in &segments {
            if matches!(seg, SendExpr::Map(_)) {
                return Err("outbound map cannot appear in kind segment position".into());
            }
            seg.validate(1)?;
        }
        for (k, expr) in &payload {
            if k.is_empty() || k.len() > 64 {
                return Err("outbound payload key length out of bounds".into());
            }
            expr.validate(1)?;
        }
        Ok(Self { segments, payload })
    }

    pub fn segments(&self) -> &[SendExpr] {
        &self.segments
    }

    pub fn payload(&self) -> &BTreeMap<String, SendExpr> {
        &self.payload
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        if source.is_empty() || source.len() > MAX_ROUTING_SOURCE_BYTES {
            return Err("outbound template out of byte bounds".into());
        }
        let cleaned = strip_comments(source);
        let trimmed = strip_optional_single_dot(cleaned.trim())?;
        let tuple_src = match split_once_top_level(trimmed, "!")? {
            Some((lhs, rhs)) => {
                let chan = lhs.trim();
                if !is_atom_ident(chan) && !is_var_ident(chan) {
                    return Err(format!(
                        "outbound send target before `!` must be an atom or variable, found {chan:?}"
                    ));
                }
                rhs.trim()
            }
            None => trimmed,
        };
        if !(tuple_src.starts_with('{') && tuple_src.ends_with('}')) {
            return Err("expected `{seg1, seg2, #{k => V}}` in outbound send template".into());
        }
        let inner = tuple_src[1..tuple_src.len() - 1].trim();
        if inner.is_empty() {
            return Err("outbound tuple cannot be empty".into());
        }
        let raw_items = split_top_level(inner, &[','])?;
        let mut items = Vec::with_capacity(raw_items.len());
        for raw in raw_items {
            let item = raw.trim();
            if item.is_empty() {
                return Err("empty element in outbound tuple".into());
            }
            items.push(item);
        }
        if items.len() > MAX_TUPLE_ITEMS + 1 {
            return Err("outbound tuple exceeds maximum arity".into());
        }
        let mut payload = BTreeMap::new();
        let mut slice = items.as_slice();
        if let Some(last) = slice.last()
            && last.starts_with("#{")
        {
            payload = parse_send_map(last, 1)?;
            slice = &slice[..slice.len() - 1];
        }
        let mut segments = Vec::with_capacity(slice.len());
        for item in slice {
            if item.starts_with("#{") {
                return Err("outbound payload map must be the final tuple element".into());
            }
            segments.push(parse_send_expr(item, 1)?);
        }
        Self::new(segments, payload)
    }

    pub fn structure(
        &self,
        bindings: &BTreeMap<String, Value>,
    ) -> Result<(String, ProfileMap), String> {
        let mut seg_strings = Vec::with_capacity(self.segments.len());
        for seg in &self.segments {
            match seg.eval(bindings, 1)? {
                Value::Text(s) if !s.is_empty() && !s.contains(['.', '/']) => seg_strings.push(s),
                Value::Integer(n) => seg_strings.push(i128::from(n).to_string()),
                other => {
                    return Err(format!(
                        "invalid structured event segment {other:?} (must be non-empty segment atom/text)"
                    ));
                }
            }
        }
        let kind = seg_strings.join(".");
        validate("capability-name", &Value::Text(kind.clone()))?;

        let mut map = ProfileMap::new();
        let mut check_entries = Vec::with_capacity(self.payload.len());
        for (k, expr) in &self.payload {
            // `payload`/`args` sits at depth 1 inside `Event` / `Action`, so its
            // field values start at depth 2.
            let v = expr.eval(bindings, 2)?;
            check_entries.push((Value::Text(k.clone()), v.clone()));
            map.insert(k.clone(), v);
        }
        check_structured_value(&Value::Map(check_entries), 1)?;
        Ok((kind, map))
    }
}

fn parse_send_map(src: &str, depth: usize) -> Result<BTreeMap<String, SendExpr>, String> {
    if depth > MAX_NEST_DEPTH {
        return Err("outbound map nesting exceeds MAX_NEST_DEPTH".into());
    }
    let Some(body) = src.strip_prefix("#{").and_then(|s| s.strip_suffix('}')) else {
        return Err(format!("invalid outbound Erlang map {src:?}"));
    };
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let entries = split_top_level(trimmed, &[','])?;
    if entries.len() > MAX_MAP_PATTERNS {
        return Err("outbound map exceeds MAX_MAP_PATTERNS".into());
    }
    let mut out = BTreeMap::new();
    for entry in entries {
        let entry = entry.trim();
        if entry.is_empty() {
            return Err("empty entry in outbound Erlang map".into());
        }
        let Some((k_raw, v_raw)) = split_once_top_level(entry, "=>")? else {
            return Err(format!(
                "Erlang outbound map structuring must use `=>`, found {entry:?}"
            ));
        };
        let key = parse_key_name(k_raw.trim())?;
        let expr = parse_send_expr(v_raw.trim(), depth + 1)?;
        if out.insert(key.clone(), expr).is_some() {
            return Err(format!("duplicate key {key:?} in outbound map"));
        }
    }
    Ok(out)
}

fn parse_send_expr(src: &str, depth: usize) -> Result<SendExpr, String> {
    if depth > MAX_NEST_DEPTH {
        return Err("outbound expression nesting exceeds MAX_NEST_DEPTH".into());
    }
    let s = src.trim();
    if s == "true" {
        return Ok(SendExpr::Bool(true));
    }
    if s == "false" {
        return Ok(SendExpr::Bool(false));
    }
    if s.starts_with("#{") {
        return Ok(SendExpr::Map(parse_send_map(s, depth)?));
    }
    if s.starts_with('"') {
        return Ok(SendExpr::Text(parse_quoted_string(s)?));
    }
    if let Ok(u) = s.parse::<u64>() {
        return Ok(SendExpr::Uint(u));
    }
    if let Ok(i) = s.parse::<i64>() {
        return Ok(SendExpr::Int(i));
    }
    if is_var_ident(s) {
        return Ok(SendExpr::Var(s.to_owned()));
    }
    if is_atom_ident(s) {
        return Ok(SendExpr::Atom(s.to_owned()));
    }
    Err(format!("unrecognized Erlang structuring expression {s:?}"))
}

fn is_diff_preamble_line(line: &str) -> bool {
    line.starts_with("diff ")
        || line.starts_with("index ")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
}

/// Apply a git-style unified diff (`@@ -a,b +c,d @@`) deterministically.
pub fn apply_unified_diff(original: &str, diff_text: &str) -> Result<String, String> {
    if diff_text.is_empty() || diff_text.len() > MAX_ROUTING_SOURCE_BYTES {
        return Err("unified diff out of byte bounds".into());
    }
    let orig_lines: Vec<&str> = original.lines().collect();
    let diff_lines: Vec<&str> = diff_text.lines().collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(orig_lines.len() + 16);
    let mut orig_idx: usize = 0;
    let mut i: usize = 0;
    let mut saw_hunk = false;

    while i < diff_lines.len() {
        let line = diff_lines[i];
        if is_diff_preamble_line(line) {
            if saw_hunk {
                return Err(
                    "multi-file unified diff headers after first hunk are forbidden".into(),
                );
            }
            i += 1;
            continue;
        }
        if line.starts_with("\\ ") {
            i += 1;
            continue;
        }
        if line.is_empty() && !saw_hunk {
            i += 1;
            continue;
        }
        if !line.starts_with("@@ ") {
            return Err(format!("unexpected line in unified diff: {line:?}"));
        }
        saw_hunk = true;
        let (old_start, old_count, new_start, new_count) = parse_hunk_header(line)?;
        let hunk_idx = if old_count == 0 {
            if old_start > orig_lines.len() || old_start < orig_idx {
                return Err("overlapping or out-of-range pure-insertion unified diff hunk".into());
            }
            old_start
        } else {
            if old_start == 0 {
                return Err("1-based hunk start cannot be 0 when old_count > 0".into());
            }
            let idx = old_start - 1;
            if idx < orig_idx || idx + old_count > orig_lines.len() {
                return Err("overlapping or out-of-range unified diff hunk".into());
            }
            idx
        };
        while orig_idx < hunk_idx {
            out_lines.push(orig_lines[orig_idx].to_owned());
            orig_idx += 1;
        }
        let expected_new_start = if new_count == 0 {
            out_lines.len()
        } else {
            out_lines.len() + 1
        };
        if new_start != expected_new_start {
            return Err(format!(
                "unified diff new_start {new_start} != expected {expected_new_start}"
            ));
        }

        i += 1;
        let mut seen_old = 0usize;
        let mut seen_new = 0usize;
        while seen_old < old_count || seen_new < new_count {
            let Some(&hline) = diff_lines.get(i) else {
                return Err("truncated unified diff hunk".into());
            };
            if hline.starts_with("\\ ") {
                i += 1;
                continue;
            }
            if let Some(ctx) = hline.strip_prefix(' ') {
                if seen_old >= old_count || seen_new >= new_count {
                    return Err("context line exceeds declared hunk line counts".into());
                }
                if orig_lines.get(orig_idx) != Some(&ctx) {
                    return Err(format!("diff context mismatch at line {}", orig_idx + 1));
                }
                out_lines.push(ctx.to_owned());
                orig_idx += 1;
                seen_old += 1;
                seen_new += 1;
            } else if let Some(rem) = hline.strip_prefix('-') {
                if seen_old >= old_count {
                    return Err("removal line exceeds declared hunk old_count".into());
                }
                if orig_lines.get(orig_idx) != Some(&rem) {
                    return Err(format!("diff removal mismatch at line {}", orig_idx + 1));
                }
                orig_idx += 1;
                seen_old += 1;
            } else if let Some(add) = hline.strip_prefix('+') {
                if seen_new >= new_count {
                    return Err("addition line exceeds declared hunk new_count".into());
                }
                out_lines.push(add.to_owned());
                seen_new += 1;
            } else {
                return Err(format!("malformed diff hunk line {hline:?}"));
            }
            i += 1;
        }
        if seen_old != old_count || seen_new != new_count {
            return Err("unified diff hunk line counts did not match header".into());
        }
    }
    if !saw_hunk {
        return Err("unified diff contains no `@@` hunks".into());
    }
    while orig_idx < orig_lines.len() {
        out_lines.push(orig_lines[orig_idx].to_owned());
        orig_idx += 1;
    }
    let mut joined = out_lines.join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    Ok(joined)
}

fn parse_hunk_header(line: &str) -> Result<(usize, usize, usize, usize), String> {
    let (coords, _trailing) = line
        .strip_prefix("@@ ")
        .and_then(|s| s.split_once(" @@"))
        .ok_or_else(|| format!("invalid hunk header {line:?}"))?;
    let (old_spec, new_spec) = coords
        .split_once(' ')
        .ok_or_else(|| format!("invalid hunk range {coords:?}"))?;
    let (old_start, old_count) = parse_range_spec(old_spec, '-')?;
    let (new_start, new_count) = parse_range_spec(new_spec, '+')?;
    Ok((old_start, old_count, new_start, new_count))
}

fn parse_range_spec(spec: &str, prefix: char) -> Result<(usize, usize), String> {
    let body = spec
        .strip_prefix(prefix)
        .ok_or_else(|| format!("expected `{prefix}` in hunk spec {spec:?}"))?;
    if let Some((start, count)) = body.split_once(',') {
        Ok((
            start.parse().map_err(|_| "bad hunk start")?,
            count.parse().map_err(|_| "bad hunk count")?,
        ))
    } else {
        Ok((body.parse().map_err(|_| "bad hunk start")?, 1))
    }
}

/// Generate a compact, memory-bounded unified diff between two texts.
///
/// Common prefix and suffix lines are stripped in `O(n + m)` first, and 2D LCS
/// DP runs only when the differing middle window satisfies
/// `mid_n * mid_m <= 16_384` (falling back to a direct linear replacement hunk
/// on pathological high-line-count inputs so memory stays `O(n + m)`).
pub fn unified_diff(old_text: &str, new_text: &str) -> String {
    const MAX_LCS_CELLS: usize = 16_384;
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let n = old_lines.len();
    let m = new_lines.len();
    if n == 0 && m == 0 {
        return String::from("--- a/hub/routing\n+++ b/hub/routing\n@@ -0,0 +0,0 @@\n");
    }

    let mut prefix = 0usize;
    while prefix < n && prefix < m && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (n - prefix)
        && suffix < (m - prefix)
        && old_lines[n - 1 - suffix] == new_lines[m - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_old = &old_lines[prefix..n - suffix];
    let mid_new = &new_lines[prefix..m - suffix];
    if mid_old.is_empty() && mid_new.is_empty() {
        return format!(
            "--- a/hub/routing\n+++ b/hub/routing\n@@ -1,1 +1,1 @@\n {}\n",
            old_lines[0]
        );
    }

    let mut out = String::from("--- a/hub/routing\n+++ b/hub/routing\n");
    let old_count = mid_old.len();
    let new_count = mid_new.len();
    let old_start = if old_count == 0 { prefix } else { prefix + 1 };
    let new_start = if new_count == 0 { prefix } else { prefix + 1 };
    out.push_str(&format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
    ));

    if old_count.saturating_mul(new_count) > MAX_LCS_CELLS {
        for line in mid_old {
            out.push('-');
            out.push_str(line);
            out.push('\n');
        }
        for line in mid_new {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
        return out;
    }

    let mut dp = vec![vec![0usize; new_count + 1]; old_count + 1];
    for i in (0..old_count).rev() {
        for j in (0..new_count).rev() {
            dp[i][j] = if mid_old[i] == mid_new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old_count && j < new_count {
        if mid_old[i] == mid_new[j] {
            out.push(' ');
            out.push_str(mid_old[i]);
            out.push('\n');
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push('-');
            out.push_str(mid_old[i]);
            out.push('\n');
            i += 1;
        } else {
            out.push('+');
            out.push_str(mid_new[j]);
            out.push('\n');
            j += 1;
        }
    }
    while i < old_count {
        out.push('-');
        out.push_str(mid_old[i]);
        out.push('\n');
        i += 1;
    }
    while j < new_count {
        out.push('+');
        out.push_str(mid_new[j]);
        out.push('\n');
        j += 1;
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
