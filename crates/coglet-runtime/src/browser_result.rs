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
        if receipt.is_none() {
            // The only no-report publication is the compiled Face's exact fixed
            // timeout failure. It claims no success/private result and cannot
            // renew entry. Other reports require joined receiver custody.
            let result = self
                .state
                .dispatches
                .get(action)
                .map(|d| &d.intent)
                .or_else(|| self.state.runtime.pending_actions.get(action))
                .ok_or("result missing")?;
            if result["args"]["status"] != "failed"
                || result["args"]["value"]
                    != json!({"code":"deadline_exceeded","message":"work deadline elapsed; effect unknown","retryable":false,"details":{"effect":"unknown"}})
                || original.intent["args"]["deadline"]
                    .as_u64()
                    .is_none_or(|d| now < d)
            {
                return Err("permission_denied: browser result lacks joined receipt".into());
            }
        }
        if original.stopped
            || receipt.is_some_and(|r| r.binding != pin.binding)
            || digest(encoded.as_bytes()) != pin.config_sha256
            || session.surface() != pin.speech_source
            || session.grant_epoch() != pin.speech_epoch
            || self.surface_epoch(session.surface()) != pin.speech_epoch
            || self.surface_epoch(&original.surface) != pin.router_epoch
            || receipt.is_some_and(|r| r.tuple["deadline"].as_u64().is_none_or(|d| now >= d))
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
