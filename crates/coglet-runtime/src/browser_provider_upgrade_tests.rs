//! Real loopback TLS upgrades that the peer refuses.
use super::{fixture::tls_configs, *};
use std::{net::TcpListener, thread};

fn refused(status: &'static str) -> io::Error {
    let (server, client) = tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut stream = rustls::StreamOwned::new(
            rustls::ServerConnection::new(Arc::new(server)).unwrap(),
            tcp,
        );
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        write!(stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").unwrap();
        stream.flush().unwrap();
    });
    let result = NativeBrowserProviderConnection::upgrade(
        "openai",
        "localhost",
        "/fixture",
        Some("fixture-token"),
        "fixture-session",
        socket,
        Arc::new(client),
    );
    peer.join().unwrap();
    result.err().expect("refused upgrade")
}

#[test]
fn upgrade_401_and_403_are_credential_rejected_without_the_secret() {
    for status in ["401 Unauthorized", "403 Forbidden"] {
        let error = refused(status);
        assert!(NativeBrowserProviderConnection::credential_rejected(&error));
        assert_eq!(error.to_string(), "provider credential rejected");
    }
}

#[test]
fn other_refused_upgrades_are_not_credential_rejected() {
    for status in ["200 OK", "429 Too Many Requests", "500 401"] {
        let error = refused(status);
        assert!(!NativeBrowserProviderConnection::credential_rejected(
            &error
        ));
    }
    // A local permission error is not a provider verdict.
    let local = io::Error::from(io::ErrorKind::PermissionDenied);
    assert!(!NativeBrowserProviderConnection::credential_rejected(
        &local
    ));
}
