use super::*;

fn target(origin: &str, visible: bool, here: bool) -> Target {
    Target { origin: origin.into(), visible, here, coglet_path: "/user/example/runtimes/tab/page".into() }
}
#[test]
fn discovery_is_strictly_single_visible_target() {
    let chrome = json!({"chrome":{"in_front":true,"tab":"open","site":"shop.example"}});
    let yes = || target("https://shop.example:8443", true, false);
    assert!(select(vec![yes()], &chrome).is_some());
    assert!(select(vec![yes(), yes()], &chrome).is_none());
    assert!(select(vec![target("https://shop.example", false, true)], &chrome).is_none());
    assert!(select(vec![target("https://evilshop.example", true, true)], &chrome).is_none());
    assert!(select(vec![target("https://shop.example.evil", true, true)], &chrome).is_none());
    assert!(select(vec![yes()], &json!({"chrome":{"in_front":false,"tab":"open","site":"shop.example"}})).is_none());
    assert!(select(vec![yes()], &json!({"chrome":{"in_front":true,"tab":"private","site":"shop.example"}})).is_none());
    let long = format!("https://{}.shop.example", "a".repeat(40));
    assert!(select(vec![target(&long,true,false)], &chrome).is_some());
    assert!(select(vec![], &chrome).is_none());
    let off = json!({"error":"off"});
    assert!(select(vec![target("https://shop.example", true, true)], &off).is_some());
    assert!(select(vec![target("https://shop.example", true, false)], &off).is_none());
    assert!(select(vec![target("https://shop.example", false, true)], &off).is_none());
    // Ambiguous IPv4/IPv6 registrations and two visible tabs both fail closed.
    assert!(select(vec![target("https://shop.example",true,true),target("https://shop.example",true,true)], &off).is_none());
}

#[tokio::test]
async fn non_browser_never_starts_discovery() {
    assert!(Page::discover(None, "com.apple.finder", &Value::Null).await.is_none());
}

async fn response(parts: &[&str]) -> reqwest::Response {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = parts.concat();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let _ = socket.read(&mut request).await.unwrap();
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        for byte in body.bytes() { socket.write_all(&[byte]).await.unwrap(); }
    });
    reqwest::get(format!("http://{addr}")).await.unwrap()
}
#[tokio::test]
async fn hosted_sse_handles_keepalive_crlf_and_page_reply() {
    let response = response(&[": waiting\r\n\r\n", "data: {\"kind\":\"other\",\"body\":{}}\r\n\r\n", "data: {\"kind\":\"page.reply\",\"body\":{\"status\":\"succeeded\",\"result\":{\"payload_json\":\"{}\"}}}\r\n\r\n"]).await;
    assert_eq!(answer(response).await.unwrap(), json!({"payload_json":"{}"}));
}
#[tokio::test]
async fn hosted_sse_rejects_end_failure_truncation_and_oversize() {
    for text in ["event: end\ndata: {\"reason\":\"withdrawn\"}\n\n", "data: {\"kind\":\"page.reply\",\"body\":{\"status\":\"failed\"}}\n\n", "data: {", "data: invalid\n\n"] {
        assert!(answer(response(&[text]).await).await.is_err());
    }
    let large = "x".repeat(MAX_REPLY + 1);
    assert!(answer(response(&[&large]).await).await.is_err());
}
