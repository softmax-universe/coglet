//! Metadata integrity only: not authorization, replay or historical byte access.
use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BaseEntry {
    original: String,
    pin: RuntimePin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalWitness {
    hub: EndpointId,
    device: EndpointId,
    target: String,
    actor: String,
    ticket: Option<String>,
    grant: Grant,
    delegation_generation: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Admission {
    intent: Intent,
    observation: Observation,
    witness: HistoricalWitness,
}
// These are historical assertions, never today's authority. Exact retained-body
// equality is required below; in particular no current observation rewrites them.
fn admitted(tx: &Transaction<'_>, target: &str, original: &str) -> Result<String> {
    let a: Admission = decode(original)?;
    let intent = a.intent;
    let w = Witness {
        hub: a.witness.hub,
        device: a.witness.device,
        target: a.witness.target,
        scope: Scope {
            actor: a.witness.actor,
            ticket: a.witness.ticket,
        },
        grant: a.witness.grant,
        delegation_generation: a.witness.delegation_generation,
    };
    // Canonical round-trip also rejects representation aliases/unknown nested
    // members rather than normalizing corrupt retained admissions.
    if intent.purpose != Purpose::Query
        || w.target != target
        || intent_body(&w, &intent, &a.observation)? != original
    {
        return Err(Error::Denied);
    }
    let retained: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_memory_intents WHERE target=?1 AND key=?2",
            params![target, intent.id],
            |r| r.get(0),
        )
        .optional()?;
    if retained.as_deref() != Some(original) {
        return Err(Error::Denied);
    }
    Ok(intent.id)
}

fn valid_pin(pin: &RuntimePin) -> bool {
    [&pin.configuration, &pin.snapshot, &pin.trace]
        .into_iter()
        .all(|h| valid("hub-hash", h))
}

fn complete(
    tx: &Transaction<'_>,
    target: &str,
    rows: &[(i64, String)],
    parent: Option<&RuntimePin>,
    used: &mut BTreeSet<String>,
) -> Result<RuntimePin> {
    if rows.len() != 4 {
        return Err(Error::Denied);
    }
    let mut original: Option<String> = None;
    let mut initial: Option<RuntimePin> = None;
    let mut final_pin = None;
    for (index, (seq, body)) in rows.iter().enumerate() {
        let (o, pin) = if let Some(parent) = parent {
            let e: EpochEntry = decode(body)?;
            if &e.parent != parent {
                return Err(Error::Denied);
            }
            (e.original, e.pin)
        } else {
            let e: BaseEntry = decode(body)?;
            (e.original, e.pin)
        };
        if *seq != index as i64 || !valid_pin(&pin) {
            return Err(Error::Denied);
        }
        if index == 0 {
            if !used.insert(admitted(tx, target, &o)?) {
                return Err(Error::Denied);
            }
            original = Some(o);
            initial = Some(pin.clone());
        } else if original.as_ref() != Some(&o)
            || initial
                .as_ref()
                .is_none_or(|p| p.configuration != pin.configuration)
            || (index < 3 && initial.as_ref() != Some(&pin))
        {
            return Err(Error::Denied);
        }
        final_pin = Some(pin);
    }
    final_pin.ok_or(Error::Denied)
}

/// Validate ALL started custody, not merely a requested prefix or last row.
/// At most four base rows + 4*MAX_EPOCHS continuation rows, with one extra row
/// fetched to detect overflow. Body byte sizes retain their existing limits;
/// this bounds row work, not SQLite physical storage or JSON allocation.
/// Caller holds the existing Immediate writer transaction. No private BLOB/WAL
/// is opened, no old deadline is renewed and no live-intent API is bypassed.
pub(super) fn completed_history(tx: &Transaction<'_>, target: &str) -> Result<(u64, RuntimePin)> {
    let base = {
        let mut q = tx.prepare("SELECT sequence,body FROM scoped_memory_runtime WHERE target=?1 ORDER BY sequence LIMIT 5")?;
        q.query_map([target], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    let mut used = BTreeSet::new();
    let mut final_pin = complete(tx, target, &base, None, &mut used)?;
    let mut q = tx.prepare("SELECT epoch,sequence,body FROM scoped_memory_epochs WHERE target=?1 ORDER BY epoch,sequence LIMIT ?2")?;
    let mut rows = q.query(params![target, (MAX_EPOCHS * 4 + 1) as i64])?;
    let mut count = 0_u64;
    let mut current = Vec::with_capacity(4);
    while let Some(row) = rows.next()? {
        let epoch: i64 = row.get(0)?;
        let sequence: i64 = row.get(1)?;
        if count >= MAX_EPOCHS * 4
            || epoch != (count / 4 + 1) as i64
            || sequence != (count % 4) as i64
        {
            return Err(Error::Denied);
        }
        current.push((sequence, row.get::<_, String>(2)?));
        count += 1;
        if current.len() == 4 {
            final_pin = complete(tx, target, &current, Some(&final_pin), &mut used)?;
            current.clear();
        }
    }
    if !current.is_empty() {
        return Err(Error::Denied);
    }
    Ok((count / 4, final_pin))
}
