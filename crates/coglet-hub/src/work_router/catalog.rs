//! Trusted-local, immutable per-link catalog selection. Schemas grant nothing.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkCatalogBinding {
    pub pin: String,
    pub kinds: Vec<String>,
    pub body: String,
    pub target: String,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_catalog_bindings(
        link TEXT PRIMARY KEY NOT NULL, binding TEXT NOT NULL, raw BLOB NOT NULL,
        registrar TEXT NOT NULL, consumer TEXT NOT NULL) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS work_catalog_insert BEFORE INSERT ON work_catalog_bindings
        WHEN EXISTS(SELECT 1 FROM work_catalog_bindings WHERE link=NEW.link)
        BEGIN SELECT RAISE(ABORT,'catalog binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_catalog_update BEFORE UPDATE ON work_catalog_bindings
        BEGIN SELECT RAISE(ABORT,'catalog binding is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_catalog_delete BEFORE DELETE ON work_catalog_bindings
        BEGIN SELECT RAISE(ABORT,'catalog binding is immutable'); END;",
    )?;
    Ok(())
}
fn valid_binding(b: &WorkCatalogBinding) -> bool {
    b.pin.len() == 64
        && b.pin
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && !b.body.is_empty()
        && b.body.len() <= 128
        && !b.target.is_empty()
        && b.target.len() <= 128
        && !b.kinds.is_empty()
        && b.kinds.len() <= 64
        && b.kinds.iter().collect::<BTreeSet<_>>().len() == b.kinds.len()
        && b.kinds.iter().all(|k| {
            k.len() <= 128
                && k.contains('.')
                && k.split('.').all(|s| {
                    !s.is_empty()
                        && s.as_bytes()[0].is_ascii_lowercase()
                        && s.bytes().all(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-'
                        })
                })
        })
}
// Expand every ref, including unreachable rules: cycles and exponential DAGs
// cannot enter the evaluator. Structural and expanded work are both bounded.
fn bounded(
    v: &Value,
    rules: &serde_json::Map<String, Value>,
    stack: &mut Vec<String>,
    depth: usize,
    count: &mut usize,
) -> Result<()> {
    *count += 1;
    if depth > 64 || *count > 8192 {
        return Err(Error::Invalid);
    }
    match v {
        Value::Object(m) => {
            if m.get("op").and_then(Value::as_str) == Some("ref") {
                let n = m
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or(Error::Invalid)?;
                if stack.iter().any(|s| s == n) {
                    return Err(Error::Invalid);
                }
                stack.push(n.to_owned());
                bounded(
                    rules.get(n).ok_or(Error::Invalid)?,
                    rules,
                    stack,
                    depth + 1,
                    count,
                )?;
                stack.pop();
            }
            for x in m.values() {
                bounded(x, rules, stack, depth + 1, count)?;
            }
        }
        Value::Array(a) => {
            for x in a {
                bounded(x, rules, stack, depth + 1, count)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn artifact(raw: &[u8], b: &WorkCatalogBinding) -> Result<String> {
    if raw.len() > 65536 || !valid_binding(b) || hex::encode(Sha256::digest(raw)) != b.pin {
        return Err(Error::Invalid);
    }
    let v: Value = serde_json::from_slice(raw)?;
    let legacy: Value = serde_json::from_slice(include_bytes!(
        "../../../../spec/catalogs/intent.catalog.v1.json"
    ))?;

    for key in ["version", "namespace", "entries", "operations", "schemas"] {
        if v.get(key) != legacy.get(key) {
            return Err(Error::Invalid);
        }
    }
    let rules = v
        .get("rules")
        .and_then(Value::as_object)
        .ok_or(Error::Invalid)?;
    if rules.len() > 256 || !rules.contains_key("intent-request") {
        return Err(Error::Invalid);
    }
    for (name, rule) in legacy["rules"].as_object().ok_or(Error::Invalid)? {
        if name != "intent-request" && rules.get(name) != Some(rule) {
            return Err(Error::Invalid);
        }
    }
    for (name, rule) in rules {
        bounded(rule, rules, &mut vec![name.clone()], 0, &mut 0)?;
    }
    // The runtime loader traverses references too: fence expansion BEFORE it
    // runs, including unused rules in otherwise valid pinned artifacts.
    coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes(raw, &b.pin)
        .map_err(|_| Error::Invalid)?;
    Ok(serde_json::to_string(rules)?)
}
#[derive(Deserialize)]
struct Saved {
    binding: WorkCatalogBinding,
    raw: Vec<u8>,
    registrar: WitnessPin,
    consumer: WitnessPin,
}
fn saved(db: &Connection, link: &str) -> Result<Option<Saved>> {
    let row: Option<(String, Vec<u8>, String, String)> = db
        .query_row(
            "SELECT binding,raw,registrar,consumer FROM work_catalog_bindings WHERE link=?1",
            [link],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    row.map(|(b, raw, r, c)| {
        Ok(Saved {
            binding: serde_json::from_str(&b)?,
            raw,
            registrar: serde_json::from_str(&r)?,
            consumer: serde_json::from_str(&c)?,
        })
    })
    .transpose()
}
pub(super) fn contains(db: &Connection, link: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_catalog_bindings WHERE link=?1)",
        [link],
        |r| r.get(0),
    )?)
}
pub(super) fn validate_opt(
    db: &Connection,
    link: &str,
    operation: &str,
    payload: &Value,
) -> Result<bool> {
    let Some(s) = saved(db, link)? else {
        return Ok(false);
    };
    let rules = artifact(&s.raw, &s.binding)?;
    if matches!(operation, "intent.request" | "intent.assign") {
        validate_tuple(payload)?;
        let object = payload.as_object().ok_or(Error::Invalid)?;
        if object.len() != 12
            || !["kind", "body", "target", "payload", "catalog"]
                .iter()
                .all(|k| object.contains_key(*k))
            || !s
                .binding
                .kinds
                .iter()
                .any(|k| payload["kind"].as_str() == Some(k))
            || payload["catalog"].as_str() != Some(&s.binding.pin)
            || payload["body"].as_str() != Some(&s.binding.body)
            || payload["target"].as_str() != Some(&s.binding.target)
        {
            return Err(Error::Invalid);
        }
        let raw = encode(payload).map_err(|_| Error::Invalid)?;
        if raw.len() > 8192 {
            return Err(Error::Invalid);
        }
        let value = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
        coglet_types_current::validate_with_schema(&rules, "intent-request", &value)
            .map_err(|_| Error::Invalid)?;
    } else {
        intent_contract::validate_payload(operation, payload)?;
    }
    Ok(true)
}
pub(super) fn validate_tuple(payload: &Value) -> Result<()> {
    intent_contract::validate_payload("intent.cancel", &tuple(payload)?)
}
fn authorize(tx: &Transaction<'_>, pin: &WitnessPin, now: Option<u64>) -> Result<u64> {
    let w = pin.witness()?;
    Ok(Authority::authorize_runtime_window_in(
        tx,
        w.hub,
        w.device,
        &w.target,
        &w.scope,
        &w.grant,
        w.delegation_generation,
        now,
    )?
    .expires_at())
}
pub(super) fn check_authority(
    tx: &Transaction<'_>,
    link: &WorkLink,
    now: Option<u64>,
) -> Result<u64> {
    let id = link.id()?;
    let pin = &link.witness;
    if let Some(s) = saved(tx, &id)? {
        if load_link(tx, &id)? != *link {
            return Err(Error::Denied);
        }
        if link.witness != *pin
            || s.consumer != *pin
            || s.consumer.method != "hub.inbox"
            || s.registrar == s.consumer
            || link.private.is_some()
            || s.registrar.method != "manage.write"
            || s.registrar.target != pin.target
            || s.registrar.hub != pin.hub
            || s.registrar.device != pin.device
        {
            return Err(Error::Denied);
        }
        artifact(&s.raw, &s.binding)?;
        return Ok(authorize(tx, &s.registrar, now)?.min(authorize(tx, &s.consumer, now)?));
    }
    Ok(u64::MAX)
}
impl Store {
    /// Trusted-local opt-in, never a grant or a guest/peer-selected schema.
    pub fn work_catalog_register(
        &mut self,
        link: &WorkLink,
        registrar: &Witness,
        consumer: &Witness,
        raw: &[u8],
        binding: &WorkCatalogBinding,
        now: &WorkClock,
    ) -> Result<()> {
        artifact(raw, binding)?;
        let r = WitnessPin::of(registrar);
        let c = WitnessPin::of(consumer);
        if link.private.is_some()
            || r.method != "manage.write"
            || r.target != link.witness.target
            || r.hub != link.witness.hub
            || r.device != link.witness.device
            || c != link.witness
            || c.method != "hub.inbox"
            || r == c
        {
            return Err(Error::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = link.id()?;
        if load_link(&tx, &id)? != *link {
            return Err(Error::Denied);
        }
        check_witness(&tx, &link.witness, Some(consumer), now.unix_s)?;
        let clock = Some(crate::memory_boundary::clock(&tx, now.unix_s)?);
        authorize(&tx, &r, clock)?;
        if let Some(old) = saved(&tx, &id)? {
            if old.binding != *binding || old.raw != raw || old.registrar != r || old.consumer != c
            {
                return Err(Error::Denied);
            }
            tx.commit()?;
            return Ok(());
        }
        let forbidden: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM work_browser_bindings WHERE link=?1) OR EXISTS(SELECT 1 FROM work_router_items WHERE link=?1)", [&id], |r| r.get(0))?;
        if forbidden {
            return Err(Error::Denied);
        }
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM work_catalog_bindings", [], |r| {
            r.get(0)
        })?;
        if count >= MAX_ITEMS {
            return Err(Error::Full);
        }
        if tx.execute("INSERT INTO work_catalog_bindings(link,binding,raw,registrar,consumer) VALUES(?1,?2,?3,?4,?5)",
            params![id,serde_json::to_string(binding)?,raw,serde_json::to_string(&r)?,serde_json::to_string(&c)?])? != 1 { return Err(Error::Unavailable); }
        audit(
            &tx,
            json!({"method":"work_catalog.register","link":id,"pin":binding.pin,"outcome":"bound"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Raw selected artifact for exactly one active runtime link; legacy is None.
    pub fn work_catalog_for(&self, role: WorkRole, coglet: &str) -> Result<Option<Vec<u8>>> {
        let mut q = self
            .db
            .prepare("SELECT link,body FROM work_router_links WHERE role=?1 AND active=1")?;
        let rows = q
            .query_map([role.as_str()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut selected = None;
        for (id, body) in rows {
            let link: WorkLink = serde_json::from_str(&body)?;
            if link.witness.target == coglet {
                if selected.is_some() {
                    return Err(Error::Denied);
                }
                selected = Some(id);
            }
        }
        let Some(id) = selected else {
            return Ok(None);
        };
        let Some(s) = saved(&self.db, &id)? else {
            return Ok(None);
        };
        artifact(&s.raw, &s.binding)?;
        Ok(Some(s.raw))
    }
}
