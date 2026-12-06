//! NONPRIVATE installed delivery registration; not provider/private authority.
//! Full-frame transmission changes assignment work-state checks, NEVER transport custody.
use super::*;
use coglet_proto::authority::{Authority, AuthorityError, publication::DurablePublication};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Trusted one-shot phase control, not a wire capability or a resend lease.
/// Its publication stays owned by Link after this local control is dropped.
pub(super) struct Assignment {
    pub(super) publication: Arc<DurablePublication>,
    transmitted: Arc<AtomicBool>,
}
impl Assignment {
    pub(super) fn transmitted(self) {
        self.transmitted.store(true, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn register_assignment(
    authority: &Authority,
    incarnation: &str,
    pin: AdapterEpoch,
    request: String,
    correlation: String,
    payload: Value,
    clocks: Clocks,
) -> Result<Assignment> {
    if pin.role != WorkRole::Executor {
        return Err(Error::Denied);
    }
    let witness = pin.witness.witness()?;
    let custody = hex::encode(Sha256::digest(
        coglet_proto::wire::encode(&json!({
            "purpose":"installed-executor-assignment-publication-v1", "pin":pin,
            "request":request,"correlation":correlation,"payload":payload
        }))
        .map_err(|_| Error::Invalid)?,
    ));
    let transmitted = Arc::new(AtomicBool::new(false));
    let phase = transmitted.clone();
    let publication =
        authority.register_publication_pending_transport(incarnation, &custody, move |tx| {
            if phase.load(Ordering::Acquire) {
                crate::work_router::authorize_assignment_owner_in(
                    tx,
                    &pin,
                    &witness,
                    &request,
                    &correlation,
                    &payload,
                    || clocks.now(),
                )
            } else {
                // Registration and EVERY actual assignment syscall use the STRICT
                // assigned/body predicate. No early phase change on partial/Pending.
                authorize_delivery_in(tx, &pin, &witness, &request, &correlation, &payload, || {
                    clocks.now()
                })
            }
            .map_err(|_| AuthorityError::PermissionDenied)
        })?;
    Ok(Assignment {
        publication,
        transmitted,
    })
}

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
