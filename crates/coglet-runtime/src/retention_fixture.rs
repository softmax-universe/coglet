//! Synthetic loopback-only provider and AWS CLI fixtures for the retention test.
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Success,
    Rejected,
    Ambiguous,
    Timeout,
    Reflected,
    AwsError,
    AwsTimeout,
    Revoked,
}

pub(super) struct Pool {
    pub endpoint: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Pool {
    pub fn new(mode: Mode, canary: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/messages", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, s) = (hits.clone(), stop.clone());
        let join = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("loopback accept: {e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0; 1024];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&raw[..pos]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .map(|v| v.parse().unwrap())
                            })
                            .unwrap();
                        if raw.len() >= pos + 4 + len {
                            assert!(
                                headers.contains(&format!("x-api-key: {}", canary.to_lowercase())),
                                "fixture key missing"
                            );
                            assert!(
                                !raw[pos + 4..]
                                    .windows(canary.len())
                                    .any(|w| w == canary.as_bytes())
                            );
                            break;
                        }
                    }
                }
                h.fetch_add(1, Ordering::SeqCst);
                let (status, body) = match mode {
                    Mode::Rejected => (401, json!({"error":{"message":canary}})),
                    Mode::Ambiguous => (503, json!({"error":{"message":canary}})),
                    Mode::Reflected => (
                        200,
                        json!({"content":[{"type":"text","text":canary}],"usage":{"input_tokens":2,"output_tokens":1}}),
                    ),
                    Mode::Timeout => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n{canary}"
                        );
                        std::thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                    _ => (
                        200,
                        json!({"content":[{"type":"text","text":"synthetic answer"}],"usage":{"input_tokens":2,"output_tokens":1}}),
                    ),
                };
                let body = body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            endpoint,
            hits,
            stop,
            join: Some(join),
        }
    }
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}

pub(super) const AWS: &str = r##"#!/bin/sh
left=$1
right=$2
count=$3
mode=$4
shift 4
[ "$*" = 'secretsmanager get-secret-value --secret-id fixture/opaque-id --version-stage AWSCURRENT --output json' ] || exit 8
[ "$AWS_MAX_ATTEMPTS" = 1 ] || exit 9
[ "$AWS_IGNORE_CONFIGURED_ENDPOINT_URLS" = true ] || exit 10
printf . >> "$count"
printf '%s%s' "$left" "$right" >&2
case "$mode" in
  AwsError) printf '%s%s' "$left" "$right"; exit 1 ;;
  AwsTimeout) exec sleep 2 ;;
esac
printf '{"SecretString":"%s%s"}\n' "$left" "$right"
"##;
