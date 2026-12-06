//! Process-local joins for incoming router authority. Not serialized leases.
use crate::{Result, SurfaceSession};

pub(crate) type IncomingActionSend<'a> =
    dyn FnMut(std::time::Instant, &dyn Fn() -> Result<()>) -> Result<()> + 'a;

pub(crate) trait ReceiverActionDriver: Send + Sync {
    fn next(&self, session: &SurfaceSession, now: u64) -> Result<Option<(String, Vec<u8>)>>;
    /// Return false for a frame outside this incoming-action ledger.
    fn publish(
        &self,
        session: &SurfaceSession,
        raw: &[u8],
        send: &mut IncomingActionSend<'_>,
    ) -> Result<bool>;
}
