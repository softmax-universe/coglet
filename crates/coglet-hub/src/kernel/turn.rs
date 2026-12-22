//! Trusted-local turn receipt and payload-free streaming diagnostics. This is
//! not a new frozen hub/surface wire method or an authorization for an action.
use super::*;
use coglet_runtime::trace::latency::{Measurements, Milestone, TurnLatency};
use std::time::Instant;

pub(super) mod usage;

pub(super) struct Telemetry {
    pub(super) latency: Mutex<TurnLatency>,
    events: tokio::sync::broadcast::Sender<Value>,
    /// Provider-reported tokens per target (console `usage`), on a private
    /// monotonic clock that starts with this router process.
    tokens: Mutex<std::collections::BTreeMap<String, usage::TokenWindow>>,
    process: Mutex<usage::ProcessSampler>,
    started: Instant,
}
impl Default for Telemetry {
    fn default() -> Self {
        Self {
            latency: Mutex::new(TurnLatency::default()),
            events: tokio::sync::broadcast::channel(128).0,
            tokens: Mutex::new(Default::default()),
            process: Mutex::new(Default::default()),
            started: Instant::now(),
        }
    }
}
impl Telemetry {
    pub(super) fn record_tokens(&self, target: &str, tokens: u64) {
        let now = self.started.elapsed();
        if let Ok(mut all) = self.tokens.lock() {
            // Hard cap on tracked targets; existing targets always keep recording.
            if all.len() < 4096 || all.contains_key(target) {
                all.entry(target.to_owned())
                    .or_default()
                    .record(now, tokens);
            }
        }
    }
    /// `None` when this process never saw provider usage for the target.
    pub(super) fn tokens_per_min(&self, target: &str) -> Option<u64> {
        let now = self.started.elapsed();
        self.tokens
            .lock()
            .ok()?
            .get_mut(target)
            .map(|w| w.per_minute(now))
    }
    /// Hub process CPU %/RSS; `null` fields mean unmeasured, never zero.
    pub(super) fn process_usage(&self) -> Value {
        match self.process.lock() {
            Ok(mut sampler) => sampler.sample(self.started.elapsed()),
            Err(_) => json!({"cpu_pct":null,"rss_bytes":null}),
        }
    }
    pub(super) fn admit(
        &self,
        target: &str,
        id: &str,
        submitted: Instant,
    ) -> Result<Option<Value>> {
        let mut latency = self.latency.lock().map_err(|_| Error::Unavailable)?;
        let ack = latency.admit(target, id, submitted);
        if let Some(ref ack) = ack {
            let _ = self.events.send(ack.clone());
        }
        Ok(ack)
    }
    pub(super) fn snapshot(&self, target: &str) -> Result<Value> {
        Ok(self
            .latency
            .lock()
            .map_err(|_| Error::Unavailable)?
            .snapshot(target))
    }
}
impl State {
    pub(super) fn admit_turn_events(
        &mut self,
        peer: iroh::EndpointId,
        target: &str,
        offset: u64,
        events: &[Value],
        submitted: Instant,
    ) -> Result<u64> {
        let retained_batch: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM batches WHERE peer=?1 AND target=?2 AND offset=?3)",
            params![peer.to_string(), target, offset.to_string()],
            |r| r.get(0),
        )?;
        let (next, delivered_targets) = self.store.admit_events_with_targets(
            &peer.to_string(),
            target,
            offset,
            events,
            (self.clock)(),
            true,
        )?;
        // Payload-free turn receipt after authenticated durable admission,
        // before any downstream observation/memory/model work. Event retries
        // keep their original correlation and do not emit a second receipt.
        for event in events {
            if !retained_batch
                && event["kind"] == "speech.end"
                && let Some(id) = event["correlation_id"].as_str()
            {
                // Diagnostics must not turn a committed admission
                // into an apparent failure (and trigger replay).
                let _ = self.turns.admit(target, id, submitted);
            }
        }
        // Non-consuming, payload-free observation AFTER durable admission.
        // Cursor retries do not create new traffic. Disabled by default.
        if !delivered_targets.is_empty() && next > *self.console_cursors.get(target).unwrap_or(&0) {
            for (e, actual_target) in events.iter().zip(delivered_targets.iter()) {
                if self.console_targets.contains(actual_target.as_str()) {
                    self.console_events.push_back(json!({"source":e["source"],"target":actual_target,"kind":e["kind"],"seq":e["seq"].to_string(),"correlation_id":e["correlation_id"]}));
                }
            }
            while self.console_events.len() > 128 {
                self.console_events.pop_front();
            }
            self.console_cursors.insert(target.to_owned(), next);
        }
        Ok(next)
    }
}

impl Kernel {
    /// Call at trusted local user-turn admission, before observation/memory/model
    /// work or waiting for a prior turn to drain. No State/SQLite lock or I/O.
    /// Receipt means accepted input, NOT completed execution or permission.
    pub fn admit_turn(&self, target: &str, id: &str, submitted: Instant) -> Result<Option<Value>> {
        if !valid("coglet-id", &json!(target))
            || !valid("correlation-id", &json!(id))
            || submitted > Instant::now()
        {
            return Err(Error::Invalid);
        }
        self.turns.admit(target, id, submitted)
    }
    /// Trusted local host subscription for immediate UI/SSE forwarding. Consumers
    /// must retain existing export authorization and target filtering. Lagged
    /// consumers recover using turn_latency_snapshot; never block admission.
    pub fn subscribe_turn_events(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.turns.events.subscribe()
    }
    pub fn turn_latency_snapshot(&self, target: &str) -> Result<Value> {
        self.turns.snapshot(target)
    }
    pub fn turn_milestone(&self, target: &str, id: &str, milestone: Milestone) -> Result<bool> {
        let changed = self
            .turns
            .latency
            .lock()
            .map_err(|_| Error::Unavailable)?
            .milestone(target, id, milestone);
        if changed {
            let _ = self
                .turns
                .events
                .send(json!({"kind":"turn.latency","target":target,
                "snapshot":self.turns.snapshot(target)?}));
        }
        Ok(changed)
    }
    pub fn turn_stages(&self, target: &str, id: &str, measurements: Measurements) -> Result<bool> {
        let tokens = measurements.prompt_tokens;
        let changed = {
            let mut latency = self.turns.latency.lock().map_err(|_| Error::Unavailable)?;
            // First provider sample wins, so a token count is charged to the
            // rolling rate at most once per turn.
            let first_sample = !latency.has_prompt_tokens(target, id);
            let changed = latency.stages(target, id, measurements);
            if let Some(tokens) = tokens
                && changed
                && first_sample
            {
                self.turns.record_tokens(target, tokens);
            }
            changed
        };
        if changed {
            let _ = self
                .turns
                .events
                .send(json!({"kind":"turn.latency","target":target,
                "snapshot":self.turns.snapshot(target)?}));
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn authenticated_speech_admission_emits_once_and_denial_emits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let hub = iroh::SecretKey::generate().public();
        let peer = iroh::SecretKey::generate().public();
        let key = iroh::SecretKey::generate();
        let target = format!("coglet:{}", key.public());
        let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(
                peer,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.events".into(),
                    target: Some(target.clone()),
                    expires: 1000,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        kernel
            .state
            .lock()
            .unwrap()
            .authority
            .enroll(peer, Some(&invite))
            .unwrap();
        let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":peer.to_string(),"coglet":target,"generation":1,"expires":1000,"methods":["hub.events"]});
        let sig = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
        kernel.register(Registration {
            coglet:target.clone(), device:peer.to_string(), grant_generation:0,
            delegation:json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),
            events:vec![EventGrant {source:"surface:1111111111111111111111111111111111111111111111111111111111111111".into(),kind:"speech.end".into()}], actions:vec![],
        }).await.unwrap();
        let context = |peer| RequestContext {
            invocation: Default::default(),
            peer,
            local: hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        let turn = "ab".repeat(16);
        let request = json!({"method":"hub.events","target":target,"correlation_id":"cd".repeat(16),"timeout_ms":5000,
            "params":{"offset":0,"events":[{"source":"surface:1111111111111111111111111111111111111111111111111111111111111111","kind":"speech.end","seq":1,"logical_time":1,"correlation_id":turn,
            "payload":{"utterance":"ef".repeat(16),"revision":1,"text":"private text","position_ms":0}}]}});
        let mut events = kernel.subscribe_turn_events();
        let denied = kernel
            .handle(
                context(iroh::SecretKey::generate().public()),
                request.clone(),
            )
            .await;
        assert_eq!(denied["type"], "error");
        assert!(events.try_recv().is_err());
        let reply = kernel.handle(context(peer), request.clone()).await;
        assert_eq!(reply["type"], "reply", "{reply}");
        let ack = events.try_recv().unwrap();
        assert_eq!(ack["kind"], "turn.ack");
        assert!(ack["submit_to_ack_ms"].as_u64().unwrap() < 250);
        assert!(!ack.to_string().contains("private text"));
        assert_eq!(kernel.handle(context(peer), request).await["type"], "reply");
        assert!(events.try_recv().is_err());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ack_precedes_two_second_model_and_does_not_wait_for_kernel_io() {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::open(
            dir.path(),
            iroh::SecretKey::generate().public(),
            Arc::new(|| Some(1)),
        )
        .unwrap();
        let target = format!("coglet:{}", iroh::SecretKey::generate().public());
        let id = "00000000000000000000000000000001";
        let mut stream = kernel.subscribe_turn_events();
        let k = kernel.clone();
        let (entered, wait) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let io = tokio::task::spawn_blocking(move || {
            let _state = k.state.lock().unwrap();
            entered.send(()).unwrap();
            blocked.recv().unwrap();
        });
        wait.await.unwrap();
        let submitted = Instant::now();
        let ack = kernel.admit_turn(&target, id, submitted).unwrap().unwrap();
        assert_eq!(ack["kind"], "turn.ack");
        assert!(ack["submit_to_ack_ms"].as_u64().unwrap() < 250);
        assert_eq!(stream.try_recv().unwrap(), ack);
        release.send(()).unwrap();
        io.await.unwrap();
        // Exercise the real HTTP codec, not a synthetic usage record.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut byte = [0];
            while !bytes.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                bytes.push(byte[0]);
            }
            let headers = String::from_utf8(bytes).unwrap();
            let len: usize = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            stream.read_exact(&mut vec![0; len]).unwrap();
            std::thread::sleep(Duration::from_millis(2000));
            let body = r#"{"choices":[{"message":{"content":"reply"}}],"usage":{"prompt_tokens":37,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":12}}}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let model = tokio::task::spawn_blocking(move || {
            use coglet_llm::{
                Call, Provider,
                http::{Api, HttpConfig, HttpProvider},
            };
            let mut provider = HttpProvider::new(
                HttpConfig {
                    api: Api::OpenAi,
                    endpoint: format!("http://{address}/v1/chat/completions"),
                    model: "fixture".into(),
                    secret_name: "fixture".into(),
                    max_output_tokens: 10,
                    max_prompt_bytes: 1024,
                    input_micro_per_token: 1,
                    output_micro_per_token: 1,
                    timeout: Duration::from_secs(5),
                    chat: Default::default(),
                },
                |_: &str| Ok("private-fixture-secret".into()),
            )
            .unwrap();
            provider
                .complete(&Call {
                    coglet: "fixture".into(),
                    provider: "fixture".into(),
                    ceiling: 3000,
                    request: json!({"id":id,"input":{"prompt":"hello"}}),
                })
                .unwrap();
            provider.take_timings().unwrap()
        });
        assert!(!model.is_finished());
        let t = model.await.unwrap();
        server.join().unwrap();
        kernel
            .turn_stages(
                &target,
                id,
                Measurements {
                    prompt_tokens: t.prompt_tokens,
                    cached_tokens: t.cached_tokens,
                    llm_total_ms: Some(t.total_ms),
                    preflight_ms: Some(t.preflight_ms),
                    ..Default::default()
                },
            )
            .unwrap();
        kernel
            .turn_milestone(&target, id, Milestone::FirstReply)
            .unwrap();
        kernel
            .turn_milestone(&target, id, Milestone::FirstAction)
            .unwrap();
        let snapshot = kernel.turn_latency_snapshot(&target).unwrap();
        let m = &snapshot["turns"][0]["measurements"];
        let ack = m["submit_to_ack_ms"].as_u64().unwrap();
        let reply = m["submit_to_first_reply_ms"].as_u64().unwrap();
        let action = m["submit_to_first_action_ms"].as_u64().unwrap();
        assert!(ack < 250 && reply >= 2000 && ack <= reply && reply <= action);
        assert_eq!(m["prompt_tokens"], 37);
        assert_eq!(m["cached_tokens"], 12);
        // Provider usage feeds the rolling console rate exactly once per turn;
        // a duplicate stage report and an unseen target stay honest.
        assert_eq!(kernel.turns.tokens_per_min(&target), Some(37));
        kernel
            .turn_stages(
                &target,
                id,
                Measurements {
                    prompt_tokens: Some(1000),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(kernel.turns.tokens_per_min(&target), Some(37));
        assert_eq!(kernel.turns.tokens_per_min("coglet:unseen"), None);
        let process = kernel.turns.process_usage();
        assert!(process["cpu_pct"].is_null() || process["cpu_pct"].as_f64().unwrap() >= 0.0);
        assert!(kernel.admit_turn(&target, id, submitted).unwrap().is_none());
        let update = stream.try_recv().unwrap();
        assert_eq!(update["kind"], "turn.latency");
        assert_eq!(update["snapshot"]["rolling"]["prompt_tokens"]["p50"], 37);
        while stream.try_recv().is_ok() {}
        assert!(stream.try_recv().is_err());
    }
}
