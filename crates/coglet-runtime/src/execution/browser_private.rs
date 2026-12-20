//! Browser-specific private authority, distinct from containment, surface grants,
//! speech ownership and provider disclosure. Trusted-local administrator APIs
//! only: no guest, network, startup-config or receipt can provision these grants.
use super::*;
use crate::SurfaceSession;
use crate::browser_work::{BrowserPrivateExecution, BrowserRegistration};

fn denied() -> String {
    "permission_denied".into()
}

impl RuntimeService {
    /// Explicit administrator approval of ONE exact original browser assignment.
    /// This does not enqueue work, enroll a browser, grant an operation, or grant
    /// provider disclosure. Retries are identical-only; revocation is permanent.
    /// Call under the same runtime owner used for admission and effect polls.
    #[allow(clippy::too_many_arguments)]
    pub fn provision_browser_private_execution(
        &mut self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        assignment: &Value,
        now: u64,
    ) -> Result<()> {
        self.browser_execution_readiness(registration, router, browser, now)?;
        let config = self.browser_config(registration)?;
        let request = &assignment["payload"];
        self.catalog
            .check("intent.assign", "event", false, request)?;
        crate::validate("correlation-id", &assignment["correlation_id"])?;
        let url = request["text"]
            .as_str()
            .and_then(coglet_types::browser_work::command_url)
            .ok_or_else(denied)?;
        if assignment["kind"] != "intent.assign"
            || assignment["source"] != config.router_source
            || request["kind"] != "do"
            || request["app"] != "browser"
            || request["owner"] != config.owner
            || request["executor"] != config.binding.browser_executor
            || request["deadline"]
                .as_u64()
                .is_none_or(|d| d <= now || d - now > 30_000_000)
            || !config.permits(url)
        {
            return Err(denied());
        }
        let id = request["request"].as_str().ok_or_else(denied)?;
        if self.state.browser_custody.work.contains_key(id) {
            return Err(denied()); // cannot retroactively authorize admitted work
        }
        let grant = BrowserPrivateExecution {
            instance: self.policy_instance.clone().ok_or_else(denied)?,
            router_source: router.surface().into(),
            kind: crate::browser_work::BrowserPrivateAuthorityKind::Execution,
            registration: registration.pin(),
            config_sha256: self
                .state
                .browser_custody
                .config_sha256
                .clone()
                .ok_or_else(denied)?,
            request_digest: digest(&cbor(request)?),
            correlation: assignment["correlation_id"]
                .as_str()
                .ok_or_else(denied)?
                .into(),
            router_epoch: router.grant_epoch(),
            browser_epoch: browser.grant_epoch(),
            approved_at: now,
            revoked: false,
        };
        if let Some(old) = self.state.browser_custody.private_execution.get(id) {
            let mut retry = grant.clone();
            retry.approved_at = old.approved_at;
            return if old == &retry { Ok(()) } else { Err(denied()) };
        }
        if self.state.browser_custody.private_execution.len() >= 128 {
            return Err("resource_exhausted: browser authority ledger full".into());
        }
        let mut next = self.state.clone();
        next.browser_custody
            .private_execution
            .insert(id.into(), grant);
        self.commit_dispatch(next)
    }

    /// No reusable permit is returned. Invoke inside every actual execution
    /// writer/poll; the request digest binds owner/executor/turn/call/work epoch,
    /// deadline AND the exact URL/origin without retaining a second private URL.
    pub(super) fn check_browser_private_execution(
        &self,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        request: &Value,
        correlation: &str,
        now: u64,
    ) -> Result<()> {
        if !cfg!(feature = "private-ownership-foundation") {
            return Err(denied());
        }
        let id = request["request"].as_str().ok_or_else(denied)?;
        let grant = self
            .state
            .browser_custody
            .private_execution
            .get(id)
            .ok_or_else(denied)?;
        if grant.revoked
            || Some(&grant.instance) != self.policy_instance.as_ref()
            || grant.router_source != router.surface()
            || grant.config_sha256
                != digest(
                    self.state
                        .runtime
                        .files
                        .files()
                        .get("/code/browser-work/config.json")
                        .ok_or_else(denied)?
                        .as_bytes(),
                )
            || grant.kind != crate::browser_work::BrowserPrivateAuthorityKind::Execution
            || grant.registration != registration.pin()
            || Some(&grant.config_sha256) != self.state.browser_custody.config_sha256.as_ref()
            || grant.request_digest != digest(&cbor(request)?)
            || grant.correlation != correlation
            || grant.router_epoch != router.grant_epoch()
            || grant.browser_epoch != browser.grant_epoch()
            || now < grant.approved_at
            || request["deadline"].as_u64().is_none_or(|d| now >= d)
        {
            return Err(denied());
        }
        Ok(())
    }

    /// The authenticated browser outcome is retained as audit even when this
    /// check fails. Only a CURRENT exact-origin execution grant may materialize
    /// its private snapshot into the consumer's staged inbox.
    pub(super) fn browser_private_receipt_allowed(
        &self,
        work: &crate::browser_work::BrowserAdmission,
        operation: &str,
        outcome: &Value,
        now: u64,
    ) -> bool {
        let checked = (|| -> Result<()> {
            self.require_managed_running()?;
            let id = work.request["request"].as_str().ok_or_else(denied)?;
            let grant = self
                .state
                .browser_custody
                .private_execution
                .get(id)
                .ok_or_else(denied)?;
            let (_, revision, generation) = self.managed_patch_basis()?;
            if !cfg!(feature = "private-ownership-foundation")
                || grant.revoked
                || self.code_pending()
                || grant.kind != crate::browser_work::BrowserPrivateAuthorityKind::Execution
                || revision != grant.registration.revision
                || generation != grant.registration.code_generation
                || digest(&cbor(&self.managed_code_history()?)?)
                    != grant.registration.history_digest
                || self.state.runtime.manifest["id"] != grant.registration.binding.browser_executor
                || grant.router_source != work.config.router_source
                || grant.router_epoch != work.router_epoch
                || grant.browser_epoch != work.browser_epoch
                || Some(&grant.instance) != self.policy_instance.as_ref()
                || grant.registration != work.registration
                || grant.request_digest != work.request_digest
                || grant.correlation != work.correlation
                || grant.router_epoch != self.surface_epoch(&grant.router_source)
                || grant.browser_epoch
                    != self.surface_epoch(&work.registration.binding.browser_adapter)
                || now < grant.approved_at
                || work.request["deadline"].as_u64().is_none_or(|d| now >= d)
                || self
                    .state
                    .runtime
                    .files
                    .files()
                    .get("/code/browser-work/config.json")
                    .is_none_or(|encoded| digest(encoded.as_bytes()) != grant.config_sha256)
            {
                return Err(denied());
            }
            if operation == "browser.open"
                && outcome["status"] == "succeeded"
                && !outcome["result"]["url"]
                    .as_str()
                    .is_some_and(|url| work.config.permits(url))
            {
                return Err(denied());
            }
            Ok(())
        })();
        checked.is_ok()
    }

    /// Durable fence FIRST; cancel/reset is the caller's subsequent cleanup.
    /// Revoked grants remain tombstones; no regrant or replacement is permitted.
    /// Existing immutable receipts/private evidence are deliberately retained.
    pub fn revoke_browser_private_execution(&mut self, request: &str) -> Result<()> {
        let mut next = self.state.clone();
        let grant = next
            .browser_custody
            .private_execution
            .get_mut(request)
            .ok_or_else(denied)?;
        grant.revoked = true;
        if let Some(work) = next.browser_custody.work.get_mut(request) {
            work.fenced = true;
        }
        for dispatch in next.dispatches.values_mut() {
            if dispatch
                .browser_work
                .as_ref()
                .is_some_and(|w| w.request["request"] == request)
            {
                dispatch.stopped = true;
            }
        }
        self.commit_dispatch(next)
    }
}
