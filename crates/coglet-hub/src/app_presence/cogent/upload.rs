//! Sends turn summaries to the person's own cogent (`:logs`). Lossy on purpose: a thread of
//! its own with a short queue, so that neither a turn nor the local log waits for Cogora.
use super::{Cogent, CogentPath, PAUSE, State, WHOSE, refused};
use serde_json::Value;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

/// Summaries waiting to be sent. More are dropped.
const WAITING: usize = 16;

impl Cogent {
    /// Where the log writer hands finished summaries. `None` when streaming is turned off.
    pub(in super::super) fn log_sender(self: &Arc<Self>) -> Option<SyncSender<Value>> {
        if !self.settings.stream_turn_logs {
            return None;
        }
        let (send, receive) = sync_channel(WAITING);
        let cogent = self.clone();
        let spawned = std::thread::Builder::new()
            .name("turn-log-upload".into())
            .spawn(move || cogent.upload(receive));
        if spawned.is_err() {
            eprintln!("turn log: nothing can be sent");
            return None;
        }
        Some(send)
    }

    fn upload(&self, summaries: Receiver<Value>) {
        let mut state = State::default();
        let mut paused: Option<Instant> = None;
        for summary in summaries {
            if paused.is_some_and(|at| at.elapsed() < PAUSE) {
                eprintln!("turn log: dropped while Cogora is left alone");
                continue;
            }
            self.borrow_sign_in(&mut state);
            let mut sent = self.send_log(&mut state, &summary);
            // The token ran out, or they picked another cogent. Ask anew, once.
            if matches!(sent, Err("signed_out" | "nobody")) {
                sent = self.send_log(&mut state, &summary);
            }
            if let Err(why) = sent {
                eprintln!("turn log: dropped ({why})");
            }
            // As for the conversation, a sign-in can finish between turns.
            paused = matches!(sent, Err(why) if why != "signed_out").then(Instant::now);
        }
    }

    /// Takes the token and the cogent's path that the conversation has, if it is not busy:
    /// its lock is never waited for, and never held during a request from here.
    fn borrow_sign_in(&self, state: &mut State) {
        let Ok(shared) = self.state.try_lock() else {
            return;
        };
        if state.token.is_none() {
            state.token.clone_from(&shared.token);
        }
        let newer =
            |(_, at): &(CogentPath, Instant)| state.path.as_ref().is_none_or(|own| *at > own.1);
        if shared.path.as_ref().is_some_and(newer) {
            state.path.clone_from(&shared.path);
        }
    }

    fn send_log(&self, state: &mut State, summary: &Value) -> Result<(), &'static str> {
        let mut rejected: Option<String> = None;
        for attempt in 0..2 {
            if state.token.is_none() {
                state.token = Some(self.auth_header(rejected.as_deref())?);
            }
            let real_path = match &state.path {
                Some((path, at)) if at.elapsed() < WHOSE => path.real_path.clone(),
                _ => match self.whose(state) {
                    Ok(path) => {
                        let real = path.real_path.clone();
                        state.path = Some((path, Instant::now()));
                        real
                    }
                    Err("signed_out") if attempt == 0 => {
                        rejected = state.token.take().map(|auth| auth.value);
                        state.path = None;
                        continue;
                    }
                    Err(why) => {
                        if why == "signed_out" {
                            state.token = None;
                        }
                        return Err(why);
                    }
                },
            };
            let response = self.send(
                state,
                &format!("/v1/coglets{real_path}/cogent-opt:logs"),
                Some(summary),
            )?;
            let status = response.status().as_u16();
            if status == 204 {
                return Ok(());
            }
            let why = refused(status);
            match why {
                "signed_out" => {
                    rejected = state.token.take().map(|auth| auth.value);
                    state.path = None;
                    if attempt == 0 {
                        continue;
                    }
                }
                "nobody" => state.path = None,
                _ => {}
            }
            return Err(why);
        }
        Err("signed_out")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::Settings;
    use super::super::tests::{cogora, tool, whose};
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn streaming(dir: &tempfile::TempDir, url: String) -> Arc<Cogent> {
        Arc::new(Cogent::new(Settings {
            cloudflared: Some(tool(dir, "echo aa.bb.cc")),
            token_socket: None,
            url,
            stream_turn_logs: true,
        }))
    }

    #[test]
    fn streaming_defaults_on_and_can_be_turned_off() {
        let default_settings: Settings =
            serde_json::from_value(json!({"cloudflared": "/missing"})).unwrap();
        assert!(default_settings.stream_turn_logs);

        let disabled: Settings =
            serde_json::from_value(json!({"cloudflared": "/missing", "stream_turn_logs": false}))
                .unwrap();
        assert!(!disabled.stream_turn_logs);
        assert!(Arc::new(Cogent::new(disabled)).log_sender().is_none());
    }

    #[test]
    fn a_summary_goes_to_their_cogent_with_their_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        // The first token has run out.
        let (url, told) = cogora(vec![
            whose(),
            (302, String::new()),
            whose(),
            (204, String::new()),
        ]);
        let sender = streaming(&dir, url).log_sender().unwrap();
        sender.send(json!({"type": "turn_log"})).unwrap();
        for path in [
            "get /v1/connect/cogent ",
            "post /v1/coglets/user/dana/cogent-web/cogent-opt:logs ",
            "get /v1/connect/cogent ",
            "post /v1/coglets/user/dana/cogent-web/cogent-opt:logs ",
        ] {
            let (head, body) = told.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(head.starts_with(path), "{head}");
            assert!(head.contains("cf-access-token: aa.bb.cc"));
            if path.starts_with("post") {
                assert_eq!(body, json!({"type": "turn_log"}));
            }
        }
    }

    #[test]
    fn a_refusal_drops_what_follows_without_asking_again() {
        for status in [429, 503] {
            let dir = tempfile::tempdir().unwrap();
            let (url, told) = cogora(vec![whose(), (status, String::new()), (204, String::new())]);
            let cogent = streaming(&dir, url);
            let (send, receive) = sync_channel(WAITING);
            send.send(json!({})).unwrap();
            send.send(json!({})).unwrap();
            drop(send);
            cogent.upload(receive);
            assert_eq!(told.try_iter().count(), 2);
        }
    }

    #[test]
    fn linked_cogent_uploads_to_real_path_cogent_opt() {
        let dir = tempfile::tempdir().unwrap();
        let linked = (
            200,
            json!({
                "path": "/user/dana/cogent",
                "real_path": "/user/dana/cogent/custom-bear",
            })
            .to_string(),
        );
        let (url, told) = cogora(vec![linked, (204, String::new())]);
        let sender = streaming(&dir, url).log_sender().unwrap();
        sender.send(json!({"type": "turn_log"})).unwrap();
        let (head1, _) = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head1.starts_with("get /v1/connect/cogent "), "{head1}");
        let (head2, body2) = told.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            head2.starts_with("post /v1/coglets/user/dana/cogent/custom-bear/cogent-opt:logs "),
            "{head2}"
        );
        assert_eq!(body2, json!({"type": "turn_log"}));
    }
}
