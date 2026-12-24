//! Authenticated fixed-origin acquisition, not provider permission. Only this
//! owner can construct AcquiredStep; self-hashed caller JSON is not a constructor.
//! Ordinary ABI records only. Existing private manage-read refusals stay intact.
use super::*;
use crate::operator::service::CurrentSession;
use coglet_llm::pool_http::Control;
use std::{future::Future, task::Poll, time::Instant};

pub(super) struct Journal {
    current: CurrentSession,
    session: Session,
    stop: Arc<AtomicBool>,
    origin: GatewayOriginPin,
    next: u64,
    previous: Value,
}

/// Historical authenticated source custody, NOT a current disclosure/spend lease.
/// No Clone, serde, public constructor or mutable record accessor.
pub(super) struct AcquiredStep {
    record: Value,
    next: u64,
    previous: Value,
    binding: [u8; 32],
    origin: GatewayOriginPin,
}
impl AcquiredStep {
    pub(super) fn record(&self) -> &Value {
        &self.record
    }
    pub(super) fn step(&self) -> u64 {
        self.next
    }
}
impl Journal {
    pub(super) fn new(
        service: &Arc<Service>,
        session: Session,
        origin: GatewayOriginPin,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let control = Control {
            deadline: Instant::now() + Duration::from_secs(3),
            cancelled: &stop,
        };
        // Reads only: another task briefly holding the registry is not a lost
        // connection, so every acquisition step waits it out.
        let current = service
            .pin_gateway_session_waiting(&session.peer().to_string(), &control)
            .map_err(acquisition_error)?;
        // Pin acquisition and the legacy worker snapshot can race. Compare the
        // ACTUAL selected connection under its lifetime lock, not another lookup.
        current
            .with_selected_waiting(&control, |selected| {
                if selected.local() != session.local()
                    || selected.peer() != session.peer()
                    || selected.channel_binding().ok() != session.channel_binding().ok()
                {
                    return Err(coglet_llm::pool_http::Error::Denied);
                }
                Ok(())
            })
            .map_err(acquisition_error)?;
        Ok(Self {
            current,
            session,
            stop,
            origin,
            next: 0,
            previous: Value::Null,
        })
    }

    fn check(&self, deadline: Instant) -> Result<()> {
        self.current
            .with_selected_waiting(
                &Control {
                    deadline,
                    cancelled: &self.stop,
                },
                |_| Ok(()),
            )
            .map_err(acquisition_error)
    }

    /// Each actual async transport poll is serialized with attach/detach. A
    /// Pending poll releases the registry; a retired source can never poll again.
    /// No SQLite, readiness query or Kernel State work runs inside that lock.
    async fn request(&self, request: Value, deadline: Instant) -> Result<Value> {
        let mut io = Box::pin(self.session.request(request));
        let control = Control {
            deadline,
            cancelled: &self.stop,
        };
        let result = std::future::poll_fn(|cx| {
            match self
                .current
                .with_selected_waiting(&control, |_| Ok(io.as_mut().poll(cx)))
            {
                Ok(Poll::Pending) => Poll::Pending,
                Ok(Poll::Ready(result)) => {
                    Poll::Ready(result.map_err(|_| "gateway read unavailable".to_owned()))
                }
                Err(error) => Poll::Ready(Err(acquisition_error(error))),
            }
        });
        // This outer timer also wakes a transport that never produces another
        // wake. Dropping Session::request invokes the shared stream reset guard.
        tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), result)
            .await
            .map_err(|_| {
                if self.stop.load(Ordering::SeqCst) {
                    ACQUISITION_CANCELLED
                } else {
                    "gateway read deadline"
                }
            })?
    }

    pub(super) fn read_next(
        &self,
        handle: &tokio::runtime::Handle,
        boundary: &Arc<std::sync::Mutex<Boundary>>,
        settings: &Settings,
    ) -> Result<Option<AcquiredStep>> {
        self.read_checked(handle, settings, || {
            boundary.lock().map_err(|_| "gateway lock")?.check()
        })
    }

    fn read_checked(
        &self,
        handle: &tokio::runtime::Handle,
        settings: &Settings,
        mut before_page: impl FnMut() -> Result<()>,
    ) -> Result<Option<AcquiredStep>> {
        if self.origin != settings.origin {
            return Err("gateway fixed-origin record mismatch".into());
        }
        let mut bytes = Vec::new();
        let mut offset = 0u64;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            before_page()?;
            self.check(deadline)?;
            let page_deadline = deadline.min(Instant::now() + Duration::from_secs(3));
            let request = json!({"method":"manage.read","target":self.origin.coglet,"correlation_id":hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]),
                "timeout_ms":3000,"context":{"actor":settings.actor},"params":{"path":format!("@step/{}",self.next),"offset":offset,"limit":65536}});
            let reply = handle.block_on(self.request(request, page_deadline))?;
            // Includes an absent-next observation: retirement cannot be turned
            // into idle by a final reply decoded before replacement.
            self.check(deadline)?;
            if offset == 0 && reply["type"] == "error" && reply["error"]["code"] == "not_found" {
                return Ok(None);
            }
            if reply["type"] != "reply" {
                return Err("gateway record read refused".into());
            }
            let result = &reply["result"];
            let text = result["text"].as_str().ok_or("gateway record text")?;
            let next = result["next_offset"]
                .as_u64()
                .ok_or("gateway record offset")?;
            let eof = result["eof"].as_bool().ok_or("gateway record eof")?;
            if next
                != offset
                    .checked_add(text.len() as u64)
                    .ok_or("record overflow")?
                || text.len() > 65536
                || (!eof && text.is_empty())
                || bytes.len().saturating_add(text.len()) > 16_777_216
            {
                return Err("gateway invalid record page".into());
            }
            bytes.extend_from_slice(text.as_bytes());
            if eof {
                let record =
                    serde_json::from_slice(&bytes).map_err(|_| "gateway invalid record JSON")?;
                return self.acquire(settings, record, deadline).map(Some);
            }
            offset = next;
        }
    }

    // Private: validation alone never authenticates a caller-supplied record.
    // The only production caller is the authenticated, fixed-session page reader.
    fn acquire(
        &self,
        settings: &Settings,
        record: Value,
        deadline: Instant,
    ) -> Result<AcquiredStep> {
        if self.origin != settings.origin {
            return Err("gateway fixed-origin record mismatch".into());
        }
        validate_record(settings, &record, self.next, &self.previous)?;
        self.check(deadline)?;
        Ok(AcquiredStep {
            record,
            next: self.next,
            previous: self.previous.clone(),
            binding: self
                .session
                .channel_binding()
                .map_err(|_| "gateway read unavailable")?,
            origin: self.origin.clone(),
        })
    }

    /// Advance only AFTER the consumer's durable binding commits. Failure leaves
    /// the cursor unchanged; restart re-acquires from step zero and exact IDs.
    /// A step from another source/cursor cannot advance this owner.
    pub(super) fn accept(&mut self, step: AcquiredStep) -> Result<()> {
        self.check(Instant::now() + Duration::from_secs(3))?;
        if step.origin != self.origin
            || step.next != self.next
            || step.previous != self.previous
            || step.binding
                != self
                    .session
                    .channel_binding()
                    .map_err(|_| "gateway read unavailable")?
        {
            return Err("gateway fixed-origin record mismatch".into());
        }
        self.next = self.next.checked_add(1).ok_or("gateway step overflow")?;
        self.previous = step.record["record_hash"].clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
