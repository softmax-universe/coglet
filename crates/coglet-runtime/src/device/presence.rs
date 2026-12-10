//! Router presence observations and stamped requests.
use super::*;

impl DeviceHandler {
    pub fn presence_snapshot(&self) -> Option<crate::presence::PresenceSnapshot> {
        self.inner
            .presence
            .lock()
            .ok()
            .and_then(|p| p.snapshot().cloned())
    }

    pub fn should_forward_to_router(&self, sender: &str, target: &str) -> bool {
        self.inner
            .presence
            .lock()
            .map_or(true, |p| p.should_forward_to_router(sender, target))
    }

    pub fn received_check_ins(&self) -> Vec<crate::presence::DeliveredCheckIn> {
        self.inner
            .presence
            .lock()
            .map(|p| p.check_ins().to_vec())
            .unwrap_or_default()
    }

    pub fn received_presence_requests(&self) -> Vec<crate::presence::ForwardedPresenceRequest> {
        self.inner
            .presence
            .lock()
            .map(|p| p.forwarded_requests().to_vec())
            .unwrap_or_default()
    }

    pub fn build_presence_request(
        &self,
        hosted_coglet: &str,
        urgency: &str,
        reason: &str,
        correlation_id: &str,
        timeout_ms: u64,
        ticket: Option<&str>,
    ) -> Result<Value> {
        self.inner
            .presence
            .lock()
            .map_err(|_| "unavailable".to_owned())?
            .build_stamped_request(
                hosted_coglet,
                urgency,
                reason,
                correlation_id,
                timeout_ms,
                ticket,
            )
    }
}
