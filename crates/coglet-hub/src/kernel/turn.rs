//! Trusted-local turn receipt and payload-free streaming diagnostics. This is
//! not a new frozen hub/surface wire method or an authorization for an action.
use super::*;
use coglet_trace::latency::{Measurements, Milestone, TurnLatency};
use std::time::Instant;

pub(super) struct Telemetry {
    pub(super) latency: Mutex<TurnLatency>,
    events: tokio::sync::broadcast::Sender<Value>,
}
impl Default for Telemetry {
    fn default() -> Self {
        Self {
            latency: Mutex::new(TurnLatency::default()),
            events: tokio::sync::broadcast::channel(128).0,
        }
    }
}
impl Telemetry {
    pub(super) fn admit(
        &self,
        target: &str,
        id: &str,
        submitted: Instant,
    ) -> Result<Option<Value>> {
        let mut latency = self.latency.lock().map_err(|_| Error::Unavailable)?;
        let ack = latency.admit(target, id, submitted);
        if let Some(ref ack) = ack {
            let _ = self.events.send(ack.clone());
        }
        Ok(ack)
    }
    pub(super) fn snapshot(&self, target: &str) -> Result<Value> {
        Ok(self
            .latency
            .lock()
            .map_err(|_| Error::Unavailable)?
            .snapshot(target))
    }
}
impl Kernel {
    /// Call at trusted local user-turn admission, before observation/memory/model
    /// work or waiting for a prior turn to drain. No State/SQLite lock or I/O.
    /// Receipt means accepted input, NOT completed execution or permission.
    pub fn admit_turn(&self, target: &str, id: &str, submitted: Instant) -> Result<Option<Value>> {
        if !valid("coglet-id", &json!(target))
            || !valid("correlation-id", &json!(id))
            || submitted > Instant::now()
        {
            return Err(Error::Invalid);
        }
        self.turns.admit(target, id, submitted)
    }
    /// Trusted local host subscription for immediate UI/SSE forwarding. Consumers
    /// must retain existing export authorization and target filtering. Lagged
    /// consumers recover using turn_latency_snapshot; never block admission.
    pub fn subscribe_turn_events(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.turns.events.subscribe()
    }
    pub fn turn_latency_snapshot(&self, target: &str) -> Result<Value> {
        self.turns.snapshot(target)
    }
    pub fn turn_milestone(&self, target: &str, id: &str, milestone: Milestone) -> Result<bool> {
        Ok(self
            .turns
            .latency
            .lock()
            .map_err(|_| Error::Unavailable)?
            .milestone(target, id, milestone))
    }
    pub fn turn_stages(&self, target: &str, id: &str, measurements: Measurements) -> Result<bool> {
        Ok(self
            .turns
            .latency
            .lock()
            .map_err(|_| Error::Unavailable)?
            .stages(target, id, measurements))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ack_precedes_two_second_model_and_does_not_wait_for_kernel_io() {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::open(
            dir.path(),
            iroh::SecretKey::generate().public(),
            Arc::new(|| Some(1)),
        )
        .unwrap();
        let target = format!("coglet:{}", iroh::SecretKey::generate().public());
        let id = "00000000000000000000000000000001";
        let mut stream = kernel.subscribe_turn_events();
        let k = kernel.clone();
        let (entered, wait) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let io = tokio::task::spawn_blocking(move || {
            let _state = k.state.lock().unwrap();
            entered.send(()).unwrap();
            blocked.recv().unwrap();
        });
        wait.await.unwrap();
        let submitted = Instant::now();
        let ack = kernel.admit_turn(&target, id, submitted).unwrap().unwrap();
        assert_eq!(ack["kind"], "turn.ack");
        assert!(ack["submit_to_ack_ms"].as_u64().unwrap() < 250);
        assert_eq!(stream.try_recv().unwrap(), ack);
        release.send(()).unwrap();
        io.await.unwrap();
        // A delayed backend is deliberately started only AFTER receipt emission.
        let model = tokio::spawn(async {
            tokio::time::sleep(Duration::from_millis(2000)).await;
            Measurements {
                prompt_tokens: Some(37),
                cached_tokens: Some(12),
                llm_total_ms: Some(2000),
                ..Default::default()
            }
        });
        assert!(!model.is_finished());
        let usage = model.await.unwrap();
        kernel.turn_stages(&target, id, usage).unwrap();
        kernel
            .turn_milestone(&target, id, Milestone::FirstReply)
            .unwrap();
        kernel
            .turn_milestone(&target, id, Milestone::FirstAction)
            .unwrap();
        let snapshot = kernel.turn_latency_snapshot(&target).unwrap();
        let m = &snapshot["turns"][0]["measurements"];
        let ack = m["submit_to_ack_ms"].as_u64().unwrap();
        let reply = m["submit_to_first_reply_ms"].as_u64().unwrap();
        let action = m["submit_to_first_action_ms"].as_u64().unwrap();
        assert!(ack < 250 && reply >= 2000 && ack <= reply && reply <= action);
        assert_eq!(m["prompt_tokens"], 37);
        assert_eq!(m["cached_tokens"], 12);
        assert!(kernel.admit_turn(&target, id, submitted).unwrap().is_none());
        assert!(stream.try_recv().is_err());
    }
}
