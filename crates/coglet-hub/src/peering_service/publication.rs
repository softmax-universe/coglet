//! Installed NONPRIVATE acceptance publication. Not private/provider authority.
//! Exact admission custody is retained independently of inbox consumption. The
//! actual transport owns the durable registration through reset or FIN-ACK.
use crate::peering::{PeerRoutePin, authorize_disclosure_in};
use coglet_proto::{
    authority::{Authority, AuthorityError, publication::DurablePublication},
    peering::validate_peering,
    wire::encode,
};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

type Clock = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

#[cfg(test)]
mod tests;

pub(super) fn register(
    authority: &Authority,
    incarnation: &str,
    request: Value,
    clock: Clock,
) -> Result<Arc<DurablePublication>, AuthorityError> {
    validate_peering("peer-route", &request).map_err(|_| AuthorityError::InvalidArgument)?;
    // Never convert an unqualified private request into a nonprivate registration.
    if request.get("private").is_some() {
        return Err(AuthorityError::PermissionDenied);
    }
    let digest = hex::encode(Sha256::digest(
        encode(&request).map_err(|_| AuthorityError::InvalidArgument)?,
    ));
    let route = PeerRoutePin {
        household: request["household"].as_str().unwrap().into(),
        sender: request["sender"].as_str().unwrap().into(),
        receiver: request["receiver"].as_str().unwrap().into(),
        origin: request["origin"].as_str().unwrap().into(),
        target: request["target"].as_str().unwrap().into(),
        capability: request["capability"].as_str().unwrap().into(),
    };
    let actor = request["actor"].as_str().unwrap().to_owned();
    let ticket = request
        .get("ticket")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let correlation = request["correlation_id"].as_str().unwrap().to_owned();
    let deadline = request["deadline"].as_u64().unwrap();
    let custody = digest.clone();
    authority.register_publication_pending_transport(incarnation, &custody, move |tx| {
        let receipt: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT request_digest,actor,ticket,target FROM peering_receipts
                 WHERE sender=?1 AND origin=?2 AND correlation_id=?3",
                params![route.sender, route.origin, correlation],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|_| AuthorityError::Storage)?;
        if receipt
            != Some((
                digest.clone(),
                actor.clone(),
                ticket.clone().unwrap_or_default(),
                route.target.clone(),
            ))
        {
            return Err(AuthorityError::PermissionDenied);
        }
        // Rechecks link/route/origin binding, kill generation, all four layers,
        // and retained classification. Omitted private metadata cannot disclose
        // a route subsequently classified private. No provider is invoked here.
        authorize_disclosure_in(tx, &route, &actor, ticket.as_deref(), None, true)
            .map_err(|_| AuthorityError::PermissionDenied)?;
        // Last check, after SQL/authority work; no persisted epoch reconstruction.
        if clock().is_none_or(|now| deadline == 0 || now >= deadline) {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    })
}
