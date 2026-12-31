use super::*;

fn select(targets: Vec<Target>, context: &Value) -> Option<Target> {
    super::select(targets, context, "chrome")
}

#[test]
fn chrome_hostname_never_selects_a_remote_runtime() {
    let context = json!({"chrome":{"in_front":true,"tab":"open","site":"shop.example"}});
    let remote = || target("https://shop.example", true, false);
    assert!(select(vec![remote()], &context).is_none());
    let selected = select(
        vec![remote(), target("https://shop.example", true, true)],
        &context,
    )
    .unwrap();
    assert!(selected.here);
}

#[test]
fn background_chrome_does_not_disable_other_foreground_browsers() {
    for bundle in [
        "com.apple.Safari",
        "org.mozilla.firefox",
        "com.microsoft.edgemac",
    ] {
        let family = browser_family(bundle).unwrap();
        let context = json!({"chrome":{"in_front":false,"tab":"open","site":"other.example"}});
        let local = || target("https://shop.example", true, true);
        assert!(super::select(vec![local()], &context, family).is_some());
        assert!(super::select(vec![], &context, family).is_none());
        assert!(super::select(vec![local(), local()], &context, family).is_none());
        assert!(
            super::select(
                vec![target("https://shop.example", true, false)],
                &context,
                family
            )
            .is_none()
        );
        assert!(
            super::select(
                vec![target("https://shop.example", false, true)],
                &context,
                family
            )
            .is_none()
        );
    }
}

fn target(origin: &str, visible: bool, here: bool) -> Target {
    Target {
        origin: origin.into(),
        visible,
        here,
        coglet_path: "/user/example/runtimes/tab/page".into(),
    }
}
#[test]
fn discovery_is_strictly_single_visible_target() {
    let chrome = json!({"chrome":{"in_front":true,"tab":"open","site":"shop.example"}});
    let yes = || target("https://shop.example:8443", true, true);
    assert!(select(vec![yes()], &chrome).is_some());
    assert!(select(vec![yes(), yes()], &chrome).is_none());
    assert!(select(vec![target("https://shop.example", false, true)], &chrome).is_none());
    assert!(
        select(
            vec![target("https://evilshop.example", true, true)],
            &chrome
        )
        .is_none()
    );
    assert!(
        select(
            vec![target("https://shop.example.evil", true, true)],
            &chrome
        )
        .is_none()
    );
    assert!(
        select(
            vec![yes()],
            &json!({"chrome":{"in_front":false,"tab":"open","site":"shop.example"}})
        )
        .is_none()
    );
    assert!(
        select(
            vec![yes()],
            &json!({"chrome":{"in_front":true,"tab":"private","site":"shop.example"}})
        )
        .is_none()
    );
    let long = format!("https://{}.shop.example", "a".repeat(40));
    assert!(select(vec![target(&long, true, true)], &chrome).is_some());
    assert!(select(vec![], &chrome).is_none());
    let off = json!({"error":"off"});
    assert!(select(vec![target("https://shop.example", true, true)], &off).is_some());
    assert!(select(vec![target("https://shop.example", true, false)], &off).is_none());
    assert!(select(vec![target("https://shop.example", false, true)], &off).is_none());
    // Ambiguous IPv4/IPv6 registrations and two visible tabs both fail closed.
    assert!(
        select(
            vec![
                target("https://shop.example", true, true),
                target("https://shop.example", true, true)
            ],
            &off
        )
        .is_none()
    );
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
        cloudflared: "/unused".into(),
        stream_turn_logs: false,
    };
    let mut page = Page {
        client: reqwest::Client::new(),
        auth: Arc::new(Cogent::new(settings)),
        token: Some("aa.bb.cc".into()),
        base,
        target: target("https://shop.example", true, true),
    };
    for cap in ["web_page.describe", "web_page.act"] {
        assert_eq!(
            page.perform(
                cap,
                json!({"payload_json":"{}"}),
                Instant::now() + Duration::from_secs(60)
            )
            .await,
            json!({"untrusted_page":{"payload_json":"{}"}})
        );
    }
    server.await.unwrap();
    let timed = page
        .perform("web_page.act", json!({"payload_json":"{}"}), Instant::now())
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
            let body = json!({"targets":[{"coglet_path":"/user/example/runtimes/tab/page","origin":"https://shop.example","visible":true,"here":true}]}).to_string();
            stream.write_all(format!("HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let settings = Settings {
        url,
        cloudflared: tool,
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
