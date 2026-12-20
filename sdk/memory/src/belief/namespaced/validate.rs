//! Closed field bounds and per-claim shape validation.

use super::model::{Check, Claim, Reject};
use std::collections::BTreeSet;

pub const MAX_CLAIMS: usize = 256;
pub const MAX_NAMESPACES: usize = 16;
pub const MAX_EDGES: usize = 512;
pub const MAX_EDGES_PER_CLAIM: usize = 8;
pub const MAX_ONE_OF: usize = 8;
/// Bounds replay cost: each append re-verifies every active cash-out claim.
pub const MAX_CASH_OUTS: usize = 32;
pub const MAX_LEDGER_BYTES: usize = 128 * 1024;
pub const MAX_REPLY_IDS: usize = 8;
pub(super) const MAX_ID: usize = 64;
pub(super) const MAX_NAME: usize = 128;
pub(super) const MAX_VALUE: usize = 256;

pub(super) fn bounded(s: &str, max: usize, allow_empty: bool) -> bool {
    (allow_empty || !s.is_empty()) && s.len() <= max && !s.chars().any(|c| c.is_control())
}
pub(super) fn bad(field: &str) -> Reject {
    Reject::InvalidField {
        field: field.into(),
    }
}

/// Shape checks that need no ledger state.
pub(super) fn validate_shape(c: &Claim) -> Result<(), Reject> {
    for (name, s, max, empty) in [
        ("id", &c.id, MAX_ID, false),
        ("namespace", &c.namespace, MAX_ID, false),
        ("entity", &c.entity, MAX_NAME, false),
        ("entity_id", &c.entity_id, MAX_ID, true),
        ("attribute", &c.attribute, MAX_NAME, false),
        ("value", &c.value, MAX_VALUE, true),
        ("source", &c.source, MAX_NAME, false),
    ] {
        if !bounded(s, max, empty) {
            return Err(bad(name));
        }
    }
    if c.supersedes.len() + c.conflicts_with.len() > MAX_EDGES_PER_CLAIM {
        return Err(Reject::TooManyEdges);
    }
    for (field, ids) in [
        ("supersedes", &c.supersedes),
        ("conflicts_with", &c.conflicts_with),
    ] {
        let unique: BTreeSet<&String> = ids.iter().collect();
        if unique.len() != ids.len() || ids.iter().any(|i| !bounded(i, MAX_ID, false)) {
            return Err(bad(field));
        }
    }
    if let Some(co) = &c.cash_out {
        for (field, v) in [
            ("cash_out.entity", &co.entity),
            ("cash_out.entity_id", &co.entity_id),
            ("cash_out.attribute", &co.attribute),
        ] {
            if let Some(s) = v
                && !bounded(s, MAX_NAME, field == "cash_out.entity_id")
            {
                return Err(bad(field));
            }
        }
        let ok = match &co.check {
            Check::Present => true,
            Check::Equals { value } | Check::NotEquals { value } => bounded(value, MAX_VALUE, true),
            Check::OneOf { values } => {
                !values.is_empty()
                    && values.len() <= MAX_ONE_OF
                    && values.iter().all(|v| bounded(v, MAX_VALUE, true))
            }
            Check::IntRange { min, max } => min <= max,
        };
        if !ok {
            return Err(bad("cash_out.check"));
        }
    }
    Ok(())
}
