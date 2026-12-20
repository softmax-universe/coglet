//! ADR-0046 peering wire shape parity + real iroh mutual enrollment/revocation tests.
use coglet_proto::{
    peering::{
        PEERING_ALPN, PeeringContext, PeeringHandler, PeeringSession, peer_accepted, peer_enrolled,
        peer_failure, validate_peering,
    },
    wire::{encode, read_frame, write_frame},
};
use iroh::{
    Endpoint,
    endpoint::{Connection, presets},
};
use serde_json::{Value, json};
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[test]
fn peering_validator_matches_all_spec_fixture_cases() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest.join("../../spec/fixtures/peering/cases.json");
    let cases: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let rule = case["type"].as_str().unwrap();
        let expected = case["valid"].as_bool().unwrap();
        let value = &case["value"];
        let actual = validate_peering(rule, value);
        assert_eq!(
            actual.is_ok(),
            expected,
            "case `{name}` rule `{rule}` expected={expected} got={actual:?}"
        );
        if expected {
            let expected_hex = case["cbor_hex"].as_str().unwrap();
            let actual_hex = hex::encode(encode(value).unwrap());
            assert_eq!(actual_hex, expected_hex, "case `{name}` cbor hex mismatch");
            if rule != "peer-private" {
                assert!(
                    validate_peering("peering", value).is_ok(),
                    "case `{name}` must also pass root `peering` rule"
                );
            }
        }
    }
}

include!("../support/peering_binding.rs");
include!("../support/peering_clock.rs");
include!("../support/peering_enrollment_order.rs");

struct MockPeerHandler {
    expected_household: String,
    expected_attending: String,
    enroll_calls: AtomicUsize,
    route_calls: AtomicUsize,
    clock_enabled: bool,
    clock_calls: AtomicUsize,
    clock_entered: tokio::sync::Notify,
    clock_release: tokio::sync::Semaphore,
    block_enroll: std::sync::atomic::AtomicBool,
    enroll_entered: tokio::sync::Notify,
    enroll_release: tokio::sync::Semaphore,
}

impl PeeringHandler for MockPeerHandler {
    fn supports_work_clock(&self) -> bool {
        self.clock_enabled
    }

    fn handle_work_clock<'a>(
        &'a self,
        binding: coglet_proto::peering::PeeringBinding,
        coglet: &'a str,
        _: &'a str,
        _: &'a str,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        coglet_proto::peering::PeerClockSample,
                        coglet_proto::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        self.handle_clock(binding, coglet)
    }

    fn supports_clock(&self) -> bool {
        self.clock_enabled
    }
    fn handle_clock<'a>(
        &'a self,
        _binding: coglet_proto::peering::PeeringBinding,
        coglet: &'a str,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        coglet_proto::peering::PeerClockSample,
                        coglet_proto::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.clock_calls.fetch_add(1, Ordering::SeqCst);
            self.clock_entered.notify_one();
            self.clock_release.acquire().await.unwrap().forget();
            Ok(coglet_proto::peering::PeerClockSample {
                coglet: coglet.into(),
                anchor: "a".repeat(64),
                instance: "b".repeat(64),
                logical_us: 123,
                continuous_us: 456,
            })
        })
    }

    fn handle_enroll<'a>(
        &'a self,
        _ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.enroll_calls.fetch_add(1, Ordering::SeqCst);
            if self.block_enroll.load(Ordering::SeqCst) {
                self.enroll_entered.notify_one();
                self.enroll_release.acquire().await.unwrap().forget();
            }
            let corr = request["correlation_id"].as_str().unwrap();
            if request["household"] != self.expected_household
                || request["attending"] != self.expected_attending
            {
                return peer_failure(corr, "unauthenticated", false);
            }
            peer_enrolled(corr)
        })
    }

    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"].as_str().unwrap();
            if !ctx.mutual_enrolled {
                return peer_failure(corr, "unauthenticated", false);
            }
            self.route_calls.fetch_add(1, Ordering::SeqCst);
            peer_accepted(corr)
        })
    }
}

struct PeerPair {
    a_ep: Endpoint,
    b_ep: Endpoint,
    raw_a: Connection,
    session_a: PeeringSession,
    session_b: PeeringSession,
    _handler_a: Arc<MockPeerHandler>,
    handler_b: Arc<MockPeerHandler>,
    serve_a: tokio::task::JoinHandle<Result<(), coglet_proto::transport::TransportError>>,
    serve_b: tokio::task::JoinHandle<Result<(), coglet_proto::transport::TransportError>>,
    household: String,
}

impl PeerPair {
    async fn new() -> Self {
        Self::new_clock(false).await
    }
    async fn new_clock(clock_enabled: bool) -> Self {
        let household = "22".repeat(16);
        let a_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![PEERING_ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
            .await
            .unwrap();
        let b_ep = Endpoint::builder(presets::Minimal)
            .alpns(vec![PEERING_ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
            .await
            .unwrap();
        let attending = format!("hub:{}", a_ep.id());
        let b_listen = b_ep.clone();
        let accepted = tokio::spawn(async move { b_listen.accept().await.unwrap().await.unwrap() });
        let b_addr = iroh::EndpointAddr::new(b_ep.id()).with_ip_addr(
            b_ep.bound_sockets()
                .into_iter()
                .next()
                .expect("loopback socket"),
        );
        let raw_a = a_ep.connect(b_addr, PEERING_ALPN).await.unwrap();
        let raw_b = accepted.await.unwrap();
        let session_a = PeeringSession::new(raw_a.clone(), a_ep.id()).unwrap();
        let session_b = PeeringSession::new(raw_b, b_ep.id()).unwrap();
        let handler_a = Arc::new(MockPeerHandler {
            expected_household: household.clone(),
            expected_attending: attending.clone(),
            enroll_calls: AtomicUsize::new(0),
            route_calls: AtomicUsize::new(0),
            clock_enabled,
            clock_calls: AtomicUsize::new(0),
            clock_entered: tokio::sync::Notify::new(),
            clock_release: tokio::sync::Semaphore::new(0),
            block_enroll: std::sync::atomic::AtomicBool::new(false),
            enroll_entered: tokio::sync::Notify::new(),
            enroll_release: tokio::sync::Semaphore::new(0),
        });
        let handler_b = Arc::new(MockPeerHandler {
            expected_household: household.clone(),
            expected_attending: attending,
            enroll_calls: AtomicUsize::new(0),
            route_calls: AtomicUsize::new(0),
            clock_enabled,
            clock_calls: AtomicUsize::new(0),
            clock_entered: tokio::sync::Notify::new(),
            clock_release: tokio::sync::Semaphore::new(0),
            block_enroll: std::sync::atomic::AtomicBool::new(false),
            enroll_entered: tokio::sync::Notify::new(),
            enroll_release: tokio::sync::Semaphore::new(0),
        });
        let serve_a = tokio::spawn(session_a.clone().serve(handler_a.clone()));
        let serve_b = tokio::spawn(session_b.clone().serve(handler_b.clone()));
        Self {
            a_ep,
            b_ep,
            raw_a,
            session_a,
            session_b,
            _handler_a: handler_a,
            handler_b,
            serve_a,
            serve_b,
            household,
        }
    }

    async fn raw_send_a(&self, frame: Value) -> Value {
        let (mut send, mut recv) = self.raw_a.open_bi().await.unwrap();
        write_frame(&mut send, &frame).await.unwrap();
        send.finish().unwrap();
        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap()
    }

    async fn close(self) {
        self.serve_a.abort();
        self.serve_b.abort();
        let _ = self.serve_a.await;
        let _ = self.serve_b.await;
        self.a_ep.close().await;
        self.b_ep.close().await;
    }
}

fn route_frame(
    corr: &str,
    household: &str,
    sender: iroh::EndpointId,
    receiver: iroh::EndpointId,
) -> Value {
    json!({
        "method": "peer.route",
        "correlation_id": corr,
        "household": household,
        "sender": format!("hub:{sender}"),
        "receiver": format!("hub:{receiver}"),
        "origin": format!("coglet:{}", "11".repeat(32)),
        "target": format!("coglet:{}", "22".repeat(32)),
        "actor": "33".repeat(32),
        "capability": "home.query",
        "deadline": 5000,
        "payload": {"query": "ping"}
    })
}

fn enroll_frame(
    corr: &str,
    household: &str,
    sender: iroh::EndpointId,
    receiver: iroh::EndpointId,
    attending: iroh::EndpointId,
    versions: Value,
) -> Value {
    json!({
        "method": "peer.enroll",
        "correlation_id": corr,
        "household": household,
        "sender": format!("hub:{sender}"),
        "receiver": format!("hub:{receiver}"),
        "attending": format!("hub:{attending}"),
        "offer": {"versions": versions}
    })
}

#[tokio::test]
async fn mutual_enrollment_pre_enrollment_race_revocation_and_reset_code_1() {
    let pair = PeerPair::new().await;
    let a = pair.a_ep.id();
    let b = pair.b_ep.id();

    // 1. Pre-enrollment route race fails unauthenticated; local client refuses too.
    let pre_route = route_frame(&"a1".repeat(16), &pair.household, a, b);
    assert!(pair.session_a.route(pre_route.clone()).await.is_err());
    let raw_pre = pair.raw_send_a(pre_route.clone()).await;
    assert_eq!(raw_pre["method"], "peer.failure");
    assert_eq!(raw_pre["error"]["code"], "unauthenticated");
    assert_eq!(pair.handler_b.route_calls.load(Ordering::SeqCst), 0);

    // 2. Unsupported version offer fails unsupported_version.
    let bad_ver = pair
        .session_a
        .enroll(enroll_frame(
            &"b0".repeat(16),
            &pair.household,
            a,
            b,
            a,
            json!(["0.2"]),
        ))
        .await
        .unwrap();
    assert_eq!(bad_ver["method"], "peer.failure");
    assert_eq!(bad_ver["error"]["code"], "unsupported_version");

    // 3. Mismatched claimed sender hub-id fails unauthenticated on responder.
    let forged_sender = json!({
        "method": "peer.enroll",
        "correlation_id": "b1".repeat(16),
        "household": pair.household,
        "sender": format!("hub:{}", "99".repeat(32)),
        "receiver": format!("hub:{b}"),
        "attending": format!("hub:{a}"),
        "offer": {"versions": ["0.1"]}
    });
    let forged_reply = pair.raw_send_a(forged_sender).await;
    assert_eq!(forged_reply["error"]["code"], "unauthenticated");

    // 4. One-sided enrollment (A -> B only) is NOT enough for routing!
    let e_ab = enroll_frame(&"c1".repeat(16), &pair.household, a, b, a, json!(["0.1"]));
    let reply_ab = pair.session_a.enroll(e_ab.clone()).await.unwrap();
    assert_eq!(reply_ab["method"], "peer.enrolled");
    assert_eq!(reply_ab["selection"]["version"], "0.1");
    assert!(!pair.session_a.is_mutually_enrolled());
    assert!(!pair.session_b.is_mutually_enrolled());
    let still_unauth = pair.raw_send_a(pre_route.clone()).await;
    assert_eq!(still_unauth["error"]["code"], "unauthenticated");

    // Identical enrollment retry returns same reply without re-running handler.
    let retry_ab = pair.session_a.enroll(e_ab).await.unwrap();
    assert_eq!(retry_ab, reply_ab);
    assert_eq!(pair.handler_b.enroll_calls.load(Ordering::SeqCst), 1);

    // Conflicting correlation_id reuse returns conflict.
    let conflict_ab = pair
        .raw_send_a(enroll_frame(
            &"c1".repeat(16),
            &"ff".repeat(16),
            a,
            b,
            a,
            json!(["0.1"]),
        ))
        .await;
    assert_eq!(conflict_ab["error"]["code"], "conflict");

    // 5. Complete reverse enrollment (B -> A); now BOTH directions are mutually enrolled!
    let e_ba = enroll_frame(&"c2".repeat(16), &pair.household, b, a, a, json!(["0.1"]));
    let reply_ba = pair.session_b.enroll(e_ba).await.unwrap();
    assert_eq!(reply_ba["method"], "peer.enrolled");
    assert!(pair.session_a.is_mutually_enrolled());
    assert!(pair.session_b.is_mutually_enrolled());

    // 6. Now peer.route succeeds!
    let ok_route = route_frame(&"d1".repeat(16), &pair.household, a, b);
    let accepted = pair.session_a.route(ok_route.clone()).await.unwrap();
    assert_eq!(accepted["method"], "peer.accepted");
    assert_eq!(accepted["correlation_id"], "d1".repeat(16));
    assert_eq!(pair.handler_b.route_calls.load(Ordering::SeqCst), 1);

    // 7. Trailing bytes after a peering frame reset the stream with QUIC code 1.
    let (mut send, mut recv) = pair.raw_a.open_bi().await.unwrap();
    write_frame(&mut send, &ok_route).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut send, b"trailing")
        .await
        .unwrap();
    send.finish().unwrap();
    let mut buf = [0u8; 8];
    let read_res = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut buf))
        .await
        .unwrap();
    match read_res {
        Err(iroh::endpoint::ReadError::Reset(code)) => assert_eq!(code, 1u32.into()),
        other => panic!("expected QUIC reset code 1 on trailing bytes, got {other:?}"),
    }

    // 8. Revocation immediately fences existing streams and session state.
    pair.session_b.revoke();
    assert!(!pair.session_b.is_mutually_enrolled());
    assert!(pair.session_a.route(ok_route).await.is_err());

    pair.close().await;
}
