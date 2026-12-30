//! How long a turn waits for the app to make a clip, and what the app is told.
use super::runtime::AFTER_BROWSER;
use serde_json::{Value, json};
use std::time::Duration;

/// Making a clip takes the app minutes: the key, then up to 180 seconds for Gemini.
const MEDIA_REPLY: Duration = Duration::from_secs(200);
/// Less than this is no time to make one, so none is started.
const SHORTEST_MEDIA: Duration = Duration::from_secs(60);
/// How long to wait for the app to make a clip. `None` means too little time
/// remains to start one, which would cost money for an answer nobody hears.
pub(super) fn media_wait(left: Duration) -> Option<Duration> {
    let usable = left.saturating_sub(AFTER_BROWSER);
    (usable >= SHORTEST_MEDIA).then(|| usable.min(MEDIA_REPLY))
}

/// Give the app the same expiration as the reply wait, including time queued on the socket.
pub(super) fn bind_media_call(call: &mut Value, turn: &str, wait: Option<Duration>) {
    if let Some(wait) = wait {
        call["turn_id"] = json!(turn);
        call["expires_at"] = json!(
            (std::time::SystemTime::now() + wait)
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, bind_media_call, media_wait};
    #[test]
    fn media_call_carries_the_live_turn_and_exact_reply_budget() {
        let now = || std::time::UNIX_EPOCH.elapsed().unwrap().as_secs_f64();
        let mut call = serde_json::json!({"kind": "tool_call"});
        bind_media_call(&mut call, "live-turn", None);
        assert!(call.get("turn_id").is_none());
        let before = now();
        bind_media_call(&mut call, "live-turn", media_wait(Duration::from_secs(110)));
        let after = now();
        assert_eq!(call["turn_id"], "live-turn");
        let expires = call["expires_at"].as_f64().unwrap();
        assert!(expires >= before + 60.0 && expires <= after + 60.0);
    }
    #[test]
    fn a_clip_gets_minutes_and_is_not_started_near_the_end_of_a_turn() {
        let wait = |left| media_wait(Duration::from_secs(left)).map(|wait| wait.as_secs());
        assert_eq!(wait(300), Some(200));
        assert_eq!(wait(150), Some(100));
        assert_eq!(wait(110), Some(60));
        assert_eq!(wait(109), None);
        assert_eq!(wait(0), None);
    }
}
