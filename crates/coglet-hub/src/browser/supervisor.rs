//! Opt-in installed startup/lifetime owner. This does not enable RuntimeHost.
//! The embedding host still supplies authenticated native enrollment and its
//! serialized typed actuator/original provider ingress. No process restart adopts a call,
//! resumes an effect cursor, reconstructs speech consent or publishes old results.
use crate::browser_installed_router::BrowserInstalledRouter;
use crate::memory_boundary::Witness;
use crate::operator::socket::{BrowserLease, StateLock};
use crate::{Error, Result, Store, audit, number};
use coglet_runtime::browser_work::BrowserBinding;
use coglet_runtime::socket::BrowserWorkAdapterSession;
use coglet_runtime::{
    DeviceHandler, InstalledBrowserProvider, NativeBrowserControlHandle,
    NativeBrowserOriginalControlPeer, NativeBrowserProviderConnection,
    NativeBrowserTerminalReceipt, SurfaceSession,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

// A final writer borrows the original connection. Never drop/reprepare it on
// WouldBlock, nor hold the native control mutex indefinitely while waiting for
// a slow provider. Exhaustion retires the lifetime, not a retryable send.
const ORIGINAL_PUBLICATION_BUDGET: Duration = Duration::from_millis(100);

fn finish_publication(
    until: Instant,
    mut poll: impl FnMut() -> Result<Poll<std::io::Result<bool>>>,
    mut wait: impl FnMut(Duration) -> std::io::Result<bool>,
) -> Result<()> {
    loop {
        if Instant::now() >= until {
            return Err(Error::DeadlineExceeded);
        }
        match poll()? {
            Poll::Ready(Ok(true)) => return Ok(()),
            Poll::Ready(Err(_)) => return Err(Error::Unavailable),
            Poll::Pending | Poll::Ready(Ok(false)) => {
                let remaining = until
                    .checked_duration_since(Instant::now())
                    .ok_or(Error::DeadlineExceeded)?;
                // Readiness is not permission: the next poll must re-enter
                // current runtime owners and Store's original writer boundary.
                wait(remaining.min(Duration::from_millis(1))).map_err(|_| Error::Unavailable)?;
            }
        }
    }
}

/// Fixed local lifecycle reasons. No provider/browser payload is retained here.
#[derive(Clone, Copy)]
pub enum StopReason {
    Stop,
    Revoke,
    CaptureChange,
    Disconnect,
    Expired,
    DriverFailure,
}
impl StopReason {
    fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Revoke => "revoke",
            Self::CaptureChange => "capture_change",
            Self::Disconnect => "disconnect",
            Self::Expired => "expired",
            Self::DriverFailure => "driver_failure",
        }
    }
}

// These rows are lifetime metadata, not a second work/execution ledger. Original
// requests, receiver acknowledgements and immutable terminals stay in WorkRouter.
fn initialize(store: &Store) -> Result<()> {
    store.db.execute_batch(
        "CREATE TABLE IF NOT EXISTS browser_supervisor(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), owner TEXT NOT NULL,
        executor TEXT NOT NULL, household TEXT NOT NULL, generation TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('starting','running','retired')));
        CREATE TRIGGER IF NOT EXISTS browser_supervisor_d BEFORE DELETE ON browser_supervisor
        BEGIN SELECT RAISE(ABORT,'supervisor history cannot reset'); END;",
    )?;
    Ok(())
}

struct Lifetime {
    store: Store,
    generation: u64,
    owner: String,
    executor: String,
    household: String,
    retired: bool,
    // Last: the process/same-process lease outlives all custody writes.
    _lease: BrowserLease,
}
impl Lifetime {
    fn begin(
        mut store: Store,
        lock: &StateLock,
        owner: &str,
        executor: &str,
        household: &str,
    ) -> Result<Self> {
        let path = PathBuf::from(store.db.path().ok_or(Error::Denied)?);
        let lease = lock.claim_browser(&path).map_err(|_| Error::Denied)?;
        initialize(&store)?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<(String,String,String,String,String)> = tx.query_row(
            "SELECT owner,executor,household,generation,state FROM browser_supervisor WHERE singleton=1", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        // Also retire pre-supervisor local custody on the first selected boot.
        // An absent lifecycle row is not evidence that no old effect entered.
        crate::work_router::retire_browser_local_in(&tx, owner, executor, household)?;
        let generation = if let Some((o, e, h, g, state)) = old {
            // A different configuration must not hide previous lifetime custody.
            if o != owner || e != executor || h != household {
                return Err(Error::Denied);
            }
            if state != "retired" {
                audit(
                    &tx,
                    json!({"method":"browser.supervisor","generation":g,
                    "outcome":"process_loss","publication":"fenced_no_replay"}),
                )?;
            }
            number(g)?.checked_add(1).ok_or(Error::Full)?
        } else {
            1
        };
        if tx.execute(
            "INSERT INTO browser_supervisor VALUES(1,?1,?2,?3,?4,'starting')
            ON CONFLICT(singleton) DO UPDATE SET generation=excluded.generation,state='starting'",
            params![owner, executor, household, generation.to_string()],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"browser.supervisor","generation":generation,"outcome":"starting"}),
        )?;
        tx.commit()?;
        Ok(Self {
            store,
            generation,
            owner: owner.into(),
            executor: executor.into(),
            household: household.into(),
            retired: false,
            _lease: lease,
        })
    }
    fn running(&mut self) -> Result<()> {
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE browser_supervisor SET state='running' WHERE singleton=1 AND generation=?1 AND state='starting'",
            [self.generation.to_string()])? != 1 { return Err(Error::Denied); }
        audit(
            &tx,
            json!({"method":"browser.supervisor","generation":self.generation,"outcome":"running"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    fn retire(&mut self, reason: StopReason) -> Result<()> {
        if self.retired {
            return Ok(());
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::work_router::retire_browser_local_in(
            &tx,
            &self.owner,
            &self.executor,
            &self.household,
        )?;
        if tx.execute("UPDATE browser_supervisor SET state='retired' WHERE singleton=1 AND generation=?1 AND state IN ('starting','running')",
            [self.generation.to_string()])? != 1 { return Err(Error::Denied); }
        audit(
            &tx,
            json!({"method":"browser.supervisor","generation":self.generation,"outcome":reason.name(),
            "publication":"fenced_no_replay"}),
        )?;
        tx.commit()?;
        self.retired = true;
        Ok(())
    }
}

/// One explicitly selected installed lifetime, retaining the existing hub lock.
/// Construction installs/starts nothing and grants neither execution nor
/// disclosure. The original SDK gets only `handoff`, never a serialized pointer.
/// Drive on bounded blocking execution, not an audio thread or the UI reactor.
pub struct BrowserInstalledSupervisor {
    #[cfg(feature = "browser-installed-host")]
    receiver: Option<DeviceHandler>,
    peer: NativeBrowserOriginalControlPeer,
    router: BrowserInstalledRouter,
    lifetime: Option<Lifetime>,
    closed: bool,
    // Independent, immutable explicit decisions, valid only in this lifetime.
    execution_decisions: BTreeMap<String, bool>,
    disclosure_decisions: BTreeMap<String, bool>,
    refused_disclosures: BTreeSet<String>,
}
impl BrowserInstalledSupervisor {
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        store: Store,
        lock: &StateLock,
        handler: &DeviceHandler,
        household: &str,
        binding: &BrowserBinding,
        browser: BrowserWorkAdapterSession,
        origin: Witness,
        executor: Witness,
        connection: NativeBrowserProviderConnection,
        speech: SurfaceSession,
        lifetime: Duration,
    ) -> Result<Self> {
        if !binding.valid()
            || !coglet_types_current::browser_work::principal(&origin.target, "coglet:")
            || !coglet_types_current::browser_work::principal(&executor.target, "coglet:")
            || household.len() != 32
            || !household
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || origin.target == executor.target
            || executor.target != binding.browser_executor
            || origin.hub != executor.hub
            || origin.device != executor.device
            || lifetime.is_zero()
            || lifetime > Duration::from_micros(crate::browser::LEASE_US)
        {
            return Err(Error::Denied);
        }
        let until = Instant::now()
            .checked_add(lifetime)
            .ok_or(Error::DeadlineExceeded)?;
        let path = PathBuf::from(store.db.path().ok_or(Error::Denied)?);
        // Commit startup/recovery before any new attachments or control handoff.
        // Cancellation of this future drops the peer/browser/lease; the retained
        // 'starting' marker is recovered as uncertain, never as a successful start.
        let mut state = Lifetime::begin(
            Store::open(&path)?,
            lock,
            &origin.target,
            &executor.target,
            household,
        )?;
        let provider =
            InstalledBrowserProvider::attach(handler.clone(), origin.target.clone(), connection)
                .map_err(|_| Error::Denied)?;
        let peer =
            NativeBrowserOriginalControlPeer::new(provider, speech).map_err(|_| Error::Denied)?;
        let remaining = until
            .checked_duration_since(Instant::now())
            .ok_or(Error::DeadlineExceeded)?;
        let router = crate::browser_installed_owner::open(
            store, handler, household, binding, browser, origin, executor, remaining,
        )
        .await?;
        // On failure, reverse local drop order fences router/peer BEFORE releasing
        // state ownership. The uncommitted running transition cannot escape.
        state.running()?;
        if Instant::now() >= until {
            return Err(Error::DeadlineExceeded);
        }
        Ok(Self {
            #[cfg(feature = "browser-installed-host")]
            receiver: None,
            peer,
            router,
            lifetime: Some(state),
            closed: false,
            execution_decisions: BTreeMap::new(),
            disclosure_decisions: BTreeMap::new(),
            refused_disclosures: BTreeSet::new(),
        })
    }
    #[cfg(feature = "browser-installed-host")]
    #[allow(clippy::too_many_arguments)]
    pub async fn open_remote(
        session: coglet_proto::transport::Session,
        handler: &DeviceHandler,
        binding: &BrowserBinding,
        browser: BrowserWorkAdapterSession,
        origin: Witness,
        executor: Witness,
        connection: NativeBrowserProviderConnection,
        speech: SurfaceSession,
        lifetime: Duration,
    ) -> Result<Self> {
        let provider =
            InstalledBrowserProvider::attach(handler.clone(), origin.target.clone(), connection)
                .map_err(|_| Error::Denied)?;
        let peer =
            NativeBrowserOriginalControlPeer::new(provider, speech).map_err(|_| Error::Denied)?;
        let router = BrowserInstalledRouter::open_remote(
            handler, session, binding, origin, executor, browser, lifetime,
        )
        .await?;
        Ok(Self {
            receiver: Some(handler.clone()),
            peer,
            router,
            lifetime: None,
            closed: false,
            execution_decisions: BTreeMap::new(),
            disclosure_decisions: BTreeMap::new(),
            refused_disclosures: BTreeSet::new(),
        })
    }
    /// Exactly one child-local control owner; no function pointer crosses IPC.
    pub fn handoff_child(&mut self) -> Result<coglet_runtime::NativeBrowserChildControl> {
        if self.closed {
            return Err(Error::Unavailable);
        }
        self.peer.handoff_child().map_err(|_| Error::Denied)
    }
    pub fn handoff(&mut self) -> Result<NativeBrowserControlHandle> {
        if self.closed {
            return Err(Error::Unavailable);
        }
        self.peer.handoff().map_err(|_| Error::Denied)
    }
    pub fn poll(&mut self) -> Result<bool> {
        if !self.terminal_capacity()? {
            return Ok(false);
        }
        let denied = self.disclosure_decisions.clone();
        let already_refused = self.refused_disclosures.clone();
        let (progressed, refused) = self.drive_original(|provider, speech, router| {
            let mut refused = Vec::new();
            let progressed = router.poll().map_err(|e| e.to_string())?;
            if !router.publication_idle() {
                return Ok(((progressed, refused), None));
            }
            // At most four original admissions can be live. Binding discovers
            // ONLY the compiled Face's committed/prepared ordinary request.
            for call in provider.pending_calls() {
                if let Some(request) = provider.bind_committed_request(&call)? {
                    if !provider.terminal_pending(&call)? {
                        continue;
                    }
                    if denied.get(&request) == Some(&false)
                        && !already_refused.contains(&request)
                        && !provider.terminal_is_deadline_failure(&call)?
                    {
                        // Explicit refusal of the actual compiled terminal only.
                        // If any other trusted driver granted disclosure, this
                        // refusal fails and retires instead of publishing it.
                        provider.refuse_denied_terminal(&call, speech)?;
                        refused.push(request);
                        continue;
                    }
                    if !provider.terminal_disclosure_ready(&call)? {
                        continue;
                    }
                    let (published, receipt) = publish_terminal(provider, speech, router, &call)?;
                    return Ok(((progressed || published, refused), receipt));
                }
            }
            Ok(((progressed, refused), None))
        })?;
        self.refused_disclosures.extend(refused);
        Ok(progressed)
    }
    /// Metadata-only discovery. Only Store-admitted requests bound to this
    /// original provider are offered. Observation is never a consent decision.
    pub fn administrator_pending(&mut self) -> Result<serde_json::Value> {
        // All four slots can be completed but not yet drained by fd5. This is
        // backpressure, not loss of administrator or original-provider custody.
        // Do not enter peer.drive (which reserves publication capacity) then.
        if !self.terminal_capacity()? {
            return Ok(json!({"execution":[],"disclosure":[]}));
        }
        let execution = &self.execution_decisions;
        let disclosure = &self.disclosure_decisions;
        let router = &mut self.router;
        self.peer
            .drive(|provider, _| {
                let mut execute = Vec::new();
                let mut disclose = Vec::new();
                let awaiting = router.awaiting_execution_approval();
                for call in provider.pending_calls() {
                    let Some(request) = provider.bind_committed_request(&call)? else {
                        continue;
                    };
                    if router.administrator_original(&request).is_err() {
                        continue;
                    }
                    if awaiting.contains(&request) && !execution.contains_key(&request) {
                        execute.push(request.clone());
                    }
                    if !disclosure.contains_key(&request) {
                        disclose.push(request);
                    }
                }
                Ok((json!({"execution":execute,"disclosure":disclose}), None))
            })
            .map_err(|_| Error::Unavailable)
    }

    /// One immutable decision for one original request. False records refusal,
    /// never transient approval/revocation. No caller assignment, destination,
    /// payload, clock or replacement call. Ack is applied decision, NOT effect
    /// or publication completion. Stop/revoke retires the lifetime separately.
    pub fn administrator_decide(
        &mut self,
        request: &str,
        disclosure: bool,
        allow: bool,
    ) -> Result<()> {
        if self.closed || !coglet_types_current::browser_work::hex(request, 32) {
            return Err(Error::Denied);
        }
        let decisions = if disclosure {
            &mut self.disclosure_decisions
        } else {
            &mut self.execution_decisions
        };
        if decisions.contains_key(request) || decisions.len() >= 128 {
            return Err(Error::Denied);
        }
        #[cfg(feature = "browser-installed-host")]
        let _order = self
            .receiver
            .as_ref()
            .map(DeviceHandler::lock_browser_receiver_order)
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        let action = self.router.administrator_original(request)?;
        if !disclosure
            && !self
                .router
                .awaiting_execution_approval()
                .iter()
                .any(|id| id == request)
        {
            return Err(Error::Denied);
        }
        let call = action["args"]["call"]
            .as_str()
            .ok_or(Error::Denied)?
            .to_owned();
        let router = &mut self.router;
        let applied = self
            .peer
            .drive(|provider, _| {
                if !provider.pending_calls().contains(&call)
                    || provider.bind_committed_request(&call)?.as_deref() != Some(request)
                {
                    return Ok((Err(Error::Denied), None));
                }
                let result = if !allow {
                    if disclosure {
                        router.refuse_original_disclosure(request)
                    } else {
                        router.refuse_private_execution(request)
                    }
                } else if disclosure {
                    let destination = provider.destination(&call)?.clone();
                    router.provision_original_disclosure(request, &destination)
                } else {
                    router.provision_private_execution(request)
                };
                // Ordinary administrator refusal is a value, not a peer failure.
                Ok((result, None))
            })
            .map_err(|_| Error::Unavailable)?;
        applied?;
        decisions.insert(request.to_owned(), allow);
        Ok(())
    }

    /// Compose the embedding host's finite original-provider driver with THIS
    /// installed Store owner. It must retain any publication borrow/cursor across
    /// Pending inside its synchronous scope, never queue an unguarded write or
    /// wait/await while holding the peer. Only a real completed publication may
    /// return a receipt. This seam is not an automatic provider/effect run loop.
    /// No replacement call, result payload or terminal boolean is accepted.
    pub fn drive_original<T>(
        &mut self,
        drive: impl FnOnce(
            &mut InstalledBrowserProvider,
            &SurfaceSession,
            &mut BrowserInstalledRouter,
        ) -> coglet_runtime::Result<(T, Option<NativeBrowserTerminalReceipt>)>,
    ) -> Result<T> {
        if self.closed {
            return Err(Error::Unavailable);
        }
        // Only this &mut supervisor publishes; the child can only drain. The
        // peer repeats this check under its publication lock BEFORE the driver.
        if !self.terminal_capacity()? {
            return Err(Error::Full);
        }
        #[cfg(feature = "browser-installed-host")]
        let _order = self
            .receiver
            .as_ref()
            .map(DeviceHandler::lock_browser_receiver_order)
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        let result = self
            .peer
            .drive(|provider, speech| drive(provider, speech, &mut self.router))
            .map_err(|_| Error::Unavailable);
        #[cfg(feature = "browser-installed-host")]
        drop(_order);
        if result.is_err() {
            self.retire(StopReason::DriverFailure)?;
        }
        result
    }
    /// Finite original-provider driver, not a payload/send-only callback. The
    /// call must already be bound to an actual compiled Face request. False
    /// means no compiled terminal exists yet, not successful publication.
    ///
    /// The embedding owner obtains independent disclosure consent before
    /// selecting publication. Each physical write still checks both current
    /// runtime owners and Store's sole IMMEDIATE writer. One opaque publication
    /// survives Pending inside this bounded scope. On exhaustion/error Drop
    /// destroys ciphertext before peer retirement; it is never re-prepared.
    pub fn publish_original_terminal(&mut self, call: &str) -> Result<bool> {
        if !self.terminal_capacity()? {
            return Ok(false);
        }
        self.drive_original(|provider, speech, router| {
            publish_terminal(provider, speech, router, call)
        })
    }

    fn terminal_capacity(&mut self) -> Result<bool> {
        if self.closed {
            return Err(Error::Unavailable);
        }
        match self.peer.has_terminal_capacity() {
            Ok(available) => Ok(available),
            Err(_) => {
                // Currentness loss is not backpressure. Preserve synchronous
                // provider fencing and durable retirement on every entry path.
                self.retire(StopReason::DriverFailure)?;
                Err(Error::Unavailable)
            }
        }
    }

    /// Call BEFORE native SDK/actuator teardown, ordinary cancellation or capture
    /// replacement. Durable failure is returned after the synchronous fence; a
    /// second call retries durability without reopening publication.
    pub fn retire(&mut self, reason: StopReason) -> Result<()> {
        self.closed = true;
        self.peer.fence();
        self.router.close();
        if let Some(lifetime) = &mut self.lifetime {
            lifetime.retire(reason)?;
        }
        Ok(())
    }
}
impl Drop for BrowserInstalledSupervisor {
    fn drop(&mut self) {
        let _ = self.retire(StopReason::Disconnect);
    }
}

fn publish_terminal(
    provider: &mut InstalledBrowserProvider,
    speech: &SurfaceSession,
    router: &mut BrowserInstalledRouter,
    call: &str,
) -> coglet_runtime::Result<(bool, Option<NativeBrowserTerminalReceipt>)> {
    let Some(publication) = provider.prepare_terminal(call, speech)? else {
        return Ok((false, None));
    };
    let until = Instant::now() + ORIGINAL_PUBLICATION_BUDGET;
    let mut cx = Context::from_waker(Waker::noop());
    // Join synchronous poll/readiness borrows without relinquishing the
    // original connection between physical polls. No permit survives a wait.
    let publication = std::cell::RefCell::new(publication);
    finish_publication(
        until,
        || router.poll_provider(&mut publication.borrow_mut(), &mut cx),
        |timeout| publication.borrow().wait_writable(timeout),
    )
    .map_err(|_| "unavailable: original publication retired")?;
    // `finished()` also includes abandonment. Only this nonconstructible token
    // proves complete original final-writer custody.
    let receipt = publication.into_inner().into_terminal_receipt()?;
    Ok((true, Some(receipt)))
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
