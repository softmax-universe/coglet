//! NONPRIVATE installed origin-report registration; not provider/private authority.
use super::*;
use coglet_proto::authority::{Authority, AuthorityError, publication::DurablePublication};
use std::sync::Arc;

pub(super) fn register_report(
    authority: &Authority,
    incarnation: &str,
    pin: AdapterEpoch,
    request: String,
    correlation: String,
    payload: Value,
    clocks: Clocks,
) -> Result<Arc<DurablePublication>> {
    if pin.role != WorkRole::Origin {
        return Err(Error::Denied);
    }
    let witness = pin.witness.witness()?;
    // Canonical original delivery tuple, not a new operation or capability.
    let custody = hex::encode(Sha256::digest(
        coglet_proto::wire::encode(&json!({
            "purpose":"installed-origin-report-publication-v1", "pin":pin,
            "request":request,"correlation":correlation,"payload":payload
        }))
        .map_err(|_| Error::Invalid)?,
    ));
    Ok(
        authority.register_publication_pending_transport(incarnation, &custody, move |tx| {
            // This callback owns no Store connection. The existing exact current
            // delivery checks and actual syscall share THIS SAME Authority writer.
            authorize_delivery_in(tx, &pin, &witness, &request, &correlation, &payload, || {
                clocks.now()
            })
            .map_err(|_| AuthorityError::PermissionDenied)
        })?,
    )
}
