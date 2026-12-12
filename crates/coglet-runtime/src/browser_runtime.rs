//! Explicit local browser-work custody, with no transport or default activation.
use super::*;
use crate::SurfaceSession;
use crate::browser_work::{
    AssignmentReceiptData, BrowserAdmission, BrowserAssignmentReceipt, BrowserConfig,
    BrowserDispatchAttempt, BrowserDispatchWritePermit, BrowserExecutionReadiness,
    BrowserRegistration, check_browser_grants,
};
use coglet_types::browser_work::{KEEP_REASON, SUMMARY, TASK_LABEL, command_url};
const CONFIG: &str = "/code/browser-work/config.json";
#[cfg(all(test, feature = "private-ownership-foundation"))]
#[path = "browser_custody_tests.rs"]
mod tests;
impl<'a> BrowserDispatchWritePermit<'a> {
    /// Retain the actual original Face runtime/session alongside the consumer
    /// borrow through final syscall publication. This grants no new authority.
    pub fn with_origin(
        mut self,
        origin: &'a RuntimeService,
        router: &'a SurfaceSession,
    ) -> Result<Self> {
        let time = origin.supervised_clock_mapping()?.0;
        origin.check_browser_origin_work(router, &self.request, time)?;
        let original = origin
            .state
            .dispatches
            .get(&self.request)
            .ok_or("original request missing")?;
        let work = self
            .runtime
            .state
            .browser_custody
            .work
            .get(&self.request)
            .ok_or("browser work missing")?;
        if original.intent["args"] != work.request
            || original.intent["correlation_id"] != work.correlation
            || origin.state.runtime.manifest["id"] != work.request["owner"]
            || original
                .browser_origin
                .as_ref()
                .is_none_or(|pin| pin.binding != *self.registration.binding())
        {
            return Err("permission_denied: original Face work differs".into());
        }
        self.origin = Some((origin, router, time));
        Ok(self)
    }
    pub(crate) fn check_bytes(&self, bytes: &[u8]) -> Result<()> {
        use sha2::{Digest, Sha256};
        if <[u8; 32]>::from(Sha256::digest(bytes)) != self.expected {
            return Err("permission_denied: original browser permit bytes differ".into());
        }
        Ok(())
    }
    pub(crate) fn check_current(&self) -> Result<()> {
        let now = self.runtime.supervised_clock_mapping()?.0;
        if now < self.sampled_at || self.runtime.policy_instance.as_ref() != Some(&self.instance) {
            return Err("permission_denied: original browser instance retired".into());
        }
        // Minting performed the full registration/config/digest/byte checks.
        // These SAME immutable runtime/session borrows remain held, so those
        // facts cannot change during the gate wait. Recheck live authority and
        // temporal predicates here without re-decoding config/wasm/envelopes or
        // acquiring the runtime mutex already held by the supervisor.
        self.runtime.require_managed_running()?;
        let work = self
            .runtime
            .state
            .browser_custody
            .work
            .get(&self.request)
            .ok_or("unavailable: original browser work missing")?;
        let grant = self
            .runtime
            .state
            .browser_custody
            .private_execution
            .get(&self.request)
            .ok_or("permission_denied: original private execution missing")?;
        let dispatch = self
            .runtime
            .state
            .dispatches
            .get(&self.action)
            .ok_or("unavailable: original browser dispatch missing")?;
        check_browser_grants(
            self.registration,
            self.router,
            &work.config.router_source,
            work.router_epoch,
            self.browser,
            work.browser_epoch,
            now,
        )?;
        if work.fenced
            || grant.revoked
            || Some(&grant.instance) != self.runtime.policy_instance.as_ref()
            || now < work.admitted_at
            || now < grant.approved_at
            || self.runtime.surface_epoch(self.router.surface()) != work.router_epoch
            || self.runtime.surface_epoch(self.browser.surface()) != work.browser_epoch
        {
            return Err("permission_denied: original browser authority fenced".into());
        }
        // Re-sample immediately before the syscall using the actual retained
        // work/action records, never a caller limit or projected Instant.
        let fresh = self.runtime.supervised_clock_mapping()?.0;
        check_browser_grants(
            self.registration,
            self.router,
            &work.config.router_source,
            work.router_epoch,
            self.browser,
            work.browser_epoch,
            fresh,
        )?;
        dispatch.check_browser_poll_authority(&self.request, fresh)?;
        if fresh < now
            || work.request["deadline"].as_u64().is_none_or(|d| fresh >= d)
            || dispatch.intent["deadline"]
                .as_u64()
                .is_none_or(|d| fresh >= d)
        {
            return Err("permission_denied: original browser deadline fenced".into());
        }
        if let Some((origin, router, sampled)) = self.origin {
            let time = origin.supervised_clock_mapping()?.0;
            let original = origin
                .state
                .dispatches
                .get(&self.request)
                .ok_or("original request missing")?;
            let pin = original
                .browser_origin
                .as_ref()
                .ok_or("original pin missing")?;
            origin.require_managed_running()?;
            router.check_transport_authority()?;
            router.authorize(
                work.request["owner"].as_str().ok_or("owner missing")?,
                "intent.report",
                "event",
                time,
            )?;
            if time < sampled
                || origin.code_pending()
                || original.stopped
                || origin
                    .state
                    .browser_custody
                    .retired_reports
                    .contains(&self.request)
                || origin.surface_epoch(&pin.speech_source) != pin.speech_epoch
                || origin.surface_epoch(router.surface()) != pin.router_epoch
                || work.request["deadline"].as_u64().is_none_or(|d| time >= d)
            {
                return Err("permission_denied: original Face publication fenced".into());
            }
        }
        Ok(())
    }
}
impl RuntimeService {
    /// Bind native socket publication to the real original attempt, while the
    /// supervisor retains runtime/session custody through its Store poll.
    /// Missing or invalid native clock mappings fail closed (no logical fallback).
    pub fn browser_dispatch_write_permit<'a>(
        &'a self,
        registration: &'a BrowserRegistration,
        router: &'a SurfaceSession,
        browser: &'a SurfaceSession,
        attempt: &mut BrowserDispatchAttempt,
    ) -> Result<BrowserDispatchWritePermit<'a>> {
        use sha2::{Digest, Sha256};
        let now = self.supervised_clock_mapping()?.0;
        let mut expected = [0; 32];
        let _ = self.poll_browser_work_dispatch(
            registration,
            router,
            browser,
            attempt,
            now,
            |bytes| {
                expected = Sha256::digest(bytes).into();
                std::task::Poll::Pending
            },
        )?;
        Ok(BrowserDispatchWritePermit {
            runtime: self,
            registration,
            router,
            browser,
            request: attempt.request.clone(),
            action: attempt.action.clone(),
            instance: attempt.instance.clone(),
            expected,
            sampled_at: now,
            written: attempt.written,
            origin: None,
        })
    }
    /// Original authenticated assignment, for same-writer host tuple comparison.
    /// This copy is not an execution or publication permit.
    pub fn browser_work_request(&self, request: &str) -> Result<Value> {
        self.state
            .browser_custody
            .work
            .get(request)
            .map(|w| w.request.clone())
            .ok_or_else(|| "unavailable: browser work custody missing".into())
    }
    /// Historical receiver admission only. No current readiness check is made:
    /// reconciliation must work after restart/revoke without granting new entry.
    /// Old WAL custody without this tombstone is deliberately not an ack.
    pub fn browser_assignment_receipt(&self, request: &str) -> Result<BrowserAssignmentReceipt> {
        let receipt = self
            .state
            .browser_custody
            .work
            .get(request)
            .and_then(|work| work.assignment_receipt.as_ref())
            .ok_or("unavailable: no retained browser receiver acknowledgement")?;
        Ok(BrowserAssignmentReceipt {
            tuple: receipt.tuple.clone(),
            request_digest: receipt.request_digest.clone(),
            correlation: receipt.correlation.clone(),
            event_sha256: receipt.event_sha256.clone(),
            source: receipt.source.clone(),
            grant_epoch: receipt.grant_epoch,
            registration: receipt.registration.clone(),
        })
    }
    /// Compare against actual authenticated installed history, never a config claim.
    pub fn check_browser_registration(&self, registration: &BrowserRegistration) -> Result<()> {
        let b = registration.binding();
        let (files, revision, generation) = self.managed_patch_basis()?;
        if self.code_pending()
            || !b.valid()
            || self.state.runtime.manifest["id"] != b.browser_executor
            || revision != registration.revision()
            || generation != registration.code_generation()
            || digest(&crate::cbor(&self.managed_code_history()?)?) != registration.history_digest
            || digest(
                &hex::decode(files.get("bin/step.wasm").ok_or("missing executable")?)
                    .map_err(|_| "invalid executable")?,
            ) != b.wasm_sha256
        {
            return Err("permission_denied: stale browser registration".into());
        }
        Ok(())
    }
    pub(super) fn browser_config(
        &self,
        registration: &BrowserRegistration,
    ) -> Result<BrowserConfig> {
        self.check_browser_registration(registration)?;
        let encoded = self
            .state
            .runtime
            .files
            .files()
            .get(CONFIG)
            .ok_or("unavailable: browser configuration missing")?;
        let raw = hex::decode(encoded).map_err(|_| "invalid_argument: browser configuration")?;
        if raw.len() > 16384 || raw.iter().find(|b| !b" \r\n\t".contains(b)) != Some(&b'{') {
            return Err("invalid_argument: browser configuration".into());
        }
        let c: BrowserConfig =
            serde_json::from_slice(&raw).map_err(|_| "invalid_argument: browser configuration")?;
        if c.binding != *registration.binding()
            || !coglet_types::browser_work::principal(&c.owner, "coglet:")
            || c.owner == c.binding.browser_executor
            || !coglet_types::browser_work::principal(&c.router_source, "surface:")
            || c.router_source == c.binding.browser_adapter
            || c.origins.is_empty()
            || c.origins.len() > 64
            || c.origins
                .iter()
                .any(|o| !c.permits(&format!("{o}/")) || o[8..].contains('/'))
        {
            return Err("unavailable: browser configuration binding mismatch".into());
        }
        Ok(c)
    }
    /// Sticky containment only: this grants no export, operation or enrollment.
    /// Existing owner-only runtime storage/receipt machinery is reused; debug,
    /// trace and log exports are refused rather than invented private authority.
    pub fn install_browser_work_boundary(
        &mut self,
        registration: &BrowserRegistration,
    ) -> Result<()> {
        if !cfg!(feature = "private-ownership-foundation") {
            return Err("unavailable: browser private containment not built".into());
        }
        self.browser_config(registration)?;
        let mut next = self.state.clone();
        if next
            .browser_custody
            .pin
            .as_ref()
            .is_some_and(|p| *p != registration.pin())
        {
            return Err("permission_denied: protected browser runtime cannot be rebound".into());
        }
        next.browser_custody.pin = Some(registration.pin());
        next.browser_custody.config_sha256 =
            Some(digest(self.state.runtime.files.files()[CONFIG].as_bytes()));
        next.browser_custody.contained = true;
        self.commit_dispatch(next)
    }
    /// Call inside the WorkRouter writer. A snapshot is not a reusable lease.
    pub fn browser_execution_readiness(
        &self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        now: u64,
    ) -> Result<BrowserExecutionReadiness> {
        if !cfg!(feature = "private-ownership-foundation") || !self.state.browser_custody.contained
        {
            return Err("unavailable: browser private containment missing".into());
        }
        self.require_managed_running()?;
        if self.state.browser_custody.pin.as_ref() != Some(&registration.pin()) {
            return Err("permission_denied: protected browser registration changed".into());
        }
        let c = self.browser_config(registration)?;
        check_browser_grants(
            registration,
            router,
            &c.router_source,
            router.grant_epoch(),
            browser,
            browser.grant_epoch(),
            now,
        )?;
        if self.surface_epoch(router.surface()) != router.grant_epoch()
            || self.surface_epoch(browser.surface()) != browser.grant_epoch()
            || self.catalog.operation_pin("intent.assign")
                != Some(c.binding.intent_catalog_sha256.as_str())
            || self.catalog.operation_pin("browser.open")
                != Some(c.binding.browser_catalog_sha256.as_str())
        {
            return Err("permission_denied: browser runtime link epoch or catalog".into());
        }
        Ok(BrowserExecutionReadiness {
            pin: registration.pin(),
            sampled_at: now,
            request: None,
        })
    }
    /// Current original-work authority, distinct from installation readiness and
    /// historical evidence. Obtain under the final writer for each actual poll.
    pub fn browser_work_readiness(
        &self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        request: &str,
        now: u64,
    ) -> Result<BrowserExecutionReadiness> {
        let mut ready = self.browser_execution_readiness(registration, router, browser, now)?;
        let work = self
            .state
            .browser_custody
            .work
            .get(request)
            .ok_or("unavailable: original browser work missing")?;
        self.check_browser_private_execution(
            registration,
            router,
            browser,
            &work.request,
            &work.correlation,
            now,
        )?;
        if work.fenced
            || work.registration != registration.pin()
            || work.config != self.browser_config(registration)?
            || work.router_epoch != router.grant_epoch()
            || work.browser_epoch != browser.grant_epoch()
            || now < work.admitted_at
            || work.request["deadline"].as_u64().is_none_or(|d| now >= d)
        {
            return Err("permission_denied: original browser work fenced".into());
        }
        ready.request = Some(request.to_owned());
        Ok(ready)
    }
    /// Admit an authenticated ordinary assignment; custody must precede entry.
    /// A crash between the event frame and custody frame leaves no entry permit.
    pub fn admit_browser_work(
        &mut self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        event: &Value,
        now: u64,
    ) -> Result<()> {
        self.browser_execution_readiness(registration, router, browser, now)?;
        let c = self.browser_config(registration)?;
        let request = &event["payload"];
        self.catalog
            .check("intent.assign", "event", false, request)?;
        let id = request["request"]
            .as_str()
            .ok_or("invalid_argument: request")?;
        let deadline = request["deadline"]
            .as_u64()
            .ok_or("invalid_argument: deadline")?;
        let correlation = event["correlation_id"]
            .as_str()
            .ok_or("invalid_argument: correlation")?;
        crate::validate("correlation-id", &json!(correlation))?;
        let url = request["text"]
            .as_str()
            .and_then(command_url)
            .ok_or("invalid_argument: browser vocabulary")?;
        if event["kind"] != "intent.assign"
            || event["source"] != c.router_source
            || request["kind"] != "do"
            || request["app"] != "browser"
            || request["owner"] != c.owner
            || request["executor"] != c.binding.browser_executor
            || request["epoch"].as_u64().is_none_or(|v| v == 0)
            || deadline <= now
            || deadline - now > 30_000_000
            || !c.permits(url)
            || cbor(request)?.len() > 8192
        {
            return Err("permission_denied: browser assignment tuple, origin or deadline".into());
        }
        self.check_browser_private_execution(
            registration,
            router,
            browser,
            request,
            correlation,
            now,
        )?;
        let d = digest(&cbor(request)?);
        if let Some(old) = self.state.browser_custody.work.get(id) {
            return if old.request_digest == d
                && old.correlation == correlation
                && old.registration == registration.pin()
            {
                Ok(()) // exact metadata retry, never a second event or fresh effect
            } else {
                Err("conflict: original browser assignment differs".into())
            };
        }
        if self.state.browser_custody.work.len() >= 128 {
            return Err("resource_exhausted: browser work ledger full".into());
        }
        let mut tuple = request.clone();
        for field in ["kind", "app", "text"] {
            tuple
                .as_object_mut()
                .ok_or("invalid_argument: assignment tuple")?
                .remove(field);
        }
        let assignment_receipt = AssignmentReceiptData {
            tuple,
            request_digest: d.clone(),
            correlation: correlation.to_owned(),
            event_sha256: digest(&cbor(event)?),
            source: router.surface().to_owned(),
            grant_epoch: router.grant_epoch(),
            registration: registration.pin(),
        };
        let admission = BrowserAdmission {
            registration: registration.pin(),
            config: c,
            request: request.clone(),
            request_digest: d,
            correlation: correlation.to_owned(),
            router_epoch: router.grant_epoch(),
            browser_epoch: browser.grant_epoch(),
            admitted_at: now,
            open: None,
            keep: None,
            fenced: false,
            assignment_receipt: Some(assignment_receipt),
        };
        // The authenticated wake, source high-water and effect-entry custody
        // must commit together. Two commits can strand a queued assignment with
        // no custody, while the sequence ledger refuses its identical retry.
        self.record_surface_event_joined(router, event, now, |next| {
            let queued = next.router.entries().any(|(_, e)| e == event);
            if !queued {
                return Err("permission_denied: browser assignment was not queued".into());
            }
            next.browser_custody.work.insert(id.to_owned(), admission);
            Ok(())
        })?;
        Ok(())
    }
    pub fn refuse_browser_work_dispatch(
        &mut self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
    ) -> Result<()> {
        self.browser_work_readiness(registration, router, browser, request, now)?;
        let work = self
            .state
            .browser_custody
            .work
            .get(request)
            .ok_or("permission_denied")?;
        let intent = self
            .state
            .runtime
            .pending_actions
            .get(action)
            .filter(|intent| {
                matches!(
                    intent["capability"].as_str(),
                    Some("browser.open" | "browser.keep")
                ) && intent["correlation_id"] == work.correlation
                    && intent["deadline"] == work.request["deadline"]
                    && !self.state.dispatches.contains_key(action)
            })
            .ok_or("permission_denied")?
            .clone();
        self.reject_undispatched(&intent, now, "permission_denied")
    }

    /// Host calls only under the original WorkRouter writer/current owner fence.
    /// Bytes are emitted once. A retained ID is audit/reconciliation, NOT resend.
    pub fn prepare_browser_work_dispatch(
        &mut self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        request_id: &str,
        action_id: &str,
        now: u64,
    ) -> Result<BrowserDispatchAttempt> {
        let instance = self
            .policy_instance
            .clone()
            .ok_or("unavailable: live runtime instance missing")?;
        self.browser_work_readiness(registration, router, browser, request_id, now)?;
        let mut work = self
            .state
            .browser_custody
            .work
            .get(request_id)
            .cloned()
            .ok_or("unavailable: browser assignment custody missing")?;
        let c = self.browser_config(registration)?;
        if work.fenced
            || work.registration != registration.pin()
            || work.config != c
            || work.router_epoch != router.grant_epoch()
            || work.browser_epoch != browser.grant_epoch()
            || now < work.admitted_at
            || work.request["deadline"].as_u64().is_none_or(|d| now >= d)
        {
            return Err("permission_denied: original browser authority fenced".into());
        }
        if self.state.dispatches.contains_key(action_id) {
            return Err(
                "unavailable: retained browser dispatch is audit-only, effect unknown".into(),
            );
        }
        let action = self
            .state
            .runtime
            .pending_actions
            .get(action_id)
            .ok_or("unavailable: browser action not committed")?;
        if action["coglet"] != c.binding.browser_executor
            || action["correlation_id"] != work.correlation
            || action["deadline"] != work.request["deadline"]
        {
            return Err("permission_denied: browser action tuple mismatch".into());
        }
        let session = match action["capability"].as_str() {
            Some("browser.open") => {
                let url = work.request["text"]
                    .as_str()
                    .and_then(command_url)
                    .ok_or("invalid_argument: browser vocabulary")?;
                if work.open.is_some()
                    || action["args"] != json!({"url":url,"task_label":TASK_LABEL})
                {
                    return Err("permission_denied: browser open reservation or arguments".into());
                }
                work.open = Some(action_id.to_owned());
                browser
            }
            Some("browser.keep") => {
                let open_id = work
                    .open
                    .as_ref()
                    .ok_or("permission_denied: no original open")?;
                let opened = self
                    .state
                    .dispatches
                    .get(open_id)
                    .ok_or("unavailable: original open unknown")?;
                let outcome = opened.browser_success_result()?;
                if work.keep.is_some()
                    || !c.permits(outcome["url"].as_str().unwrap_or(""))
                    || action["args"] != json!({"tab_id":outcome["tab_id"],"why":KEEP_REASON})
                {
                    return Err(
                        "permission_denied: browser keep reservation, origin or arguments".into(),
                    );
                }
                work.keep = Some(action_id.to_owned());
                browser
            }
            Some("intent.complete") => {
                for key in [
                    "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                ] {
                    if action["args"][key] != work.request[key] {
                        return Err("permission_denied: browser completion tuple".into());
                    }
                }
                if action["args"]["status"] == "succeeded" {
                    if action["args"]["summary"] != SUMMARY || !action["args"]["error"].is_null() {
                        return Err("invalid_argument: browser success vocabulary".into());
                    }
                    self.browser_joined_evidence(registration, request_id, now)?;
                }
                router
            }
            _ => {
                return Err(
                    "permission_denied: browser consumer operation outside finite program".into(),
                );
            }
        };
        let payload = self.prepare_dispatch_with_browser(session, action_id, now, Some(work))?;
        // Own the complete ordinary socket frame before the first write. A caller
        // must not expose a header outside the writer fence or hand raw CBOR to
        // a buffered Link::send after that fence has been released.
        let len = u32::try_from(payload.len()).map_err(|_| "browser frame too large")?;
        let mut bytes = Vec::with_capacity(4 + payload.len());
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(&payload);
        Ok(BrowserDispatchAttempt {
            instance,
            surface: session.surface().to_owned(),
            request: request_id.to_owned(),
            action: action_id.to_owned(),
            bytes,
            written: 0,
            abandoned: false,
        })
    }
    /// Exactly one nonblocking write poll, called while the Store writer and
    /// both actual SurfaceSession/runtime owners remain held. A Pending poll
    /// releases custody; the next poll rechecks everything. Never creates a new
    /// attempt or restarts a partial write. Errors abandon the original token.
    #[allow(clippy::too_many_arguments)]
    pub fn poll_browser_work_dispatch(
        &self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        attempt: &mut BrowserDispatchAttempt,
        now: u64,
        poll: impl FnOnce(&[u8]) -> std::task::Poll<std::io::Result<usize>>,
    ) -> Result<std::task::Poll<std::io::Result<bool>>> {
        use std::task::Poll;
        if attempt.finished() || self.policy_instance.as_ref() != Some(&attempt.instance) {
            return Err("unavailable: original browser transport attempt retired".into());
        }
        let checked = (|| {
            self.browser_work_readiness(registration, router, browser, &attempt.request, now)?;
            let d = self
                .state
                .dispatches
                .get(&attempt.action)
                .ok_or("unavailable: original browser dispatch missing")?;
            let payload = d.browser_poll_bytes(&attempt.request, now)?;
            if attempt.surface != d.surface
                || attempt.bytes.get(4..) != Some(payload.as_slice())
                || attempt.bytes.get(..4) != Some((payload.len() as u32).to_be_bytes().as_slice())
            {
                return Err("permission_denied: original browser transport bytes differ".into());
            }
            Ok(())
        })();
        if let Err(e) = checked {
            attempt.abandoned = true;
            return Err(e);
        }
        match poll(&attempt.bytes[attempt.written..]) {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Ok(n)) if n > 0 && n <= attempt.bytes.len() - attempt.written => {
                attempt.written += n;
                Ok(Poll::Ready(Ok(attempt.finished())))
            }
            Poll::Ready(result) => {
                attempt.abandoned = true;
                Ok(Poll::Ready(Err(result.err().unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "browser transport made invalid progress",
                    )
                }))))
            }
        }
    }
    /// Fence first; original receipts remain audit facts and are never retargeted.
    pub fn fence_browser_work(&mut self, request: &str) -> Result<()> {
        let mut next = self.state.clone();
        let work = next
            .browser_custody
            .work
            .get_mut(request)
            .ok_or("unavailable: browser assignment missing")?;
        work.fenced = true;
        for d in next.dispatches.values_mut() {
            if d.browser_work
                .as_ref()
                .is_some_and(|w| w.request["request"] == request)
            {
                d.stopped = true;
            }
        }
        self.commit_dispatch(next)
    }
}
