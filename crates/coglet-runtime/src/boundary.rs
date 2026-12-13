use crate::{Result, Snapshot, validate};
use serde_json::Value;
use std::collections::BTreeSet;
#[cfg(test)]
#[path = "boundary_inbox_cache_tests.rs"]
mod inbox_cache_tests;
#[cfg(test)]
#[path = "boundary_work_clock_tests.rs"]
mod work_clock_tests;

/// Validated, canonical inbox rows. The inbox is append-only, so a validated
/// prefix is retained and only newly appended rows are parsed and validated.
/// Validation is per-row plus index/duplicate-id invariants carried in the
/// cache, so incremental validation accepts exactly what a full pass accepts.
#[derive(Clone, Debug)]
pub(crate) struct InboxCache {
    profile: crate::ContractProfile,
    rows: std::sync::Arc<Vec<Value>>,
    ids: BTreeSet<String>,
}
#[cfg(test)]
thread_local!(static PARSED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
/// Owned by immutable snapshots, never shared across unrelated guests.
#[derive(Debug, Default)]
pub(crate) struct InboxCaches(pub(crate) std::sync::Mutex<Vec<InboxCache>>);

fn inbox_rows_from(
    raw: &[u8],
    rows: &mut Vec<Value>,
    ids: &mut BTreeSet<String>,
    profile: crate::ContractProfile,
) -> Result<()> {
    if !raw.is_empty() && raw.last() != Some(&b'\n') {
        return Err("inbox missing LF".into());
    }
    for terminated in raw.split_inclusive(|b| *b == b'\n') {
        #[cfg(test)]
        PARSED_ROWS.with(|n| n.set(n.get() + 1));
        let line = &terminated[..terminated.len() - 1];
        let message: Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        profile.validate("inbox-message", &message)?;
        if serde_json::to_vec(&message).map_err(|e| e.to_string())? != line {
            return Err("noncanonical inbox JSONL".into());
        }
        if message["index"].as_u64() != Some(rows.len() as u64)
            || message["sender"] != message["event"]["source"]
        {
            return Err("inbox index/sender mismatch".into());
        }
        if !ids.insert(message["id"].as_str().unwrap().to_owned()) {
            return Err("duplicate inbox ID".into());
        }
        match message["event"]["kind"].as_str().unwrap() {
            crate::guest_read::REPLY => {
                crate::guest_read::validate_reply(&message["event"]["payload"])?
            }
            "llm.reply" => validate("llm-reply", &message["event"]["payload"])?,
            "runtime.action_rejected" => {
                validate("action-rejection", &message["event"]["payload"])?
            }
            "action.outcome" => {
                validate("action-outcome", &message["event"]["payload"])?;
                if message["event"]["correlation_id"]
                    != message["event"]["payload"]["correlation_id"]
                {
                    return Err("outcome correlation mismatch".into());
                }
            }
            _ => (),
        }
        rows.push(message);
    }
    Ok(())
}

/// Shared, incrementally validated inbox rows (hot path).
pub(crate) fn inbox_shared(
    files: &Snapshot,
    profile: crate::ContractProfile,
) -> Result<std::sync::Arc<Vec<Value>>> {
    let encoded = files
        .files()
        .get("/data/inbox.jsonl")
        .map(String::as_str)
        .unwrap_or("");
    let mut cache = files.3.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache.iter().find(|entry| entry.profile == profile) {
        return Ok(entry.rows.clone());
    }
    let raw = hex::decode(encoded).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    inbox_rows_from(&raw, &mut rows, &mut ids, profile)?;
    let result = std::sync::Arc::new(rows);
    cache.push(InboxCache {
        profile,
        rows: result.clone(),
        ids,
    });
    Ok(result)
}

/// Parse exact canonical JSONL, then validate the embedded event as well as its
/// container. Canonical reserialization also rejects duplicate JSON object keys.
#[cfg(test)]
pub fn inbox_with_profile(files: &Snapshot, profile: crate::ContractProfile) -> Result<Vec<Value>> {
    Ok(inbox_shared(files, profile)?.as_ref().clone())
}

/// Input is an already authenticated applied mutation, not an authorization API.
/// The hub link must authenticate the operation before passing it to this seam.
pub(crate) fn apply_with_profile(
    files: &Snapshot,
    change: &Value,
    coglet: &Value,
    profile: crate::ContractProfile,
) -> Result<Snapshot> {
    validate("boundary-change", change)?;
    if &change["target"] != coglet {
        return Err("boundary target mismatch".into());
    }
    let path = change["path"].as_str().unwrap();
    let before = files
        .files()
        .get(path)
        .map(|s| Value::String(s.clone()))
        .unwrap_or(Value::Null);
    if before != change["before"] {
        return Err("boundary before bytes mismatch".into());
    }
    let method = change["method"].as_str().unwrap();
    match method {
        "runtime.work_clock" if path == coglet_types::work_clock::PROJECTION_PATH => {
            use coglet_types::work_clock::RequestClocks;
            if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime Work clock actor/ticket mismatch".into());
            }
            let old = before
                .as_str()
                .map(|s| {
                    RequestClocks::decode(&crate::filesystem::decode_hex(s)?)
                        .ok_or_else(|| "invalid previous Work projection".to_owned())
                })
                .transpose()?
                .unwrap_or_default();
            let encoded = change["after"]
                .as_str()
                .ok_or("Work projection cannot be removed")?;
            if encoded.len() > coglet_types::work_clock::MAX_PROJECTION_BYTES * 2 {
                return Err("Work projection exceeds byte budget".into());
            }
            let next = RequestClocks::decode(&crate::filesystem::decode_hex(encoded)?)
                .ok_or("invalid Work projection")?;
            if !next.extends(
                &old,
                change["audit_id"].as_str().unwrap(),
                coglet.as_str().unwrap(),
            ) {
                return Err("Work projection must append one immutable request".into());
            }
        }
        "runtime.heard" if path == crate::heard::PATH => {
            if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime heard actor/ticket mismatch".into());
            }
            crate::heard::transition(
                before.as_str(),
                change["after"]
                    .as_str()
                    .ok_or("heard history cannot be removed")?,
            )?;
        }
        "hub.inbox" | "runtime.receipt" | crate::guest_read::REPLY
            if path == "/data/inbox.jsonl" =>
        {
            if method == "hub.inbox" {
                if !change["actor"].as_str().unwrap().starts_with("hub:") {
                    return Err("inbox requires authenticated hub actor".into());
                }
            } else if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime receipt actor/ticket mismatch".into());
            }
            let old = before.as_str().unwrap_or("");
            let new = change["after"].as_str().ok_or("inbox cannot be removed")?;
            if !new.starts_with(old) || new.len() <= old.len() {
                return Err("inbox is append-only".into());
            }
        }
        "manage.write" | "debug.write"
            if (method == "manage.write"
                || crate::hash_upgrade::historical()
                || crate::hash_upgrade::recovering_manage())
                && path.starts_with("/data/")
                && !crate::filesystem::reserved_collision(path) =>
        {
            if !change["actor"].as_str().unwrap().starts_with("hub:") {
                return Err("manage.write requires authenticated hub actor".into());
            }
        }
        _ => return Err("unsupported or forbidden boundary mutation".into()),
    }
    let mut next = files.files().clone();
    if let Some(after) = change["after"].as_str() {
        next.insert(path.into(), after.into());
    } else {
        next.remove(path);
    }
    let mut next = Snapshot::new(next)?;
    if path != "/data/inbox.jsonl" {
        next.3 = files.3.clone();
    }
    if matches!(
        method,
        "hub.inbox" | "runtime.receipt" | crate::guest_read::REPLY
    ) {
        let previous = inbox_shared(files, profile)?;
        let old_count = previous.len();
        // Prefix equality was checked above at the mutation boundary. No global
        // lookup or repeated prefix scan is needed by subsequent readers.
        let mut entry = files
            .3
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|entry| entry.profile == profile)
            .unwrap()
            .clone();
        let suffix = &change["after"].as_str().unwrap()[before.as_str().unwrap_or("").len()..];
        let raw = hex::decode(suffix).map_err(|e| e.to_string())?;
        inbox_rows_from(
            &raw,
            std::sync::Arc::make_mut(&mut entry.rows),
            &mut entry.ids,
            profile,
        )?;
        let messages = entry.rows.clone();
        next.3
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        if messages.len() != old_count + 1 {
            return Err("one inbox append required per boundary".into());
        }
        let kind = messages.last().unwrap()["event"]["kind"].as_str();
        if (kind == Some(crate::guest_read::REPLY)) != (method == crate::guest_read::REPLY) {
            return Err("guest read reply requires its dedicated runtime boundary".into());
        }
        let terminal = matches!(
            messages.last().unwrap()["event"]["kind"].as_str(),
            Some("action.outcome" | "runtime.action_rejected")
        );
        if terminal != (method == "runtime.receipt") {
            return Err("terminal messages require runtime.receipt exclusively".into());
        }
    }
    Ok(next)
}
