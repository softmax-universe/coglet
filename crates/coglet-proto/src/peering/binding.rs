//! A native connection-custody token, not a wire epoch or runtime clock proof.
use super::*;

// Serve-task cancellation is a connection boundary too. Merely retaining an
// enrolled session clone must not keep supervisor custody live after its sole
// receive loop has ended (including JoinHandle::abort).
pub(super) struct ServingBinding(pub(super) PeeringSession);
impl Drop for ServingBinding {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

/// Opaque process-local binding to ONE mutually enrolled encrypted connection.
/// Clones share revocation/connection state. There is no constructor from peer
/// strings or configuration and no serialization. Re-enrollment on a new
/// connection cannot make a retained binding current for that new session.
#[derive(Clone)]
pub struct PeeringBinding {
    session: PeeringSession,
}
impl PeeringBinding {
    /// The local ID was supplied by the trusted owner of PeeringSession::new;
    /// the Connection authenticates the REMOTE endpoint, not this argument.
    pub fn local(&self) -> EndpointId {
        self.session.local()
    }
    pub fn peer(&self) -> EndpointId {
        self.session.peer()
    }
    /// Local connection liveness only; current route/Authority and original
    /// remote runtime epoch must still be checked at the actual writer edge.
    pub fn is_current(&self) -> bool {
        self.session.is_mutually_enrolled()
    }
    pub fn is_current_for(&self, session: &PeeringSession) -> bool {
        Arc::ptr_eq(&self.session.revoked, &session.revoked)
            && self.session.connection.stable_id() == session.connection.stable_id()
            && self.local() == session.local()
            && self.peer() == session.peer()
            && self.is_current()
            && session.is_mutually_enrolled()
    }
}
impl PeeringSession {
    pub fn binding(&self) -> Result<PeeringBinding, TransportError> {
        if !self.is_mutually_enrolled() {
            return Err(err("peering session is not mutually enrolled"));
        }
        Ok(PeeringBinding {
            session: self.clone(),
        })
    }
}
