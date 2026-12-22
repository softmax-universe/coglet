//! Qualifies the host-side egress allowlist and fail-closed audit contract.
//! These tests exercise policy, audit and the real TCP connector on loopback;
//! they do not (and cannot) prove a guest has no NIC — see the module docs.
use coglet_worker_control::egress::*;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone)]
struct Counting(Arc<AtomicUsize>);
impl Connector for Counting {
    type Stream = ();
    fn dial(&self, _: &str, _: u16) -> Result<(), Rejection> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FailingSink;
impl AuditSink for FailingSink {
    fn record(&self, _: &AuditRecord) -> Result<(), String> {
        Err("disk full".into())
    }
}

/// Sink that fails every call after the first `n` records.
struct FailAfter(Mutex<usize>);
impl AuditSink for FailAfter {
    fn record(&self, _: &AuditRecord) -> Result<(), String> {
        let mut n = self.0.lock().unwrap();
        if *n == 0 {
            return Err("full".into());
        }
        *n -= 1;
        Ok(())
    }
}

fn policy() -> EgressPolicy {
    EgressPolicy::new()
        .allow("registry.example.com", 443)
        .unwrap()
        .allow("*.cdn.example.com", 443)
        .unwrap()
}

fn guard() -> (EgressGuard<MemoryAudit, Counting>, Arc<AtomicUsize>) {
    let c = Counting::default();
    let dials = c.0.clone();
    (EgressGuard::new(policy(), MemoryAudit::default(), c), dials)
}

#[test]
fn allowlisted_host_passes_and_is_audited() {
    let (g, dials) = guard();
    g.connect("w1", "Registry.Example.COM.", 443).unwrap();
    g.connect("w1", "a.cdn.example.com", 443).unwrap();
    assert_eq!(dials.load(Ordering::SeqCst), 2);
    let r = g.sink().records();
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(|x| x.outcome == Outcome::Allow));
    assert_eq!(r[0].target, "registry.example.com:443");
    assert_eq!((r[0].seq, r[1].seq), (0, 1));
    assert_eq!(r[0].to_json()["type"], "egress.decision");
}

#[test]
fn non_allowlisted_destination_fails_closed_with_auditable_rejection() {
    let (g, dials) = guard();
    let cases: &[(&str, u16, RejectKind)] = &[
        ("evil.example.org", 443, RejectKind::NotAllowlisted),
        ("registry.example.com", 80, RejectKind::NotAllowlisted),
        ("cdn.example.com", 443, RejectKind::NotAllowlisted), // wildcard excludes apex
        (
            "registry.example.com.evil.org",
            443,
            RejectKind::NotAllowlisted,
        ),
        ("evilcdn.example.com", 443, RejectKind::NotAllowlisted),
        ("169.254.169.254", 443, RejectKind::NotAllowlisted),
        ("registry.example.com@evil.org", 443, RejectKind::Malformed),
        ("", 443, RejectKind::Malformed),
        ("registry.example.com", 0, RejectKind::Malformed),
    ];
    for (host, port, kind) in cases {
        let e = g
            .connect("w9", host, *port)
            .err()
            .unwrap_or_else(|| panic!("{host} passed"));
        assert_eq!(e.kind, *kind, "{host}:{port}");
    }
    assert_eq!(
        dials.load(Ordering::SeqCst),
        0,
        "connector reached for a rejected host"
    );
    let r = g.sink().records();
    assert_eq!(r.len(), cases.len());
    for (rec, (_, _, kind)) in r.iter().zip(cases) {
        assert_eq!(rec.outcome, Outcome::Reject(*kind));
        assert_eq!(rec.worker, "w9");
        let j = rec.to_json();
        assert_eq!(j["outcome"], "reject");
        assert_eq!(j["reason"], kind.as_str());
    }
}

#[test]
fn unrecordable_decision_is_a_rejection_before_any_dial() {
    let c = Counting::default();
    let dials = c.0.clone();
    let g = EgressGuard::new(policy(), FailingSink, c);
    let e = g.connect("w", "registry.example.com", 443).err().unwrap();
    assert_eq!(e.kind, RejectKind::AuditUnavailable);
    let e = g.connect("w", "evil.org", 443).err().unwrap();
    assert_eq!(e.kind, RejectKind::AuditUnavailable);
    assert!(
        g.check_spawn(&SpawnSpec {
            worker: "w".into(),
            ..Default::default()
        })
        .is_err()
    );
    assert_eq!(dials.load(Ordering::SeqCst), 0);
}

#[test]
fn empty_policy_denies_everything() {
    let g = EgressGuard::new(
        EgressPolicy::new(),
        MemoryAudit::default(),
        Counting::default(),
    );
    assert!(g.connect("w", "registry.example.com", 443).is_err());
}

#[test]
fn bad_rules_are_refused_at_policy_construction() {
    assert!(EgressPolicy::new().allow("*.com", 443).is_err());
    assert!(EgressPolicy::new().allow("*.", 443).is_err());
    assert!(EgressPolicy::new().allow("a.example.com", 0).is_err());
    assert!(EgressPolicy::new().allow("not a host", 443).is_err());
}

fn spec(env: &[(&str, &str)], mounts: &[&str]) -> SpawnSpec {
    SpawnSpec {
        worker: "build-1".into(),
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
        mounts: mounts.iter().map(|m| m.to_string()).collect(),
    }
}

#[test]
fn credential_in_env_is_refused_at_spawn_without_leaking_the_value() {
    let (g, _) = guard();
    let secret = "hunter2-do-not-log";
    for (name, value) in [
        ("GITHUB_TOKEN", secret),
        ("aws_secret_access_key", secret),
        ("API_KEY", secret),
        ("DB_PASSWORD", secret),
        ("HTTP_PROXY_AUTH", secret),
        ("BENIGN", "ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
        ("BENIGN", "Bearer abc.def"),
        ("BENIGN", "-----BEGIN PRIVATE KEY-----"),
        ("BENIGN", "https://user:pw@example.com/x"),
        ("BENIGN", "eyJhbGciOi.eyJzdWIi.sig"),
    ] {
        let e = g.check_spawn(&spec(&[(name, value)], &[])).unwrap_err();
        assert_eq!(e.kind, RejectKind::CredentialInEnv, "{name}={value}");
    }
    for r in g.sink().records() {
        let text = format!("{:?}{}", r, r.to_json());
        assert!(
            !text.contains(secret) && !text.contains("ghp_abc"),
            "value leaked: {text}"
        );
        assert_eq!(r.operation, Operation::Spawn);
    }
    assert_eq!(g.sink().records().len(), 10);
}

#[test]
fn credential_mounts_are_refused_and_clean_spawn_passes() {
    let (g, _) = guard();
    for m in [
        "/home/u/.ssh",
        "/home/u/.aws/credentials",
        "/srv/app/.env.local",
        "/home/u/.config/gh/hosts.yml",
        "C:\\Users\\u\\.npmrc",
        "/k/tls.pem",
    ] {
        let e = g.check_spawn(&spec(&[], &[m])).unwrap_err();
        assert_eq!(e.kind, RejectKind::CredentialInMount, "{m}");
    }
    g.check_spawn(&spec(
        &[
            ("PATH", "/usr/bin"),
            ("LANG", "C"),
            ("HTTPS_PROXY", "http://egress.internal:3128"),
        ],
        &["/work/src", "/tmp/out"],
    ))
    .unwrap();
    let last = g.sink().records().pop().unwrap();
    assert_eq!(last.outcome, Outcome::Allow);
}

#[test]
fn spawn_allow_audit_failure_refuses() {
    let g = EgressGuard::new(policy(), FailAfter(Mutex::new(0)), Counting::default());
    let e = g
        .check_spawn(&spec(&[("PATH", "/usr/bin")], &[]))
        .unwrap_err();
    assert_eq!(e.kind, RejectKind::AuditUnavailable);
}

#[test]
fn real_tcp_connector_reaches_an_allowlisted_listener_only() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut b = [0u8; 4];
        s.read_exact(&mut b).unwrap();
        s.write_all(&b).unwrap();
    });
    let allow = EgressPolicy::new().allow("127.0.0.1", port).unwrap();
    let conn = TcpConnector::new(Duration::from_secs(2)).allow_non_public();
    let g = EgressGuard::new(allow, MemoryAudit::default(), conn);
    // A different port on the same IP is not allowlisted and is never dialed.
    assert_eq!(
        g.connect("w", "127.0.0.1", port.wrapping_add(1).max(1))
            .err()
            .unwrap()
            .kind,
        RejectKind::NotAllowlisted
    );
    let mut s = g.connect("w", "127.0.0.1", port).unwrap();
    s.write_all(b"ping").unwrap();
    let mut b = [0u8; 4];
    s.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"ping");
    t.join().unwrap();
}

#[test]
fn default_connector_refuses_non_public_targets_even_if_allowlisted() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let allow = EgressPolicy::new()
        .allow("127.0.0.1", port)
        .unwrap()
        .allow("localhost", port)
        .unwrap();
    let g = EgressGuard::new(
        allow,
        MemoryAudit::default(),
        TcpConnector::new(Duration::from_secs(1)),
    );
    for h in ["127.0.0.1", "localhost"] {
        assert_eq!(
            g.connect("w", h, port).err().unwrap().kind,
            RejectKind::NonPublicAddress,
            "{h}"
        );
    }
    let r = g.sink().records();
    // allow decision followed by the post-resolution rejection, per attempt
    assert_eq!(r.len(), 4);
    assert_eq!(r[1].outcome, Outcome::Reject(RejectKind::NonPublicAddress));
    l.set_nonblocking(true).unwrap();
    assert!(l.accept().is_err(), "listener was dialed");
}

/// The post-dial record is extra diagnostics: losing it must not replace the
/// dial's own error. (A sink that blocks is not covered; `record` is synchronous.)
#[test]
fn post_dial_audit_failure_still_returns_the_dial_error() {
    struct Failing(RejectKind);
    impl Connector for Failing {
        type Stream = ();
        fn dial(&self, _: &str, _: u16) -> Result<(), Rejection> {
            Err(Rejection {
                kind: self.0,
                detail: "injected".into(),
            })
        }
    }

    for kind in [RejectKind::DialFailed, RejectKind::NonPublicAddress] {
        // Accepts the allow decision, then raises on the post-dial record.
        let g = EgressGuard::new(policy(), FailAfter(Mutex::new(1)), Failing(kind));
        let e = g.connect("w", "registry.example.com", 443).unwrap_err();
        assert_eq!((e.kind, e.detail.as_str()), (kind, "injected"));
    }
}

#[test]
fn dial_failure_is_audited_as_dial_failed_not_a_policy_rejection() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l); // nothing listens now
    let allow = EgressPolicy::new().allow("127.0.0.1", port).unwrap();
    let conn = TcpConnector::new(Duration::from_secs(1)).allow_non_public();
    let g = EgressGuard::new(allow, MemoryAudit::default(), conn);
    assert_eq!(
        g.connect("w", "127.0.0.1", port).err().unwrap().kind,
        RejectKind::DialFailed
    );
    let r = g.sink().records();
    assert_eq!(r[0].outcome, Outcome::Allow);
    assert_eq!(r[1].outcome, Outcome::DialFailed);
}
