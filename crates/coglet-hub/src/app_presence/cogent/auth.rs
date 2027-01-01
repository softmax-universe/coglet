//! Cogora auth header acquisition via local `auth.sock` or `cloudflared` fallback.
use super::{Cogent, TOOL};
use serde_json::{Value, json};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::app_presence) struct AuthHeader {
    pub name: &'static str,
    pub value: String,
}

impl Cogent {
    pub(in crate::app_presence) fn auth_header(
        &self,
        rejected: Option<&str>,
    ) -> Result<AuthHeader, &'static str> {
        if let Some(socket) = &self.settings.token_socket {
            match Self::socket_auth_header(socket, rejected) {
                Ok(header) => return Ok(header),
                Err(_) if self.settings.cloudflared.is_some() => {}
                Err(why) => return Err(why),
            }
        }
        if let Some(cloudflared) = &self.settings.cloudflared {
            return self.cloudflared_token(cloudflared).map(|value| AuthHeader {
                name: "cf-access-token",
                value,
            });
        }
        Err("signed_out")
    }

    #[cfg(unix)]
    fn socket_auth_header(path: &Path, rejected: Option<&str>) -> Result<AuthHeader, &'static str> {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(path).map_err(|_| "signed_out")?;
        let timeout = Duration::from_secs(2);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let request = match rejected {
            Some(old) => json!({"kind": "token", "rejected": old}),
            None => json!({"kind": "token"}),
        };
        let mut line = serde_json::to_vec(&request).map_err(|_| "signed_out")?;
        line.push(b'\n');
        stream.write_all(&line).map_err(|_| "signed_out")?;
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut reply = String::new();
        stream
            .take(16 * 1024)
            .read_to_string(&mut reply)
            .map_err(|_| "signed_out")?;
        let first = reply.lines().next().unwrap_or_default().trim();
        let parsed: Value = serde_json::from_str(first).map_err(|_| "signed_out")?;
        let header = parsed["header"].as_str().ok_or("signed_out")?;
        let name = if header.eq_ignore_ascii_case("authorization") {
            "authorization"
        } else if header.eq_ignore_ascii_case("cf-access-token") {
            "cf-access-token"
        } else {
            return Err("signed_out");
        };
        let value = parsed["value"].as_str().ok_or("signed_out")?.trim();
        if value.is_empty()
            || value.len() > 8192
            || !value.bytes().all(|b| (0x20..=0x7E).contains(&b))
        {
            return Err("signed_out");
        }
        if name == "authorization" {
            let Some(rest) = value.strip_prefix("Bearer ") else {
                return Err("signed_out");
            };
            if rest.is_empty() || rest.bytes().any(|b| b.is_ascii_whitespace()) {
                return Err("signed_out");
            }
        }
        Ok(AuthHeader {
            name,
            value: value.to_owned(),
        })
    }

    #[cfg(not(unix))]
    fn socket_auth_header(
        _path: &Path,
        _rejected: Option<&str>,
    ) -> Result<AuthHeader, &'static str> {
        Err("signed_out")
    }

    fn cloudflared_token(&self, cloudflared: &Path) -> Result<String, &'static str> {
        let app = format!("--app={}", self.settings.url);
        let mut child = Command::new(cloudflared)
            .args(["access", "token", &app])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "no_tool")?;
        let ends = Instant::now() + TOOL;
        // A token is far smaller than a pipe, so the tool never waits for a reader.
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < ends => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("signed_out");
                }
            }
        };
        let mut printed = String::new();
        if let Some(out) = child.stdout.take() {
            let _ = out.take(16 * 1024).read_to_string(&mut printed);
        }
        let token = printed.trim();
        let parts: Vec<_> = token.split('.').collect();
        let letters = |part: &&str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if status.success() && parts.len() == 3 && parts.iter().all(letters) {
            Ok(token.to_owned())
        } else {
            Err("signed_out")
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{cogora, pair, past, tool, whose};
    use super::super::{COGORA, Settings};
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;

    #[test]
    fn token_socket_serves_opaque_bearer_and_refreshes_on_rejection() {
        let dir = tempfile::Builder::new().prefix("csock").tempdir().unwrap();
        let sock_path = dir.path().join("auth.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let (seen_tx, seen_rx) = mpsc::channel::<Value>();
        let server = std::thread::spawn(move || {
            for (idx, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut buf = String::new();
                stream.read_to_string(&mut buf).unwrap();
                let req: Value = serde_json::from_str(buf.trim()).unwrap();
                seen_tx.send(req).unwrap();
                let reply = if idx == 0 {
                    json!({"header": "authorization", "value": "Bearer opaque-token-1"})
                } else {
                    json!({"header": "authorization", "value": "Bearer opaque-token-2"})
                };
                let _ = writeln!(stream, "{reply}");
            }
        });

        let (url, told) = cogora(vec![
            whose(),
            (401, String::new()),
            whose(),
            past(json!([["From Mac", "OK."]])),
        ]);
        let settings = Settings {
            cloudflared: None,
            token_socket: Some(sock_path),
            url,
            stream_turn_logs: false,
        };
        assert!(settings.valid());
        let cogent = Cogent::new(settings);
        cogent.catch_up().unwrap();
        server.join().unwrap();

        let (all, _) = cogent.joined(vec![], vec![], &[]);
        assert_eq!(all, vec![pair("From Mac", "OK.")]);

        let first_req = seen_rx.recv().unwrap();
        assert_eq!(first_req["kind"], "token");
        assert!(first_req["rejected"].is_null());

        let second_req = seen_rx.recv().unwrap();
        assert_eq!(second_req["kind"], "token");
        assert_eq!(second_req["rejected"], "Bearer opaque-token-1");

        let (head1, _) = told.recv().unwrap();
        assert!(head1.contains("authorization: bearer opaque-token-1"));
        let _ = told.recv().unwrap();
        let (head3, _) = told.recv().unwrap();
        assert!(head3.contains("authorization: bearer opaque-token-2"));
    }

    #[test]
    fn token_socket_falls_back_to_cloudflared_and_rejects_invalid_headers() {
        let dir = tempfile::Builder::new().prefix("cfall").tempdir().unwrap();
        let sock_path = dir.path().join("auth.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let server = std::thread::spawn(move || {
            for (idx, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut buf = String::new();
                let _ = stream.read_to_string(&mut buf);
                if idx == 0 {
                    let _ = writeln!(
                        stream,
                        "{}",
                        json!({"header": "authorization", "value": "Bearer bad\r\nX: y"})
                    );
                } else {
                    let _ = writeln!(stream, "{}", json!({"error": "signed_out"}));
                }
            }
        });

        let only_socket = Cogent::new(Settings {
            cloudflared: None,
            token_socket: Some(sock_path.clone()),
            url: COGORA.into(),
            stream_turn_logs: false,
        });
        assert_eq!(only_socket.auth_header(None), Err("signed_out"));

        let with_fallback = Cogent::new(Settings {
            cloudflared: Some(tool(&dir, "echo aa.bb.cc")),
            token_socket: Some(sock_path),
            url: COGORA.into(),
            stream_turn_logs: false,
        });
        assert_eq!(
            with_fallback.auth_header(None),
            Ok(AuthHeader {
                name: "cf-access-token",
                value: "aa.bb.cc".into(),
            })
        );
        server.join().unwrap();

        let empty = Settings {
            cloudflared: None,
            token_socket: None,
            url: COGORA.into(),
            stream_turn_logs: false,
        };
        assert!(!empty.valid());
    }
}
