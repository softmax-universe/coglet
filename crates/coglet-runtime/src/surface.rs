//! Shared surface-message boundary: catalog/grants, private events/reads,
//! durable receipt authority and native committed-dispatch pumping.
use crate::{Result, cbor, validate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[path = "surface_authority.rs"]
mod authority;
#[path = "surface_reads.rs"]
pub(crate) mod reads;

/// Ephemeral authorization from one authenticated live connection. Never restored
/// from WAL: reconnect must negotiate fresh grants before native execution.
#[cfg(feature = "native-engine")]
pub(crate) use crate::guest_read::SourcePin as ExecutionSourcePin;
#[cfg(feature = "native-engine")]
pub(crate) struct ExecutionSourceLease {
    pub pin: ExecutionSourcePin,
    pub live: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub sampled_at: u64,
    pub until: u64,
    pub reads: BTreeSet<String>,
    #[cfg(unix)]
    pub native_mcp: Option<std::sync::Arc<crate::native_mcp::NativeMcpAuthority>>,
}

#[cfg(feature = "native-engine")]
impl ExecutionSourceLease {
    pub(crate) fn is_live(&self, now: u64) -> bool {
        #[cfg(unix)]
        if self
            .native_mcp
            .as_ref()
            .is_some_and(|approval| approval.check_live().is_err())
        {
            return false;
        }
        self.live.load(std::sync::atomic::Ordering::SeqCst)
            && now >= self.sampled_at
            && now < self.until
    }
}

pub(crate) struct QueuedSurfaceFrame {
    pub bytes: Vec<u8>,
    #[cfg(unix)]
    pub native_grant: Option<NativeFrameGrant>,
}

#[cfg(unix)]
pub(crate) struct NativeFrameGrant {
    pub epoch: u64,
    pub until: u64,
}

pub const SURFACE_MAX_FRAME: usize = 1_048_576;
pub const SURFACE_QUEUE: usize = 128;
pub(crate) const OBSERVATION_BACKPRESSURE: &str = "surface observation backpressure";

/// Trusted supervisor configuration, never populated from hello. Transport
/// authentication must succeed before creating a session with this binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceBinding {
    surface: String,
    permitted_coglets: Vec<String>,
}
impl SurfaceBinding {
    pub fn new(surface: String, permitted_coglets: Vec<String>) -> Result<Self> {
        validate("surface-id", &json!(surface))?;
        let mut seen = BTreeSet::new();
        for coglet in &permitted_coglets {
            validate("coglet-id", &json!(coglet))?;
            if !seen.insert(coglet) {
                return Err("duplicate permitted coglet".into());
            }
        }
        Ok(Self {
            surface,
            permitted_coglets,
        })
    }
    pub fn from_config(raw: &[u8]) -> Result<Self> {
        let binding: Self = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        Self::new(binding.surface, binding.permitted_coglets)
    }
    #[cfg(unix)]
    pub(crate) fn native_mcp_owner(&self) -> Result<&str> {
        let [owner] = self.permitted_coglets.as_slice() else {
            return Err("native MCP binding requires exactly one installed owner".into());
        };
        // SurfaceBinding also implements Deserialize; verify trusted input shape.
        validate("surface-id", &json!(self.surface))?;
        validate("coglet-id", &json!(owner))?;
        Ok(owner)
    }

    pub fn surface(&self) -> &str {
        &self.surface
    }
}

#[cfg(test)]
#[path = "browser_grant_tests.rs"]
mod browser_grant_tests;
#[cfg(all(test, unix, feature = "private-ownership-foundation"))]
pub(crate) use browser_grant_tests::expires as browser_test_grant_expires;
#[cfg(all(test, feature = "private-ownership-foundation"))]
pub(crate) use browser_grant_tests::session as browser_test_session;

#[cfg(test)]
type TestPumpHook = Box<dyn FnMut(&SurfaceSession, u64) + Send>;

#[cfg(all(test, feature = "device"))]
pub(crate) fn work_admission_test_session(source: &str, target: &str, now: u64) -> SurfaceSession {
    let mut session = browser_grant_tests::session(
        source,
        target,
        include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        &[("intent.assign", "event")],
    );
    session.grants.get_mut(target).unwrap()["expires"] = json!(u64::MAX);
    session.last_received = now;
    session.runtime_clock = now;
    session.mapping = Some((now, now));
    session
}
#[cfg(all(test, feature = "native-engine", feature = "device"))]
pub(crate) fn work_native_test_session(source: &str, target: &str, now: u64) -> SurfaceSession {
    let mut session = browser_grant_tests::session(
        source,
        target,
        include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        &[("intent.assign", "event"), ("intent.complete", "action")],
    );
    session.grants.get_mut(target).unwrap()["expires"] = json!(u64::MAX);
    session.last_received = now;
    session.runtime_clock = now;
    session.mapping = Some((now, now));
    session
}
#[cfg(all(test, feature = "device"))]
pub(crate) fn work_admission_test_attach(
    mut session: SurfaceSession,
    service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
) -> SurfaceSession {
    session.service = Some(service);
    #[cfg(unix)]
    {
        session.attachment = Some(std::sync::Arc::new(()));
    }
    session
}

pub struct SurfaceSession {
    #[cfg(any(feature = "device", feature = "native-engine"))]
    execution_live: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    test_pump_hook: Option<TestPumpHook>,
    #[cfg(all(test, unix))]
    pub(crate) test_before_native_receipt: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) test_socket_sends: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    phase: Option<crate::phase_evidence::Sink>,
    catalog: std::sync::Arc<crate::TrustedExtensionCatalog>,
    /// Trusted local ceiling (what this runtime can validate), never peer input.
    ceiling: crate::ContractProfile,
    /// Negotiated wire minor; selects every surface-message/action/event rule.
    wire: crate::ContractProfile,
    /// Provisioned catalog withheld from a downgraded (ceiling 0.2, wire 0.1) link.
    withheld: Option<std::sync::Arc<crate::TrustedExtensionCatalog>>,
    binding: SurfaceBinding,
    negotiated: bool,
    closed: bool,
    stopped: bool,
    input_pending: bool,
    peer_clock: Option<u64>,
    runtime_clock: u64,
    last_received: u64,
    last_health: u64,
    output: VecDeque<QueuedSurfaceFrame>,
    revision: u64,
    epoch: u64,
    operations: BTreeMap<String, BTreeSet<String>>,
    resources: BTreeSet<String>,
    grants: BTreeMap<String, Value>,
    mapping: Option<(u64, u64)>,
    killed: bool,
    reads: BTreeMap<String, reads::PendingRead>,
    read_ids: BTreeSet<String>,
    #[cfg(feature = "native-engine")]
    guest_reads: BTreeMap<String, (String, crate::guest_read::Pending)>,
    read_results: VecDeque<(String, Value)>,
    read_result_authority: BTreeMap<String, reads::PendingRead>,
    heard_reads: BTreeSet<String>,
    read_expiry_diagnostics: VecDeque<Value>,
    read_expiry_stderr: bool,
    service: Option<std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>>,
    sent_dispatches: BTreeSet<String>,
    /// ADR-0033 output custody. `None` is the legacy ungated behavior; with a
    /// gate no new dispatch is even prepared while it is not enabled, and the
    /// transport re-checks it at the physical write (see `socket.rs`).
    gate: Option<std::sync::Arc<crate::output_lease::OutputGate>>,
    pub(crate) native_mcp_only: bool,
    #[cfg(unix)]
    native_mcp: Option<std::sync::Arc<crate::native_mcp::NativeMcpAuthority>>,
    #[cfg(unix)]
    attachment: Option<std::sync::Arc<()>>,
    #[cfg(unix)]
    native_installed_grants: bool,
}
#[cfg(any(feature = "device", feature = "native-engine"))]
impl Drop for SurfaceSession {
    fn drop(&mut self) {
        // Lock-free revocation also covers Rust callers that drop a session
        // without disconnect(), including while holding the coordinator lock.
        self.execution_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}
/// Entry-only snapshot for a prepared native wake. No queues or writer cursors
/// are cloned; the original session remains exclusively with the control owner.
#[cfg(any(feature = "device", feature = "native-engine"))]
pub(crate) struct NativeEntryBinding {
    pub surface: String,
    pub epoch: u64,
    live: std::sync::Arc<std::sync::atomic::AtomicBool>,
    gate: Option<std::sync::Arc<crate::OutputGate>>,
    #[cfg(feature = "native-engine")]
    reconciliation: Option<(Vec<String>, u64, u64)>,
    #[cfg(unix)]
    native_mcp: Option<std::sync::Arc<crate::native_mcp::NativeMcpAuthority>>,
}
#[cfg(any(feature = "device", feature = "native-engine"))]
impl NativeEntryBinding {
    pub fn check_transport(&self) -> Result<()> {
        if !self.live.load(std::sync::atomic::Ordering::SeqCst)
            || self.gate.as_ref().is_some_and(|gate| !gate.is_open())
        {
            return Err("permission_denied".into());
        }
        #[cfg(unix)]
        if let Some(authority) = &self.native_mcp {
            authority.check_live()?;
        }
        Ok(())
    }
    #[cfg(feature = "native-engine")]
    pub fn check_reconciliation(&self, coglet: &str, now: u64) -> Result<()> {
        self.check_transport()?;
        if self
            .reconciliation
            .as_ref()
            .is_none_or(|(owners, start, until)| {
                !owners.iter().any(|owner| owner == coglet) || now < *start || now >= *until
            })
        {
            return Err("permission_denied".into());
        }
        Ok(())
    }
}
impl SurfaceSession {
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_ingress_live(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.execution_live.clone()
    }
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn private_ingress_coordinator(
        &self,
    ) -> Result<(std::sync::Arc<std::sync::Mutex<()>>, u64)> {
        let service = self
            .service
            .as_ref()
            .ok_or("permission_denied")?
            .lock()
            .map_err(|_| "unavailable")?;
        Ok((
            service.surface_commit_gate.clone(),
            service.private_ingress_revision(self.surface())?,
        ))
    }
    #[cfg(any(feature = "device", feature = "native-engine"))]
    pub(crate) fn native_entry_binding(&self) -> NativeEntryBinding {
        NativeEntryBinding {
            surface: self.surface().into(),
            epoch: self.epoch,
            live: self.execution_live.clone(),
            gate: self.gate.clone(),
            #[cfg(feature = "native-engine")]
            reconciliation: (!self.closed && self.negotiated)
                .then(|| {
                    self.last_received.checked_add(3_000_000).map(|until| {
                        (
                            self.binding.permitted_coglets.clone(),
                            self.runtime_clock,
                            until,
                        )
                    })
                })
                .flatten(),
            #[cfg(unix)]
            native_mcp: self.native_mcp.clone(),
        }
    }
    #[cfg(test)]
    pub(crate) fn test_set_pump_hook(&mut self, hook: TestPumpHook) {
        self.test_pump_hook = Some(hook);
    }

    #[cfg(test)]
    pub(crate) fn test_last_received(&self) -> u64 {
        self.last_received
    }

    pub(crate) fn phase_sink(&self) -> Option<crate::phase_evidence::Sink> {
        self.phase.clone()
    }
    pub(crate) fn has_queued_output(&self) -> bool {
        !self.output.is_empty()
    }
    pub fn with_output_gate(
        mut self,
        gate: std::sync::Arc<crate::output_lease::OutputGate>,
    ) -> Self {
        self.gate = Some(gate);
        self
    }
    pub(crate) fn owns_surface_epoch(&self) -> bool {
        #[cfg(unix)]
        if self.is_native_mcp() {
            return self.native_installed_grants;
        }
        true
    }

    #[cfg(unix)]
    pub(crate) fn lock_native_service(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, crate::RuntimeService>> {
        self.service
            .as_ref()
            .ok_or("missing native surface coordinator")?
            .lock()
            .map_err(|_| "runtime service poisoned".into())
    }

    #[cfg(unix)]
    pub(crate) fn native_frame_deadline(
        &self,
        service: &crate::RuntimeService,
        grant: &NativeFrameGrant,
    ) -> Result<u64> {
        if grant.epoch != self.epoch {
            return Err("stale queued native grant epoch".into());
        }
        // Pair with a continuous sample taken before sampling logical time.
        // Waiting for publication or sleeping the host consumes this allowance.
        let started = crate::execution::continuous_micros()?;
        let now = self.native_receive_now(service, self.runtime_clock)?;
        let current = self.native_frame_grant(self.binding.native_mcp_owner()?, now)?;
        let remaining = grant
            .until
            .min(current.until)
            .checked_sub(now)
            .filter(|remaining| *remaining > 0)
            .ok_or("queued native grant expired")?;
        started
            .checked_add(remaining)
            .ok_or_else(|| "native publication cutoff overflow".into())
    }

    pub(crate) fn is_native_mcp(&self) -> bool {
        #[cfg(unix)]
        {
            self.native_mcp.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Called with the service lock already held. Native receipts use a
    /// fresh clock and must still belong to this connection's installed epoch.
    pub(crate) fn native_receive_now(
        &self,
        service: &crate::RuntimeService,
        entry: u64,
    ) -> Result<u64> {
        if !self.is_native_mcp() {
            return Ok(entry);
        }
        let now = service.read_publication_now(entry)?;
        if service.surface_epoch(self.surface()) != self.epoch || !self.owns_surface_epoch() {
            return Err("stale native surface grant epoch".into());
        }
        self.check_transport_authority()?;
        Ok(now)
    }

    pub(crate) fn permits_transport_operation(&self, operation: &str) -> bool {
        #[cfg(unix)]
        if let Some(authority) = &self.native_mcp {
            return authority.permits_operation(operation);
        }
        self.allows_ordinary_capability(operation)
    }

    pub(super) fn allows_ordinary_capability(&self, name: &str) -> bool {
        !self.native_mcp_only || !name.starts_with("mcp.")
    }

    pub(crate) fn check_transport_dispatch(
        &self,
        coglet: &str,
        operation: &str,
        now: u64,
    ) -> Result<()> {
        #[cfg(unix)]
        if self.native_mcp.is_some() {
            // Native approvals are per connection. Reconciliation needs this
            // connection's live grant in addition to its operation selection.
            return self.authorize(coglet, operation, "action", now);
        }
        let _ = (coglet, operation, now);
        Ok(())
    }

    #[cfg(all(unix, feature = "native-engine"))]
    pub(crate) fn native_mcp_approval(
        &self,
    ) -> Option<&std::sync::Arc<crate::native_mcp::NativeMcpAuthority>> {
        self.native_mcp.as_ref()
    }

    pub(crate) fn check_transport_authority(&self) -> Result<()> {
        #[cfg(unix)]
        if let Some(authority) = &self.native_mcp {
            authority.check_live()?;
        }
        Ok(())
    }

    /// Bounded outbound drivers retain the existing bounded diagnostic queue
    /// without waiting on a process-wide stderr lock or pipe capacity.
    pub(crate) fn buffer_read_diagnostics(&mut self) {
        self.read_expiry_stderr = false;
    }
    pub(crate) fn transport_now(&self, probe_clock: std::time::Instant) -> Result<u64> {
        if let Some(service) = &self.service {
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .supervised_now()
        } else {
            u64::try_from(probe_clock.elapsed().as_micros())
                .map_err(|_| "runtime clock overflow".into())
        }
    }
    pub fn new(binding: SurfaceBinding) -> Self {
        Self {
            #[cfg(any(feature = "device", feature = "native-engine"))]
            execution_live: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            #[cfg(test)]
            test_pump_hook: None,
            #[cfg(all(test, unix))]
            test_before_native_receipt: None,
            #[cfg(all(test, feature = "native-engine"))]
            test_socket_sends: None,
            phase: None,
            catalog: std::sync::Arc::new(crate::TrustedExtensionCatalog::default()),
            ceiling: crate::ContractProfile::Surface01,
            wire: crate::ContractProfile::Surface01,
            withheld: None,
            binding,
            negotiated: false,
            closed: false,
            stopped: true,
            input_pending: false,
            peer_clock: None,
            runtime_clock: 0,
            last_received: 0,
            last_health: 0,
            output: VecDeque::new(),
            revision: 0,
            epoch: 0,
            operations: BTreeMap::new(),
            resources: BTreeSet::new(),
            grants: BTreeMap::new(),
            mapping: None,
            killed: false,
            reads: BTreeMap::new(),
            read_ids: BTreeSet::new(),
            #[cfg(feature = "native-engine")]
            guest_reads: BTreeMap::new(),
            read_results: VecDeque::new(),
            read_result_authority: BTreeMap::new(),
            heard_reads: BTreeSet::new(),
            read_expiry_diagnostics: VecDeque::new(),
            read_expiry_stderr: true,
            service: None,
            sent_dispatches: BTreeSet::new(),
            gate: None,
            native_mcp_only: false,
            #[cfg(unix)]
            native_mcp: None,
            #[cfg(unix)]
            attachment: None,
            #[cfg(unix)]
            native_installed_grants: false,
        }
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    /// Wire minor selected by hello; `Surface01` before negotiation.
    pub fn wire_profile(&self) -> crate::ContractProfile {
        self.wire
    }
    /// Trusted extension operations/names are usable unless the local ceiling
    /// is 0.2 but this link selected 0.1 (only built-in Face/speech remain).
    pub(crate) fn extensions_enabled(&self) -> bool {
        self.withheld.is_none()
    }
    pub(crate) fn catalog(&self) -> &crate::TrustedExtensionCatalog {
        &self.catalog
    }
    pub(crate) fn withholds(&self, name: &str) -> bool {
        self.withheld
            .as_ref()
            .is_some_and(|catalog| catalog.is_extension_name(name))
    }
    /// Native transport pump. Reconnect automatically reconciles saved IDs.
    pub fn pump_dispatch(&mut self, now: u64) -> Result<()> {
        if !self.negotiated || self.closed || self.input_pending {
            return Ok(());
        }
        self.check_transport_authority()?;
        // D1 gates inside the pump, AFTER the transport's tick/sample. The
        // callback cannot renew the already-sampled authority for this read.
        #[cfg(test)]
        if let Some(mut hook) = self.test_pump_hook.take() {
            hook(self, now);
            self.test_pump_hook = Some(hook);
        }
        let Some(service) = self.service.clone() else {
            return Ok(());
        };
        let commit_gate = service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .surface_commit_gate
            .clone();
        let commit = match commit_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            Err(_) => return Err("surface commit gate poisoned".into()),
        };
        // Recovery owns the existing WAL writer outside this mutex. Keep the
        // socket reading valid health instead of trying to publish new durable
        // work from the old committed snapshot. No authority cutoff is renewed.
        if service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .recovery_in_progress()
        {
            return Ok(());
        }
        crate::phase_evidence::mark(&self.phase, crate::phase_evidence::Phase::SupervisorEnter);
        let result = self.pump_supervisor_reads(now);
        crate::phase_evidence::returned(
            &self.phase,
            crate::phase_evidence::Phase::SupervisorReturn,
            result,
        )?;
        #[cfg(feature = "native-engine")]
        {
            self.prune_guest_read_output(now)?;
        }
        // Native execution acquires this gate only at detached completion.
        // Never keep it across synchronous native execution or guest entry.
        drop(commit);
        #[cfg(feature = "native-engine")]
        {
            crate::RuntimeService::run_native(&service, self, now)?;
        }
        let _commit = match commit_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            Err(_) => return Err("surface commit gate poisoned".into()),
        };
        #[cfg(feature = "native-engine")]
        {
            self.pump_guest_reads(now)?;
        }
        // Execution and observation continue, but no new effect is prepared for
        // exposure unless the output lease is currently enabled.
        if self.gate.as_ref().is_some_and(|gate| !gate.is_open()) {
            return Ok(());
        }
        while self.output.len() < SURFACE_QUEUE {
            self.check_transport_authority()?;
            // Guest execution and fsync can outlive the admission lease. Native
            // routes recheck the supervised clock for EACH new dispatch, never
            // authorize with the pre-execution transport sample.
            #[cfg(feature = "native-engine")]
            let now = {
                let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
                if guard.native_enabled() {
                    guard.supervised_now()?
                } else {
                    now
                }
            };
            crate::phase_evidence::mark(&self.phase, crate::phase_evidence::Phase::DispatchEnter);
            #[cfg(feature = "device")]
            let incoming = {
                let driver = service
                    .lock()
                    .map_err(|_| "runtime service poisoned")?
                    .receiver_action_driver
                    .clone();
                match driver {
                    Some(driver) => driver.next(self, now)?,
                    None => None,
                }
            };
            #[cfg(not(feature = "device"))]
            let incoming: Option<(String, Vec<u8>)> = None;
            let next = if incoming.is_some() {
                Ok(incoming)
            } else {
                service
                    .lock()
                    .map_err(|_| "runtime service poisoned".to_string())
                    .and_then(|mut guard| guard.next_dispatch(self, &self.sent_dispatches, now))
            };
            let next = crate::phase_evidence::returned(
                &self.phase,
                crate::phase_evidence::Phase::DispatchReturn,
                next,
            )?;
            let Some((id, bytes)) = next else {
                break;
            };
            #[cfg(unix)]
            let native_grant = if self.is_native_mcp() {
                // The retained envelope can carry a historical epoch. Bind
                // publication to the current grant that authorized this retry.
                let owner = self.binding.native_mcp_owner()?;
                Some(self.native_frame_grant(owner, now)?)
            } else {
                None
            };
            self.output.push_back(QueuedSurfaceFrame {
                bytes,
                #[cfg(unix)]
                native_grant,
            });
            self.sent_dispatches.insert(id);
        }
        Ok(())
    }
    fn health(&self, now: u64, correlation: &Value) -> Result<Value> {
        let (state, pending) = if let Some(service) = &self.service {
            let pending = service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .admitted_pending(self.surface());
            let ready = !self.stopped
                && !self.killed
                && self.grants.values().any(|g| {
                    self.surface_now(now)
                        .is_ok_and(|clock| g["expires"].as_u64().is_some_and(|e| e > clock))
                });
            (if ready { "ready" } else { "stopped" }, pending)
        } else {
            ("stopped", 0)
        };
        Ok(
            json!({"type":"health","body":{"state":state,"clock":now,"pending":pending,"correlation_id":correlation}}),
        )
    }
    pub fn front(&self) -> Option<&[u8]> {
        if self.input_pending {
            return None;
        }
        let frame = self.output.front()?.bytes.as_slice();
        #[cfg(feature = "native-engine")]
        if !self.guest_read_frame_allowed(frame) {
            return None;
        }
        Some(frame)
    }
    pub(crate) fn output_depth(&self) -> usize {
        self.output.len()
    }
    #[cfg(feature = "device")]
    pub(crate) fn publish_receiver_action(
        &self,
        raw: &[u8],
        send: &mut crate::receiver_action_driver::IncomingActionSend<'_>,
    ) -> Result<bool> {
        let Some(service) = &self.service else {
            return Ok(false);
        };
        let driver = service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .receiver_action_driver
            .clone();
        match driver {
            Some(driver) => driver.publish(self, raw, send),
            None => Ok(false),
        }
    }
    pub fn pop(&mut self) -> Option<Vec<u8>> {
        self.pop_queued_frame().map(|frame| frame.bytes)
    }

    pub(crate) fn pop_queued_frame(&mut self) -> Option<QueuedSurfaceFrame> {
        if self.input_pending {
            return None;
        }
        #[cfg(feature = "native-engine")]
        if self.prune_guest_read_output(self.runtime_clock).is_err() {
            self.disconnect();
            return None;
        }
        self.output.pop_front()
    }
    /// Consume exactly the front frame already published by the transport.
    /// Exclusive session custody keeps the queue stable across publication.
    /// Do not prune here: a later authority cut may remove that read and would
    /// make an ordinary pop consume the next, still-unpublished frame instead.
    pub(crate) fn pop_published_front(&mut self) {
        self.output.pop_front();
    }
    pub fn disconnect(&mut self) {
        #[cfg(unix)]
        if let Some(authority) = &self.native_mcp {
            authority.revoke();
        }

        #[cfg(any(feature = "device", feature = "native-engine"))]
        self.execution_live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        crate::phase_evidence::mark(&self.phase, crate::phase_evidence::Phase::DisconnectEnter);
        #[cfg(unix)]
        let purge = if self.is_native_mcp() {
            std::mem::take(&mut self.native_installed_grants)
        } else {
            self.attachment.is_some()
        };
        #[cfg(not(unix))]
        let purge = true;
        if purge
            && let Some(service) = &self.service
            && let Ok(mut service) = service.lock()
            && (!self.is_native_mcp() || service.surface_epoch(self.surface()) == self.epoch)
        {
            let _ = service.purge_surface_events(self.surface(), self.epoch);
        }
        #[cfg(unix)]
        {
            self.attachment = None;
        }
        self.closed = true;
        self.stopped = true;
        self.negotiated = false;
        self.peer_clock = None;
        self.output.clear();
        self.grants.clear();
        self.mapping = None;
        self.reads.clear();
        #[cfg(feature = "native-engine")]
        self.guest_reads.clear();
        self.read_results.clear();
        self.read_result_authority.clear();
        self.heard_reads.clear();
        crate::phase_evidence::mark(&self.phase, crate::phase_evidence::Phase::DisconnectReturn);
    }
    fn enqueue(&mut self, message: Value) -> Result<()> {
        self.wire.validate("surface-message", &message)?;
        let bytes = cbor(&message)?;
        if bytes.len() > SURFACE_MAX_FRAME {
            return Err("response too large".into());
        }
        self.output.push_back(QueuedSurfaceFrame {
            bytes,
            #[cfg(unix)]
            native_grant: None,
        });
        Ok(())
    }
    fn error(&mut self, code: &str, correlation: &Value) -> Result<()> {
        self.enqueue(json!({"type":"error","body":{"error":{"code":code,"message":"Surface session refused","retryable":false},"correlation_id":correlation}}))?;
        // Retain the one terminal error for recv/socket flush, but no authority.
        self.closed = true;
        self.stopped = true;
        self.negotiated = false;
        self.peer_clock = None;
        Ok(())
    }
    /// Drive health/inactivity on the serialized control queue. Embedded callers
    /// must poll at least once per second while connected.
    pub fn tick(&mut self, now: u64) {
        if self.closed {
            return;
        }
        if now < self.runtime_clock {
            self.disconnect();
            return;
        }
        self.runtime_clock = now;
        #[cfg(feature = "native-engine")]
        if self.prune_guest_read_output(now).is_err() {
            self.disconnect();
            return;
        }
        self.expire_reads(now);
        if !self.negotiated {
            return;
        }
        if now - self.last_received >= 3_000_000 {
            self.disconnect();
            return;
        }
        if now - self.last_health >= 1_000_000 {
            if self.output.len() == SURFACE_QUEUE {
                self.disconnect();
                return;
            }
            let mut id = [0u8; 16];
            // Runtime correlation IDs remain unique across process restarts.
            #[cfg(unix)]
            let random_ok = unsafe { libc::getentropy(id.as_mut_ptr().cast(), id.len()) } == 0;
            #[cfg(not(unix))]
            let random_ok = false;
            if !random_ok
                || self
                    .health(now, &json!(hex::encode(id)))
                    .and_then(|h| self.enqueue(h))
                    .is_err()
            {
                self.disconnect();
                return;
            }
            self.last_health = now;
        }
    }
    /// Same return values as the C send API. Full queue copies nothing and does
    /// not update protocol state, so the exact input can be retried.
    pub fn send(&mut self, raw: &[u8], now: u64) -> i32 {
        if self.closed {
            return -2;
        }
        if raw.is_empty() || raw.len() > SURFACE_MAX_FRAME {
            return -1;
        }
        if self.output.len() == SURFACE_QUEUE {
            return 1;
        }
        if self.negotiated && now.saturating_sub(self.last_received) >= 3_000_000 {
            self.disconnect();
            return -2;
        }
        if let Err(error) = self.receive(raw, now) {
            if error == OBSERVATION_BACKPRESSURE {
                return 1;
            }
            self.disconnect();
            return -2;
        }
        0
    }
    fn receive(&mut self, raw: &[u8], now: u64) -> Result<()> {
        self.check_transport_authority()?;
        let decoded = coglet_types::decode_profile(raw)?;
        // Hello is common to both minors; afterwards the selected minor governs.
        crate::profile_codec::validate(self.wire.rule("surface-message"), &decoded)?;
        let message: Value = decoded.deserialized().map_err(|e| e.to_string())?;
        let body = &message["body"];
        let kind = message["type"].as_str().ok_or("missing type")?;
        let commit_gate = self
            .service
            .as_ref()
            .map(|service| {
                service
                    .lock()
                    .map(|s| s.surface_commit_gate.clone())
                    .map_err(|_| "runtime service poisoned".to_owned())
            })
            .transpose()?;
        let _commit = if kind != "health" {
            match commit_gate.as_ref().map(|gate| gate.try_lock()) {
                Some(Ok(guard)) => Some(guard),
                Some(Err(std::sync::TryLockError::WouldBlock)) => {
                    // Freeze publication immediately, before deferring any
                    // lifecycle/grant/event transition. Health cannot clear it.
                    self.input_pending = true;
                    #[cfg(feature = "native-engine")]
                    if let Some(service) = &self.service {
                        service
                            .lock()
                            .map_err(|_| "runtime service poisoned")?
                            .revoke_execution_source(self.surface(), self.epoch);
                    }
                    return Err(OBSERVATION_BACKPRESSURE.into());
                }
                Some(Err(_)) => return Err("surface commit gate poisoned".into()),
                None => None,
            }
        } else {
            None
        };
        if kind != "health" {
            self.input_pending = false;
        }
        if now < self.runtime_clock {
            return Err("runtime clock rollback".into());
        }
        if !self.negotiated {
            if kind != "hello" {
                return Err("hello required".into());
            }
            if body["surface"] != self.binding.surface {
                return self.error("unauthenticated", &body["correlation_id"]);
            }
            let offered = body["offer"]["versions"]
                .as_array()
                .ok_or("offer required")?;
            // Highest common minor bounded by the trusted local ceiling.
            let selected = if self.ceiling == crate::ContractProfile::Surface02
                && offered.iter().any(|v| v == "0.2")
            {
                crate::ContractProfile::Surface02
            } else if offered.iter().any(|v| v == "0.1") {
                crate::ContractProfile::Surface01
            } else {
                return self.error("unsupported_version", &body["correlation_id"]);
            };
            #[cfg(unix)]
            if self.native_mcp.is_some() && selected != crate::ContractProfile::Surface02 {
                return self.error("unsupported_version", &body["correlation_id"]);
            }
            self.wire = selected;
            if self.ceiling == crate::ContractProfile::Surface02
                && selected == crate::ContractProfile::Surface01
            {
                // Keep provisioned identity in the service; this link sees
                // only built-ins, with no extension names in any direction.
                let echo = self.catalog.echo_fixture;
                let mut builtin = crate::TrustedExtensionCatalog::without_artifact(selected);
                builtin.echo_fixture = echo;
                self.withheld = Some(std::mem::replace(
                    &mut self.catalog,
                    std::sync::Arc::new(builtin),
                ));
            }
            let version = if selected == crate::ContractProfile::Surface02 {
                "0.2"
            } else {
                "0.1"
            };
            self.enqueue(json!({"type":"hello_reply","body":{"selection":{"version":version},"correlation_id":body["correlation_id"]}}))?;
            self.negotiated = true;
            self.last_health = now;
            self.peer_clock = body["clock"].as_u64();
        } else {
            #[cfg(feature = "native-engine")]
            if matches!(kind, "capabilities" | "grants" | "kill")
                && self.owns_surface_epoch()
                && let Some(service) = &self.service
            {
                service
                    .lock()
                    .map_err(|_| "runtime service poisoned")?
                    .revoke_execution_source(self.surface(), self.epoch);
            }
            // Runtime->surface and repeated negotiation messages are fatal,
            // even when structurally valid in the bidirectional schema.
            match kind {
                "health" => {
                    let clock = body["clock"].as_u64().ok_or("missing clock")?;
                    if self.peer_clock.is_some_and(|previous| clock < previous) {
                        return Err("surface clock rollback".into());
                    }
                    self.peer_clock = Some(clock);
                    self.mapping = Some((now, clock));
                    self.last_health = now;
                    self.enqueue(self.health(now, &body["correlation_id"])?)?;
                }
                "kill" => {
                    if self.owns_surface_epoch()
                        && let Some(service) = &self.service
                    {
                        service
                            .lock()
                            .map_err(|_| "runtime service poisoned")?
                            .purge_surface_events(self.surface(), self.epoch)?;
                    }
                    self.killed = true;
                    self.grants.clear();
                    self.stopped = true;
                    self.expire_reads(now);
                    self.enqueue(json!({"type":"health","body":{"state":"stopped","clock":now,"pending":0,"correlation_id":body["correlation_id"]}}))?;
                }
                "capabilities" => self.install_capabilities(body, now)?,
                "grants" => self.install_grants(body, now)?,
                "accept" => {
                    #[cfg(all(test, unix))]
                    if let Some(hook) = self.test_before_native_receipt.take() {
                        hook();
                    }
                    let service = self
                        .service
                        .clone()
                        .ok_or("no durable receipt coordinator")?;
                    service
                        .lock()
                        .map_err(|_| "runtime service poisoned")?
                        .record_surface_accept(self, body, now)?;
                }
                "event" if body["kind"] == "action.outcome" => {
                    let service = self
                        .service
                        .clone()
                        .ok_or("no durable receipt coordinator")?;
                    service
                        .lock()
                        .map_err(|_| "runtime service poisoned")?
                        .record_surface_outcome(self, body, now)?;
                }
                "read_reply" => self.receive_read_reply(body, now)?,
                "event" => {
                    let service = self.service.clone().ok_or("no durable event coordinator")?;
                    let heard = service
                        .lock()
                        .map_err(|_| "runtime service poisoned")?
                        .record_surface_event(self, body, now)?;
                    if let Some(id) = heard {
                        let owner = service
                            .lock()
                            .map_err(|_| "runtime service poisoned")?
                            .heard_owner();
                        // Persistence is not part of this not-yet-issued read's
                        // allowance. Existing PendingRead deadlines stay fixed.
                        let publication_time = service
                            .lock()
                            .map_err(|_| "runtime service poisoned")?
                            .read_publication_now(now)?;
                        // This event passed the arrival-time inactivity check.
                        // Count persistence against this receipt, not the prior
                        // message. A >=3s commit still fails the unchanged fence.
                        self.last_received = now;
                        self.request_read(
                            &owner,
                            "speech.heard",
                            json!({"item":body["payload"]["item"]}),
                            &id,
                            publication_time
                                .checked_add(1_000_000)
                                .ok_or("read deadline overflow")?,
                            publication_time,
                        )?;
                        self.heard_reads.insert(id);
                    }
                }
                "error" => {
                    self.disconnect();
                }
                _ => return Err("wrong direction or lifecycle".into()),
            }
        }
        // This is the transport's input high-water mark, not an internal
        // publication sample: its post-send pump may reuse the arrival sample.
        self.runtime_clock = now;
        self.last_received = now;
        #[cfg(feature = "native-engine")]
        self.prune_guest_read_output(now)?;
        #[cfg(feature = "native-engine")]
        if kind == "health"
            && let Some(service) = &self.service
        {
            // Refresh under one coordinator lock: a normal heartbeat never
            // temporarily removes otherwise valid complementary authority.
            service
                .lock()
                .map_err(|_| "runtime service poisoned")?
                .refresh_execution_source(self, now)?;
        }
        Ok(())
    }
}
