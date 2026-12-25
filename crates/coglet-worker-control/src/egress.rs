//! Host-side egress allowlist and fail-closed audit contract for hosted
//! cold-path (build/tool) workers.
//!
//! A hosted worker is launched without a guest NIC and without raw credentials;
//! the only way out is an operator-allowlisted destination reached through the
//! host-side [`EgressGuard`]. This module is the policy and audit half of that
//! design. It does **not** launch workers and cannot observe a guest's network
//! devices: that enforcement belongs to the protected executor / CAOS launcher
//! (see `coglets/factory/WORKER_CONTROL.md`). Nothing here accepts a caller
//! "no NIC" assertion, so a passing check is never evidence of isolation.
//!
//! Required invariants:
//! - Default deny: a destination is reachable only if an operator rule matches
//!   its normalised host and exact port. Malformed destinations are rejected.
//! - Fail closed: the allow/reject record must be accepted by the [`AuditSink`]
//!   *before* the decision is returned or any dial happens. A sink failure turns
//!   an allow into a rejection.
//! - The connector is never invoked for a rejected destination, and the real
//!   [`TcpConnector`] dials the address it resolved and vetted (no second
//!   lookup), refusing loopback/private/link-local targets unless the operator
//!   opts in, so an allowlisted name cannot be steered at host-internal services.
//! - Credential-shaped environment variables, values and mounts are refused at
//!   spawn ([`EgressGuard::check_spawn`]). Records carry the offending *name*,
//!   never a value.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Longest operator- or worker-supplied text kept in an audit record.
const MAX_TEXT: usize = 200;
const MAX_HOST: usize = 253;

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectKind {
    Malformed,
    DialFailed,
    NotAllowlisted,
    NonPublicAddress,
    CredentialInEnv,
    CredentialInMount,
    AuditUnavailable,
}

impl RejectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::DialFailed => "dial_failed",
            Self::NotAllowlisted => "not_allowlisted",
            Self::NonPublicAddress => "non_public_address",
            Self::CredentialInEnv => "credential_in_env",
            Self::CredentialInMount => "credential_in_mount",
            Self::AuditUnavailable => "audit_unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub kind: RejectKind,
    pub detail: String,
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "egress rejected ({}): {}",
            self.kind.as_str(),
            self.detail
        )
    }
}
impl std::error::Error for Rejection {}

fn reject(kind: RejectKind, detail: impl Into<String>) -> Rejection {
    Rejection {
        kind,
        detail: clip(&detail.into()),
    }
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Connect,
    Spawn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allow,
    Reject(RejectKind),
    /// Allowed by policy, but the dial itself failed.
    DialFailed,
}

/// One auditable decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRecord {
    pub seq: u64,
    pub worker: String,
    pub operation: Operation,
    /// `host:port` for a connect; the worker id for a spawn.
    pub target: String,
    pub outcome: Outcome,
    pub detail: String,
}

impl AuditRecord {
    /// Stable JSON form (`egress.decision`) for the trace/journal.
    pub fn to_json(&self) -> Value {
        let (outcome, reason) = match &self.outcome {
            Outcome::Allow => ("allow", None),
            Outcome::Reject(k) => ("reject", Some(k.as_str())),
            Outcome::DialFailed => ("dial_failed", None),
        };
        json!({
            "type": "egress.decision",
            "seq": self.seq,
            "worker": self.worker,
            "operation": match self.operation { Operation::Connect => "connect", Operation::Spawn => "spawn" },
            "target": self.target,
            "outcome": outcome,
            "reason": reason,
            "detail": self.detail,
        })
    }
}

/// Durable audit destination. An `Err` makes the decision a rejection.
pub trait AuditSink: Send + Sync {
    fn record(&self, record: &AuditRecord) -> Result<(), String>;
}

/// In-memory sink, used by tests and as a reference implementation.
#[derive(Default)]
pub struct MemoryAudit(Mutex<Vec<AuditRecord>>);

impl MemoryAudit {
    pub fn records(&self) -> Vec<AuditRecord> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
impl AuditSink for MemoryAudit {
    fn record(&self, record: &AuditRecord) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(record.clone());
        Ok(())
    }
}

/// Operator allowlist: exact `host:port` rules, plus `*.suffix` rules that match
/// proper subdomains only. IP literals must be listed exactly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EgressPolicy {
    exact: BTreeSet<(String, u16)>,
    suffix: BTreeSet<(String, u16)>,
}

impl EgressPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Allow `host` (or `*.domain`) on `port`.
    pub fn allow(mut self, host: &str, port: u16) -> Result<Self, Rejection> {
        if port == 0 {
            return Err(reject(
                RejectKind::Malformed,
                "port 0 cannot be allowlisted",
            ));
        }
        if let Some(domain) = host.strip_prefix("*.") {
            let domain = normalize_host(domain)?;
            if domain.parse::<IpAddr>().is_ok() || !domain.contains('.') {
                return Err(reject(
                    RejectKind::Malformed,
                    "wildcard needs a registrable domain",
                ));
            }
            self.suffix.insert((format!(".{domain}"), port));
        } else {
            self.exact.insert((normalize_host(host)?, port));
        }
        Ok(self)
    }

    fn permits(&self, host: &str, port: u16) -> bool {
        self.exact.contains(&(host.to_string(), port))
            || self
                .suffix
                .iter()
                .any(|(s, p)| *p == port && host.len() > s.len() && host.ends_with(s.as_str()))
    }
}

/// Lower-case, strip one trailing dot, and require ASCII hostname or IP literal.
pub(crate) fn normalize_host(host: &str) -> Result<String, Rejection> {
    let h = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if h.is_empty() || h.len() > MAX_HOST {
        return Err(reject(RejectKind::Malformed, "host empty or too long"));
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    let ok = h.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    if ok {
        Ok(h)
    } else {
        Err(reject(
            RejectKind::Malformed,
            format!("invalid host {:?}", clip(host)),
        ))
    }
}

/// Opens an outbound connection on behalf of the guard.
pub trait Connector: Send + Sync {
    type Stream;
    /// Called only for destinations the policy allowed.
    fn dial(&self, host: &str, port: u16) -> Result<Self::Stream, Rejection>;
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public_v4(v4),
            None => public_v6(v6),
        },
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || o[0] == 0
        || o[0] >= 240)
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    let s = seg[0];
    // 6to4 (2002::/16) and NAT64 (64:ff9b::/96) embed an IPv4 address that
    // would otherwise smuggle a private target past the IPv6 rules.
    let embedded = if s == 0x2002 {
        Some(Ipv4Addr::new(
            (seg[1] >> 8) as u8,
            seg[1] as u8,
            (seg[2] >> 8) as u8,
            seg[2] as u8,
        ))
    } else if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        Some(Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        ))
    } else {
        None
    };
    // Deprecated IPv4-compatible form (::a.b.c.d).
    let compat = (seg[..6] == [0; 6]).then(|| {
        Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        )
    });
    if embedded.or(compat).is_some_and(|v4| !public_v4(v4)) {
        return false;
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s & 0xfe00) == 0xfc00
        || (s & 0xffc0) == 0xfe80
        || (s & 0xffc0) == 0xfec0
        || (s == 0x2001 && seg[1] == 0x0db8))
}

/// Real TCP connector. Resolves once, refuses the whole name if any answer is
/// non-public (unless `allow_non_public`), then dials the vetted address.
pub struct TcpConnector {
    allow_non_public: bool,
    timeout: Duration,
}

impl TcpConnector {
    pub fn new(timeout: Duration) -> Self {
        Self {
            allow_non_public: false,
            timeout,
        }
    }
    /// Operator opt-in for allowlisted internal destinations.
    pub fn allow_non_public(mut self) -> Self {
        self.allow_non_public = true;
        self
    }
}

impl Connector for TcpConnector {
    type Stream = TcpStream;
    fn dial(&self, host: &str, port: u16) -> Result<TcpStream, Rejection> {
        let addrs: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|e| reject(RejectKind::DialFailed, format!("resolve failed: {e}")))?
            .collect();
        if addrs.is_empty() {
            return Err(reject(RejectKind::DialFailed, "no addresses"));
        }
        if !self.allow_non_public && addrs.iter().any(|a| !is_public(a.ip())) {
            return Err(reject(
                RejectKind::NonPublicAddress,
                format!("{host} resolves to a non-public address"),
            ));
        }
        let mut last: Option<io::Error> = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, self.timeout) {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
        Err(reject(
            RejectKind::DialFailed,
            format!(
                "connect failed: {}",
                last.map(|e| e.to_string()).unwrap_or_default()
            ),
        ))
    }
}

/// What a hosted worker is about to be started with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnSpec {
    pub worker: String,
    pub env: BTreeMap<String, String>,
    /// Host paths exposed to the guest filesystem.
    pub mounts: Vec<String>,
}

pub struct EgressGuard<S: AuditSink, C: Connector> {
    policy: EgressPolicy,
    sink: S,
    connector: C,
    seq: AtomicU64,
}

impl<S: AuditSink, C: Connector> EgressGuard<S, C> {
    pub fn new(policy: EgressPolicy, sink: S, connector: C) -> Self {
        Self {
            policy,
            sink,
            connector,
            seq: AtomicU64::new(0),
        }
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    fn audit(
        &self,
        worker: &str,
        operation: Operation,
        target: &str,
        outcome: Outcome,
        detail: &str,
    ) -> Result<(), String> {
        self.sink.record(&AuditRecord {
            seq: self.seq.fetch_add(1, Ordering::SeqCst),
            worker: clip(worker),
            operation,
            target: clip(target),
            outcome,
            detail: clip(detail),
        })
    }

    /// Record a rejection. A sink failure is reported as `AuditUnavailable`
    /// (still a rejection), so the caller always sees a refusal.
    fn refuse(&self, worker: &str, op: Operation, target: &str, r: Rejection) -> Rejection {
        match self.audit(worker, op, target, Outcome::Reject(r.kind), &r.detail) {
            Ok(()) => r,
            Err(e) => reject(
                RejectKind::AuditUnavailable,
                format!("{}; audit sink: {e}", r.detail),
            ),
        }
    }

    /// Decide a destination without dialing. The decision is durably recorded
    /// first; an unrecordable allow is a rejection.
    pub fn authorize(
        &self,
        worker: &str,
        host: &str,
        port: u16,
    ) -> Result<(String, u16), Rejection> {
        let target = format!("{host}:{port}");
        let checked = normalize_host(host).and_then(|h| {
            if port == 0 {
                Err(reject(RejectKind::Malformed, "port 0"))
            } else if self.policy.permits(&h, port) {
                Ok(h)
            } else {
                Err(reject(
                    RejectKind::NotAllowlisted,
                    format!("{h}:{port} is not operator-allowlisted"),
                ))
            }
        });
        match checked {
            Ok(h) => self
                .audit(
                    worker,
                    Operation::Connect,
                    &format!("{h}:{port}"),
                    Outcome::Allow,
                    "allowlisted",
                )
                .map(|()| (h, port))
                .map_err(|e| reject(RejectKind::AuditUnavailable, e)),
            Err(r) => Err(self.refuse(worker, Operation::Connect, &target, r)),
        }
    }

    /// Authorize then dial. A rejected destination never reaches the connector.
    pub fn connect(&self, worker: &str, host: &str, port: u16) -> Result<C::Stream, Rejection> {
        let (host, port) = self.authorize(worker, host, port)?;
        let target = format!("{host}:{port}");
        match self.connector.dial(&host, port) {
            Ok(stream) => Ok(stream),
            Err(r) => {
                let outcome = if r.kind == RejectKind::NonPublicAddress {
                    Outcome::Reject(r.kind)
                } else {
                    Outcome::DialFailed
                };
                let _ = self.audit(worker, Operation::Connect, &target, outcome, &r.detail);
                Err(r)
            }
        }
    }

    /// Refuse a spawn that would hand the worker raw credentials.
    pub fn check_spawn(&self, spec: &SpawnSpec) -> Result<(), Rejection> {
        let w = &spec.worker;
        if let Some((name, why)) = credential_env(&spec.env) {
            return Err(self.refuse(
                w,
                Operation::Spawn,
                w,
                reject(RejectKind::CredentialInEnv, format!("env {name}: {why}")),
            ));
        }
        if let Some(path) = spec.mounts.iter().find(|m| credential_path(m)) {
            return Err(self.refuse(
                w,
                Operation::Spawn,
                w,
                reject(RejectKind::CredentialInMount, format!("mount {path}")),
            ));
        }
        self.audit(
            w,
            Operation::Spawn,
            w,
            Outcome::Allow,
            "no credentials in env/mounts",
        )
        .map_err(|e| reject(RejectKind::AuditUnavailable, e))
    }
}

const NAME_SUBSTRINGS: [&str; 6] = [
    "TOKEN",
    "SECRET",
    "PASSW",
    "CREDENTIAL",
    "APIKEY",
    "PRIVATEKEY",
];
const NAME_TOKENS: [&str; 4] = ["KEY", "AUTH", "AUTHORIZATION", "COOKIE"];
const VALUE_PREFIXES: [&str; 14] = [
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "sk-",
    "sk_live_",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "ASIA",
    "AIza",
    "npm_",
];

/// First credential-shaped variable, as `(name, reason)`. Never returns a value.
fn credential_env(env: &BTreeMap<String, String>) -> Option<(String, &'static str)> {
    for (name, value) in env {
        let upper = name.to_ascii_uppercase();
        let squashed: String = upper
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let by_substring = NAME_SUBSTRINGS.iter().any(|s| squashed.contains(s));
        let by_token = upper
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| NAME_TOKENS.contains(&t));
        if by_substring || by_token {
            return Some((name.clone(), "credential-shaped name"));
        }
        if credential_value(value) {
            return Some((name.clone(), "credential-shaped value"));
        }
    }
    None
}

fn credential_value(v: &str) -> bool {
    let t = v.trim();
    if t.contains("-----BEGIN ") || VALUE_PREFIXES.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("bearer ") || lower.starts_with("basic ") {
        return true;
    }
    if t.starts_with("eyJ") && t.matches('.').count() == 2 {
        return true;
    }
    // scheme://user:pass@host
    t.split_once("://").is_some_and(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        authority
            .rsplit_once('@')
            .is_some_and(|(info, _)| info.contains(':'))
    })
}

const CRED_DIRS: [&str; 9] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".azure",
    ".gcloud",
    ".netrc",
    ".git-credentials",
];
const CRED_FILES: [&str; 7] = [
    ".npmrc",
    ".pypirc",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "credentials",
    "credentials.json",
];

/// Best-effort name-based lint of a mounted host path.
fn credential_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let comps: Vec<&str> = lower.split(['/', '\\']).filter(|c| !c.is_empty()).collect();
    let gh = comps.windows(2).any(|w| w == [".config", "gh"]);
    let last = comps.last().copied().unwrap_or("");
    gh || comps.iter().any(|c| CRED_DIRS.contains(c))
        || CRED_FILES.contains(&last)
        || last.starts_with(".env")
        || last.ends_with(".pem")
        || last.ends_with(".key")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_normalisation_is_strict() {
        assert_eq!(normalize_host("Example.COM.").unwrap(), "example.com");
        assert_eq!(normalize_host("::1").unwrap(), "::1");
        for bad in [
            "",
            "a b",
            "exa\u{e9}mple.com",
            "a..b",
            "-a.com",
            "user@host",
            "h:80",
        ] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn public_address_classification() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "2002:0a00:0001::1",
            "64:ff9b::a00:1",
            "fec0::1",
            "2001:db8::1",
            "::a00:1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "2606:2800:220:1::1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
