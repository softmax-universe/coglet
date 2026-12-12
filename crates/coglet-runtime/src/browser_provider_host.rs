//! Finite native provider owner for an explicitly selected installed browser path.
//! Owns the ORIGINAL TLS connection and opaque call associations, never a native
//! browser executor. Store routing, enrolled S4a transport and SDK lifecycle remain
//! separate mandatory owners. Construction supplies NO execution/disclosure grant.
use super::browser_provider_ingress::{NativeBrowserCallReceipt, NativeBrowserRequestProof};
use super::*;
use crate::browser_work::{BrowserProviderAttempt, BrowserProviderWriter};
use crate::{
    DeviceHandler, NativeBrowserProviderConnection, NativeBrowserProviderWriter, SurfaceSession,
};
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

/// Trusted-local final poll vocabulary. Only DeviceHandler constructs the
/// implementation that owns the original runtime and native writer borrows.
/// Metadata is not authority; Store must re-intersect it in its own writer.
pub trait NativeBrowserProviderPoll {
    fn owner(&self) -> &str;
    fn executor(&self) -> &str;
    fn owner_generation(&self) -> u64;
    fn executor_generation(&self) -> u64;
    fn request(&self) -> Result<Value>;
    fn binding(&self) -> &crate::browser_work::BrowserBinding;
    fn sample(&self) -> Result<(Option<u64>, u64, u64)>;
    fn readiness(&self) -> Result<crate::browser_work::BrowserExecutionReadiness>;
    fn poll(
        &mut self,
        check: &dyn Fn(Option<u64>, u64, u64) -> Result<()>,
    ) -> Result<Poll<std::io::Result<bool>>>;
    /// Receiver-local Authority composition for a remote canonical Work Store.
    fn poll_receiver(
        &mut self,
        registration: &crate::browser_work::BrowserRegistration,
        origin_router: &SurfaceSession,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        check: &dyn Fn(Option<u64>, u64, u64) -> Result<()>,
    ) -> Result<Poll<std::io::Result<bool>>>;
}
impl RuntimeService {
    /// Recover the destination from authenticated native ingress in the original
    /// WAL instance, never from an approval, provider alias or remote reply.
    pub fn original_browser_provider_destination(
        &self,
        action: &Value,
    ) -> Result<&crate::browser_work::BrowserProviderDestination> {
        let args = &action["args"];
        let request = args["request"].as_str().ok_or("permission_denied")?;
        let original = self
            .state
            .dispatches
            .get(request)
            .ok_or("permission_denied")?;
        let pin = original
            .browser_origin
            .as_ref()
            .ok_or("permission_denied")?;
        let call = args["call"].as_str().ok_or("permission_denied")?;
        let ingress = self
            .state
            .browser_custody
            .native_provider_calls
            .get(call)
            .ok_or("permission_denied")?;
        let envelope: Value = coglet_types::decode_profile(
            &hex::decode(&original.envelope_hex).map_err(|_| "permission_denied")?,
        )?
        .deserialized()
        .map_err(|_| "permission_denied")?;
        if envelope["body"]["action"] != *action
            || original.intent["args"] != *args
            || Some(&ingress.instance) != self.policy_instance.as_ref()
            || args["turn"] != ingress.turn
            || args["epoch"] != ingress.epoch
            || action["correlation_id"] != ingress.correlation
            || pin.speech_source != ingress.source
            || pin.speech_epoch != ingress.source_epoch
            || ingress.arguments_sha256
                != digest(&cbor(&json!({"app":args["app"],"request":args["text"]}))?)
        {
            return Err("permission_denied".into());
        }
        Ok(&ingress.destination)
    }

    pub fn check_installed_browser_disclosure(
        &self,
        request: &str,
        destination: &crate::browser_work::BrowserProviderDestination,
    ) -> Result<()> {
        self.check_browser_provider_disclosure(
            request,
            destination,
            self.supervised_clock_mapping()?.0,
        )
    }
    pub(crate) fn native_provider_store_request(&self, request: &str) -> Result<Value> {
        self.state
            .dispatches
            .get(request)
            .map(|d| d.intent["args"].clone())
            .ok_or_else(|| "permission_denied".into())
    }
    pub(crate) fn native_provider_store_readiness(
        &self,
        identity: &crate::browser_work::BrowserProviderPollIdentity,
    ) -> Result<crate::browser_work::BrowserExecutionReadiness> {
        // A fixed public refusal needs no private execution consent; it still
        // cannot replace the request's original retained registration.
        let work = self
            .state
            .browser_custody
            .work
            .get(&identity.request)
            .ok_or("permission_denied")?;
        if work.request_digest != identity.request_digest
            || work.correlation != identity.correlation
            || work.registration.binding != identity.origin.binding
        {
            return Err("permission_denied".into());
        }
        Ok(crate::browser_work::BrowserExecutionReadiness {
            pin: work.registration.clone(),
            sampled_at: self.supervised_clock_mapping()?.0,
            request: Some(identity.request.clone()),
        })
    }
}

/// IDs and original source-position metadata, returned only AFTER atomic WAL
/// admission for the SDK's suspended ingress reservation acknowledgement. This
/// copy is neither an opaque ingress receipt nor execution/disclosure authority;
/// only the installed trusted host may forward it to that same SDK incarnation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBrowserSpeechWork {
    pub owner: String,
    pub turn: String,
    pub call: String,
    pub epoch: u64,
    pub source: String,
    pub source_grant_epoch: u64,
    pub sequence: u64,
    pub logical_time: u64,
    pub correlation_id: String,
    pub name: &'static str,
}
struct Call {
    work: NativeBrowserSpeechWork,
    receipt: Option<NativeBrowserCallReceipt>,
    proof: Option<NativeBrowserRequestProof>,
    terminal: bool,
}

impl Call {
    // Keep shared and exclusive borrows intact while applying the same fence.
    fn current<C: Borrow<Self>>(call: Option<C>) -> Result<C> {
        call.filter(|c| !c.borrow().terminal)
            .ok_or_else(|| "permission_denied".into())
    }

    fn matches(&self, args: &Value) -> bool {
        args["call"] == self.work.call
            && args["turn"] == self.work.turn
            && args["epoch"] == self.work.epoch
    }

    fn terminal_action(&self, service: &RuntimeService) -> Result<Option<String>> {
        let mut ids = service
            .state
            .runtime
            .pending_actions
            .iter()
            .filter(|(_, a)| a["capability"] == "speech.work_result" && self.matches(&a["args"]))
            .map(|(id, _)| id.clone());
        let first = ids.next();
        if ids.next().is_some() {
            return Err("permission_denied".into());
        }
        Ok(first)
    }
}

/// One connection incarnation; no reconnect, generated identities, automatic
/// enrollment, consent provisioning, queued result Values or public raw writer.
/// The host must serialize speech source sequence reservation with its SDK pump.
/// An admission error burns the connection, including uncertain WAL errors.
/// RuntimeHost must NOT enable browser work merely because this owner exists:
/// the installed consumer/Store/typed actuator join must also be qualified.
pub struct InstalledBrowserProvider {
    pub(super) handler: DeviceHandler,
    pub(super) owner: String,
    pub(super) connection: NativeBrowserProviderConnection,
    pub(super) control_incarnation: Arc<()>,
    calls: BTreeMap<String, Call>,
}
impl InstalledBrowserProvider {
    // Resolve on each operation: a previously attached service is not authority
    // for a replacement or retired owner.
    pub(super) fn service(
        handler: &DeviceHandler,
        owner: &str,
    ) -> Result<Arc<Mutex<RuntimeService>>> {
        handler
            .share_service(owner)
            .ok_or_else(|| "unavailable".into())
    }

    pub fn attach(
        handler: DeviceHandler,
        owner: String,
        connection: NativeBrowserProviderConnection,
    ) -> Result<Self> {
        if !coglet_types::browser_work::principal(&owner, "coglet:") {
            return Err("invalid_argument: native browser owner".into());
        }
        let service = handler
            .share_service(&owner)
            .ok_or("unavailable: signed owner not running")?;
        {
            let s = service.lock().map_err(|_| "unavailable")?;
            s.require_managed_running()?;
            s.supervised_clock_mapping()?;
            if s.state.runtime.manifest["id"] != owner {
                return Err("permission_denied".into());
            }
        }
        Ok(Self {
            handler,
            owner,
            connection,
            control_incarnation: Arc::new(()),
            calls: BTreeMap::new(),
        })
    }

    /// Receive ordinary original authenticated provider traffic. Parsing call
    /// arguments and generating local IDs remains exclusively in the TLS owner.
    pub fn receive_text(&mut self) -> std::io::Result<Option<String>> {
        self.connection.receive_text()
    }

    /// Bounded local driver inventory. IDs originate only in this connection's
    /// committed admissions; no provider arguments, result bodies or authority
    /// escape. Terminal reservations are excluded, including uncertain writes.
    pub fn pending_calls(&self) -> Vec<String> {
        self.calls
            .iter()
            .filter(|(_, call)| !call.terminal)
            .map(|(id, _)| id.clone())
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn admit_original_call(
        &mut self,
        speech: &SurfaceSession,
        provider_call: &str,
        turn: &str,
        epoch: u64,
        seq: u64,
        logical_time: u64,
        correlation: &str,
    ) -> Result<NativeBrowserSpeechWork> {
        let result = (|| {
            if self.calls.len() >= 128 || self.calls.values().filter(|c| !c.terminal).count() >= 4 {
                return Err("resource_exhausted".into());
            }
            let original = self
                .connection
                .take_original_call(provider_call)
                .map_err(|_| "permission_denied")?;
            let service = Self::service(&self.handler, &self.owner)?;
            let mut service = service.lock().map_err(|_| "unavailable")?;
            let now = service.supervised_clock_mapping()?.0;
            let receipt = service.admit_native_browser_provider_call(
                speech,
                original,
                turn,
                epoch,
                seq,
                logical_time,
                correlation,
                now,
            )?;
            let work = NativeBrowserSpeechWork {
                owner: self.owner.clone(),
                turn: turn.into(),
                call: receipt.call().into(),
                epoch,
                source: speech.surface().into(),
                source_grant_epoch: speech.grant_epoch(),
                sequence: seq,
                logical_time,
                correlation_id: correlation.into(),
                name: "face.do",
            };
            if self.calls.contains_key(&work.call) {
                return Err("permission_denied".into());
            }
            self.calls.insert(
                work.call.clone(),
                Call {
                    work: work.clone(),
                    receipt: Some(receipt),
                    proof: None,
                    terminal: false,
                },
            );
            Ok(work)
        })();
        if result.is_err() {
            self.connection.close();
        }
        result
    }

    /// Discover ONLY an actual committed and prepared compiled Face request for
    /// this original call. No caller request ID, arguments, action or report.
    /// None means Face has not produced/prepared its ordinary request yet.
    pub fn bind_committed_request(&mut self, call: &str) -> Result<Option<String>> {
        let c = Call::current(self.calls.get_mut(call))?;
        if let Some(proof) = &c.proof {
            return Ok(Some(proof.identity.request.clone()));
        }
        let service = Self::service(&self.handler, &self.owner)?;
        let service = service.lock().map_err(|_| "unavailable")?;
        let mut ids = service
            .state
            .dispatches
            .iter()
            .filter(|(_, d)| d.operation() == "intent.request" && c.matches(&d.intent["args"]))
            .map(|(id, _)| id.clone());
        let Some(id) = ids.next() else {
            return Ok(None);
        };
        if ids.next().is_some() {
            self.connection.close();
            return Err("permission_denied".into());
        }
        let receipt = c.receipt.take().ok_or("permission_denied")?;
        match service.bind_native_browser_provider_request(receipt, &id) {
            Ok(proof) => {
                c.proof = Some(proof);
                Ok(Some(id))
            }
            Err(e) => {
                c.terminal = true;
                self.connection.close();
                Err(e)
            }
        }
    }

    /// Actual original authenticated destination metadata for a SEPARATE explicit
    /// administrator disclosure decision. Reading it creates no consent or lease.
    pub fn destination(
        &self,
        call: &str,
    ) -> Result<&crate::browser_work::BrowserProviderDestination> {
        let c = Call::current(self.calls.get(call))?;
        Ok(&c.proof.as_ref().ok_or("unavailable")?.identity.destination)
    }

    /// Metadata-only readiness for the original call. Does not reserve a result,
    /// disclose its payload, acknowledge delivery or grant provider permission.
    pub fn terminal_pending(&self, call: &str) -> Result<bool> {
        let c = Call::current(self.calls.get(call))?;
        let service = Self::service(&self.handler, &self.owner)?;
        let service = service.lock().map_err(|_| "unavailable")?;
        let Some(action) = c.terminal_action(&service)? else {
            return Ok(false);
        };
        // A rejected success can remain pending until the next compiled wake.
        // It is not readiness for the separately generated fixed public failure.
        let denied = c.proof.as_ref().is_some_and(|proof| {
            service
                .state
                .browser_custody
                .denied_results
                .contains_key(&proof.identity.request)
        });
        let args = &service.state.runtime.pending_actions[&action]["args"];
        Ok(!denied
            || (args["status"] == "failed"
                && args["value"]
                    == serde_json::json!({"code":"permission_denied","message":"work failed","retryable":false})))
    }

    /// Pre-reservation driver readiness, NOT a publication lease. An undecided
    /// or denied disclosure stays pending until an explicit administrator grant
    /// or `refuse_denied_terminal` decision. Only the compiled fixed refusal
    /// after that decision can use the no-private-disclosure path. Every final
    /// physical poll independently rechecks current authority.
    pub fn terminal_disclosure_ready(&self, call: &str) -> Result<bool> {
        let c = Call::current(self.calls.get(call))?;
        let proof = c.proof.as_ref().ok_or("unavailable: request not bound")?;
        let service = Self::service(&self.handler, &self.owner)?;
        let service = service.lock().map_err(|_| "unavailable")?;
        let now = service.supervised_clock_mapping()?.0;
        Ok(service
            .state
            .browser_custody
            .denied_results
            .contains_key(&proof.identity.request)
            || service
                .check_browser_provider_disclosure(
                    &proof.identity.request,
                    &proof.identity.destination,
                    now,
                )
                .is_ok())
    }

    /// Reserve ONLY the actual compiled Face's original pending terminal. The
    /// result/report checks and independent disclosure remain in RuntimeService;
    /// this owner accepts no result payload and does not create a success.
    /// None is delayed completion, never a `started` result. Denial is not silently
    /// converted into a terminal: explicit refusal requires the separate method.
    pub fn prepare_terminal<'a>(
        &'a mut self,
        call: &str,
        speech: &'a SurfaceSession,
    ) -> Result<Option<InstalledBrowserPublication<'a>>> {
        let c = Call::current(self.calls.get_mut(call))?;
        let proof = c.proof.as_ref().ok_or("unavailable: request not bound")?;
        let service = Self::service(&self.handler, &self.owner)?;
        let mut service = service.lock().map_err(|_| "unavailable")?;
        let action = c.terminal_action(&service)?;
        let Some(action) = action else {
            return Ok(None);
        };
        let now = service.supervised_clock_mapping()?.0;
        let prepare = if service
            .state
            .browser_custody
            .denied_results
            .contains_key(&proof.identity.request)
        {
            RuntimeService::prepare_browser_provider_permission_failure
        } else {
            RuntimeService::prepare_browser_provider_result
        };
        let attempt = prepare(
            &mut service,
            speech,
            &proof.identity.request,
            &action,
            &proof.identity.destination,
            now,
        )?;
        drop(service);
        // After reservation, every failure is uncertain and non-replaceable.
        c.terminal = true;
        let writer = self
            .connection
            .bind_original_call(c.proof.take().ok_or("permission_denied")?)
            .map_err(|_| "unavailable")?;
        Ok(Some(InstalledBrowserPublication {
            handler: &self.handler,
            control_incarnation: self.control_incarnation.clone(),
            work: &c.work,
            speech,
            attempt,
            writer,
        }))
    }

    /// Refuse only actual independent disclosure denial for a NEVER-reserved
    /// success. Compiled Face must process the retained rejection and emit its
    /// fixed failure before prepare_terminal can reserve that failure.
    pub fn refuse_denied_terminal(&mut self, call: &str, speech: &SurfaceSession) -> Result<()> {
        let c = Call::current(self.calls.get(call))?;
        let proof = c.proof.as_ref().ok_or("unavailable")?;
        let service = Self::service(&self.handler, &self.owner)?;
        let mut service = service.lock().map_err(|_| "unavailable")?;
        let now = service.supervised_clock_mapping()?.0;
        if service
            .check_browser_provider_disclosure(
                &proof.identity.request,
                &proof.identity.destination,
                now,
            )
            .is_ok()
        {
            return Err("permission_denied: disclosure has not been denied".into());
        }
        let action = c.terminal_action(&service)?;
        let action = action.ok_or("unavailable")?;
        service.reject_browser_result_disclosure(speech, &proof.identity.request, &action, now)
    }

    /// Close is a publication fence, not ordinary cancellation or rollback. The
    /// installed lifecycle owner must fence runtime work BEFORE sending cancel.
    pub fn close(&mut self) {
        self.connection.close();
    }
}

/// Exclusive original final writer borrow. No public raw bytes/result Value,
/// ordinary provider send, connection adoption or successor-connection replay.
/// Dropping an incomplete publication destroys ciphertext and TCP-shuts down.
pub struct InstalledBrowserPublication<'a> {
    handler: &'a DeviceHandler,
    control_incarnation: Arc<()>,
    work: &'a NativeBrowserSpeechWork,
    speech: &'a SurfaceSession,
    attempt: BrowserProviderAttempt,
    writer: NativeBrowserProviderWriter<'a>,
}
impl InstalledBrowserPublication<'_> {
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn test_ciphertext_written(&self) -> usize {
        self.writer.test_ciphertext_written()
    }
    /// Consume only completed original final-writer custody, never reservation
    /// or send-only acknowledgement. This token is local and non-constructible.
    pub fn into_terminal_receipt(self) -> Result<crate::NativeBrowserTerminalReceipt> {
        if self.attempt.abandoned || self.attempt.written != self.attempt.frames.len() {
            return Err("unavailable: original publication incomplete".into());
        }
        Ok(crate::NativeBrowserTerminalReceipt {
            work: self.work.clone(),
            incarnation: self.control_incarnation.clone(),
        })
    }
    pub fn work(&self) -> &NativeBrowserSpeechWork {
        self.work
    }
    pub fn finished(&self) -> bool {
        self.attempt.finished()
    }
    /// Readiness carries NO permission. Every following progress poll re-enters
    /// BOTH current signed delegations and independent runtime authority.
    pub fn wait_writable(&self, timeout: Duration) -> std::io::Result<bool> {
        self.writer.wait_writable(timeout)
    }
    /// No standalone installed poll: runtime authority alone cannot substitute
    /// for the selected Store pair's current grant/ticket/catalog/cancel fence.
    pub fn poll(&mut self, _cx: &mut Context<'_>) -> Result<Poll<std::io::Result<bool>>> {
        self.abort();
        Err("permission_denied: Store publication boundary required".into())
    }
    /// Trusted-local Store composition only. The callback must hold its sole
    /// IMMEDIATE writer and both verified temporal windows through `poll.poll`.
    pub fn poll_with_store_boundary(
        &mut self,
        cx: &mut Context<'_>,
        apply: impl FnOnce(&mut dyn NativeBrowserProviderPoll) -> Result<Poll<std::io::Result<bool>>>,
    ) -> Result<Poll<std::io::Result<bool>>> {
        self.handler.with_native_browser_provider_poll(
            &self.work.owner,
            self.speech,
            &mut self.attempt,
            &mut self.writer,
            cx,
            apply,
        )
    }
    pub fn abort(&mut self) {
        self.writer.abort();
    }
}
