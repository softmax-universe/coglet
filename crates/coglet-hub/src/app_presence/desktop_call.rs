//! Cancellation and deadline-bounded dispatch for desktop computer-use calls.
use super::bridge::Bridge;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Kept free after a desktop computer-use call so the planner still has room to answer.
const AFTER_DESKTOP: Duration = Duration::from_secs(15);
/// Maximum wait for a single long-running shell/AppleScript call.
const DESKTOP_LONG_REPLY: Duration = Duration::from_secs(125);
/// Maximum wait for standard desktop computer-use calls (fs/screen/ax/gui).
const DESKTOP_REPLY: Duration = Duration::from_secs(60);

pub(super) fn desktop_wait(cap: &str, left: Duration) -> Option<Duration> {
    let usable = left.saturating_sub(AFTER_DESKTOP);
    let longest = if cap.starts_with("shell.") || cap == "applescript.run" {
        DESKTOP_LONG_REPLY
    } else {
        DESKTOP_REPLY
    };
    (usable >= Duration::from_secs(1)).then(|| usable.min(longest))
}

fn bind_turn_call(call: &mut Value, turn: &str, wait: Duration) {
    call["turn_id"] = json!(turn);
    call["expires_at"] = json!(
        (std::time::SystemTime::now() + wait)
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
    );
}

/// What came of a call. The two are kept apart, because a program can send any words.
pub(super) enum Answer {
    /// The frame that the program sent.
    Sent(Value),
    /// Why the host has none.
    Host(&'static str),
}
impl Answer {
    /// As a frame, for a caller that takes the host's word and the Mac app's alike.
    pub(super) fn frame(self) -> Value {
        match self {
            Self::Sent(frame) => frame,
            Self::Host(code) => json!({"kind": "tool_result", "result": {"error": code}}),
        }
    }
}

pub(super) struct CancelOnDrop {
    stopped: Arc<AtomicBool>,
    notify: Option<Arc<Notify>>,
}
impl CancelOnDrop {
    pub(super) fn new(stopped: Arc<AtomicBool>) -> Self {
        Self {
            stopped,
            notify: None,
        }
    }
    pub(super) fn with_notify(stopped: Arc<AtomicBool>, notify: Arc<Notify>) -> Self {
        Self {
            stopped,
            notify: Some(notify),
        }
    }
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(notify) = &self.notify {
            notify.notify_waiters();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn dispatch(
    bridge: &Bridge,
    domain: &str,
    cap: &str,
    mut call: Value,
    app_turn: &str,
    deadline: Instant,
    stopped: &AtomicBool,
    stop_notify: &Notify,
    concurrent: bool,
    unanswered: &mut bool,
) -> Result<Answer, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    let Some(wait) = desktop_wait(cap, left) else {
        return Ok(Answer::Host("deadline_exceeded"));
    };
    if !concurrent && *unanswered {
        return Ok(Answer::Host("not_sent"));
    }
    bind_turn_call(&mut call, app_turn, wait);
    let mut reply = bridge.request(domain, call).await?;
    let notified = stop_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if stopped.load(Ordering::Acquire) {
        bridge.send_cancel(domain, app_turn).await;
        return Err("turn cancelled".to_owned());
    }
    tokio::select! {
        biased;
        _ = &mut notified => {
            bridge.send_cancel(domain, app_turn).await;
            Err("turn cancelled".to_owned())
        }
        answer = reply.next_within(wait) => match answer {
            Ok(value) => Ok(Answer::Sent(value)),
            Err(err) if err == "domain reply timeout" => {
                // The Mac app expires its own calls. A bridge is told to stop.
                if domain != "computer" {
                    bridge.send_cancel(domain, app_turn).await;
                }
                if !concurrent {
                    *unanswered = true;
                }
                Ok(Answer::Host("deadline_exceeded"))
            }
            Err(err) => Err(err),
        }
    }
}
