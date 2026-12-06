//! One-shot signing and transport of exact promotion commands.
pub(super) mod custody;
pub(super) mod fence;

use super::dispatch_check::{self, CheckedCommand, Eligibility, SigningInput};
use super::{GateBinding, PromotionAuthority, PromotionBoundary};
use crate::kernel::actions::ActiveDispatch;
use crate::{Error, Kernel, Result};
use coglet_proto::transport::{Role, Session};
use rusqlite::{Connection, Transaction, TransactionBehavior};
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
    signer: Arc<dyn PromotionBoundary>,
    deadline: Instant,
}

impl Kernel {
    /// Revalidate an unsigned intent, sign and send once, or observe the receiver's
    /// receipt under the original operation ID and context. This trusted-local
    /// API requires a Session constructed by the owning hub endpoint and an
    /// explicitly operator-pinned signer.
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
        signer: Arc<dyn PromotionBoundary>,
    ) -> Result<Value> {
        dispatch_check::validate_ids(target, operation_id)?;
        if session.role() != Role::Hub || session.selected_version().is_none() {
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
            signer,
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

    fn with_store<T>(
        &self,
        cancelled: &watch::Receiver<bool>,
        f: impl FnOnce(&mut Connection, &Eligibility<'_>) -> Result<T>,
    ) -> Result<T> {
        self.ready(cancelled)?;
        let mut s = self.kernel.state.lock().map_err(|_| Error::Denied)?;
        let fence = self.kernel.boundary.lock().map_err(|_| Error::Denied)?;
        self.ready(cancelled)?;
        if s.hub != self.session.local() || fence.revoked.contains(&self.session.peer()) {
            return Err(Error::Denied);
        }
        let s = &mut *s;
        let eligibility = Eligibility {
            target: &self.target,
            operation: &self.operation,
            device: self.session.peer(),
            authority: self.authority.as_ref(),
            hub: s.hub,
            clock: s.clock.as_ref(),
        };
        f(&mut s.store.db, &eligibility)
    }

    fn transaction<T>(
        &self,
        cancelled: &watch::Receiver<bool>,
        f: impl FnOnce(Transaction<'_>, &Eligibility<'_>) -> Result<T>,
    ) -> Result<T> {
        self.with_store(cancelled, |db, eligibility| {
            f(
                db.transaction_with_behavior(TransactionBehavior::Immediate)?,
                eligibility,
            )
        })
    }

    fn start(&self, cancelled: &watch::Receiver<bool>) -> Result<Start> {
        self.transaction(cancelled, |tx, eligibility| {
            if custody::attempt(&tx, &self.operation)?.is_some() {
                let command = eligibility.check(&tx, true)?;
                let patch = patch_request(&self.target, &self.operation, &command);
                self.ready(cancelled)?;
                return Ok(Start::Receipt {
                    patch,
                    cached: custody::terminal(&tx, &self.operation)?,
                });
            }

            #[cfg(unix)]
            if super::restore::exists(&tx, &self.operation)? {
                let command = super::restore::check(eligibility, &tx, false)?;
                let patch = patch_request(&self.target, &self.operation, &command);
                self.session.channel_binding().map_err(|_| Error::Denied)?;
                let binding = super::restore::dispatch_binding(&tx, &self.operation)?;
                self.ready(cancelled)?;
                return Ok(Start::Send {
                    patch,
                    bundle: command.bundle,
                    binding,
                });
            }
            custody::ensure_fresh(&tx, &self.operation)?;
            let input = eligibility.signing_input(&tx)?;
            if input.binding.base.is_some() {
                let retained: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM promotion_installed_bases_v1 WHERE operation_id=?1)",
                    [&self.operation], |r| r.get(0),
                )?;
                if !retained { return Err(Error::Denied); }
            }
            self.session.channel_binding().map_err(|_| Error::Denied)?;
            self.ready(cancelled)?;
            custody::claim_signing(&tx, &self.target, &self.operation, input.generation)?;
            tx.commit()?;
            Ok(Start::Sign(Box::new(input)))
        })
    }

    /// Only NEW effects enter here. Neither historical receipt classification
    /// nor transport polling invokes receiver SQL. Absolute original deadline and
    /// one-shot claims survive cancellation/refusal without refreshing admission.
    async fn current_manifest(
        &self,
        binding: &GateBinding,
        cancelled: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        self.ready(cancelled)?;
        if binding.base.is_none() {
            return Ok(());
        }
        let admission = self.authority.installed_manifest(binding)?;
        if admission.tree() != binding.candidate
            || admission.basis().target() != binding.coglet
            || binding.base.as_deref() != Some(admission.basis().tree())
        {
            return Err(Error::Denied);
        }
        tokio::select! {
            biased;
            _ = cancelled.changed() => return Err(Error::Denied),
            _ = tokio::time::sleep_until(self.deadline) => return Err(Error::DeadlineExceeded),
            checked = admission.check_current_for_new_effect() => checked.map_err(|_| Error::Denied)?,
        }
        self.ready(cancelled)?;
        self.authority.now_ms()?;
        Ok(())
    }

    async fn run(&self, mut cancelled: watch::Receiver<bool>) -> Result<Value> {
        let mut changed = self.kernel.changed.subscribe();
        let (patch, bundle, receipt, cached) = match self.start(&cancelled)? {
            Start::Send {
                patch,
                bundle,
                binding,
            } => {
                self.current_manifest(&binding, &mut cancelled).await?;
                self.transaction(&cancelled, |tx, eligibility| {
                    let command = eligibility.check(&tx, false)?;
                    if patch_request(&self.target, &self.operation, &command) != patch
                        || command.bundle != bundle
                    {
                        return Err(Error::Denied);
                    }
                    self.session.channel_binding().map_err(|_| Error::Denied)?;
                    custody::claim(&tx, &patch, &command.sha256)?;
                    self.ready(&cancelled)?;
                    tx.commit()?;
                    Ok(())
                })?;
                (patch, bundle, false, None)
            }
            Start::Receipt { patch, cached } => (patch, Vec::new(), true, cached),
            Start::Sign(input) => {
                self.current_manifest(&input.binding, &mut cancelled)
                    .await?;
                self.transaction(&cancelled, |tx, eligibility| {
                    eligibility.recheck_signing_input(&tx, &input)?;
                    self.ready(&cancelled)
                })?;
                self.ready(&cancelled)?;
                let signed = self.signer.prepare(&input.binding, input.generation)?;
                self.current_manifest(&input.binding, &mut cancelled)
                    .await?;
                self.transaction(&cancelled, |tx, eligibility| {
                    self.session.channel_binding().map_err(|_| Error::Denied)?;
                    let command = eligibility.retain(&tx, &input, signed)?;
                    let patch = patch_request(&self.target, &self.operation, &command);
                    custody::claim(&tx, &patch, &command.sha256)?;
                    self.ready(&cancelled)?;
                    tx.commit()?;
                    Ok((patch, command.bundle, false, None))
                })?
            }
        };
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
                let result = self.with_store(&cancel_view, |db, eligibility| {
                    fence::poll_transport(
                        db,
                        |tx| {
                            self.check_attempt(tx, eligibility, receipt, &patch)?;
                            self.ready(&cancel_view)?;
                            if receipt {
                                custody::terminal(tx, &self.operation)
                            } else {
                                Ok(None)
                            }
                        },
                        || sending.as_mut().poll(cx),
                        |tx, reply| {
                            let reply = reply.map_err(|_| Error::Unavailable)?;
                            if reply["correlation_id"] != request["correlation_id"] {
                                return Err(Error::Invalid);
                            }
                            self.check_attempt(tx, eligibility, receipt, &patch)?;
                            self.ready(&cancel_view)?;
                            custody::record(tx, &patch, &reply)
                        },
                    )
                    .map(|poll| poll.map(Ok))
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
    fn check_attempt(
        &self,
        tx: &Transaction<'_>,
        eligibility: &Eligibility<'_>,
        receipt: bool,
        patch: &Value,
    ) -> Result<()> {
        let command = eligibility.check(tx, receipt)?;
        let current = patch_request(&self.target, &self.operation, &command);
        if current != *patch {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

enum Start {
    Send {
        patch: Value,
        bundle: Vec<u8>,
        binding: GateBinding,
    },
    Receipt {
        patch: Value,
        cached: Option<Value>,
    },
    Sign(Box<SigningInput>),
}
