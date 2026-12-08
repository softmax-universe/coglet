//! One-shot, in-process handoff of an original selected-query guest reply.
//! No history lookup, transport, new observation, or serialized return queue.
use super::*;
use crate::guest_read::{Pending, request_args};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Exact original native request association. `item_id` is NOT a returned field.
/// None of these caller-supplied strings constitutes disclosure authorization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestReadOrigin {
    pub coglet: String,
    pub surface: String,
    pub read_id: String,
    pub correlation_id: String,
    pub capability: String,
    pub deadline: u64,
    pub owner: String,
    pub source_epoch: String,
    pub item_id: String,
}

/// Borrowed, synchronous in-process payload consumer; cannot outlive release.
pub type GuestReadReturnConsumer<'a> = dyn FnMut(&Value) + 'a;
/// One-shot final framework fence, invoked while product authorization is held.
pub type GuestReadReturnRelease<'a> = dyn FnMut(&mut GuestReadReturnConsumer<'_>) + 'a;

/// Product-owned final disclosure boundary; not implemented by the framework.
///
/// Revalidate the originating native request, fresh disclosure, current enrollment
/// and connector authorization, including a non-reusable source incarnation.
/// Hold that product fence continuously while calling `release(consumer)`.
/// Refusal calls no release. The framework checks its own authority INSIDE release,
/// after durable guest publication. Repeated release calls cannot deliver twice.
///
/// This callback and consumer run under exclusive runtime/session custody. They
/// must be bounded, nonblocking, non-reentrant and in-process only: no persistence,
/// events, logs, history queries, or further adapter observations. A registration
/// handle or syntactically valid owner is never authorization.
pub trait GuestReadReturnBoundary: Send {
    fn with_authorized_consumer(
        &mut self,
        origin: &GuestReadOrigin,
        release: &mut GuestReadReturnRelease<'_>,
    );
}

/// Dropping or cancelling this handle suppresses native return, not the guest's
/// original read/reply. Cancellation is irreversible; it cannot authorize reuse.
#[must_use = "retain this handle until terminal publication; dropping it cancels native return"]
pub struct GuestReadReturnCancellation(Arc<AtomicBool>);
impl GuestReadReturnCancellation {
    pub fn cancel(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
impl Drop for GuestReadReturnCancellation {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Exact original camera request, including its unmodified question.
/// These fields identify a request; they never grant disclosure authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestCameraReadOrigin {
    pub coglet: String,
    pub surface: String,
    pub read_id: String,
    pub correlation_id: String,
    pub capability: String,
    pub deadline: u64,
    pub owner: String,
    pub source_epoch: String,
    pub camera_id: String,
    pub question: String,
}

/// Product-owned camera disclosure fence. All bounded, synchronous, nonblocking,
/// non-reentrant obligations of GuestReadReturnBoundary apply unchanged. Hold
/// fresh capture/provider/disclosure authority continuously through release.
pub trait GuestCameraReadReturnBoundary: Send {
    fn with_authorized_consumer(
        &mut self,
        origin: &GuestCameraReadOrigin,
        release: &mut GuestReadReturnRelease<'_>,
    );
}

enum ReturnBoundary {
    Selected(GuestReadOrigin, Box<dyn GuestReadReturnBoundary>),
    Camera(
        GuestCameraReadOrigin,
        Box<dyn GuestCameraReadReturnBoundary>,
    ),
}
impl ReturnBoundary {
    fn identity(&self) -> (&str, &str, &str) {
        match self {
            Self::Selected(o, _) => (&o.read_id, &o.owner, &o.source_epoch),
            Self::Camera(o, _) => (&o.read_id, &o.owner, &o.source_epoch),
        }
    }
    fn release(&mut self, release: &mut GuestReadReturnRelease<'_>) {
        match self {
            Self::Selected(o, b) => b.with_authorized_consumer(o, release),
            Self::Camera(o, b) => b.with_authorized_consumer(o, release),
        }
    }
}

pub(super) struct Registration {
    boundary: ReturnBoundary,
    pending: Pending,
    live: Arc<AtomicBool>,
}

impl RuntimeService {
    /// Opt-in only, before terminal publication. Exact pending request matching
    /// does not authorize return. Registration never reads private history and
    /// does not queue or repeat an adapter read. See spec/guest-read-return.md.
    pub fn register_guest_read_return(
        &mut self,
        origin: GuestReadOrigin,
        boundary: Box<dyn GuestReadReturnBoundary>,
    ) -> Result<GuestReadReturnCancellation> {
        let pending = self
            .effective_guest_reads()
            .pending
            .get(&origin.read_id)
            .ok_or("guest read return requires original pending request")?;
        let request = pending.request()?;
        if pending.source.pin.coglet != origin.coglet
            || request.surface != origin.surface
            || request.correlation_id != origin.correlation_id
            || request.capability != origin.capability
            || request.deadline != origin.deadline
            || request_args(&request)?
                != json!({"owner":origin.owner,
                "source_epoch":origin.source_epoch,"item_id":origin.item_id})
            || self
                .state
                .guest_read_preparations
                .contains_key(&origin.read_id)
        {
            return Err("guest read return origin mismatch".into());
        }
        if self.guest_read_returns.contains_key(&origin.read_id)
            || self.guest_read_returns.len() >= crate::guest_read::MAX_PENDING
        {
            return Err("guest read return already registered or full".into());
        }
        let live = Arc::new(AtomicBool::new(true));
        self.guest_read_returns.insert(
            origin.read_id.clone(),
            Registration {
                boundary: ReturnBoundary::Selected(origin, boundary),
                pending: pending.clone(),
                live: live.clone(),
            },
        );
        Ok(GuestReadReturnCancellation(live))
    }

    /// Register only the exact original pending camera query; never reads history
    /// or dispatches another observation. Product authorization remains mandatory.
    pub fn register_guest_camera_read_return(
        &mut self,
        origin: GuestCameraReadOrigin,
        boundary: Box<dyn GuestCameraReadReturnBoundary>,
    ) -> Result<GuestReadReturnCancellation> {
        if origin.capability != "babybear.camera_answer"
            || origin.camera_id.is_empty()
            || origin.camera_id.len() > 256
            || origin.owner.is_empty()
            || origin.owner.len() > 256
            || origin.question.is_empty()
            || origin.question.len() > 4096
            || origin.source_epoch.len() != 32
            || !origin
                .source_epoch
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("guest camera read return invalid origin".into());
        }
        let pending = self
            .effective_guest_reads()
            .pending
            .get(&origin.read_id)
            .ok_or("guest camera read return requires original pending request")?;
        let request = pending.request()?;
        if pending.source.pin.coglet != origin.coglet
            || request.surface != origin.surface
            || request.correlation_id != origin.correlation_id
            || request.capability != origin.capability
            || request.deadline != origin.deadline
            || request_args(&request)?
                != json!({"camera_id":origin.camera_id,
                "question":origin.question,"owner":origin.owner,"source_epoch":origin.source_epoch})
            || self
                .state
                .guest_read_preparations
                .contains_key(&origin.read_id)
        {
            return Err("guest camera read return origin mismatch".into());
        }
        if self.guest_read_returns.contains_key(&origin.read_id)
            || self.guest_read_returns.len() >= crate::guest_read::MAX_PENDING
        {
            return Err("guest read return already registered or full".into());
        }
        let live = Arc::new(AtomicBool::new(true));
        self.guest_read_returns.insert(
            origin.read_id.clone(),
            Registration {
                pending: pending.clone(),
                live: live.clone(),
                boundary: ReturnBoundary::Camera(origin, boundary),
            },
        );
        Ok(GuestReadReturnCancellation(live))
    }

    pub(super) fn release_guest_read_return(
        &self,
        mut registration: Registration,
        session: &crate::SurfaceSession,
        pending: &Pending,
        payload: &Value,
        attempt_live: Option<&Arc<AtomicBool>>,
        now: u64,
    ) {
        let (read_id, owner, source_epoch) = registration.boundary.identity();
        if registration.pending != *pending
            || payload["ok"] != true
            || payload["id"] != read_id
            || payload["value"]["owner"] != owner
            || payload["value"]["source_epoch"] != source_epoch
        {
            return;
        }
        let Ok(request) = pending.request() else {
            return;
        };
        let mut once = Some(payload);
        registration.boundary.release(&mut |consumer| {
            // Consume before ANY callback, even if denied or consumer panics.
            let Some(payload) = once.take() else { return };
            let Ok(checked_at) = self.read_publication_now(now) else {
                return;
            };
            if !matches!(
                self.guest_read_failure(session, pending, &request, checked_at),
                Ok(None)
            ) {
                return;
            }
            let Ok(Some(current)) =
                session.execution_source(&pending.source.pin.coglet, checked_at)
            else {
                return;
            };
            // Final authority observations, followed by a fresh clock bound.
            // Product authorization stays held around this callback. As for the
            // guest release, revocation after this decision cannot retract data.
            let enabled = session.guest_read_output_enabled();
            let live = registration.live.load(Ordering::SeqCst)
                && attempt_live.is_some_and(|live| live.load(Ordering::SeqCst))
                && current.live.load(Ordering::SeqCst);
            let Ok(publication) = self.read_publication_now(checked_at) else {
                return;
            };
            if enabled
                && live
                && publication
                    < request
                        .deadline
                        .min(pending.source.expires)
                        .min(current.until)
            {
                consumer(payload);
            }
        });
    }
}
