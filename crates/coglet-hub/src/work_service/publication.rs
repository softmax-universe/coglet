//! NONPRIVATE installed delivery registration; not provider/private authority.
//! Full-frame transmission changes assignment work-state checks, NEVER transport custody.
use super::*;
use coglet_proto::authority::{Authority, AuthorityError, publication::DurablePublication};
use std::sync::{
    Arc, OnceLock,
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
    // Pin cancellation in the SAME registration writer. Payload equality alone
    // misses a later cancellation of an originally status=cancelled report.
    // Initial legitimate cancellation delivery is still permitted.
    let cancellation = OnceLock::<bool>::new();
    Ok(
        authority.register_publication_pending_transport(incarnation, &custody, move |tx| {
            // This callback owns no Store connection. The cancellation pin,
            // current delivery checks and syscall share this SAME writer.
            let current: bool = tx.query_row(
                "SELECT cancel FROM work_router_items WHERE role='origin' AND request=?1",
                [&request],
                |row| row.get(0),
            )?;
            if *cancellation.get_or_init(|| current) != current {
                return Err(AuthorityError::PermissionDenied);
            }
            // Keep the existing final fresh-clock check after SQL custody work.
            authorize_delivery_in(tx, &pin, &witness, &request, &correlation, &payload, || {
                clocks.now()
            })
            .map_err(|_| AuthorityError::PermissionDenied)
        })?,
    )
}
