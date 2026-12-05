//! Minimal strict HTTP/1.1 listener for the lease endpoint and the MCP gateway.
//!
//! One request per connection (`Connection: close`), bounded header and body sizes,
//! `Content-Length` bodies only (no chunked, no `Expect`, no `Upgrade`), no query
//! strings, thread-per-connection with a hard connection cap and I/O deadlines.
//! It speaks plain TCP: TLS for the node-facing endpoint is terminated in front of
//! it (see module docs) and is NOT provided here.
use super::{
    GATEWAY_PATH, LEASE_PATH, REVOKE_PATH,
    service::{Gateway, GatewayError, GatewayRequest, LeaseRequest, bearer},
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub max_connections: usize,
    pub max_header_bytes: usize,
    pub max_lease_body: usize,
    pub io_deadline: Duration,
}
impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            max_connections: 32,
            max_header_bytes: 16 * 1024,
            max_lease_body: 4096,
            io_deadline: Duration::from_secs(15),
        }
    }
}

pub struct GatewayServer;
pub struct ServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl ServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl GatewayServer {
    pub fn bind(
        addr: SocketAddr,
        gateway: Arc<Gateway>,
        config: ServerConfig,
    ) -> std::io::Result<ServerHandle> {
        // This transport has no TLS. Only a local TLS terminator may reach it;
        // never expose node or lease bearers on a cleartext network listener.
        if !addr.ip().is_loopback() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "MCP gateway plaintext listener must bind loopback behind TLS",
            ));
        }
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if active.fetch_add(1, Ordering::SeqCst) >= config.max_connections {
                            active.fetch_sub(1, Ordering::SeqCst);
                            let mut s = stream;
                            let _ = respond(&mut s, 503, None, "unavailable", &[]);
                            continue;
                        }
                        let (gw, cfg, act) = (gateway.clone(), config.clone(), active.clone());
                        std::thread::spawn(move || {
                            let _ = serve(stream, &gw, &cfg);
                            act.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Ok(ServerHandle {
            addr,
            stop,
            thread: Some(thread),
        })
    }
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    content_type: Option<&str>,
    body: impl AsRef<[u8]>,
    extra: &[(&str, String)],
) -> std::io::Result<()> {
    let body = body.as_ref();
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        _ => "Service Unavailable",
    };
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    if status != 204 && status != 202 {
        head += &format!(
            "Content-Type: {}\r\n",
            content_type.unwrap_or("application/json")
        );
    }
    head += &format!(
        "Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        // Values are server-generated; refuse anything that could split headers.
        if !v.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            continue;
        }
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
fn respond_error(stream: &mut TcpStream, error: &GatewayError) -> std::io::Result<()> {
    let mut extra = Vec::new();
    match error {
        GatewayError::Unauthenticated => extra.push(("WWW-Authenticate", "Bearer".to_owned())),
        GatewayError::MethodNotAllowed => extra.push(("Allow", "POST".to_owned())),
        _ => {}
    }
    let body = format!("{{\"error\":\"{}\"}}", error.code());
    respond(
        stream,
        error.status(),
        Some("application/json"),
        body,
        &extra,
    )
}

struct Parsed {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    content_length: Option<usize>,
    /// Body bytes already read together with the head.
    leftover: Vec<u8>,
}

fn ingress_budget(stream: &TcpStream, deadline: Instant) -> Result<(), GatewayError> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or(GatewayError::BadRequest("ingress timeout"))?;
    stream
        .set_read_timeout(Some(remaining.min(Duration::from_secs(5))))
        .map_err(|_| GatewayError::BadRequest("ingress timeout"))
}

fn ingress_live(deadline: Instant) -> Result<(), GatewayError> {
    if Instant::now() >= deadline {
        return Err(GatewayError::BadRequest("ingress timeout"));
    }
    Ok(())
}

fn read_head(
    stream: &mut TcpStream,
    max: usize,
    deadline: Instant,
) -> Result<Parsed, GatewayError> {
    let bad = GatewayError::BadRequest("malformed request");
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 2048];
    let end = loop {
        ingress_live(deadline)?;
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > max {
            return Err(GatewayError::BadRequest("headers too large"));
        }
        ingress_budget(stream, deadline)?;
        let n = stream.read(&mut chunk).map_err(|_| bad.clone())?;
        ingress_live(deadline)?;
        if n == 0 {
            return Err(bad);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    if end > max {
        return Err(GatewayError::BadRequest("headers too large"));
    }
    let head = std::str::from_utf8(&buf[..end]).map_err(|_| bad.clone())?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or(bad.clone())?;
    let parts: Vec<&str> = request_line.split(' ').collect();
    if parts.len() != 3 || parts[2] != "HTTP/1.1" {
        return Err(bad);
    }
    let (method, target) = (parts[0], parts[1]);
    if method.is_empty() || method.len() > 8 || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(bad);
    }
    if !target.starts_with('/')
        || target.len() > 128
        || !target
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'?' && b != b'#')
    {
        return Err(GatewayError::BadRequest("target"));
    }
    let mut headers = Vec::new();
    let mut content_length = None;
    for line in lines {
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(GatewayError::BadRequest("obsolete line folding"));
        }
        let (name, value) = line.split_once(':').ok_or(bad.clone())?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(bad);
        }
        let value = value.trim_matches(|c| c == ' ' || c == '\t');
        if !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..0x7f).contains(&b))
        {
            return Err(bad);
        }
        let name = name.to_ascii_lowercase();
        if matches!(name.as_str(), "transfer-encoding" | "expect" | "upgrade") {
            return Err(GatewayError::BadRequest("header not allowed"));
        }
        if name == "content-length" {
            if content_length.is_some()
                || value.is_empty()
                || value.len() > 9
                || !value.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(GatewayError::BadRequest("content-length"));
            }
            content_length = value.parse::<usize>().ok();
        }
        if headers.len() >= 40 {
            return Err(GatewayError::BadRequest("too many headers"));
        }
        headers.push((name, value.to_owned()));
    }
    Ok(Parsed {
        method: method.to_owned(),
        path: target.to_owned(),
        headers,
        content_length,
        leftover: buf[end + 4..].to_vec(),
    })
}

fn read_body(
    stream: &mut TcpStream,
    p: &mut Parsed,
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, GatewayError> {
    let len = p
        .content_length
        .ok_or(GatewayError::BadRequest("content-length required"))?;
    if len > limit {
        return Err(GatewayError::TooLarge);
    }
    let mut body = std::mem::take(&mut p.leftover);
    ingress_live(deadline)?;
    if body.len() > len {
        return Err(GatewayError::BadRequest("trailing bytes")); // pipelining/smuggling
    }
    let mut chunk = [0u8; 4096];
    while body.len() < len {
        ingress_budget(stream, deadline)?;
        let want = (len - body.len()).min(chunk.len());
        let n = stream
            .read(&mut chunk[..want])
            .map_err(|_| GatewayError::BadRequest("body"))?;
        ingress_live(deadline)?;
        if n == 0 {
            return Err(GatewayError::BadRequest("body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    ingress_live(deadline)?;
    Ok(body)
}

/// Read (and discard) a bounded amount of an oversized body so closing the socket
/// does not reset the connection before the client sees the error response.
fn drain(stream: &mut TcpStream, declared: usize, already: usize) {
    let mut left = declared.saturating_sub(already).min(256 * 1024);
    let end = Instant::now() + Duration::from_secs(1);
    let mut chunk = [0u8; 4096];
    while left > 0 && Instant::now() < end {
        match stream.read(&mut chunk[..left.min(4096)]) {
            Ok(0) | Err(_) => break,
            Ok(n) => left -= n,
        }
    }
}

fn serve(mut stream: TcpStream, gateway: &Gateway, cfg: &ServerConfig) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(cfg.io_deadline))?;
    let deadline = Instant::now() + cfg.io_deadline;
    let mut parsed = match read_head(&mut stream, cfg.max_header_bytes, deadline) {
        Ok(p) => p,
        Err(e) => return respond_error(&mut stream, &e),
    };
    let route = parsed.path.clone();
    if ![GATEWAY_PATH, LEASE_PATH, REVOKE_PATH].contains(&route.as_str()) {
        return respond_error(&mut stream, &GatewayError::NotFound);
    }
    if parsed.method != "POST" {
        return respond_error(&mut stream, &GatewayError::MethodNotAllowed);
    }
    let limit = if route == GATEWAY_PATH {
        gateway.config().max_request_body
    } else {
        cfg.max_lease_body
    };
    let body = match read_body(&mut stream, &mut parsed, limit, deadline) {
        Ok(b) => b,
        Err(e) => {
            drain(
                &mut stream,
                parsed.content_length.unwrap_or(0),
                parsed.leftover.len(),
            );
            return respond_error(&mut stream, &e);
        }
    };
    if let Err(error) = ingress_live(deadline) {
        return respond_error(&mut stream, &error);
    }
    if route == GATEWAY_PATH {
        return match gateway.handle_gateway(GatewayRequest {
            method: parsed.method,
            headers: parsed.headers,
            body,
        }) {
            Ok(r) => {
                let mut extra = Vec::new();
                if let Some(id) = r.mcp_session_id {
                    extra.push(("Mcp-Session-Id", id));
                }
                respond(&mut stream, r.status, r.content_type, r.body, &extra)
            }
            Err(e) => respond_error(&mut stream, &e),
        };
    }
    // Lease and revoke: share the same strict header allow-list as the gateway.
    let auth = parsed
        .headers
        .iter()
        .find(|(k, _)| k == "authorization")
        .map(|(_, v)| v.as_str());
    let result = (|| -> Result<Vec<u8>, GatewayError> {
        let mut seen = std::collections::BTreeSet::new();
        for (k, _) in &parsed.headers {
            if !seen.insert(k.as_str()) {
                return Err(GatewayError::BadRequest("duplicate header"));
            }
            if ![
                "host",
                "authorization",
                "content-type",
                "content-length",
                "accept",
                "accept-encoding",
                "accept-language",
                "user-agent",
                "connection",
            ]
            .contains(&k.as_str())
            {
                return Err(GatewayError::BadRequest("header not allowed"));
            }
        }
        let token = bearer(auth).ok_or(GatewayError::Unauthenticated)?;
        if route == REVOKE_PATH {
            ingress_live(deadline)?;
            gateway.revoke_by_token(&token)?;
            return Ok(Vec::new());
        }
        let ct = parsed
            .headers
            .iter()
            .find(|(k, _)| k == "content-type")
            .map(|(_, v)| v.to_ascii_lowercase());
        if ct
            .as_deref()
            .map(|c| c.split(';').next().unwrap_or("").trim())
            != Some("application/json")
        {
            return Err(GatewayError::UnsupportedMedia);
        }
        let request: LeaseRequest =
            serde_json::from_slice(&body).map_err(|_| GatewayError::BadRequest("lease request"))?;
        ingress_live(deadline)?;
        let grant = gateway.issue_lease(&token, &request)?;
        serde_json::to_vec(&grant).map_err(|_| GatewayError::Unavailable)
    })();
    match result {
        Ok(b) if route == REVOKE_PATH => respond(&mut stream, 204, None, b, &[]),
        Ok(b) => respond(&mut stream, 200, Some("application/json"), b, &[]),
        Err(e) => respond_error(&mut stream, &e),
    }
}

#[cfg(test)]
mod ingress_deadline_tests {
    use super::*;
    use std::net::TcpListener;

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = listener.accept().unwrap().0;
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        (client, server)
    }

    #[test]
    fn final_header_fragment_after_ingress_cutoff_is_refused() {
        let (mut client, mut server) = pair();
        client
            .write_all(b"POST /mcp HTTP/1.1\r\nContent-Length: 0\r\n")
            .unwrap();
        let deadline = Instant::now() + Duration::from_millis(20);
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = client.write_all(b"\r\n");
        });
        assert!(read_head(&mut server, 4096, deadline).is_err());
        sender.join().unwrap();
    }

    #[test]
    fn final_body_fragment_after_ingress_cutoff_is_refused() {
        let (mut client, mut server) = pair();
        let mut parsed = Parsed {
            method: "POST".into(),
            path: "/mcp".into(),
            headers: Vec::new(),
            content_length: Some(2),
            leftover: vec![b'{'],
        };
        let deadline = Instant::now() + Duration::from_millis(20);
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = client.write_all(b"}");
        });
        assert!(read_body(&mut server, &mut parsed, 4096, deadline).is_err());
        sender.join().unwrap();
    }

    #[test]
    fn already_buffered_body_is_not_admitted_after_deadline() {
        let (_client, mut server) = pair();
        let mut parsed = Parsed {
            method: "POST".into(),
            path: "/mcp".into(),
            headers: Vec::new(),
            content_length: Some(2),
            leftover: b"{}".to_vec(),
        };
        assert!(read_body(&mut server, &mut parsed, 4096, Instant::now()).is_err());
    }

    #[test]
    fn complete_live_request_still_parses() {
        let (mut client, mut server) = pair();
        client
            .write_all(b"POST /mcp HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut parsed = read_head(&mut server, 4096, deadline).unwrap();
        assert_eq!(
            read_body(&mut server, &mut parsed, 4096, deadline).unwrap(),
            b"{}"
        );
    }
}
