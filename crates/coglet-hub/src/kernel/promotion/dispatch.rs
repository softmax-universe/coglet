//! Transport of exact, already signed promotion commands.
pub(super) mod custody;

use super::PromotionAuthority;
use super::dispatch_check::{self, CheckedCommand};
use crate::kernel::actions::ActiveDispatch;
use crate::{Error, Kernel, Result};
use coglet_proto::transport::Session;
use rusqlite::{Transaction, TransactionBehavior};
use serde_json::{Value, json};
use std::future::{Future, poll_fn};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

pub(super) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    custody::initialize(db)
}

const TIMEOUT_MS: u64 = 5000;
const RECHECK: Duration = Duration::from_millis(25);

struct Cancel(watch::Sender<bool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

struct Driver {
    kernel: Kernel,
    target: String,
    operation: String,
    session: Session,
    authority: Arc<dyn PromotionAuthority>,
    deadline: Instant,
}

impl Kernel {
    /// Send an already admitted signed Patch once, or observe the receiver's
    /// receipt under the original operation ID and context. This trusted-local
    /// API requires a Session constructed by the owning hub endpoint.
    ///
    /// Cached terminal replies require the same fresh promotion and receipt
    /// eligibility as a network lookup. An error after claiming the attempt
    /// leaves its effect unknown. This API records transport evidence only.
    pub async fn dispatch_promotion(
        &self,
        target: &str,
        operation_id: &str,
        session: Session,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<Value> {
        dispatch_check::validate_ids(target, operation_id)?;
        if session.selected_version().is_none() {
            return Err(Error::Denied);
        }
        let deadline = Instant::now() + Duration::from_millis(TIMEOUT_MS);
        let permit = Arc::new(
            self.dispatch
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Full)?,
        );
        let driver = Driver {
            kernel: self.clone(),
            target: target.to_owned(),
            operation: operation_id.to_owned(),
            session,
            authority,
            deadline,
        };
        let (cancel, cancelled) = watch::channel(false);
        let _cancel = Cancel(cancel);
        let worker_permit = permit.clone();
        let runtime = tokio::runtime::Handle::current();
        let child = tokio::task::spawn_blocking(move || {
            let _permit = worker_permit;
            let key = (driver.target.clone(), driver.operation.clone());
            {
                let mut fence = driver.kernel.boundary.lock().map_err(|_| Error::Denied)?;
                driver.ready(&cancelled)?;
                if !fence.active.insert(key.clone()) {
                    return Err(Error::Full);
                }
            }
            let _active = ActiveDispatch {
                boundary: driver.kernel.boundary.clone(),
                key,
            };
            runtime.block_on(driver.run(cancelled))
        });
        tokio::time::timeout_at(deadline, child)
            .await
            .map_err(|_| Error::DeadlineExceeded)?
            .map_err(|_| Error::Unavailable)?
    }
}

pub(super) fn patch_request(target: &str, operation: &str, command: &CheckedCommand) -> Value {
    json!({
        "method":"manage.patch","target":target,"correlation_id":operation,
        "timeout_ms":TIMEOUT_MS,"context":command.context,
        "params":{"size":command.bundle.len(),"sha256":command.sha256}
    })
}

impl Driver {
    fn ready(&self, cancelled: &watch::Receiver<bool>) -> Result<()> {
        if *cancelled.borrow() {
            return Err(Error::Denied);
        }
        if Instant::now() >= self.deadline {
            return Err(Error::DeadlineExceeded);
        }
        Ok(())
    }

    fn transaction<T>(
        &self,
        cancelled: &watch::Receiver<bool>,
        f: impl FnOnce(Transaction<'_>, &StatePins<'_>) -> Result<T>,
    ) -> Result<T> {
        self.ready(cancelled)?;
        let mut s = self.kernel.state.lock().map_err(|_| Error::Denied)?;
        let fence = self.kernel.boundary.lock().map_err(|_| Error::Denied)?;
        self.ready(cancelled)?;
        if s.hub != self.session.local() || fence.revoked.contains(&self.session.peer()) {
            return Err(Error::Denied);
        }
        let s = &mut *s;
        let pins = StatePins {
            hub: s.hub,
            clock: s.clock.as_ref(),
        };
        let tx = s
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        f(tx, &pins)
    }

    fn check(
        &self,
        tx: &Transaction<'_>,
        pins: &StatePins<'_>,
        receipt: bool,
    ) -> Result<CheckedCommand> {
        dispatch_check::check(
            tx,
            &self.target,
            &self.operation,
            self.session.peer(),
            self.authority.as_ref(),
            pins.hub,
            pins.clock,
            receipt,
        )
    }

    async fn run(&self, mut cancelled: watch::Receiver<bool>) -> Result<Value> {
        let mut changed = self.kernel.changed.subscribe();
        let (patch, bundle, receipt, cached) = self.transaction(&cancelled, |tx, pins| {
            let attempt = custody::attempt(&tx, &self.operation)?;
            let receipt = attempt.is_some();
            let command = self.check(&tx, pins, receipt)?;
            let patch = patch_request(&self.target, &self.operation, &command);
            self.ready(&cancelled)?;
            let cached = if let Some(attempt) = attempt {
                attempt.matches(&patch, &command.sha256)?;
                custody::terminal(&tx, &self.operation)?
            } else {
                // Refuse a known closed or unenrolled connection before claim.
                // A failure discovered by the transport future is uncertain.
                self.session.channel_binding().map_err(|_| Error::Denied)?;
                custody::claim(&tx, &patch, &command.sha256)?;
                self.ready(&cancelled)?;
                tx.commit()?;
                None
            };
            let bundle = if receipt { Vec::new() } else { command.bundle };
            Ok((patch, bundle, receipt, cached))
        })?;
        if let Some(cached) = cached {
            return Ok(cached);
        }

        let request = if receipt {
            json!({
                "method":"hub.receipt","target":self.target,"correlation_id":super::admission::id(),
                "timeout_ms":TIMEOUT_MS,"context":patch["context"],
                "params":{"operation_id":self.operation}
            })
        } else {
            patch.clone()
        };
        let mut source = std::io::Cursor::new(bundle);
        let mut sending = if receipt {
            Box::pin(self.session.request(request.clone()))
                as std::pin::Pin<Box<dyn Future<Output = _> + Send>>
        } else {
            Box::pin(self.session.patch(request.clone(), &mut source))
        };
        let cancel_view = cancelled.clone();
        loop {
            let guarded = poll_fn(|cx| {
                let result = self.transaction(&cancel_view, |tx, pins| {
                    let command = self.check(&tx, pins, receipt)?;
                    let current = patch_request(&self.target, &self.operation, &command);
                    if current != patch {
                        return Err(Error::Denied);
                    }
                    custody::attempt(&tx, &self.operation)?
                        .ok_or(Error::Denied)?
                        .matches(&current, &command.sha256)?;
                    self.ready(&cancel_view)?;
                    if receipt && let Some(cached) = custody::terminal(&tx, &self.operation)? {
                        return Ok(Poll::Ready(Ok(cached)));
                    }
                    match sending.as_mut().poll(cx) {
                        Poll::Pending => Ok(Poll::Pending),
                        Poll::Ready(reply) => {
                            let reply = reply.map_err(|_| Error::Unavailable)?;
                            if reply["correlation_id"] != request["correlation_id"] {
                                return Err(Error::Invalid);
                            }
                            self.ready(&cancel_view)?;
                            let reply = custody::record(&tx, &patch, &reply)?;
                            tx.commit()?;
                            Ok(Poll::Ready(Ok(reply)))
                        }
                    }
                });
                result.unwrap_or_else(|error| Poll::Ready(Err(error)))
            });
            tokio::select! {
                biased;
                _ = cancelled.changed() => return Err(Error::Denied),
                _ = tokio::time::sleep_until(self.deadline) => return Err(Error::DeadlineExceeded),
                _ = changed.changed() => continue,
                result = guarded => return result,
                _ = tokio::time::sleep(RECHECK) => continue,
            }
        }
    }
}

struct StatePins<'a> {
    hub: iroh::EndpointId,
    clock: &'a dyn Fn() -> Option<u64>,
}
