//! Independent provider disclosure, at the actual final writer, not Surface
//! transport admission. No installed/native writer is enabled by this module.
use super::*;
use crate::SurfaceSession;
use crate::browser_work::{
    BrowserPrivateAuthorityKind, BrowserProviderAttempt, BrowserProviderDestination,
    BrowserProviderDisclosure, BrowserProviderWriter,
};
use std::task::{Context, Poll};

fn denied() -> String {
    "permission_denied".into()
}

impl RuntimeService {
    /// Trusted-local administrator consent for the exact original request and
    /// independently authenticated provider connection. Config/receipts do not
    /// call this API. It grants no execution, operation or browser enrollment.
    pub fn provision_browser_provider_disclosure(
        &mut self,
        request: &str,
        destination: &BrowserProviderDestination,
        now: u64,
    ) -> Result<()> {
        if !cfg!(feature = "private-ownership-foundation") || !destination.valid() {
            return Err(denied());
        }
        self.require_managed_running()?;
        let original = self.state.dispatches.get(request).ok_or_else(denied)?;
        let pin = original.browser_origin.as_ref().ok_or_else(denied)?;
        if original.stopped
            || self.state.browser_custody.retired_reports.contains(request)
            || original.intent["args"]["deadline"]
                .as_u64()
                .is_none_or(|d| d <= now)
            || original.intent["args"]["kind"] != "do"
            || original.intent["args"]["app"] != "browser"
        {
            return Err(denied());
        }
        let grant = BrowserProviderDisclosure {
            instance: self.policy_instance.clone().ok_or_else(denied)?,
            kind: BrowserPrivateAuthorityKind::ProviderDisclosure,
            request_digest: digest(&cbor(&original.intent["args"])?),
            correlation: original.intent["correlation_id"]
                .as_str()
                .ok_or_else(denied)?
                .into(),
            binding: pin.clone(),
            destination: destination.clone(),
            approved_at: now,
            revoked: false,
        };
        if let Some(old) = self.state.browser_custody.provider_disclosure.get(request) {
            let mut retry = grant.clone();
            retry.approved_at = old.approved_at;
            return if old == &retry { Ok(()) } else { Err(denied()) };
        }
        if self.state.browser_custody.provider_disclosure.len() >= 128 {
            return Err("resource_exhausted: browser disclosure ledger full".into());
        }
        let mut next = self.state.clone();
        next.browser_custody
            .provider_disclosure
            .insert(request.into(), grant);
        self.commit_dispatch(next)
    }

    /// Commit denial before ordinary cancel/reset/drain. An in-flight writer
    /// cannot race this mutation: all polls borrow the SAME runtime owner.
    pub fn revoke_browser_provider_disclosure(&mut self, request: &str) -> Result<()> {
        let mut next = self.state.clone();
        next.browser_custody
            .provider_disclosure
            .get_mut(request)
            .ok_or_else(denied)?
            .revoked = true;
        self.commit_dispatch(next)
    }

    fn check_browser_provider_disclosure(
        &self,
        request: &str,
        destination: &BrowserProviderDestination,
        now: u64,
    ) -> Result<()> {
        if !cfg!(feature = "private-ownership-foundation") {
            return Err(denied());
        }
        let grant = self
            .state
            .browser_custody
            .provider_disclosure
            .get(request)
            .ok_or_else(denied)?;
        let original = self.state.dispatches.get(request).ok_or_else(denied)?;
        if grant.revoked
            || Some(&grant.instance) != self.policy_instance.as_ref()
            || !destination.valid()
            || grant.kind != BrowserPrivateAuthorityKind::ProviderDisclosure
            || &grant.destination != destination
            || now < grant.approved_at
            || grant.request_digest != digest(&cbor(&original.intent["args"])?)
            || original.intent["correlation_id"] != grant.correlation
            || original.browser_origin.as_ref() != Some(&grant.binding)
            || original.stopped
            || self.state.browser_custody.retired_reports.contains(request)
            || original.intent["args"]["deadline"]
                .as_u64()
                .is_none_or(|d| now >= d)
        {
            return Err(denied());
        }
        Ok(())
    }

    /// Reserve ONE opaque provider attempt. Only the bounded verified original
    /// result is encoded; no caller-supplied provider output/URL/DOM/error text.
    /// This is distinct from a Surface BrowserResultAttempt. No raw bytes escape.
    pub fn prepare_browser_provider_result(
        &mut self,
        speech: &SurfaceSession,
        request: &str,
        action: &str,
        destination: &BrowserProviderDestination,
        now: u64,
    ) -> Result<BrowserProviderAttempt> {
        self.check_browser_provider_disclosure(request, destination, now)?;
        self.check_browser_result(speech, request, action, now)?;
        let intent = self
            .state
            .runtime
            .pending_actions
            .get(action)
            .ok_or_else(denied)?;
        let output = json!({"status":intent["args"]["status"],"value":intent["args"]["value"]});
        let frames = provider_frames(destination, output)?;
        let original = self.prepare_browser_result_dispatch(speech, request, action, now)?;
        Ok(BrowserProviderAttempt {
            original,
            destination: destination.clone(),
            frames,
            written: 0,
            abandoned: false,
            public_failure: false,
        })
    }

    /// Publish only the exact fixed public permission failure generated after
    /// rejecting a NEVER-reserved success. This is not private disclosure and
    /// cannot replace a partial/uncertain provider attempt. Current speech epoch
    /// and immutable original-call custody remain mandatory at every poll.
    pub fn prepare_browser_provider_permission_failure(
        &mut self,
        speech: &SurfaceSession,
        request: &str,
        action: &str,
        destination: &BrowserProviderDestination,
        now: u64,
    ) -> Result<BrowserProviderAttempt> {
        if !destination.valid() {
            return Err(denied());
        }
        let frames = provider_frames(
            destination,
            json!({"status":"failed","value":{"code":"permission_denied","message":"work failed","retryable":false}}),
        )?;
        let original =
            self.prepare_browser_permission_failure_dispatch(speech, request, action, now)?;
        Ok(BrowserProviderAttempt {
            original,
            destination: destination.clone(),
            frames,
            written: 0,
            abandoned: false,
            public_failure: true,
        })
    }

    /// ONE actual final nonblocking write. Current disclosure and original
    /// speech/report/lifecycle are checked on EVERY Pending wake, including the
    /// OpenAI response.create frame. No MainActor/provider queue may receive an
    /// authorized Value. The trusted writer must satisfy its unsafe contract.
    pub fn poll_browser_provider_result(
        &mut self,
        speech: &SurfaceSession,
        attempt: &mut BrowserProviderAttempt,
        writer: &mut impl BrowserProviderWriter,
        now: u64,
        cx: &mut Context<'_>,
    ) -> Result<Poll<std::io::Result<bool>>> {
        let a = &attempt.original.0;
        let checked = (|| {
            if attempt.finished()
                || self.policy_instance.as_ref() != Some(&a.instance)
                || writer.destination() != &attempt.destination
            {
                return Err(denied());
            }
            if !attempt.public_failure {
                self.check_browser_provider_disclosure(&a.request, writer.destination(), now)?;
            }
            self.check_browser_result(speech, &a.request, &a.action, now)?;
            Ok(())
        })();
        if let Err(error) = checked {
            attempt.abandoned = true;
            writer.abort();
            return Err(error);
        }
        let mut permit = crate::browser_work::BrowserProviderWritePermit { _runtime: self };
        match writer.poll_write(&mut permit, cx, &attempt.frames[attempt.written..]) {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Ok(n)) if n > 0 && n <= attempt.frames.len() - attempt.written => {
                attempt.written += n;
                Ok(Poll::Ready(Ok(attempt.finished())))
            }
            Poll::Ready(result) => {
                attempt.abandoned = true;
                writer.abort();
                Ok(Poll::Ready(Err(result.err().unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "browser provider write failed",
                    )
                }))))
            }
        }
    }
}

fn provider_frames(destination: &BrowserProviderDestination, output: Value) -> Result<Vec<u8>> {
    let messages = match destination.provider.as_str() {
        "openai" => vec![
            json!({"type":"conversation.item.create","item":{"type":"function_call_output","call_id":destination.call,"output":serde_json::to_string(&output).map_err(|_| denied())?}}),
            json!({"type":"response.create"}),
        ],
        "gemini" => vec![
            json!({"toolResponse":{"functionResponses":[{"id":destination.call,"name":"face.do","response":output}]}}),
        ],
        _ => return Err(denied()),
    };
    let mut frames = Vec::new();
    for message in messages {
        frames.extend(websocket_text(
            &serde_json::to_vec(&message).map_err(|_| denied())?,
        )?);
    }
    Ok(frames)
}

#[cfg(not(unix))]
fn websocket_text(_: &[u8]) -> Result<Vec<u8>> {
    Err("unavailable".into())
}

/// RFC6455 masked client text frame. Fresh mask per frame, no provider secrets.
#[cfg(unix)]
pub(super) fn websocket_text(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > 32_000 {
        return Err(denied());
    }
    let mut mask = [0u8; 4];
    // SAFETY: writable four-byte array; getentropy fills at most its length.
    if unsafe { libc::getentropy(mask.as_mut_ptr().cast(), mask.len()) } != 0 {
        return Err("unavailable".into());
    }
    let mut out = vec![0x81];
    if bytes.len() < 126 {
        out.push(0x80 | bytes.len() as u8);
    } else {
        out.push(0x80 | 126);
        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    out.extend(bytes.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    Ok(out)
}
