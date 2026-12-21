use coglet_llm::{Call, Completion, Provider, http::SecretStore, inference_lease::*};
use serde_json::{Value, json};
use std::sync::{
    Arc, Barrier, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;

const KEY: &str = "private-fixture-credential";
#[derive(Clone, Default)]
struct TestClock(Arc<AtomicU64>);
impl Clock for TestClock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0.load(Ordering::SeqCst))
    }
}
#[derive(Default)]
struct Counts {
    acquired: AtomicUsize,
    renewed: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    fail: AtomicBool,
    ids: Mutex<Vec<String>>,
}
struct Controller(Arc<Counts>, TestClock);
impl Controller {
    fn enter(&self) {
        let active = self.0.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.peak.fetch_max(active, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(3));
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}
impl LeaseController for Controller {
    fn acquire(&mut self) -> Result<LeaseAllocation, LeaseError> {
        self.enter();
        self.0.acquired.fetch_add(1, Ordering::SeqCst);
        Ok(LeaseAllocation {
            lease_id: "lease-1".into(),
            secret_name: "broker-fixture".into(),
            expires_at: self.1.now() + Duration::from_secs(60),
        })
    }
    fn renew(&mut self, id: &str) -> Result<Duration, LeaseError> {
        self.enter();
        self.0.ids.lock().unwrap().push(id.into());
        self.0.renewed.fetch_add(1, Ordering::SeqCst);
        if self.0.fail.load(Ordering::SeqCst) {
            return Err(LeaseError::Unavailable);
        }
        Ok(self.1.now() + Duration::from_secs(60))
    }
}
struct Secrets(Arc<AtomicUsize>);
impl SecretStore for Secrets {
    fn get(&mut self, name: &str) -> coglet_llm::Result<String> {
        assert_eq!(name, "broker-fixture");
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(KEY.into())
    }
}
fn manager(
    counts: Arc<Counts>,
    clock: TestClock,
    reads: Arc<AtomicUsize>,
) -> LeaseManager<Controller, Secrets, TestClock> {
    LeaseManager::with_clock(
        Controller(counts, clock.clone()),
        Secrets(reads),
        clock,
        DEFAULT_DECLINE_DEBOUNCE,
    )
}
fn attribution() -> Attribution {
    Attribution::new("cogent", "coglet", "session", "world").unwrap()
}
fn call(purpose: &str) -> Call {
    Call {
        coglet: "coglet".into(),
        request: json!({"purpose": purpose}),
        provider: "fixture".into(),
        ceiling: 1,
    }
}
#[derive(Clone)]
struct Recorder(Arc<Mutex<Vec<Value>>>);
impl InferenceTransport for Recorder {
    fn send(
        &mut self,
        call: AttributedCall<'_>,
        key: &LeaseKey,
    ) -> Result<Completion, ProviderFailure> {
        assert_eq!(
            key.authorization().to_str().unwrap(),
            format!("Bearer {KEY}")
        );
        assert!(key.authorization().is_sensitive());
        let trace = json!({"attribution": call.attribution().metadata(), "purpose": call.call().request["purpose"]});
        assert!(!format!("{key:?} {:?} {trace}", key.authorization()).contains(KEY));
        self.0.lock().unwrap().push(trace);
        Ok(Completion {
            reply: json!({"ok": true}),
            cost: 0,
        })
    }
}
#[test]
fn in_place_renewal_never_issues_concurrent_lease_requests() {
    let counts = Arc::new(Counts::default());
    let reads = Arc::new(AtomicUsize::new(0));
    let clock = TestClock::default();
    let manager = Arc::new(manager(counts.clone(), clock.clone(), reads.clone()));
    let barrier = Arc::new(Barrier::new(16));
    std::thread::scope(|s| {
        for _ in 0..16 {
            let m = manager.clone();
            let b = barrier.clone();
            s.spawn(move || {
                b.wait();
                m.renew().unwrap();
            });
        }
    });
    assert_eq!(counts.acquired.load(Ordering::SeqCst), 1);
    assert_eq!(counts.peak.load(Ordering::SeqCst), 1);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        1,
        "renewal must retain the same key"
    );
    assert!(counts.ids.lock().unwrap().iter().all(|id| id == "lease-1"));
    clock.0.store(61, Ordering::SeqCst);
    let before = counts.renewed.load(Ordering::SeqCst);
    std::thread::scope(|s| {
        for _ in 0..16 {
            let m = manager.clone();
            s.spawn(move || {
                let mut p = HostProvider::new(&*m, attribution(), Recorder(Default::default()));
                p.complete(&call("primary")).unwrap();
            });
        }
    });
    assert_eq!(
        counts.renewed.load(Ordering::SeqCst),
        before + 1,
        "expiry is single-flight"
    );
    assert_eq!(counts.peak.load(Ordering::SeqCst), 1);
}
#[test]
fn auth_and_billing_declines_are_debounced_even_when_renewal_fails() {
    let counts = Arc::new(Counts::default());
    let clock = TestClock::default();
    let m = manager(counts.clone(), clock.clone(), Default::default());
    m.renew().unwrap();
    counts.fail.store(true, Ordering::SeqCst);
    assert_eq!(m.decline(401), Err(LeaseError::Unavailable));
    for _ in 0..10 {
        assert_eq!(m.decline(402), Ok(false));
    }
    clock.0.store(179, Ordering::SeqCst);
    assert_eq!(m.decline(401), Ok(false));
    clock.0.store(180, Ordering::SeqCst);
    assert_eq!(m.decline(402), Err(LeaseError::Unavailable));
    assert_eq!(m.decline(403), Ok(false));
    assert_eq!(m.decline(429), Ok(false));
    assert_eq!(counts.renewed.load(Ordering::SeqCst), 2);
    assert_eq!(Decline::from_status(401), Some(Decline::Authentication));
    assert_eq!(Decline::from_status(402), Some(Decline::Billing));
}
#[test]
fn primary_compaction_narrator_and_reflection_share_required_attribution() {
    let m = manager(Default::default(), Default::default(), Default::default());
    let traces = Arc::new(Mutex::new(Vec::new()));
    let mut p = HostProvider::new(&m, attribution(), Recorder(traces.clone()));
    for purpose in ["primary", "compaction", "narrator", "reflection"] {
        let mut c = call(purpose);
        // Request JSON belongs to the guest; none of these lookalikes may
        // replace the immutable host context on any dispatch entry point.
        c.request["attribution"] = json!({"cogent_id":"forged", "coglet_id":"forged",
            "session_id":"forged", "world_id":"forged"});
        c.request["metadata"] = c.request["attribution"].clone();
        c.request["headers"] = json!({"x-coglet-attribution":"forged"});
        match purpose {
            "primary" => {
                p.complete(&c).unwrap();
            }
            "compaction" => {
                p.complete_checked(&c, || Ok(())).unwrap();
            }
            _ => {
                p.complete_scoped(&c, &mut || Ok(())).unwrap();
            }
        }
    }
    let traces = traces.lock().unwrap();
    assert_eq!(traces.len(), 4);
    for (trace, purpose) in traces
        .iter()
        .zip(["primary", "compaction", "narrator", "reflection"])
    {
        assert_eq!(trace["attribution"], attribution().metadata());
        assert_eq!(trace["purpose"], purpose);
    }
    let mut wrong = call("primary");
    wrong.coglet = "other".into();
    assert!(p.complete(&wrong).is_err());
    assert_eq!(traces.len(), 4);
    for labels in [
        ("", "c", "s", "w"),
        ("g", "", "s", "w"),
        ("g", "c", "", "w"),
        ("g", "c", "s", ""),
    ] {
        assert!(Attribution::new(labels.0, labels.1, labels.2, labels.3).is_err());
    }
}
#[test]
fn scoped_auxiliary_dispatch_checks_authority_after_lease_lookup() {
    for purpose in ["primary", "compaction", "narrator"] {
        let resolved = Arc::new(AtomicBool::new(false));
        let observed = resolved.clone();
        let clock = TestClock::default();
        let m = LeaseManager::with_clock(
            Controller(Default::default(), clock.clone()),
            move |_: &str| {
                observed.store(true, Ordering::SeqCst);
                Ok(KEY.into())
            },
            clock,
            DEFAULT_DECLINE_DEBOUNCE,
        );
        let traces = Arc::new(Mutex::new(Vec::new()));
        let mut provider = HostProvider::new(&m, attribution(), Recorder(traces.clone()));
        let error = provider
            .complete_scoped(&call(purpose), &mut || {
                // A pre-lookup check would pass: authority changes while resolving
                // the memory-only key. The final send must observe that change.
                if resolved.load(Ordering::SeqCst) {
                    Err("revoked".into())
                } else {
                    Ok(())
                }
            })
            .err()
            .unwrap();
        assert_eq!(error, "permission_denied");
        assert!(traces.lock().unwrap().is_empty());
    }
}

#[test]
fn expiry_during_blocking_broker_lookup_refuses_dispatch() {
    struct SlowSecrets(TestClock);
    impl SecretStore for SlowSecrets {
        fn get(&mut self, _: &str) -> coglet_llm::Result<String> {
            self.0.0.store(61, Ordering::SeqCst);
            Ok(KEY.into())
        }
    }
    let clock = TestClock::default();
    let m = LeaseManager::with_clock(
        Controller(Default::default(), clock.clone()),
        SlowSecrets(clock.clone()),
        clock,
        DEFAULT_DECLINE_DEBOUNCE,
    );
    let traces = Arc::new(Mutex::new(Vec::new()));
    let mut provider = HostProvider::new(&m, attribution(), Recorder(traces.clone()));
    assert_eq!(
        provider.complete(&call("primary")).err().unwrap(),
        "invalid inference lease"
    );
    assert!(traces.lock().unwrap().is_empty());
}

#[test]
fn key_absent_from_debug_serde_and_trace_output() {
    let m = manager(Default::default(), Default::default(), Default::default());
    let traces = Arc::new(Mutex::new(Vec::new()));
    HostProvider::new(&m, attribution(), Recorder(traces.clone()))
        .complete(&call("primary"))
        .unwrap();
    let traces = traces.lock().unwrap();
    let output = format!(
        "{m:?} {traces:?} {}",
        serde_json::to_string(&*traces).unwrap()
    );
    assert!(!output.contains(KEY));
    assert!(!output.contains("broker-fixture"));
}
#[test]
fn http_dispatch_attribution_and_decline_redaction_are_real_boundary_behavior() {
    use coglet_llm::http::{Api, HttpConfig};
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = seen.clone();
    let server = std::thread::spawn(move || {
        for i in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            loop {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                    let length: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if raw.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let request = String::from_utf8(raw).unwrap();
            let header = request
                .lines()
                .find_map(|line| line.strip_prefix("x-coglet-attribution: "))
                .unwrap();
            captured
                .lock()
                .unwrap()
                .push(serde_json::from_str::<Value>(header).unwrap());
            assert!(request.contains("x-openrouter-metadata: enabled"));
            assert!(
                !request.contains("forged"),
                "guest attribution must not reach HTTP"
            );
            let (status, body) = if i < 4 {
                ("200 OK", json!({"choices":[{"message":{"content":"ok"}}], "usage":{"prompt_tokens":1,"completion_tokens":1}}).to_string())
            } else {
                (
                    if i == 4 {
                        "401 Unauthorized"
                    } else {
                        "402 Payment Required"
                    },
                    format!(
                        "{KEY} https://provider.test/billing https://provider.test/settings/keys"
                    ),
                )
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let config = HttpConfig {
        api: Api::OpenAi,
        endpoint,
        model: "fixture".into(),
        secret_name: "unused".into(),
        max_output_tokens: 10,
        max_prompt_bytes: 100,
        input_micro_per_token: 0,
        output_micro_per_token: 0,
        timeout: Duration::from_secs(5),
        chat: Default::default(),
    };
    let counts = Arc::new(Counts::default());
    let m = manager(counts.clone(), Default::default(), Default::default());
    let mut provider = HostProvider::new(
        &m,
        attribution(),
        HttpInferenceTransport::new(config).unwrap(),
    );
    for (i, purpose) in [
        "primary",
        "compaction",
        "narrator",
        "reflection",
        "primary",
        "narrator",
    ]
    .into_iter()
    .enumerate()
    {
        let mut c = call(purpose);
        c.request = json!({"id":"0123456789abcdef0123456789abcdef", "input":{"prompt":purpose},
            "attribution":{"cogent_id":"forged", "coglet_id":"forged",
                "session_id":"forged", "world_id":"forged"},
            "metadata":{"session_id":"forged"},
            "headers":{"x-coglet-attribution":"forged"}});
        match i {
            0 => {
                provider.complete(&c).unwrap();
            }
            1 => {
                provider.complete_checked(&c, || Ok(())).unwrap();
            }
            2..=3 => {
                provider.complete_scoped(&c, &mut || Ok(())).unwrap();
            }
            4 => {
                // 401 is a definitive receipt (same as HttpProvider); the raw body
                // never enters the completion.
                let completion = provider.complete(&c).unwrap();
                let text = completion.reply.to_string();
                assert_eq!(completion.reply["error"]["code"], "permission_denied");
                assert!(!text.contains(KEY));
                assert!(!text.contains("https://"));
            }
            5 => {
                // 402 stays uncertain so the reservation is retained.
                let error = provider.complete(&c).err().unwrap();
                assert!(!error.contains(KEY));
                assert!(!error.contains("https://"));
            }
            _ => unreachable!(),
        }
    }
    server.join().unwrap();
    assert_eq!(counts.renewed.load(Ordering::SeqCst), 1);
    assert_eq!(seen.lock().unwrap().len(), 6);
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|value| *value == attribution().metadata())
    );
}

#[test]
fn surfaced_errors_redact_billing_and_key_settings_links() {
    struct Declining;
    impl InferenceTransport for Declining {
        fn send(
            &mut self,
            _: AttributedCall<'_>,
            _: &LeaseKey,
        ) -> Result<Completion, ProviderFailure> {
            // Raw bodies (even key echoes and billing links) cannot enter this type.
            let body =
                format!("{KEY} https://provider.test/settings/keys https://provider.test/billing");
            assert!(body.contains(KEY));
            Err(ProviderFailure { status: Some(402) })
        }
    }
    let counts = Arc::new(Counts::default());
    let m = manager(counts.clone(), Default::default(), Default::default());
    let mut p = HostProvider::new(&m, attribution(), Declining);
    for _ in 0..3 {
        let error = p.complete(&call("narrator")).err().unwrap();
        assert_eq!(error, "inference billing declined");
        assert!(!error.contains("https://"));
        assert!(!error.contains(KEY));
    }
    assert_eq!(counts.renewed.load(Ordering::SeqCst), 1);
}

#[test]
fn failed_decline_reacquisition_does_not_bypass_debounce_on_next_dispatch() {
    let clock = TestClock::default();
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let manager = LeaseManager::with_clock(
        SecretLeaseController::new("broker-fixture", Duration::from_secs(60), clock.clone()),
        move |_: &str| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(KEY.into())
            } else {
                Err("broker unavailable".into())
            }
        },
        clock.clone(),
        DEFAULT_DECLINE_DEBOUNCE,
    );
    HostProvider::new(&manager, attribution(), Recorder(Default::default()))
        .complete(&call("primary"))
        .unwrap();
    assert_eq!(manager.decline(402), Err(LeaseError::Unavailable));
    for time in [0, 60, 179] {
        clock.0.store(time, Ordering::SeqCst);
        assert!(
            HostProvider::new(&manager, attribution(), Recorder(Default::default()))
                .complete(&call("narrator"))
                .is_err()
        );
    }
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    clock.0.store(180, Ordering::SeqCst);
    assert!(
        HostProvider::new(&manager, attribution(), Recorder(Default::default()))
            .complete(&call("narrator"))
            .is_err()
    );
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

#[test]
fn secret_lease_expiry_overflow_is_typed_error() {
    struct EndClock;
    impl Clock for EndClock {
        fn now(&self) -> Duration {
            Duration::MAX
        }
    }
    let mut controller =
        SecretLeaseController::new("broker-fixture", Duration::from_nanos(1), EndClock);
    assert!(matches!(
        controller.acquire(),
        Err(LeaseError::InvalidLease)
    ));
}

#[test]
fn zero_ttl_refused_without_secret_read() {
    let clock = TestClock::default();
    let reads = Arc::new(AtomicUsize::new(0));
    let manager = LeaseManager::with_clock(
        SecretLeaseController::new("broker-fixture", Duration::ZERO, clock.clone()),
        Secrets(reads.clone()),
        clock,
        DEFAULT_DECLINE_DEBOUNCE,
    );
    // Repeated failures must remain typed errors, not poison the manager mutex.
    for _ in 0..2 {
        assert_eq!(manager.renew(), Err(LeaseError::InvalidLease));
    }
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn failed_allocation_preserves_generation() {
    let clock = TestClock::default();
    let mut controller =
        SecretLeaseController::new("broker-fixture", Duration::from_secs(1), clock.clone());
    assert_eq!(controller.acquire().unwrap().lease_id, "broker-1");
    clock.0.store(u64::MAX, Ordering::SeqCst);
    assert!(matches!(
        controller.acquire(),
        Err(LeaseError::InvalidLease)
    ));
    clock.0.store(1, Ordering::SeqCst);
    let next = controller.acquire().unwrap();
    assert_eq!(next.lease_id, "broker-2");
    assert_eq!(next.expires_at, Duration::from_secs(2));
}

#[test]
fn secret_lease_reacquire_is_single_flight_after_ttl() {
    let clock = TestClock::default();
    let reads = Arc::new(AtomicUsize::new(0));
    let manager = LeaseManager::with_clock(
        SecretLeaseController::new("broker-fixture", Duration::from_secs(60), clock.clone()),
        Secrets(reads.clone()),
        clock.clone(),
        DEFAULT_DECLINE_DEBOUNCE,
    );
    HostProvider::new(&manager, attribution(), Recorder(Default::default()))
        .complete(&call("primary"))
        .unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    clock.0.store(61, Ordering::SeqCst);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                HostProvider::new(&manager, attribution(), Recorder(Default::default()))
                    .complete(&call("narrator"))
                    .unwrap();
            });
        }
    });
    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "TTL expiry re-reads once on the serialized chain"
    );
}
