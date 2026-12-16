//! Bounded provider I/O off the gateway/runtime owner thread. No durable state.
use crate::{Call, Completion, Provider, Result};
use std::sync::{Arc, mpsc};

/// Owned, current authority for the exact Call, including Stop and generation.
/// This is separate from the pump's borrowed receiver check. Blocking providers
/// must invoke it after secret lookup and immediately before network I/O via
/// Provider::complete_scoped. It must not acquire or mutate RuntimeService.
pub type CurrentAuthority = Arc<dyn Fn(&Call) -> Result<()> + Send + Sync>;

/// A late receipt, never an instruction to resend. On the owner thread, pass an
/// Ok completion to Gateway::reconcile using this Call's coglet and request id,
/// even if authority is now revoked. Err leaves the durable claim uncertain.
/// Pump again for delivery; current receiver authority still gates delivery.
pub struct ProviderOutcome {
    pub call: Call,
    pub completion: Result<Completion>,
}

/// One detached worker and bounded input/output queues. Owner operations never
/// wait for provider I/O, including Drop. At most `capacity` calls are queued,
/// one executing and `capacity` outcomes waiting (plus one blocked result).
/// A full/disconnected queue fails closed: the gateway claim stays uncertain.
/// Dropping/reopening never resends claims. A blocked worker is not cancelled;
/// the host must revoke its owned authority on Stop or binding replacement.
/// Keep this handoff alive and drain late outcomes across Stop; dropping it
/// discards unconsumed receipts, leaving their durable claims uncertain.
/// Use as the Provider passed to Gateway::pump, which durably marks uncertain
/// before invoking this callback. Never retry complete directly after Err.
pub struct ProviderHandoff {
    calls: mpsc::SyncSender<Call>,
    outcomes: mpsc::Receiver<ProviderOutcome>,
}

impl ProviderHandoff {
    pub fn new(
        mut provider: impl Provider + Send + 'static,
        capacity: usize,
        current: CurrentAuthority,
    ) -> Result<Self> {
        if capacity == 0 {
            return Err("handoff capacity must be positive".into());
        }
        let (calls, incoming) = mpsc::sync_channel::<Call>(capacity);
        let (completed, outcomes) = mpsc::sync_channel(capacity);
        std::thread::Builder::new()
            .name("llm-provider".into())
            .spawn(move || {
                while let Ok(call) = incoming.recv() {
                    let completion = current(&call)
                        .and_then(|()| provider.complete_scoped(&call, &mut || current(&call)));
                    if completed
                        .send(ProviderOutcome { call, completion })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { calls, outcomes })
    }

    /// Nonblocking. Only the owner reconciles definitive completions; no worker
    /// holds the gateway or runtime. Retain an outcome if reconciliation fails.
    pub fn try_recv(&self) -> Result<Option<ProviderOutcome>> {
        match self.outcomes.try_recv() {
            Ok(outcome) => Ok(Some(outcome)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err("provider worker disconnected".into()),
        }
    }
}

impl Provider for ProviderHandoff {
    fn complete(&mut self, call: &Call) -> Result<Completion> {
        self.calls
            .try_send(call.clone())
            .map_err(|_| "provider handoff unavailable")?;
        Err("provider handed off; reconcile only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    struct Blocked {
        entered: mpsc::SyncSender<()>,
        resume: mpsc::Receiver<()>,
        exited: mpsc::SyncSender<()>,
    }
    impl Provider for Blocked {
        fn complete(&mut self, _: &Call) -> Result<Completion> {
            self.entered.send(()).unwrap();
            self.resume.recv().unwrap();
            Err("ambiguous".into())
        }
    }
    impl Drop for Blocked {
        fn drop(&mut self) {
            let _ = self.exited.send(());
        }
    }

    #[test]
    fn handoff_rejects_zero_capacity() {
        struct Never;
        impl Provider for Never {
            fn complete(&mut self, _: &Call) -> Result<Completion> {
                panic!("invalid handoff must not start provider")
            }
        }
        assert!(ProviderHandoff::new(Never, 0, Arc::new(|_| Ok(()))).is_err());
    }

    #[test]
    fn handoff_checks_owned_authority_before_entering_provider() {
        struct Never;
        impl Provider for Never {
            fn complete(&mut self, _: &Call) -> Result<Completion> {
                panic!("revoked authority must not enter provider")
            }
        }
        let mut handoff = ProviderHandoff::new(
            Never,
            1,
            Arc::new(|call| {
                assert_eq!(call.coglet, "test");
                assert_eq!(call.request["id"], "request");
                Err("permission_denied".into())
            }),
        )
        .unwrap();
        let call = Call {
            coglet: "test".into(),
            request: json!({"id":"request"}),
            provider: "test".into(),
            ceiling: 1,
        };
        assert!(handoff.complete(&call).is_err());
        let outcome = handoff
            .outcomes
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(outcome.call.request, call.request);
        assert_eq!(outcome.completion.err().unwrap(), "permission_denied");
    }

    #[test]
    fn handoff_is_bounded_and_drop_does_not_wait_for_blocked_provider() {
        let (entered, waiting) = mpsc::sync_channel(1);
        let (resume, blocked) = mpsc::sync_channel(1);
        let (exited, finished) = mpsc::sync_channel(1);
        let mut handoff = ProviderHandoff::new(
            Blocked {
                entered,
                resume: blocked,
                exited,
            },
            1,
            Arc::new(|_| Ok(())),
        )
        .unwrap();
        let call = Call {
            coglet: "test".into(),
            request: json!({}),
            provider: "test".into(),
            ceiling: 1,
        };
        assert_eq!(
            handoff.complete(&call).err().unwrap(),
            "provider handed off; reconcile only"
        );
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            handoff.complete(&call).err().unwrap(),
            "provider handed off; reconcile only"
        );
        let start = Instant::now();
        assert_eq!(
            handoff.complete(&call).err().unwrap(),
            "provider handoff unavailable"
        );
        assert!(handoff.try_recv().unwrap().is_none());
        drop(handoff);
        assert!(start.elapsed() < Duration::from_secs(1));
        resume.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            waiting.try_recv().is_err(),
            "queued call ran after receiver dropped"
        );
    }
}
