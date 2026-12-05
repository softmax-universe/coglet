//! Final original-call result transport. Trusted-local composition must hold the
//! original Store report writer during BOTH preparation and every write poll.
//! Queue admission is not provider acknowledgement; a lost cursor is not retried.
use super::*;
use crate::{
    SurfaceSession,
    browser_work::{BrowserDispatchAttempt, BrowserResultAttempt},
};
impl RuntimeService {
    fn check_browser_result(
        &self,
        session: &SurfaceSession,
        request: &str,
        action: &str,
        now: u64,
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
        let elapsed = original.intent["args"]["deadline"]
            .as_u64()
            .ok_or("original browser deadline missing")?
            <= now;
        // Face expires pending calls before consuming queued reports. This exact
        // unknown-effect failure is valid at the ORIGINAL deadline, even when a
        // report was admitted earlier. It does not revive success/disclosure.
        let timeout = elapsed
            && result["args"]["status"] == "failed"
            && result["args"]["value"]
                == json!({"code":"deadline_exceeded","message":"work deadline elapsed; effect unknown","retryable":false,"details":{"effect":"unknown"}});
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
        if !timeout && (elapsed || (receipt.is_none() && !admission_failure)) {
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
        } else if !timeout && receipt.is_some() {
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
            if a.finished() || self.policy_instance.as_ref() != Some(&a.instance) {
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
