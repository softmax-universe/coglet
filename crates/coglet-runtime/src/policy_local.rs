//! ADR-0033 §1: opt-in, authenticated local producer endpoint.
//!
//! Transport only: a private Unix socket, kernel peer-UID authentication, a finite
//! configured principal -> actor/target/ticket binding, and closed bounded
//! duplicate-rejecting newline-delimited JSON frames. Policy decisions and the
//! effects themselves live behind [`LocalOps`] (implemented by `DeviceHandler`).
//! The exact schema is published in `policy-local-interface.md`, with shared
//! vectors in `tests/vectors/policy_local_frames.json`.
use crate::{Result, validate};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

/// At most 64 KiB per request line (excluding the newline) and per reply.
pub(crate) const MAX_FRAME: usize = 64 * 1024;
const MAX_PRINCIPALS: usize = 16;
const MAX_NAME: usize = 256;

/// Operator-configured producer profile. Absent means the endpoint does not
/// exist and legacy behavior is unchanged.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducerProfile {
    /// Absolute path whose immediate parent is an owner-only (0700) directory.
    pub socket: PathBuf,
    pub principals: Vec<PrincipalBinding>,
}

/// One local principal. A UID is local operator authority, never proof of a
/// remote actor; the request must repeat this exact binding.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrincipalBinding {
    pub principal: String,
    pub uid: u32,
    pub actor: String,
    pub target: String,
    #[serde(default)]
    pub ticket: Option<String>,
    pub stop: StopPlan,
}

/// The pre-configured emergency `hub.stop` that is retained in the WAL before any
/// lease is granted. `actor`/`ticket`/`params` must be exactly what the original
/// hub authority will present; they are never taken from a later reader.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopPlan {
    pub actor: String,
    #[serde(default)]
    pub ticket: Option<String>,
    pub operation_id: String,
    #[serde(default = "empty_object")]
    pub params: Value,
}
fn empty_object() -> Value {
    json!({})
}

fn name_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-' | b'@'))
}

impl ProducerProfile {
    /// Fail startup on an ambiguous or unsafe profile.
    pub(crate) fn validate(&self, targets: &BTreeMap<String, crate::TargetPin>) -> Result<()> {
        if !self.socket.is_absolute() {
            return Err("producer socket path must be absolute".into());
        }
        if self.principals.is_empty() || self.principals.len() > MAX_PRINCIPALS {
            return Err("producer profile needs 1..=16 principals".into());
        }
        let mut names = BTreeSet::new();
        let mut stops = BTreeSet::new();
        for p in &self.principals {
            if !name_ok(&p.principal) || !names.insert(p.principal.as_str()) {
                return Err("invalid or duplicate producer principal".into());
            }
            if !targets.contains_key(&p.target) {
                return Err("producer principal targets an unpinned coglet".into());
            }
            if p.actor.is_empty()
                || p.actor.len() > MAX_NAME
                || p.stop.actor.is_empty()
                || p.stop.actor.len() > MAX_NAME
                || p.ticket
                    .as_deref()
                    .is_some_and(|t| t.is_empty() || t.len() > MAX_NAME)
                || p.stop
                    .ticket
                    .as_deref()
                    .is_some_and(|t| t.is_empty() || t.len() > MAX_NAME)
                || !p.stop.params.is_object()
            {
                return Err("invalid producer actor/ticket/stop binding".into());
            }
            validate("correlation-id", &json!(p.stop.operation_id))?;
            if !stops.insert((p.target.as_str(), p.stop.operation_id.as_str())) {
                return Err("duplicate emergency stop operation ID for a target".into());
            }
        }
        Ok(())
    }
    pub(crate) fn binding(&self, principal: &str) -> Option<&PrincipalBinding> {
        self.principals.iter().find(|p| p.principal == principal)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    AttestApplied,
    ObserveHealth,
    EnableOutputLease,
    RevokeOutputLease,
    ReconcileEmergencyStop,
}
impl Method {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AttestApplied => "attest_applied",
            Self::ObserveHealth => "observe_health",
            Self::EnableOutputLease => "enable_output_lease",
            Self::RevokeOutputLease => "revoke_output_lease",
            Self::ReconcileEmergencyStop => "reconcile_emergency_stop",
        }
    }
    fn parse(name: &str) -> Option<Self> {
        [
            Self::AttestApplied,
            Self::ObserveHealth,
            Self::EnableOutputLease,
            Self::RevokeOutputLease,
            Self::ReconcileEmergencyStop,
        ]
        .into_iter()
        .find(|m| m.as_str() == name)
    }
}

/// Exact generation pin carried by attest/health/enable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Params {
    pub generation: Option<u64>,
    pub commit: Option<String>,
    pub executable_sha256: Option<String>,
    pub daemon_instance: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub method: Method,
    pub nonce: String,
    pub principal: String,
    pub actor: String,
    pub target: String,
    pub ticket: Option<String>,
    pub params: Params,
}

/// Reject duplicate object keys at any depth BEFORE building a map (serde_json's
/// `Value` silently keeps the last). Structure-only scan; the real parse follows.
fn reject_duplicate_keys(raw: &str) -> Result<()> {
    let bytes = raw.as_bytes();
    // (is_object, keys seen, next string is a key)
    let mut stack: Vec<(bool, BTreeSet<String>, bool)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                if i >= bytes.len() {
                    return Err("unterminated string".into());
                }
                if let Some((true, keys, expect_key)) = stack.last_mut()
                    && *expect_key
                {
                    let key: String = serde_json::from_str(&raw[start..=i])
                        .map_err(|_| "invalid object key".to_owned())?;
                    if !keys.insert(key) {
                        return Err("duplicate object key".into());
                    }
                    *expect_key = false;
                }
            }
            b'{' => stack.push((true, BTreeSet::new(), true)),
            b'[' => stack.push((false, BTreeSet::new(), false)),
            b'}' | b']' => {
                stack.pop();
            }
            b',' => {
                if let Some((true, _, expect_key)) = stack.last_mut() {
                    *expect_key = true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

fn closed(object: &serde_json::Map<String, Value>, names: &[&str]) -> Result<()> {
    if object.len() != names.len() || names.iter().any(|n| !object.contains_key(*n)) {
        return Err("closed object field mismatch".into());
    }
    Ok(())
}
fn text(value: &Value, max: usize) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max)
        .ok_or_else(|| "invalid string field".into())
}
fn hex_len(value: &Value, lens: &[usize]) -> Result<String> {
    let s = value.as_str().ok_or("invalid hex field")?;
    if !lens.contains(&s.len()) || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("invalid hex field".into());
    }
    Ok(s.to_owned())
}

/// Parse one request line (newline already stripped).
pub(crate) fn parse_request(line: &[u8]) -> Result<Request> {
    if line.is_empty() || line.len() > MAX_FRAME {
        return Err("invalid frame size".into());
    }
    let raw = std::str::from_utf8(line).map_err(|_| "frame is not UTF-8")?;
    reject_duplicate_keys(raw)?;
    let value: Value = serde_json::from_str(raw).map_err(|_| "malformed frame")?;
    let object = value.as_object().ok_or("frame must be an object")?;
    closed(
        object,
        &[
            "version",
            "method",
            "nonce",
            "principal",
            "actor",
            "target",
            "ticket",
            "params",
        ],
    )?;
    if object["version"].as_u64() != Some(1) {
        return Err("unsupported version".into());
    }
    let method = Method::parse(text(&object["method"], 64)?).ok_or("unknown method")?;
    let nonce = text(&object["nonce"], 128)?;
    if !nonce
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err("invalid nonce".into());
    }
    let ticket = match &object["ticket"] {
        Value::Null => None,
        other => Some(text(other, MAX_NAME)?.to_owned()),
    };
    let params = object["params"]
        .as_object()
        .ok_or("params must be object")?;
    let pin = |p: &serde_json::Map<String, Value>, with_instance: bool| -> Result<Params> {
        let mut names = vec!["generation", "commit", "executable_sha256"];
        if with_instance {
            names.push("daemon_instance");
        }
        closed(p, &names)?;
        Ok(Params {
            generation: Some(p["generation"].as_u64().ok_or("invalid generation")?),
            commit: Some(hex_len(&p["commit"], &[40, 64])?),
            executable_sha256: Some(hex_len(&p["executable_sha256"], &[64])?),
            daemon_instance: if with_instance {
                Some(hex_len(&p["daemon_instance"], &[64])?)
            } else {
                None
            },
        })
    };
    let params = match method {
        Method::AttestApplied | Method::ObserveHealth => pin(params, false)?,
        Method::EnableOutputLease => pin(params, true)?,
        Method::RevokeOutputLease | Method::ReconcileEmergencyStop => {
            closed(params, &[])?;
            Params::default()
        }
    };
    Ok(Request {
        method,
        nonce: nonce.to_owned(),
        principal: text(&object["principal"], MAX_NAME)?.to_owned(),
        actor: text(&object["actor"], MAX_NAME)?.to_owned(),
        target: text(&object["target"], MAX_NAME)?.to_owned(),
        ticket,
        params,
    })
}

pub(crate) fn reply_ok(request: &Request, daemon_instance: &str, result: Value) -> Value {
    json!({"version":1,"ok":true,"method":request.method.as_str(),"nonce":request.nonce,
        "principal":request.principal,"actor":request.actor,"target":request.target,
        "ticket":request.ticket,"daemon_instance":daemon_instance,"result":result})
}
pub(crate) fn reply_err(nonce: Option<&str>, code: &str) -> Value {
    json!({"version":1,"ok":false,"nonce":nonce,
        "error":{"code":code,"retryable":matches!(code,"unavailable"|"resource_exhausted")}})
}

/// Authenticated request to effect mapping, implemented by the device handler.
pub(crate) trait LocalOps: Send + Sync + 'static {
    fn daemon_instance(&self) -> &str;
    /// `binding` is already proven to match the peer UID and every request
    /// identity field. Errors are wire codes only (no internal detail).
    fn call(
        &self,
        binding: &PrincipalBinding,
        request: &Request,
    ) -> std::result::Result<Value, &'static str>;
}

/// Authenticate a parsed request against the profile and the kernel peer UID.
/// Everything is refused as one undisclosing `permission_denied`.
pub(crate) fn authenticate<'a>(
    profile: &'a ProducerProfile,
    peer_uid: u32,
    request: &Request,
) -> std::result::Result<&'a PrincipalBinding, &'static str> {
    let binding = profile
        .binding(&request.principal)
        .ok_or("permission_denied")?;
    if binding.uid != peer_uid
        || binding.actor != request.actor
        || binding.target != request.target
        || binding.ticket != request.ticket
    {
        return Err("permission_denied");
    }
    Ok(binding)
}

/// One frame in, one frame out. `true` means close the connection afterward.
pub(crate) fn handle_frame(
    profile: &ProducerProfile,
    ops: &dyn LocalOps,
    peer_uid: u32,
    seen: &mut BTreeSet<String>,
    line: &[u8],
) -> (Value, bool) {
    let request = match parse_request(line) {
        Ok(request) => request,
        Err(_) => return (reply_err(None, "invalid_argument"), true),
    };
    let binding = match authenticate(profile, peer_uid, &request) {
        Ok(binding) => binding,
        Err(code) => return (reply_err(None, code), true),
    };
    if seen.len() >= 256 || !seen.insert(request.nonce.clone()) {
        return (reply_err(Some(&request.nonce), "invalid_argument"), true);
    }
    match ops.call(binding, &request) {
        Ok(result) => (reply_ok(&request, ops.daemon_instance(), result), false),
        Err(code) => (reply_err(Some(&request.nonce), code), false),
    }
}

/// ADR-0043 reserved lane: exactly one `revoke_output_lease` per connection.
/// Parsing and authentication are the ordinary ones; any other authenticated
/// method is refused with its nonce WITHOUT reaching [`LocalOps::call`], so the
/// lane can never wait on SQL or runtime custody. The caller always closes.
pub(crate) fn handle_emergency_frame(
    profile: &ProducerProfile,
    ops: &dyn LocalOps,
    peer_uid: u32,
    line: &[u8],
) -> Value {
    let request = match parse_request(line) {
        Ok(request) => request,
        Err(_) => return reply_err(None, "invalid_argument"),
    };
    let binding = match authenticate(profile, peer_uid, &request) {
        Ok(binding) => binding,
        Err(code) => return reply_err(None, code),
    };
    if request.method != Method::RevokeOutputLease {
        return reply_err(Some(&request.nonce), "invalid_argument");
    }
    match ops.call(binding, &request) {
        Ok(result) => reply_ok(&request, ops.daemon_instance(), result),
        Err(code) => reply_err(Some(&request.nonce), code),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
pub(crate) use unix::{LocalListener, LocalWorkers};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
mod unix {
    use super::*;
    use std::{
        io::{Read, Write},
        os::unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    const MAX_CONNECTIONS: usize = 16;
    /// ADR-0043: reserved revoke-only admission, never shared with ordinary load.
    const MAX_EMERGENCY: usize = 4;
    const EMERGENCY_SUFFIX: &str = ".revoke";
    const IDLE: Duration = Duration::from_secs(10);
    const FRAME: Duration = Duration::from_secs(3);
    /// Whole emergency request, measured from acceptance (no idle allowance).
    const EMERGENCY_REQUEST: Duration = Duration::from_secs(3);

    /// The revoke-only sibling: the literal suffix appended to the COMPLETE
    /// socket path (never an extension replacement).
    fn emergency_path(socket: &std::path::Path) -> PathBuf {
        let mut path = socket.as_os_str().to_owned();
        path.push(EMERGENCY_SUFFIX);
        PathBuf::from(path)
    }

    /// One bound socket created by THIS startup; dropping it unlinks only that
    /// exact inode, never a live or foreign replacement.
    pub(super) struct Bound {
        listener: UnixListener,
        path: PathBuf,
        inode: u64,
        device: u64,
    }
    impl Drop for Bound {
        fn drop(&mut self) {
            if std::fs::symlink_metadata(&self.path)
                .is_ok_and(|m| m.ino() == self.inode && m.dev() == self.device)
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    /// Read-only admission of one path. `Ok(true)`: a refused-connection stale
    /// socket of ours (after SIGKILL) that may be unlinked, since boot-closed
    /// custody makes that safe. A live listener is never displaced.
    fn preflight(path: &std::path::Path, euid: u32) -> Result<bool> {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: sockaddr_un is plain old data; only its field size is read.
        let bound = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
            .sun_path
            .len();
        // Room for the terminating NUL; never truncate or omit a listener.
        if path.as_os_str().as_bytes().len() >= bound {
            return Err("producer socket path exceeds the Unix socket bound".into());
        }
        let Ok(existing) = std::fs::symlink_metadata(path) else {
            return Ok(false);
        };
        if !existing.file_type().is_socket() || existing.uid() != euid {
            return Err("refusing to replace a non-socket or foreign path".into());
        }
        match UnixStream::connect(path) {
            Ok(_) => Err("producer socket already has a live listener".into()),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Ok(true),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(super) fn bind_one(path: PathBuf, stale: bool) -> Result<Bound> {
        if stale {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
        // Own the inode before anything else can fail, so cleanup is exact.
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        let bound = Bound {
            listener,
            path,
            inode: meta.ino(),
            device: meta.dev(),
        };
        std::fs::set_permissions(&bound.path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
        Ok(bound)
    }

    /// Releases one admission slot on completion, error or panic.
    struct Slot(Arc<AtomicUsize>);
    impl Drop for Slot {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    type Go = (std::sync::Mutex<Option<bool>>, std::sync::Condvar);
    /// Drop requests shutdown; only retire proves that all callbacks released custody.
    pub(crate) struct LocalWorkers {
        stop: Arc<AtomicBool>,
        workers: Vec<std::thread::JoinHandle<Result<()>>>,
        detached: bool,
    }
    impl LocalWorkers {
        pub(crate) fn retire(mut self) -> Result<()> {
            self.stop.store(true, Ordering::SeqCst);
            let mut failed = false;
            for worker in self.workers.drain(..) {
                failed |= !matches!(worker.join(), Ok(Ok(())));
            }
            if failed {
                Err("producer worker failed during retirement".into())
            } else {
                Ok(())
            }
        }
    }
    impl Drop for LocalWorkers {
        fn drop(&mut self) {
            if !self.detached {
                self.stop.store(true, Ordering::SeqCst);
            }
        }
    }
    #[derive(Default)]
    struct Connections {
        workers: Vec<std::thread::JoinHandle<()>>,
        failed: bool,
    }
    impl Connections {
        fn reap(&mut self, all: bool) {
            let mut i = 0;
            while i < self.workers.len() {
                if all || self.workers[i].is_finished() {
                    self.failed |= self.workers.swap_remove(i).join().is_err();
                } else {
                    i += 1;
                }
            }
        }
        fn finish(mut self) -> Result<()> {
            self.reap(true);
            if self.failed {
                Err("producer connection panicked".into())
            } else {
                Ok(())
            }
        }
    }
    fn wait_go(go: &Go) -> bool {
        let mut state = go.0.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(run) = *state {
                return run;
            }
            state = go.1.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The ordinary listener and its revoke-only sibling (ADR-0043). Both exist
    /// or neither does.
    pub(crate) struct LocalListener {
        ordinary: Bound,
        emergency: Bound,
        profile: Arc<ProducerProfile>,
        ops: Arc<dyn LocalOps>,
    }
    impl LocalListener {
        /// Bind both sockets (mode 0600) inside an owned 0700 parent. BOTH paths
        /// are preflighted before either is unlinked or bound; a failure of the
        /// second bind drops (and unlinks) only the first socket made here.
        pub(crate) fn bind(profile: Arc<ProducerProfile>, ops: Arc<dyn LocalOps>) -> Result<Self> {
            let path = profile.socket.clone();
            let sibling = emergency_path(&path);
            let parent = path.parent().ok_or("socket has no parent")?;
            match std::fs::DirBuilder::new().mode(0o700).create(parent) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.to_string()),
            }
            // SAFETY: geteuid has no preconditions.
            let euid = unsafe { libc::geteuid() };
            let meta = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
            if !meta.is_dir() || meta.uid() != euid || meta.mode() & 0o7777 != 0o700 {
                return Err("socket parent must be owned directory mode 0700".into());
            }
            let stale = preflight(&path, euid)?;
            let sibling_stale = preflight(&sibling, euid)?;
            let ordinary = bind_one(path, stale)?;
            let emergency = bind_one(sibling, sibling_stale)?;
            Ok(Self {
                ordinary,
                emergency,
                profile,
                ops,
            })
        }

        /// Start both accept workers, or neither: they wait for a shared go
        /// signal, so a failed spawn drops (and unlinks) both sockets before any
        /// connection is served.
        pub(crate) fn start(self) -> Result<()> {
            let mut workers = self.start_owned()?;
            workers.detached = true;
            Ok(())
        }

        pub(crate) fn start_owned(self) -> Result<LocalWorkers> {
            let Self {
                ordinary,
                emergency,
                profile,
                ops,
            } = self;
            ordinary
                .listener
                .set_nonblocking(true)
                .map_err(|e| e.to_string())?;
            emergency
                .listener
                .set_nonblocking(true)
                .map_err(|e| e.to_string())?;
            let stop = Arc::new(AtomicBool::new(false));
            let go: Arc<Go> = Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
            let signal = |run: bool| {
                *go.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(run);
                go.1.notify_all();
            };
            let (wait, lane_profile, lane_ops) = (go.clone(), profile.clone(), ops.clone());
            let lane_stop = stop.clone();
            let lane = std::thread::Builder::new()
                .name("cogletd-emerg-accept".into())
                .spawn(move || {
                    if wait_go(&wait) {
                        serve_emergency(emergency, lane_profile, lane_ops, lane_stop)
                    } else {
                        Ok(())
                    }
                })
                .map_err(|e| e.to_string())?;
            let wait = go.clone();
            let ordinary_stop = stop.clone();
            let spawned = std::thread::Builder::new()
                .name("cogletd-producer".into())
                .spawn(move || {
                    if wait_go(&wait) {
                        serve_ordinary(ordinary, profile, ops, ordinary_stop)
                    } else {
                        Ok(())
                    }
                });
            signal(spawned.is_ok());
            match spawned {
                Ok(ordinary) => Ok(LocalWorkers {
                    stop,
                    workers: vec![lane, ordinary],
                    detached: false,
                }),
                Err(error) => {
                    // The sibling is unlinked before startup reports the failure.
                    let _ = lane.join();
                    Err(error.to_string())
                }
            }
        }
    }

    // Darwin inherits O_NONBLOCK from the listener. Only accept is polled;
    // synchronous connection workers require blocking reads/writes with timeouts.
    pub(super) fn blocking_connection(stream: UnixStream) -> std::io::Result<UnixStream> {
        stream.set_nonblocking(false)?;
        Ok(stream)
    }

    // Wait for readiness rather than adding an unconditional sleep to every
    // applied/health exchange. The timeout only bounds owned-worker shutdown;
    // it is not a request deadline and does not change admission capacity.
    fn wait_listener(listener: &UnixListener) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll borrows one live descriptor and a valid one-element array.
        let result = unsafe { libc::poll(&mut fd, 1, 10) };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }

    /// Each connection has its own thread, bounded at 16. This
    /// pool alone gives revoke NO liveness under ordinary saturation (ADR-0043).
    fn serve_ordinary(
        bound: Bound,
        profile: Arc<ProducerProfile>,
        ops: Arc<dyn LocalOps>,
        stop: Arc<AtomicBool>,
    ) -> Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        let mut connections = Connections::default();
        while !stop.load(Ordering::SeqCst) {
            connections.reap(false);
            let stream = match bound
                .listener
                .accept()
                .and_then(|(stream, _)| blocking_connection(stream))
            {
                Ok(stream) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_listener(&bound.listener).map_err(|e| e.to_string())?;
                    continue;
                }
                Err(error) => {
                    eprintln!("cogletd producer accept: {error}");
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                active.fetch_sub(1, Ordering::SeqCst);
                continue; // drop: too many local connections
            }
            // The guard releases on completion, error, panic and failed spawn.
            let slot = Slot(active.clone());
            let (profile, ops) = (profile.clone(), ops.clone());
            if let Ok(worker) = std::thread::Builder::new()
                .name("cogletd-producer".into())
                .spawn(move || {
                    let _slot = slot;
                    if let Err(error) = serve_connection(stream, &profile, ops.as_ref()) {
                        eprintln!("cogletd producer connection: {error}");
                    }
                })
            {
                connections.workers.push(worker);
            }
        }
        connections.finish()
    }

    /// The reserved lane: its own accept loop, counter and four workers. A full
    /// pool closes the new connection; it never borrows ordinary capacity.
    fn serve_emergency(
        bound: Bound,
        profile: Arc<ProducerProfile>,
        ops: Arc<dyn LocalOps>,
        stop: Arc<AtomicBool>,
    ) -> Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        let mut connections = Connections::default();
        while !stop.load(Ordering::SeqCst) {
            connections.reap(false);
            let stream = match bound
                .listener
                .accept()
                .and_then(|(stream, _)| blocking_connection(stream))
            {
                Ok(stream) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_listener(&bound.listener).map_err(|e| e.to_string())?;
                    continue;
                }
                Err(error) => {
                    eprintln!("cogletd emergency accept: {error}");
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            let accepted = Instant::now();
            // Kernel UID first: an unconfigured peer never occupies a worker.
            let uid = match crate::socket::peer_uid(&stream) {
                Ok(uid) if profile.principals.iter().any(|p| p.uid == uid) => uid,
                _ => continue,
            };
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_EMERGENCY {
                active.fetch_sub(1, Ordering::SeqCst);
                continue; // drop: reserved pool exhausted
            }
            let slot = Slot(active.clone());
            let (profile, ops) = (profile.clone(), ops.clone());
            // A failed spawn drops the closure, which releases the slot.
            if let Ok(worker) = std::thread::Builder::new()
                .name("cogletd-emerg".into())
                .spawn(move || {
                    let _slot = slot;
                    if let Err(error) =
                        serve_emergency_connection(stream, uid, accepted, &profile, ops.as_ref())
                    {
                        eprintln!("cogletd emergency connection: {error}");
                    }
                })
            {
                connections.workers.push(worker);
            }
        }
        connections.finish()
    }

    /// One request, one reply attempt, immediate close (no lingering drain).
    fn serve_emergency_connection(
        mut stream: UnixStream,
        uid: u32,
        accepted: Instant,
        profile: &ProducerProfile,
        ops: &dyn LocalOps,
    ) -> Result<()> {
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let deadline = accepted + EMERGENCY_REQUEST;
        let mut buffer: Vec<u8> = Vec::new();
        let reply = loop {
            if let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                break if pos > MAX_FRAME {
                    reply_err(None, "resource_exhausted")
                } else {
                    handle_emergency_frame(profile, ops, uid, &buffer[..pos])
                };
            }
            if buffer.len() > MAX_FRAME {
                break reply_err(None, "resource_exhausted");
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or("emergency request deadline")?;
            stream
                .set_read_timeout(Some(remaining.min(Duration::from_millis(100))))
                .map_err(|e| e.to_string())?;
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk) {
                Ok(0) => return Err("EOF before a complete emergency request".into()),
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        };
        let mut bytes = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
        if bytes.len() >= MAX_FRAME {
            return Err("reply exceeds frame bound".into());
        }
        bytes.push(b'\n');
        stream.write_all(&bytes).map_err(|e| e.to_string())
    }

    pub(super) fn serve_connection(
        mut stream: UnixStream,
        profile: &ProducerProfile,
        ops: &dyn LocalOps,
    ) -> Result<()> {
        let uid = crate::socket::peer_uid(&stream)?;
        // Not any configured principal's UID: close without reading a byte.
        if !profile.principals.iter().any(|p| p.uid == uid) {
            return Err("unauthenticated peer UID".into());
        }
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let mut buffer: Vec<u8> = Vec::new();
        let mut seen = BTreeSet::new();
        loop {
            let Some(line) = next_line(&mut stream, &mut buffer)? else {
                return Ok(());
            };
            let (reply, close) = match line {
                Line::Frame(line) => handle_frame(profile, ops, uid, &mut seen, &line),
                Line::Oversize => (reply_err(None, "resource_exhausted"), true),
            };
            let mut bytes = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
            if bytes.len() >= MAX_FRAME {
                return Err("reply exceeds frame bound".into());
            }
            bytes.push(b'\n');
            stream.write_all(&bytes).map_err(|e| e.to_string())?;
            if close {
                // Let the peer read the refusal instead of resetting it over
                // unread input.
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                let mut sink = [0u8; 4096];
                for _ in 0..32 {
                    if !matches!(stream.read(&mut sink), Ok(n) if n > 0) {
                        break;
                    }
                }
                return Ok(());
            }
        }
    }

    enum Line {
        Frame(Vec<u8>),
        Oversize,
    }
    /// `Ok(None)`: clean EOF or idle timeout between frames.
    fn next_line(stream: &mut UnixStream, buffer: &mut Vec<u8>) -> Result<Option<Line>> {
        let mut deadline = Instant::now() + if buffer.is_empty() { IDLE } else { FRAME };
        let mut started = !buffer.is_empty();
        loop {
            if let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                let mut line: Vec<u8> = buffer.drain(..=pos).collect();
                line.pop();
                return Ok(Some(if line.len() > MAX_FRAME {
                    Line::Oversize
                } else {
                    Line::Frame(line)
                }));
            }
            if buffer.len() > MAX_FRAME {
                return Ok(Some(Line::Oversize));
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero());
            let Some(remaining) = remaining else {
                return if started {
                    Err("frame timeout".into())
                } else {
                    Ok(None)
                };
            };
            stream
                .set_read_timeout(Some(remaining.min(Duration::from_millis(100))))
                .map_err(|e| e.to_string())?;
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk) {
                Ok(0) if buffer.is_empty() => return Ok(None),
                Ok(0) => return Err("EOF mid-frame".into()),
                Ok(n) => {
                    if !started {
                        started = true;
                        deadline = Instant::now() + FRAME;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

#[cfg(test)]
#[path = "policy_local_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "policy_local_reply_tests.rs"]
pub(crate) mod reply_tests;
