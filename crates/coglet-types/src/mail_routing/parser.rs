use super::{
    ErlangMailTable, GuardType, HeadPattern, MAX_CLAUSES, MAX_MAP_PATTERNS, MAX_NEST_DEPTH,
    MAX_ROUTING_SOURCE_BYTES, MAX_STRING_BYTES, MAX_TUPLE_ITEMS, MailClause, RouteTarget, TermPat,
};
use std::collections::BTreeMap;

pub(super) fn parse_mail_table(source: &str) -> Result<ErlangMailTable, String> {
    if source.is_empty() || source.len() > MAX_ROUTING_SOURCE_BYTES {
        return Err("routing source out of byte bounds".into());
    }
    let cleaned = strip_comments(source);
    let outer = strip_optional_single_dot(cleaned.trim())?;
    let body = strip_receive_wrapper(outer)?;
    let raw_clauses = split_top_level(body, &[';', '\n'])?;
    let mut clauses = Vec::new();
    for raw in raw_clauses {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let clause_src = strip_optional_single_dot(trimmed)?;
        if clause_src.is_empty() {
            return Err("empty routing clause".into());
        }
        clauses.push(parse_clause(clause_src)?);
        if clauses.len() > MAX_CLAUSES {
            return Err("mail routing table exceeds clause limit".into());
        }
    }
    ErlangMailTable::new(clauses)
}

pub(super) fn strip_optional_single_dot(s: &str) -> Result<&str, String> {
    if let Some(rest) = s.strip_suffix('.') {
        let rest = rest.trim_end();
        if rest.ends_with('.') {
            return Err("unexpected repeated trailing '.'".into());
        }
        Ok(rest)
    } else {
        Ok(s)
    }
}

pub(super) fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let mut in_str = false;
        let mut esc = false;
        let mut cut = line.len();
        for (idx, ch) in line.char_indices() {
            if in_str {
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
            } else if ch == '"' {
                in_str = true;
            } else if ch == '%' || (ch == '#' && !line[idx..].starts_with("#{")) {
                cut = idx;
                break;
            }
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

fn strip_receive_wrapper(src: &str) -> Result<&str, String> {
    if let Some(after_recv) = src.strip_prefix("receive")
        && after_recv
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '{')
    {
        let inner = after_recv.trim();
        let Some(before_end) = inner.strip_suffix("end") else {
            return Err("expected closing `end` for Erlang `receive` block".into());
        };
        if before_end
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err("invalid token immediately preceding `end`".into());
        }
        Ok(before_end.trim())
    } else {
        Ok(src)
    }
}

fn parse_clause(src: &str) -> Result<MailClause, String> {
    let Some((lhs, rhs)) = split_once_top_level(src, "->")? else {
        return Err(format!("expected `->` in routing clause: {src:?}"));
    };
    let lhs = lhs.trim();
    let rhs = rhs.trim();
    if lhs.is_empty() || rhs.is_empty() {
        return Err("routing clause requires non-empty pattern and target".into());
    }
    let pattern = parse_head_pattern(lhs)?;
    let target = parse_route_target(rhs)?;
    let clause = MailClause { pattern, target };
    clause.validate()?;
    Ok(clause)
}

fn parse_head_pattern(src: &str) -> Result<HeadPattern, String> {
    if src == "_" || src == "*" {
        return Ok(HeadPattern::Any { bind: None });
    }
    if is_var_ident(src) {
        return Ok(HeadPattern::Any {
            bind: Some(src.to_owned()),
        });
    }
    if !(src.starts_with('{') && src.ends_with('}')) {
        return Err(format!(
            "expected Erlang tuple pattern `{{...}}` or variable, found {src:?}"
        ));
    }
    let inner = src[1..src.len() - 1].trim();
    if inner.is_empty() {
        return Err("empty tuple pattern `{}` is not permitted".into());
    }
    let raw_items = split_top_level(inner, &[','])?;
    let mut items = Vec::with_capacity(raw_items.len());
    for raw in raw_items {
        let item = raw.trim();
        if item.is_empty() {
            return Err("empty element in tuple pattern".into());
        }
        items.push(item);
    }
    if items.len() > MAX_TUPLE_ITEMS + 2 {
        return Err("tuple pattern exceeds maximum arity".into());
    }

    let mut payload = BTreeMap::new();
    let mut slice = items.as_slice();
    if let Some(last) = slice.last()
        && last.starts_with("#{")
    {
        payload = parse_map_pat(last, 1)?;
        slice = &slice[..slice.len() - 1];
    }

    let mut tail_wildcard = false;
    if let Some(&"*") = slice.last() {
        tail_wildcard = true;
        slice = &slice[..slice.len() - 1];
    }

    let mut segments = Vec::with_capacity(slice.len());
    for item in slice {
        if *item == "*" {
            return Err("`*` wildcard may only appear as the last path segment".into());
        }
        if item.starts_with("#{") {
            return Err("`#{...}` payload map pattern must be the final tuple element".into());
        }
        segments.push(parse_term_pat(item, 1)?);
    }
    let head = HeadPattern::Tuple {
        segments,
        tail_wildcard,
        payload,
    };
    head.validate()?;
    Ok(head)
}

fn parse_map_pat(src: &str, depth: usize) -> Result<BTreeMap<String, TermPat>, String> {
    if depth > MAX_NEST_DEPTH {
        return Err("map pattern nesting exceeds MAX_NEST_DEPTH".into());
    }
    let Some(body) = src.strip_prefix("#{").and_then(|s| s.strip_suffix('}')) else {
        return Err(format!("invalid Erlang map pattern {src:?}"));
    };
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let entries = split_top_level(trimmed, &[','])?;
    if entries.len() > MAX_MAP_PATTERNS {
        return Err("map pattern exceeds MAX_MAP_PATTERNS".into());
    }
    let mut out = BTreeMap::new();
    for entry in entries {
        let entry = entry.trim();
        if entry.is_empty() {
            return Err("empty entry in Erlang map pattern".into());
        }
        let Some((k_raw, v_raw)) = split_once_top_level(entry, ":=")? else {
            return Err(format!(
                "Erlang inbound map pattern must use `:=` destructuring bind, found {entry:?}"
            ));
        };
        let key = parse_key_name(k_raw.trim())?;
        let pat = parse_term_pat(v_raw.trim(), depth + 1)?;
        if out.insert(key.clone(), pat).is_some() {
            return Err(format!("duplicate key {key:?} in map pattern"));
        }
    }
    Ok(out)
}

fn parse_term_pat(src: &str, depth: usize) -> Result<TermPat, String> {
    if depth > MAX_NEST_DEPTH {
        return Err("pattern nesting exceeds MAX_NEST_DEPTH".into());
    }
    let s = src.trim();
    if s == "_" {
        return Ok(TermPat::Ignore {});
    }
    if s == "true" {
        return Ok(TermPat::Bool { value: true });
    }
    if s == "false" {
        return Ok(TermPat::Bool { value: false });
    }
    if s.starts_with("#{") {
        return Ok(TermPat::Map {
            entries: parse_map_pat(s, depth)?,
        });
    }
    if s.starts_with('"') {
        return Ok(TermPat::Text {
            value: parse_quoted_string(s)?,
        });
    }
    if let Ok(u) = s.parse::<u64>() {
        return Ok(TermPat::Uint { value: u });
    }
    if let Ok(i) = s.parse::<i64>() {
        return Ok(TermPat::Int { value: i });
    }
    if let Some((var_part, guard_part)) = s.split_once(':') {
        let name = var_part.trim();
        if !is_var_ident(name) {
            return Err(format!("invalid variable name {name:?} before type guard"));
        }
        let guard = GuardType::parse(guard_part)?;
        return Ok(TermPat::Var {
            name: name.to_owned(),
            guard,
        });
    }
    if is_var_ident(s) {
        return Ok(TermPat::Var {
            name: s.to_owned(),
            guard: GuardType::Any,
        });
    }
    if is_atom_ident(s) {
        return Ok(TermPat::Atom {
            value: s.to_owned(),
        });
    }
    Err(format!("unrecognized Erlang pattern term {s:?}"))
}

fn parse_route_target(src: &str) -> Result<RouteTarget, String> {
    let target_expr = match split_once_top_level(src, "!")? {
        Some((lhs, rhs)) => {
            let msg_rhs = rhs.trim();
            if msg_rhs != "_" && !is_var_ident(msg_rhs) {
                return Err(format!(
                    "Erlang forward target `Target ! Msg` requires variable or `_` on RHS, found {msg_rhs:?}"
                ));
            }
            lhs.trim()
        }
        None => src.trim(),
    };
    if target_expr == "self" || target_expr == "supervisor" {
        return Ok(RouteTarget::SelfSupervisor);
    }
    if let Some(inner) = target_expr
        .strip_prefix("worker(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let inner = inner.trim();
        let id = if inner.starts_with('"') {
            parse_quoted_string(inner)?
        } else if is_atom_ident(inner) {
            inner.to_owned()
        } else {
            return Err(format!("invalid worker target argument {inner:?}"));
        };
        if id.trim().is_empty() || id.len() > 128 {
            return Err(format!("worker target id out of bounds: {id:?}"));
        }
        return Ok(RouteTarget::Worker(id));
    }
    Err(format!(
        "expected `self` or `worker(\"...\")` after `->`, found {src:?}"
    ))
}

pub(super) fn parse_key_name(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        let s = parse_quoted_string(raw)?;
        if s.is_empty() || s.len() > 64 {
            return Err("map key length out of bounds".into());
        }
        Ok(s)
    } else if is_atom_ident(raw) {
        Ok(raw.to_owned())
    } else {
        Err(format!("invalid Erlang map key {raw:?}"))
    }
}

pub fn is_atom_ident(s: &str) -> bool {
    if matches!(s, "true" | "false") {
        return false;
    }
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && s.len() <= 64
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_var_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_uppercase())
        && s.len() <= 64
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn parse_quoted_string(src: &str) -> Result<String, String> {
    if src.len() < 2 || !src.starts_with('"') || !src.ends_with('"') {
        return Err(format!("unterminated quoted string {src:?}"));
    }
    let decoded =
        serde_json::from_str::<String>(src).map_err(|e| format!("invalid string literal: {e}"))?;
    if decoded.len() > MAX_STRING_BYTES {
        return Err("string literal exceeds MAX_STRING_BYTES".into());
    }
    Ok(decoded)
}

fn matching_open(close: char) -> char {
    match close {
        '}' => '{',
        ')' => '(',
        ']' => '[',
        _ => unreachable!(),
    }
}

pub(super) fn split_top_level<'a>(src: &'a str, seps: &[char]) -> Result<Vec<&'a str>, String> {
    let mut parts = Vec::new();
    let mut stack = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    let mut start = 0;

    for (idx, ch) in src.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' | '(' | '[' => stack.push(ch),
            '}' | ')' | ']' => {
                if stack.pop() != Some(matching_open(ch)) {
                    return Err("mismatched or unbalanced closing delimiter".into());
                }
            }
            c if stack.is_empty() && seps.contains(&c) => {
                parts.push(&src[start..idx]);
                start = idx + c.len_utf8();
            }
            _ => {}
        }
    }
    if in_str || !stack.is_empty() {
        return Err("unbalanced quotes or delimiters in Erlang expression".into());
    }
    parts.push(&src[start..]);
    Ok(parts)
}

pub(super) fn split_once_top_level<'a>(
    src: &'a str,
    op: &str,
) -> Result<Option<(&'a str, &'a str)>, String> {
    let bytes = src.as_bytes();
    let op_b = op.as_bytes();
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    let mut found = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'(' | b'[' => stack.push(char::from(b)),
            b'}' | b')' | b']' => {
                if stack.pop() != Some(matching_open(char::from(b))) {
                    return Err("mismatched or unbalanced closing delimiter".into());
                }
            }
            _ if found.is_none()
                && stack.is_empty()
                && i + op_b.len() <= bytes.len()
                && &bytes[i..i + op_b.len()] == op_b =>
            {
                found = Some((&src[..i], &src[i + op_b.len()..]));
                i += op_b.len();
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    if in_str || !stack.is_empty() {
        return Err("unbalanced quotes or delimiters in Erlang expression".into());
    }
    Ok(found)
}
