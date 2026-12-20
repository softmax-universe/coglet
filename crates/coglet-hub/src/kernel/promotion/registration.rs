//! Current manage.patch eligibility under the caller's Store writer.
use crate::{Error, Registration, Result};
use coglet_proto::{authority::Authority, wire};
use rusqlite::{OptionalExtension, Transaction, params};

// Allow JSON escaping overhead for the registration and signed delegation.
const MAX_REGISTRY_JSON: i64 = 6 * wire::MAX_FRAME as i64;

pub(super) fn load(tx: &Transaction<'_>, target: &str) -> Result<Registration> {
    let config: String = tx
        .query_row(
            "SELECT config FROM registry WHERE target=?1 AND length(CAST(config AS BLOB))<=?2",
            params![target, MAX_REGISTRY_JSON],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let registration: Registration = serde_json::from_str(&config)?;
    if registration.coglet != target {
        return Err(Error::Denied);
    }
    Ok(registration)
}

/// Check the current peer, exact grant and signed delegation in one snapshot.
/// Canonical decimal equality pins SQL generations without narrowing uint64.
pub(super) fn check(
    tx: &Transaction<'_>,
    hub: iroh::EndpointId,
    registration: &Registration,
    now: u64,
) -> Result<()> {
    let device = registration.device.parse().map_err(|_| Error::Denied)?;
    check_grant(tx, registration, "manage.patch", now)?;
    let generation = registration.delegation["statement"]["generation"]
        .as_u64()
        .ok_or(Error::Denied)?;
    // Bound the signed text before the proto verifier loads it.
    tx.query_row(
        "SELECT 1 FROM proto_delegations WHERE hub=?1 AND coglet=?2
         AND purpose='delegation' AND device=?3 AND active=1 AND generation=?4
         AND length(CAST(signed AS BLOB))<=?5",
        params![
            hub.to_string(),
            registration.coglet,
            registration.device,
            generation.to_string(),
            MAX_REGISTRY_JSON
        ],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)?;
    Authority::authorize_publication_in(
        tx,
        hub,
        device,
        &registration.coglet,
        &registration.delegation,
        || Some(now),
    )?;
    Ok(())
}

/// The publication check has already authenticated this exact delegation in
/// this writer snapshot. Receipt lookup requires its own method on both grants.
pub(super) fn check_receipt(
    tx: &Transaction<'_>,
    registration: &Registration,
    now: u64,
) -> Result<()> {
    check_grant(tx, registration, "hub.receipt", now)?;
    if !registration.delegation["statement"]["methods"]
        .as_array()
        .is_some_and(|methods| methods.iter().any(|method| method == "hub.receipt"))
    {
        return Err(Error::Denied);
    }
    Ok(())
}

fn check_grant(
    tx: &Transaction<'_>,
    registration: &Registration,
    method: &str,
    now: u64,
) -> Result<()> {
    let expiry: String = tx
        .query_row(
            "SELECT g.expires FROM proto_grants g JOIN proto_peers p ON p.peer=g.peer
             WHERE g.peer=?1 AND g.method=?4 AND g.target=?2
             AND g.generation=?3 AND length(CAST(g.expires AS BLOB)) BETWEEN 1 AND 20",
            params![
                registration.device,
                registration.coglet,
                registration.grant_generation.to_string(),
                method
            ],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    let expires: u64 = expiry.parse().map_err(|_| Error::Denied)?;
    if expiry != expires.to_string() || now >= expires {
        return Err(Error::Denied);
    }
    Ok(())
}
