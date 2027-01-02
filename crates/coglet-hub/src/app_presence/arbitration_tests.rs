use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
const G: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn negotiation_and_legacy_register() {
    let face = "face-arbitration-v1";
    assert!(!supported(&json!({"type":"registered"}), face));
    assert!(!supported(&json!({"features":["page-listener-v1"]}), face));
    assert!(supported(&json!({"features":[face]}), face));
    assert_eq!(
        serde_json::from_str::<Value>(REGISTER).unwrap(),
        json!({"type":"register","compute_mode":"softmax-app-v1","namespaces":[]})
    );
    assert!(POLL <= Duration::from_secs(5));
}

fn state(request: u64) -> Value {
    json!({"generation":G,"request":request,"revision":1,"winner_generation":G,"winner_kind":"mac_app","lease_ms":15000})
}
#[tokio::test(start_paused = true)]
async fn monotonic_send_deadline_and_stale_frames() {
    let mut lease = Lease::default();
    let sent = Instant::now();
    lease.poll(sent, G).unwrap();
    lease.state(&state(2), sent, G).unwrap();
    assert!(lease.pending.is_some());
    tokio::time::advance(Duration::from_secs(4)).await;
    lease.state(&state(1), Instant::now(), G).unwrap();
    assert_eq!(lease.until, Some(sent + LEASE));
    tokio::time::advance(Duration::from_secs(11)).await;
    lease.expire(Instant::now());
    assert!(lease.until.is_none());
    lease.poll(Instant::now(), G).unwrap();
    tokio::time::advance(LEASE).await;
    lease.state(&state(2), Instant::now(), G).unwrap();
    assert!(
        lease.until.is_none(),
        "late replies cannot renew from receipt time"
    );
}

#[test]
fn a_lease_that_outlived_a_sleep_is_dropped() {
    let mut lease = Lease::default();
    let now = Instant::now();
    lease.poll(now, G).unwrap();
    lease.state(&state(1), now, G).unwrap();
    lease.expire(now);
    assert!(lease.until.is_some());
    // The monotonic time is the same, but the wall clock has moved past the lease.
    lease.held = Some(SystemTime::now() - LEASE);
    lease.expire(now);
    assert!(lease.until.is_none());
}

#[test]
fn invalid_snapshots_and_counter_exhaustion_fail_closed() {
    let mut lease = Lease::default();
    let now = Instant::now();
    lease.poll(now, G).unwrap();
    assert!(lease.poll(now, G).is_err(), "only one outstanding poll");
    let mut v = state(1);
    v["winner_generation"] = json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    assert!(lease.state(&v, now, G).is_err());
    v = state(1);
    v["winner_kind"] = Value::Null;
    assert!(lease.state(&v, now, G).is_err());
    v = state(1);
    v["winner_generation"] = Value::Null;
    v["winner_kind"] = Value::Null;
    v["lease_ms"] = json!(0);
    lease.state(&v, now, G).unwrap();
    assert!(lease.until.is_none());
    lease.request = MAX_INTEGER;
    assert!(lease.poll(now, G).is_err());
}

async fn request(s: &mut TcpStream) -> (String, Value) {
    let mut bytes = Vec::new();
    let mut b = [0; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).await.unwrap();
        bytes.push(b[0]);
    }
    let head = String::from_utf8(bytes).unwrap();
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|n| n.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0; len];
    s.read_exact(&mut body).await.unwrap();
    (head, serde_json::from_slice(&body).unwrap())
}
async fn event(s: &mut TcpStream, v: Value) {
    s.write_all(format!("data: {v}\n\n").as_bytes())
        .await
        .unwrap();
}

// Real HTTP SSE + POST, including the authenticated headers and bounded leave flush.
#[tokio::test]
async fn stream_negotiates_polls_and_flushes_leave() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    for enabled in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (seen, mut frames) = mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, register) = request(&mut stream).await;
            assert!(head.contains("cf-access-token: fixture"));
            assert_eq!(register, serde_json::from_str::<Value>(REGISTER).unwrap());
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
            event(&mut stream, json!({"type":"registered","runtime_id":G,"features":if enabled {vec!["face-arbitration-v1"]} else {vec![]}})).await;
            if !enabled {
                event(&mut stream, json!({"type":"ping"})).await;
            }
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let (head, body) = request(&mut s).await;
                assert!(head.starts_with(&format!("POST /v1/runtimes/{G}/frames ")));
                assert!(head.contains("cf-access-token: fixture"));
                s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                seen.send(body.clone()).unwrap();
                match body[0]["type"].as_str() {
                    Some("face_join") => {
                        event(&mut stream, json!({"type":"face_joined","generation":G})).await
                    }
                    Some("face_poll") => {
                        // Another face wins the first poll, this one the second.
                        let request = body[0]["request"].as_u64().unwrap();
                        let mut v = state(request);
                        v["type"] = json!("face_state");
                        v["revision"] = json!(request);
                        if request == 1 {
                            v["winner_generation"] = json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
                            v["lease_ms"] = json!(0);
                        }
                        event(&mut stream, v).await;
                    }
                    Some("face_leave") => break,
                    _ => {}
                }
            }
        });
        let client = reqwest::Client::new();
        let response = client
            .post(format!("{base}/v1/runtimes/stream"))
            .header("cf-access-token", "fixture")
            .body(REGISTER)
            .send()
            .await
            .unwrap();
        let mut events = Events {
            response,
            buffer: vec![],
        };
        let (stop, mut stopping) = oneshot::channel();
        let (say, mut said) = mpsc::unbounded_channel();
        let mut app = App::new(move |line| say.send(line).unwrap());
        let fixture_auth = AuthHeader {
            name: "cf-access-token",
            value: "fixture".into(),
        };
        let task = tokio::spawn(async move {
            session(
                &client,
                &base,
                &fixture_auth,
                &mut events,
                &mut app,
                &mut stopping,
            )
            .await
        });
        let first = tokio::time::timeout(REPLY, frames.recv())
            .await
            .unwrap()
            .unwrap();
        if enabled {
            assert_eq!(
                first,
                json!([{"type":"face_join","peer_key":"00000000000000000000000000000000","face_kind":"mac_app"}])
            );
            let first = tokio::time::timeout(REPLY, frames.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(first[0]["type"], "face_poll");
            let at = Instant::now();
            let second = tokio::time::timeout(REPLY, frames.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(at.elapsed() <= REPLY);
            assert_eq!(second[0]["request"], 2);
            for face in ["quiet", "local"] {
                let told = tokio::time::timeout(REPLY, said.recv()).await.unwrap();
                assert_eq!(told, Some(json!({"face":face})), "lost, then won again");
            }
        } else {
            assert_eq!(
                first,
                json!([]),
                "unsupported servers receive only heartbeat frames"
            );
        }
        // Exercise the exact shutdown wrapper used by Runtime::shutdown.
        let participation = Participation {
            stop: Some(stop),
            task: tokio::spawn(async move {
                task.await.unwrap().unwrap();
            }),
        };
        participation.shutdown().await;
        if enabled {
            assert_eq!(
                frames.recv().await.unwrap(),
                json!([{"type":"face_leave","generation":G}])
            );
            server.await.unwrap();
        } else {
            server.abort();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_is_bounded_even_if_worker_is_stuck() {
    let (stop, _stopping) = oneshot::channel();
    let participation = Participation {
        stop: Some(stop),
        task: tokio::spawn(std::future::pending()),
    };
    let at = Instant::now();
    participation.shutdown().await;
    assert_eq!(at.elapsed(), Duration::from_millis(2500));
}

// A connection that ends while another face has the person leaves the app on its own.
#[tokio::test]
async fn a_lost_connection_gives_the_face_back() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        request(&mut stream).await;
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let features = ["face-arbitration-v1"];
        event(
            &mut stream,
            json!({"type":"registered","runtime_id":G,"features":features}),
        )
        .await;
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let (_, body) = request(&mut s).await;
            s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            match body[0]["type"].as_str() {
                Some("face_join") => {
                    event(&mut stream, json!({"type":"face_joined","generation":G})).await
                }
                Some("face_poll") => {
                    let mut v = state(1);
                    v["type"] = json!("face_state");
                    v["winner_generation"] = Value::Null;
                    v["winner_kind"] = Value::Null;
                    v["lease_ms"] = json!(0);
                    event(&mut stream, v).await;
                    event(&mut stream, json!({"type":"error"})).await;
                }
                Some("face_leave") => break,
                _ => {}
            }
        }
    });
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{base}/v1/runtimes/stream"))
        .body(REGISTER)
        .send()
        .await
        .unwrap();
    let mut events = Events {
        response,
        buffer: vec![],
    };
    let (_stop, mut stopping) = oneshot::channel();
    let (say, mut said) = mpsc::unbounded_channel();
    let mut app = App::new(move |line| say.send(line).unwrap());
    let fixture_auth = AuthHeader {
        name: "cf-access-token",
        value: "fixture".into(),
    };
    let ended = session(
        &client,
        &base,
        &fixture_auth,
        &mut events,
        &mut app,
        &mut stopping,
    );
    assert!(ended.await.is_err());
    server.await.unwrap();
    for line in [
        json!({"face":"quiet"}),
        json!({"face":"local"}),
        json!({"cogora":"disconnected"}),
    ] {
        assert_eq!(said.recv().await, Some(line));
    }
}

// Only a Cogora that advertises appearance pushes lets the app stop polling for them.
#[tokio::test]
async fn appearance_pushes_are_relayed_and_their_feature_gates_connected() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    for pushes in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            request(&mut stream).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let features = if pushes {
                vec!["appearance-v1"]
            } else {
                vec![]
            };
            event(
                &mut stream,
                json!({"type":"registered","runtime_id":G,"features":features}),
            )
            .await;
            event(&mut stream, json!({"type":"appearance"})).await;
            // Closing the connection ends the session.
        });
        let client = reqwest::Client::new();
        let response = client
            .post(format!("{base}/v1/runtimes/stream"))
            .body(REGISTER)
            .send()
            .await
            .unwrap();
        let mut events = Events {
            response,
            buffer: vec![],
        };
        let (_stop, mut stopping) = oneshot::channel();
        let (say, mut said) = mpsc::unbounded_channel();
        let mut app = App::new(move |line| say.send(line).unwrap());
        let fixture_auth = AuthHeader {
            name: "cf-access-token",
            value: "fixture".into(),
        };
        let ended = session(
            &client,
            &base,
            &fixture_auth,
            &mut events,
            &mut app,
            &mut stopping,
        );
        assert!(ended.await.is_err());
        server.await.unwrap();
        drop(app);
        let mut lines = Vec::new();
        while let Some(line) = said.recv().await {
            lines.push(line);
        }
        let mut expected = vec![
            json!({"appearance":"changed"}),
            json!({"cogora":"disconnected"}),
        ];
        if pushes {
            expected.insert(0, json!({"cogora":"connected"}));
        }
        assert_eq!(lines, expected);
    }
}
