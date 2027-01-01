use super::*;
use crate::face_presence::PresenceBackend;

fn select(targets: Vec<Target>, context: &Value) -> Option<Target> {
    super::select(targets, context, "chrome")
}

fn target(_origin: &str, visible: bool, here: bool) -> Target {
    Target {
        runtime_id: "tab".into(),
        visible,
        here,
        coglet_path: "/user/example/runtimes/tab/page".into(),
        browser: Some("chrome".into()),
        focused: true,
        fresh: true,
        age_ms: Some(0),
        lease_ms: 3000,
    }
}
#[test]
fn focus_contract_requires_unique_fresh_foreground_family() {
    let yes = || target("https://shop.example", true, true);
    for family in ["safari", "firefox", "chrome", "edge"] {
        let mut t = yes();
        t.browser = Some(family.into());
        assert!(super::select(vec![t], &Value::Null, family).is_some());
        assert!(super::select(vec![yes()], &Value::Null, "other").is_none());
    }
    assert!(select(vec![yes(), yes()], &Value::Null).is_none());
    for field in [
        "visible", "here", "focused", "fresh", "browser", "age_ms", "lease_ms",
    ] {
        let mut value = serde_json::json!({"runtime_id":"tab","coglet_path":"/u/tab/page",
            "visible":true,"here":true,"focused":true,"fresh":true,"browser":"chrome","age_ms":0,"lease_ms":3000});
        value[field] = match field {
            "browser" | "age_ms" => Value::Null,
            "lease_ms" => json!(0),
            _ => json!(false),
        };
        let t: Target = serde_json::from_value(value).unwrap();
        assert!(select(vec![t], &Value::Null).is_none(), "{field}");
    }
    let mut expired = yes();
    expired.age_ms = Some(3000);
    assert!(select(vec![expired], &Value::Null).is_none());
    let old: Target = serde_json::from_value(
        json!({"runtime_id":"tab","coglet_path":"/u/tab/page","visible":true,"here":true}),
    )
    .unwrap();
    assert!(select(vec![old], &Value::Null).is_none());
    let mut background = yes();
    background.focused = false;
    assert!(select(vec![yes(), background], &Value::Null).is_some());
}

#[tokio::test]
async fn non_browser_never_starts_discovery() {
    assert!(
        Page::discover(None, "com.apple.finder", &Value::Null)
            .await
            .is_none()
    );
}

async fn response(parts: &[&str]) -> reqwest::Response {
    let _ = rustls::crypto::ring::default_provider().install_default();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = parts.concat();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let _ = socket.read(&mut request).await.unwrap();
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        for byte in body.bytes() {
            socket.write_all(&[byte]).await.unwrap();
        }
    });
    reqwest::get(format!("http://{addr}")).await.unwrap()
}
#[tokio::test]
async fn hosted_sse_handles_keepalive_crlf_and_page_reply() {
    let response = response(&[": waiting\r\n\r\n", "data: {\"kind\":\"other\",\"body\":{}}\r\n\r\n", "data: {\"kind\":\"page.reply\",\"body\":{\"status\":\"succeeded\",\"result\":{\"payload_json\":\"{}\"}}}\r\n\r\n"]).await;
    assert_eq!(
        answer(response).await.unwrap(),
        json!({"payload_json":"{}"})
    );
}
#[tokio::test]
async fn hosted_sse_rejects_end_failure_truncation_and_oversize() {
    for text in [
        "event: end\ndata: {\"reason\":\"withdrawn\"}\n\n",
        "data: {\"kind\":\"page.reply\",\"body\":{\"status\":\"failed\"}}\n\n",
        "data: {",
        "data: invalid\n\n",
    ] {
        assert!(answer(response(&[text]).await).await.is_err());
    }
    let large = "x".repeat(MAX_REPLY + 1);
    assert!(answer(response(&[&large]).await).await.is_err());
}

#[tokio::test]
async fn perform_sends_hosted_ask_envelope_and_returns_untrusted_result() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for op in ["describe", "act"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = [0; 4096];
            assert!(stream.read(&mut req).await.unwrap() > 0);
            let body = json!({"targets":[{"runtime_id":"tab","coglet_path":"/user/example/runtimes/tab/page","visible":true,"here":true,"browser":"chrome","focused":true,"fresh":true,"age_ms":0,"lease_ms":3000}]}).to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                header.push(byte[0]);
            }
            let header = String::from_utf8(header).unwrap();
            assert!(header.starts_with("POST /v1/coglets/user/example/runtimes/tab/page:ask "));
            assert!(header.to_lowercase().contains("cf-access-token: aa.bb.cc"));
            let size: usize = header
                .lines()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; size];
            stream.read_exact(&mut body).await.unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["kind"], "router.message");
            assert_eq!(request["body"]["op"], op);
            assert!(
                request["timeout_ms"].as_u64().unwrap()
                    <= if op == "describe" { 10_000 } else { 30_000 }
            );
            if op == "act" {
                assert_eq!(request["body"]["payload_json"], "{}");
            }
            let answer = "data: {\"kind\":\"page.reply\",\"body\":{\"status\":\"succeeded\",\"result\":{\"payload_json\":\"{}\"}}}\n\n";
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).as_bytes()).await.unwrap();
        }
    });
    let settings = Settings {
        url: base.clone(),
        cloudflared: Some("/unused".into()),
        token_socket: None,
        stream_turn_logs: false,
    };
    let mut page = Page {
        client: reqwest::Client::new(),
        auth: Arc::new(Cogent::new(settings)),
        token: Some(AuthHeader {
            name: "cf-access-token",
            value: "aa.bb.cc".into(),
        }),
        base,
        target: target("https://shop.example", true, true),
        expires: Instant::now(),
        family: "chrome".into(),
        invalid: false,
    };
    for cap in ["web_page.describe", "web_page.act"] {
        assert_eq!(
            page.perform(
                cap,
                json!({"payload_json":"{}"}),
                Instant::now() + Duration::from_secs(60),
                || true
            )
            .await,
            json!({"untrusted_page":{"payload_json":"{}"}})
        );
    }
    server.await.unwrap();
    let timed = page
        .perform(
            "web_page.act",
            json!({"payload_json":"{}"}),
            Instant::now(),
            || true,
        )
        .await;
    assert_eq!(timed["error"], "deadline_exceeded");
}

#[tokio::test]
async fn discovery_refreshes_401_without_cogent_state_lock() {
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("token");
    std::fs::write(&tool, "#!/bin/sh\necho aa.bb.cc\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for status in [401, 200] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = [0; 4096];
            let size = stream.read(&mut req).await.unwrap();
            assert!(
                std::str::from_utf8(&req[..size])
                    .unwrap()
                    .starts_with("GET /v1/runtimes/page-coglets ")
            );
            let body = json!({"targets":[{"coglet_path":"/user/example/runtimes/tab/page","runtime_id":"tab","visible":true,"here":true,"browser":"safari","focused":true,"fresh":true,"age_ms":0,"lease_ms":3000}]}).to_string();
            stream.write_all(format!("HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let settings = Settings {
        url,
        cloudflared: Some(tool),
        token_socket: None,
        stream_turn_logs: false,
    };
    let page = Page::discover(
        Some(settings),
        "com.apple.Safari",
        &json!({"app_in_front":"Safari", "chrome":{"in_front":false,"tab":"open","site":"other.example"}}),
    ).await;
    assert!(page.is_some());
    server.await.unwrap();
}

#[tokio::test]
async fn foreground_observation_is_pinned_and_never_retargets() {
    use super::super::backend::AppPresenceBackend;
    use iroh::SecretKey;
    let root = tempfile::tempdir().unwrap();
    let clock = crate::app_presence::clock::resume(root.path()).unwrap();
    let kernel = crate::Kernel::open_with_presence_clock(
        root.path(),
        SecretKey::generate().public(),
        Arc::new(|| Some(1)),
        clock.clone(),
    )
    .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = AppPresenceBackend::new(kernel, &face, clock).unwrap();
    assert!(backend.page_foreground(None).is_none());
    backend
        .init_or_upsert_face(SecretKey::generate().public())
        .await
        .unwrap();
    backend.set_face_present(true, "test").await.unwrap();
    backend
        .foreground(1, "com.apple.Safari".into())
        .await
        .unwrap();
    let pinned = backend.page_foreground(Some(1)).unwrap();
    assert_eq!(pinned.1, "com.apple.Safari");
    backend
        .foreground(2, "org.mozilla.firefox".into())
        .await
        .unwrap();
    assert!(backend.page_foreground(Some(1)).is_none());
    assert_ne!(backend.page_foreground(None).as_ref(), Some(&pinned));
    backend
        .foreground(3, "com.apple.finder".into())
        .await
        .unwrap();
    assert!(browser_family(&backend.page_foreground(None).unwrap().1).is_none());
    backend.reset_session();
    assert!(backend.page_foreground(None).is_none());
}

#[tokio::test]
async fn stale_ambiguous_disconnected_or_switched_targets_never_receive_ask() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = rustls::crypto::ring::default_provider().install_default();
    for reason in [
        "expired",
        "delayed",
        "ambiguous",
        "disconnect",
        "different",
        "foreground",
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = [0; 4096];
            assert!(socket.read(&mut req).await.unwrap() > 0);
            let mut t = json!({"runtime_id":"tab","coglet_path":"/user/example/runtimes/tab/page",
                "visible":true,"here":true,"browser":"chrome","focused":true,"fresh":true,"age_ms":0,"lease_ms":3000});
            if reason == "expired" {
                t["lease_ms"] = json!(0);
            }
            if reason == "different" {
                t["runtime_id"] = json!("another-tab");
            }
            if reason == "delayed" {
                t["lease_ms"] = json!(1);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let targets = match reason {
                "ambiguous" => vec![t.clone(), t],
                "disconnect" => vec![],
                _ => vec![t],
            };
            let body = json!({"targets": targets}).to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err(),
                "must not send ask"
            );
        });
        let mut page = Page {
            client: reqwest::Client::new(),
            auth: Arc::new(Cogent::new(Settings {
                url: base.clone(),
                cloudflared: Some("/unused".into()),
                token_socket: None,
                stream_turn_logs: false,
            })),
            token: Some(AuthHeader {
                name: "cf-access-token",
                value: "aa.bb.cc".into(),
            }),
            base,
            target: target("", true, true),
            expires: Instant::now(),
            family: "chrome".into(),
            invalid: false,
        };
        let result = page
            .perform(
                "web_page.describe",
                json!({}),
                Instant::now() + Duration::from_secs(1),
                || reason != "foreground",
            )
            .await;
        assert!(result.get("error").is_some(), "{reason}: {result}");
        assert!(page.invalid);
        server.await.unwrap();
    }
}
