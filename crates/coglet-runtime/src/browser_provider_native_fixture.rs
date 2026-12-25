//! Ephemeral TLS fixture keys generated for this process only, never deployment
//! credentials. Actual TCP/TLS/HTTP-upgrade is used on both Linux and the Mini.
use super::*;
use std::{net::TcpListener, process::Command, sync::mpsc, thread};

impl NativeBrowserProviderWriter<'_> {
    pub(crate) fn test_replace_request_pin(&mut self, request: String) {
        self.identity.request = request;
    }
    pub(crate) fn test_ciphertext_written(&self) -> usize {
        self.connection.inner.as_ref().unwrap().ciphertext_written
    }
    pub(crate) fn test_actual_would_block(&self) -> bool {
        self.connection.inner.as_ref().unwrap().last_would_block
    }
    pub(crate) fn test_fill_tcp(&mut self) -> usize {
        self.connection.test_fill_tcp()
    }
}

pub(crate) struct Peer {
    pub start: mpsc::Sender<bool>,
    pub done: thread::JoinHandle<Vec<u8>>,
}
/// One ephemeral self-signed localhost pair.
pub(crate) fn tls_configs() -> (rustls::ServerConfig, ClientConfig) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("openssl.cnf"), "[req]\ndistinguished_name=dn\nx509_extensions=v3\n[dn]\n[v3]\nsubjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n").unwrap();
    for args in [
        vec![
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-config",
            "openssl.cnf",
            "-keyout",
            "key.pem",
            "-out",
            "cert.pem",
        ],
        vec![
            "x509", "-in", "cert.pem", "-outform", "DER", "-out", "cert.der",
        ],
        vec![
            "pkcs8", "-topk8", "-nocrypt", "-in", "key.pem", "-outform", "DER", "-out", "key.der",
        ],
    ] {
        let out = Command::new("openssl")
            .args(args)
            .current_dir(p)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "ephemeral TLS fixture generation: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let cert = rustls::pki_types::CertificateDer::from(std::fs::read(p.join("cert.der")).unwrap());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        std::fs::read(p.join("key.der")).unwrap(),
    ));
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(crypto.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let client = ClientConfig::builder_with_provider(crypto)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (server, client)
}
pub(crate) fn pair(provider: &str) -> (NativeBrowserProviderConnection, Peer) {
    pair_with_ingress_wait(provider, Duration::from_secs(10))
}

pub(crate) fn pair_with_ingress_wait(
    provider: &str,
    ingress_wait: Duration,
) -> (NativeBrowserProviderConnection, Peer) {
    let (server, client) = tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    // Pin the receive window before SYN negotiation. Native autotuning can keep
    // accepting tiny writes after a large write has returned WouldBlock; an
    // unbounded default receive window is not a deterministic Pending fixture.
    {
        use std::os::fd::AsRawFd;
        let size: libc::c_int = 4096;
        // SAFETY: live listener, matching initialized c_int and socklen_t.
        assert_eq!(
            unsafe {
                libc::setsockopt(
                    listener.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&size as *const libc::c_int).cast(),
                    std::mem::size_of_val(&size) as libc::socklen_t,
                )
            },
            0
        );
    }
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (start, rx) = mpsc::channel();
    let provider = provider.to_owned();
    let server_provider = provider.clone();
    let done = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut stream = rustls::StreamOwned::new(
            rustls::ServerConnection::new(Arc::new(server)).unwrap(),
            tcp,
        );
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            stream.read_exact(&mut b).unwrap();
            header.push(b[0]);
        }
        let header = String::from_utf8(header).unwrap();
        assert!(header.starts_with("GET /fixture HTTP/1.1\r\n"));
        let key = header
            .lines()
            .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
            .unwrap();
        let accept = STANDARD.encode(Sha1::digest(format!(
            "{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        )));
        stream.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).unwrap();
        let call = if server_provider == "openai" {
            serde_json::json!({"type":"response.function_call_arguments.done","name":"face.do","call_id":"fixture-original-call","arguments":"{\"app\":\"browser\",\"request\":\"open https://example.com/\"}"})
        } else {
            serde_json::json!({"toolCall":{"functionCalls":[{"id":"fixture-original-call","name":"face.do","args":{"app":"browser","request":"open https://example.com/"}}]}})
        };
        let payload = serde_json::to_vec(&call).unwrap();
        let mut frame = vec![0x81, 126];
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        frame.extend(payload);
        stream.write_all(&frame).unwrap();
        stream.flush().unwrap();
        let raw = rx.recv_timeout(ingress_wait).unwrap();
        let mut captured = Vec::new();
        let mut buf = [0; 16_384];
        loop {
            let read = if raw {
                stream.sock.read(&mut buf)
            } else {
                stream.read(&mut buf)
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(n) => captured.extend_from_slice(&buf[..n]),
            }
        }
        captured
    });
    let mut connection = NativeBrowserProviderConnection::upgrade(
        &provider,
        "localhost",
        "/fixture",
        None,
        "fixture-session",
        socket,
        Arc::new(client),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if connection.receive_text().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    (connection, Peer { start, done })
}

impl NativeBrowserProviderConnection {
    pub(crate) fn test_limit_write(&mut self, max: usize) {
        self.inner.as_mut().unwrap().max_write = max;
    }
    /// Fill the actual TCP send window against a paused reader. These adversarial
    /// bytes deliberately corrupt the fixture TLS stream; this proves final wire
    /// backpressure/fencing, not a successful provider protocol exchange.
    pub(crate) fn test_fill_tcp(&mut self) -> usize {
        use std::os::fd::AsRawFd;
        let inner = self.inner.as_mut().unwrap();
        let size: libc::c_int = 4096;
        // SAFETY: owned valid socket; pointer/size match c_int on both platforms.
        assert_eq!(
            unsafe {
                libc::setsockopt(
                    inner.socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&size as *const libc::c_int).cast(),
                    std::mem::size_of_val(&size) as libc::socklen_t,
                )
            },
            0
        );
        let mut n = 0;
        let until = Instant::now() + Duration::from_secs(3);
        let filler = [0x5a; 16_384];
        let mut chunk = filler.len();
        let mut blocked_since = None;
        loop {
            match inner.socket.write(&filler[..chunk]) {
                Ok(0) => panic!("paused TCP peer unexpectedly closed"),
                Ok(k) => {
                    blocked_since = None;
                    n += k;
                    // ACKs/native send-buffer autotuning may free a whole window
                    // after the first WouldBlock. Do not spend the rest of the
                    // deadline draining that window one syscall per byte.
                    chunk = filler.len();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if chunk > 1 {
                        chunk = 1;
                        continue;
                    }
                    // Wait for delayed ACK/autotuning progress to cease, rather
                    // than mistaking the first full send buffer for a closed
                    // receive window. The signed SQL guard can take longer than
                    // a native delayed ACK interval before the actual write.
                    let since = blocked_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(150) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
            assert!(
                Instant::now() < until,
                "actual TCP window did not saturate after {n} bytes"
            );
        }
        n
    }
}
