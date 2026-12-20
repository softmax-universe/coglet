//! Final original-call result transport. Trusted-local composition must hold the
//! original Store report writer during BOTH preparation and every write poll.
//! Queue admission is not provider acknowledgement; a lost cursor is not retried.
use super::*;
#[cfg(feature = "device")]
use crate::{
    SurfaceSession,
    browser_work::{BrowserDispatchAttempt, BrowserResultAttempt},
};
/// Runtime-local terminal vocabulary; not an intent or speech wire extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserTerminalReason {
    Completed,
    StoppedByUser,
    Refused,
    InferenceUnavailable,
    CredentialRejected,
    BudgetExhausted,
    NoProgress,
}

/// Public route names only. Never copy endpoints, credentials or provider errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserProviderRoute {
    Openai,
    Gemini,
    Unconfigured,
}

/// Diagnostic metadata only: does not authorize execution or result disclosure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserTerminal {
    pub reason: BrowserTerminalReason,
    pub provider_route: Option<BrowserProviderRoute>,
}
impl BrowserTerminal {
    /// Project an existing terminal status/error without retaining raw error data.
    /// Unknown failures are explicitly no_progress; working is not terminal.
    /// Pass Some(route) only at a trusted provider-failure boundary. A task or
    /// adapter error code alone does not establish inference failure provenance.
    pub fn from_status(
        status: &str,
        error: &Value,
        route: Option<BrowserProviderRoute>,
    ) -> Option<Self> {
        use BrowserTerminalReason::*;
        let reason = match status {
            "succeeded" => Completed,
            "cancelled" => StoppedByUser,
            "failed" | "needs_help" => match error["code"].as_str() {
                Some("cancelled") => StoppedByUser,
                Some("permission_denied") => Refused,
                Some("unauthenticated") if route.is_some() => CredentialRejected,
                Some("unavailable") if route.is_some() => InferenceUnavailable,
                Some("resource_exhausted" | "deadline_exceeded") => BudgetExhausted,
                _ => NoProgress,
            },
            _ => return None,
        };
        Some(Self {
            reason,
            provider_route: matches!(reason, CredentialRejected | InferenceUnavailable)
                .then_some(route)
                .flatten(),
        })
    }
}

#[cfg(feature = "device")]
fn permission_failure() -> Value {
    json!({"code":"permission_denied","message":"work failed","retryable":false})
}
#[cfg(feature = "device")]
fn timeout_failure() -> Value {
    json!({"code":"deadline_exceeded","message":"work deadline elapsed; effect unknown","retryable":false,"details":{"effect":"unknown"}})
}
#[cfg(feature = "device")]
fn declined_effect(args: &Value) -> bool {
    args["status"] == "failed"
        && args["value"]
            == json!({"code":"permission_denied",
        "message":"Browser work did not complete.","retryable":false})
}
#[cfg(feature = "device")]
impl RuntimeService {
    pub(super) fn browser_terminal_route(&self, request: &str, call: &str) -> BrowserProviderRoute {
        let provider = self
            .state
            .browser_custody
            .native_provider_calls
            .get(call)
            .map(|b| b.destination.provider.as_str())
            .or_else(|| {
                self.state
                    .browser_custody
                    .provider_disclosure
                    .get(request)
                    .map(|d| d.destination.provider.as_str())
            });
        match provider {
            Some("openai") => BrowserProviderRoute::Openai,
            Some("gemini") => BrowserProviderRoute::Gemini,
            _ => BrowserProviderRoute::Unconfigured,
        }
    }

    /// Retain explicit owner Stop separately from generic authority retirement.
    pub(super) fn retain_browser_user_stop(&self, next: &mut ServiceState, now: u64) {
        for (id, dispatch) in &self.state.dispatches {
            if dispatch.intent["capability"] == "intent.request"
                && dispatch.intent["args"]["app"] == "browser"
                && matches!(self.browser_terminal(id, now), Ok(None))
                && next.browser_custody.terminal_failures.len() < 128
            {
                next.browser_custody.terminal_failures.insert(
                    id.clone(),
                    BrowserTerminal {
                        reason: BrowserTerminalReason::StoppedByUser,
                        provider_route: None,
                    },
                );
            }
        }
    }

    /// Trusted-local inference boundary: retain a sanitized failure even when no
    /// browser operation/report exists. Never pass adapter errors here. This is
    /// diagnostic metadata only and does not grant execution or disclosure.
    pub fn record_browser_provider_failure(
        &mut self,
        request: &str,
        reason: BrowserTerminalReason,
        now: u64,
    ) -> Result<BrowserTerminal> {
        if !matches!(
            reason,
            BrowserTerminalReason::CredentialRejected | BrowserTerminalReason::InferenceUnavailable
        ) {
            return Err("invalid_argument: not a provider failure".into());
        }
        if let Some(old) = self.browser_terminal(request, now)? {
            return Ok(old);
        }
        let original = self
            .state
            .dispatches
            .get(request)
            .ok_or("not_found: browser dispatch")?;
        let terminal = BrowserTerminal {
            reason,
            provider_route: Some(self.browser_terminal_route(
                request,
                original.intent["args"]["call"].as_str().unwrap_or(""),
            )),
        };
        let mut next = self.state.clone();
        if next.browser_custody.terminal_failures.len() >= 128 {
            return Err("resource_exhausted: browser terminal ledger full".into());
        }
        next.browser_custody
            .terminal_failures
            .insert(request.into(), terminal.clone());
        self.commit_dispatch(next)?;
        Ok(terminal)
    }

    /// Historical, local diagnostic. Never a result/disclosure permit. Also covers
    /// zero-operation failed admission, Stop, and the original deadline without a
    /// report. An active request returns None; an unknown request is an error.
    pub fn browser_terminal(&self, request: &str, now: u64) -> Result<Option<BrowserTerminal>> {
        let original = self.state.dispatches.get(request);
        let intent = original
            .map(|d| &d.intent)
            .or_else(|| self.state.runtime.pending_actions.get(request))
            .ok_or("not_found: browser task")?;
        if intent["capability"] != "intent.request" || intent["args"]["app"] != "browser" {
            return Err("invalid_argument: not a browser task".into());
        }

        if let Some(terminal) = self.state.browser_custody.terminal_failures.get(request) {
            return Ok(Some(terminal.clone()));
        }
        if self
            .state
            .browser_custody
            .denied_results
            .contains_key(request)
        {
            return Ok(BrowserTerminal::from_status(
                "failed",
                &permission_failure(),
                None,
            ));
        }
        if let Some(receipt) = self.state.browser_custody.reports.get(request) {
            // Old WALs retain only a report digest. Never infer success from it.
            return Ok(Some(receipt.terminal.clone().unwrap_or(BrowserTerminal {
                reason: BrowserTerminalReason::NoProgress,
                provider_route: None,
            })));
        }

        if let Some(accept) = original
            .and_then(|d| d.accept.as_ref())
            .filter(|a| a["accepted"] == false)
        {
            return Ok(BrowserTerminal::from_status(
                "failed",
                &accept["error"],
                None,
            ));
        }
        if let Some(outcome) = original.and_then(|d| d.outcome.as_ref()) {
            // intent.request success is admission, NOT task completion.
            if outcome["status"] != "succeeded" {
                return Ok(BrowserTerminal::from_status(
                    outcome["status"].as_str().unwrap_or("failed"),
                    &outcome["error"],
                    None,
                ));
            }
        }
        if intent["args"]["deadline"]
            .as_u64()
            .is_some_and(|d| now >= d)
        {
            return Ok(BrowserTerminal::from_status(
                "failed",
                &timeout_failure(),
                None,
            ));
        }
        if original.is_some_and(|d| d.stopped)
            || self.state.browser_custody.retired_reports.contains(request)
        {
            return Ok(Some(BrowserTerminal {
                reason: BrowserTerminalReason::NoProgress,
                provider_route: None,
            }));
        }
        Ok(None)
    }

    /// Trusted-local final writer may refuse an unprepared success. This grants
    /// no effect/disclosure: it permanently burns that success and journals only
    /// the existing runtime.action_rejected receipt for compiled Face to handle.
    /// Caller invokes this only for an actual return-authority denial (including
    /// the original deadline), not I/O uncertainty. An expired success may be
    /// burned, never published. A reserved/partially written result is NEVER replaceable.
    pub fn reject_browser_result_disclosure(
        &mut self,
        speech: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
    ) -> Result<()> {
        if self.state.dispatches.contains_key(action)
            || self
                .state
                .browser_custody
                .denied_results
                .contains_key(request)
            || self.state.browser_custody.denied_results.len() >= 128
        {
            return Err("unavailable: browser result already reserved or refused".into());
        }
        // Expiry may refuse a never-started success too. Do not backdate the
        // authority check: current speech grants/lifecycle/config still apply.
        self.check_browser_result_for_refusal(speech, request, action, now, true)?;
        let intent = self
            .state
            .runtime
            .pending_actions
            .get(action)
            .ok_or("pending result missing")?;
        let declined = declined_effect(&intent["args"])
            && self.state.browser_custody.reports.contains_key(request);
        if intent["args"]["status"] != "succeeded" && !declined {
            return Err("permission_denied: terminal cannot be refused".into());
        }
        let mut next = self.state.clone();
        next.browser_custody
            .denied_results
            .insert(request.into(), action.into());
        // Face already settled the failed report. Keep that fixed terminal;
        // only a refused success needs a second compiled wake.
        if declined {
            return self.commit_dispatch(next);
        }
        // Stamped under the service lock; see `stage_inbox`.
        let now = now.max(next.runtime.time);
        let event = json!({"source":intent["coglet"],"kind":"runtime.action_rejected",
            "seq":next.runtime.next_source_seq,"logical_time":now,
            "correlation_id":intent["correlation_id"],
            "payload":{"id":action,"correlation_id":intent["correlation_id"],
                "accepted":false,"error":permission_failure()}});
        Self::stage_terminal(&mut next, event, now)?;
        self.commit_dispatch(next)
    }
    /// Only the compiled original Face's exact public failure after the retained
    /// pre-publication refusal may bypass private report disclosure. Current
    /// original speech/lifecycle/epoch checks still run at every cursor poll.
    pub fn prepare_browser_permission_failure_dispatch(
        &mut self,
        speech: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
    ) -> Result<BrowserResultAttempt> {
        if !self
            .state
            .runtime
            .pending_actions
            .get(action)
            .is_some_and(|a| {
                self.public_browser_failure(request, action, &a["args"])
                    || self.timeout_browser_failure(request, &a["args"], now)
            })
        {
            return Err("permission_denied: no fixed public browser failure".into());
        }
        self.prepare_browser_result_dispatch(speech, request, action, now)
    }
    /// Face's fixed unknown-effect terminal at the ORIGINAL deadline. It carries
    /// no private data, so it needs no disclosure grant and no live report.
    pub(super) fn timeout_browser_failure(&self, request: &str, args: &Value, now: u64) -> bool {
        args["status"] == "failed"
            && args["value"] == timeout_failure()
            && self.state.dispatches.get(request).is_some_and(|o| {
                o.intent["args"]["deadline"]
                    .as_u64()
                    .is_some_and(|d| d <= now)
            })
    }
    #[cfg_attr(not(feature = "browser-provider-native"), allow(dead_code))]
    pub(crate) fn deadline_terminal(&self, request: &str, action: &str, now: u64) -> bool {
        self.state
            .runtime
            .pending_actions
            .get(action)
            .is_some_and(|a| self.timeout_browser_failure(request, &a["args"], now))
    }
    pub(super) fn public_browser_failure(&self, request: &str, action: &str, args: &Value) -> bool {
        self.state
            .browser_custody
            .denied_results
            .get(request)
            .is_some_and(|id| {
                if id == action {
                    return declined_effect(args);
                }
                args["status"] == "failed" && args["value"] == permission_failure()
            })
    }
    pub(super) fn check_browser_result(
        &self,
        session: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
    ) -> Result<()> {
        self.check_browser_result_for_refusal(session, request, action, now, false)
    }
    fn check_browser_result_for_refusal(
        &self,
        session: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
        refusing_unreserved: bool,
    ) -> Result<()> {
        self.require_managed_running()?;
        if !self.store.is_healthy()
            || self.code_pending()
            || self.browser_result_request(action).as_deref() != Some(request)
            || self.state.browser_custody.retired_reports.contains(request)
        {
            return Err("permission_denied: original browser result retired".into());
        }
        let receipt = self.state.browser_custody.reports.get(request);
        let original = self
            .state
            .dispatches
            .get(request)
            .ok_or("original browser request missing")?;
        let pin = original
            .browser_origin
            .as_ref()
            .ok_or("original browser binding missing")?;
        let encoded = self
            .state
            .runtime
            .files
            .files()
            .get("/code/face/work.json")
            .ok_or("browser configuration removed")?;
        let result = self
            .state
            .dispatches
            .get(action)
            .map(|d| &d.intent)
            .or_else(|| self.state.runtime.pending_actions.get(action))
            .ok_or("result missing")?;
        let denied = self.state.browser_custody.denied_results.get(request);
        let permission_release = denied.is_some_and(|id| id != action)
            && result["args"]["status"] == "failed"
            && result["args"]["value"] == permission_failure()
            && result["correlation_id"] == original.intent["correlation_id"];
        if permission_release
            && self.state.dispatches.iter().any(|(id, d)| {
                id != action
                    && d.intent["capability"] == "speech.work_result"
                    && d.intent["args"]["status"] == "failed"
                    && d.intent["args"]["value"] == permission_failure()
                    && ["turn", "call", "epoch"]
                        .iter()
                        .all(|k| d.intent["args"][k] == original.intent["args"][k])
            })
        {
            return Err("permission_denied: original public failure already reserved".into());
        }
        if denied.is_some() && !self.public_browser_failure(request, action, &result["args"]) {
            return Err("permission_denied: original success permanently refused".into());
        }
        let elapsed = original.intent["args"]["deadline"]
            .as_u64()
            .ok_or("original browser deadline missing")?
            <= now;
        // Face expires pending calls before consuming queued reports. This exact
        // unknown-effect failure is valid at the ORIGINAL deadline, even when a
        // report was admitted earlier. It does not revive success/disclosure.
        let timeout = elapsed
            && result["args"]["status"] == "failed"
            && result["args"]["value"] == timeout_failure();
        // An ordinary authenticated failed intent.request outcome releases the
        // call without an intent.report. Match only Face's exact redaction of
        // that retained error, never a guest-supplied error or private message.
        let admission_failure = !elapsed
            && result["args"]["status"] == "failed"
            && original.outcome.as_ref().is_some_and(|outcome| {
                if outcome["status"] != "failed"
                    || !outcome["error"].is_object()
                    || outcome["error"]["message"]
                        .as_str()
                        .is_none_or(|s| s.is_empty() || s.len() > 4096)
                    || outcome["error"]
                        .get("details")
                        .is_some_and(|d| *d != json!({"effect":"unknown"}))
                {
                    return false;
                }
                let mut error = outcome["error"].clone();
                error["message"] = json!("Browser work did not complete.");
                error["retryable"] = json!(false);
                result["args"]["value"] == error
            });
        if !permission_release
            && !timeout
            && ((!refusing_unreserved && elapsed) || (receipt.is_none() && !admission_failure))
        {
            return Err("permission_denied: browser result lacks current joined receipt".into());
        }
        if result["args"]["status"] == "succeeded" {
            let mut success = receipt
                .ok_or("browser success lacks joined receipt")?
                .tuple
                .clone();
            success["status"] = json!("succeeded");
            success["summary"] = json!(coglet_types::browser_work::SUMMARY);
            if result["args"]["value"]
                != json!({"status":"succeeded","summary":coglet_types::browser_work::SUMMARY})
                || receipt.unwrap().report_sha256 != digest(&cbor(&success)?)
            {
                return Err("permission_denied: browser success differs from joined report".into());
            }
        } else if !permission_release && !timeout && receipt.is_some() {
            let value = &result["args"]["value"];
            if result["args"]["status"] != "failed"
                || value["message"] != "Browser work did not complete."
                || value["retryable"] != false
                || value
                    .get("details")
                    .is_some_and(|d| *d != json!({"effect":"unknown"}))
            {
                return Err("permission_denied: browser failure is not redacted".into());
            }
        }
        if original.stopped
            || receipt.is_some_and(|r| r.binding != pin.binding)
            || digest(encoded.as_bytes()) != pin.config_sha256
            || session.surface() != pin.speech_source
            || session.grant_epoch() != pin.speech_epoch
            || self.surface_epoch(session.surface()) != pin.speech_epoch
            || self.surface_epoch(&original.surface) != pin.router_epoch
            || (!timeout
                && !permission_release
                && !refusing_unreserved
                && receipt.is_some_and(|r| r.tuple["deadline"].as_u64().is_none_or(|d| now >= d)))
        {
            return Err("permission_denied: original browser result authority fenced".into());
        }
        let owner = self.state.runtime.manifest["id"]
            .as_str()
            .ok_or("owner missing")?;
        session.authorize(owner, "speech.work_result", "action", now)?;
        session.check_single_owner(owner)?;
        Ok(())
    }
    /// No raw envelope escape: reserve one original framed attempt, inside the
    /// Store writer that independently rechecks return/private disclosure.
    pub fn prepare_browser_result_dispatch(
        &mut self,
        session: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
    ) -> Result<BrowserResultAttempt> {
        self.check_browser_result(session, request, action, now)?;
        if self.state.dispatches.contains_key(action) {
            return Err("unavailable: original browser result already reserved".into());
        }
        let instance = self
            .policy_instance
            .clone()
            .ok_or("live runtime instance missing")?;
        let payload = self.prepare_dispatch_guarded(session, action, now, None, true)?;
        let mut bytes = Vec::with_capacity(payload.len() + 4);
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&payload);
        Ok(BrowserResultAttempt(BrowserDispatchAttempt {
            instance,
            surface: session.surface().to_owned(),
            request: request.into(),
            action: action.into(),
            bytes,
            written: 0,
            abandoned: false,
        }))
    }
    /// Exactly one nonblocking poll, with the Store writer/current disclosure
    /// guard held. Header AND body share this cursor and the same final fence.
    pub fn poll_browser_result_dispatch(
        &mut self,
        session: &SurfaceSession,
        cursor: &mut BrowserResultAttempt,
        now: u64,
        poll: impl FnOnce(&[u8]) -> std::task::Poll<std::io::Result<usize>>,
    ) -> Result<std::task::Poll<std::io::Result<bool>>> {
        use std::task::Poll;
        let a = &mut cursor.0;
        let checked = (|| {
            if a.finished()
                || a.surface != session.surface()
                || self.policy_instance.as_ref() != Some(&a.instance)
            {
                return Err("original browser result attempt retired".into());
            }
            self.check_browser_result(session, &a.request, &a.action, now)?;
            let payload = self.prepare_dispatch_guarded(session, &a.action, now, None, true)?;
            if a.bytes.get(4..) != Some(payload.as_slice()) {
                return Err("original browser result bytes differ".into());
            }
            Ok(())
        })();
        if let Err(e) = checked {
            a.abandoned = true;
            return Err(e);
        }
        match poll(&a.bytes[a.written..]) {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Ok(n)) if n > 0 && n <= a.bytes.len() - a.written => {
                a.written += n;
                Ok(Poll::Ready(Ok(a.finished())))
            }
            Poll::Ready(r) => {
                a.abandoned = true;
                Ok(Poll::Ready(Err(r.err().unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "invalid browser result progress",
                    )
                }))))
            }
        }
    }
}
