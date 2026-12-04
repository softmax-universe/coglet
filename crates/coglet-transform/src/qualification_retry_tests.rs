// Archive/jobs client controls, folded into the existing protected test inventory.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

pub(super) fn archive_retry_controls(operation: Acquisition) {
    for (label, failures, error, headers, expected_calls, waits) in [
        ("recover", 1, "gh: HTTP 502", "", 2, vec![1]),
        ("persistent", 9, "gh: HTTP 502", "", 3, vec![1, 2]),
        ("503-recover", 2, "gh: HTTP 503", "", 3, vec![1, 2]),
        ("502", 1, "gh: HTTP 502", "", 2, vec![1]),
        ("504", 1, "gh: HTTP 504", "", 2, vec![1]),
        ("429", 1, "gh: HTTP 429", "Retry-After: 4\\r\\n", 2, vec![4]),
        (
            "reset",
            1,
            "Get \"https://private/\": read tcp private: connection reset by peer",
            "",
            2,
            vec![1],
        ),
        (
            "timeout",
            1,
            "Get \"https://private/\": net/http: TLS handshake timeout",
            "",
            2,
            vec![1],
        ),
        ("401", 1, "gh: HTTP 401", "", 1, vec![]),
        ("403", 1, "gh: HTTP 403", "", 1, vec![]),
        ("404", 1, "gh: HTTP 404", "", 1, vec![]),
        ("unknown", 1, "PRIVATE_CLIENT_SENTINEL", "", 1, vec![]),
        // Refuse rather than retry earlier than an unrepresentable/over-budget delay.
        (
            "long-delay",
            1,
            "gh: HTTP 503",
            "Retry-After: 99999\\r\\n",
            1,
            vec![],
        ),
        (
            "bad-delay",
            1,
            "gh: HTTP 503",
            "Retry-After: private\\r\\n",
            1,
            vec![],
        ),
        (
            "duplicate-delay",
            1,
            "gh: HTTP 503",
            "Retry-After: 1\\r\\nRetry-After: 2\\r\\n",
            1,
            vec![],
        ),
    ] {
        let dir = PrivateDir::new(&format!("retry-{}-{label}", operation.label()));
        let (path, body) = match operation {
            Acquisition::Jobs => ("repos/fixed/runs/7/jobs", r#"{"total_count":0,"jobs":[]}"#),
            _ => ("repos/fixed/artifacts/1/zip", "PKexact-archive-bytes"),
        };
        let client = dir.0.join("client");
        std::fs::write(
            &client,
            format!(
                r#"#!/bin/sh
cd -- "${{0%/*}}" || exit 99
n=0; if [ -f count ]; then n=$(cat count); fi
n=$((n+1)); printf '%s' "$n" > count
if [ "$n" -le {failures} ]; then
  printf 'HTTP/2.0 503 Service Unavailable\n{headers}\r\nPRIVATE_CLIENT_SENTINEL'
  printf '%s\n' '{error}' >&2
  exit 1
fi
printf 'HTTP/2.0 200 OK\nContent-Type: application/octet-stream\r\n\r\n{body}'
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o500)).unwrap();
        let (_, mut trust) = fixture();
        trust.github_client = client;
        let mut delays = Vec::new();
        let result = github_with_wait(&trust, path, operation, &mut |d| delays.push(d.as_secs()));
        if failures < expected_calls {
            assert_eq!(
                result.unwrap(),
                body.as_bytes(),
                "{}:{label}",
                operation.label()
            );
        } else {
            assert_eq!(result, Err(QualificationError::Transport), "{label}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.0.join("count")).unwrap(),
            expected_calls.to_string(),
            "{label}"
        );
        assert_eq!(delays, waits, "{label}");
        // Other acquisition operations remain single-attempt.
        let mut delays = Vec::new();
        std::fs::remove_file(dir.0.join("count")).unwrap();
        assert_eq!(
            github_with_wait(&trust, "fixed", Acquisition::Run, &mut |d| delays.push(d)),
            Err(QualificationError::Transport)
        );
        assert!(delays.is_empty());
        assert_eq!(std::fs::read_to_string(dir.0.join("count")).unwrap(), "1");
    }
    for (header, expected) in [
        ("Retry-After: 3\r\n", Some(Duration::from_secs(3))),
        ("retry-after: 0\r\n", Some(Duration::ZERO)),
    ] {
        let bytes = format!("HTTP/2.0 503 Service Unavailable\n{header}\r\nbody").into_bytes();
        let (body, delay) = archive_response(&bytes).unwrap();
        assert_eq!(body, b"body");
        assert_eq!(delay.unwrap(), expected);
    }
    for prefix in [
        b"HTTP/2.0 200 OK\n\r\n".as_slice(),
        b"HTTP/2.0 200 OK\nType: zip\n\n",
        b"HTTP/1.1 200 OK\r\nType: zip\r\n\r\n",
    ] {
        let body = b"PK\0\xffbinary\r\n\r\n\n\n";
        let mut bytes = prefix.to_vec();
        bytes.extend_from_slice(body);
        assert_eq!(archive_response(&bytes).unwrap().0, body);
    }
    let mut oversized = b"HTTP/2.0 200 OK\nX: ".to_vec();
    oversized.extend(vec![b'x'; 16 * 1024]);
    oversized.extend_from_slice(b"\r\n\r\nPK");
    assert!(archive_response(&oversized).is_err());
    for header in [
        "Retry-After: Fri, 04 Dec 2026 16:00:04 GMT\r\n",
        "Retry-After: 18446744073709551616\r\n",
    ] {
        let bytes = format!("HTTP/2.0 503 Error\n{header}\r\nbody");
        assert!(archive_response(bytes.as_bytes()).unwrap().1.is_err());
    }
    for bytes in [
        b"PKno-headers".as_slice(),
        b"HTTP/2.0 200 OK\nno terminator",
        b"HTTP/2.0 200 OK\nBadHeader\r\n\r\nbody",
    ] {
        assert!(archive_response(bytes).is_err());
    }
}
