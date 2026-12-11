//! Trusted-local LIVE gateway-origin readiness seam (`coglet-gateway-readiness/2`).
//!
//! Prerequisite only, NOT a configured gateway host and NOT a hub, adapter or
//! guest method. It is separate from the closed ADR-0033 producer interface and
//! changes no frozen hub schema: its own opt-in `readiness` config member, its
//! own private Unix socket, its own version.
//!
//! What a successful reply proves: at the instant of the read, THIS `cogletd`
//! process holds the target's opened/recovered `RuntimeService`, read under the
//! existing per-target service mutex; that service's ACTUAL
//! `RuntimeService::gateway_origin()` equals the configured pin (the same check
//! `open_service` applies; retained records were validated at open); the target
//! is installed and started (running or paused, never stopped/faulted); and the
//! daemon is currently serving its authenticated hub connection. The reply
//! echoes the caller's fresh challenge and carries the per-process
//! `daemon_instance` plus a per-serving-connection `session_epoch`.
//!
//! The TLS exporter binding identifies the actual enrolled Session at both
//! endpoints. A reply remains a point-in-time sample, not a liveness lease.
//! Same-UID local processes remain trusted; no host/provider is qualified here.
use super::*;
use crate::GatewayOriginPin;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};

pub const READINESS_VERSION: u64 = 2;
const METHOD: &str = "gateway_origin_ready";
const CLOCK_METHOD: &str = "runtime_clock_sample";
/// Request and reply frames are far below this; anything larger is refused.
const MAX_REQUEST: usize = 1024;
const MAX_REPLY: usize = 8192;
const MAX_CONNECTIONS: usize = 4;
const REQUEST_DEADLINE: Duration = Duration::from_secs(2);
const WRITE_DEADLINE: Duration = Duration::from_secs(2);
/// One shared acquisition budget for registry and service mutexes: transient
/// registry contention must not cause an immediate refusal, while a long guest
/// call must not wedge a worker. Exhaustion is `unavailable`, never a stale answer.
const LOCK_WAIT: Duration = Duration::from_millis(500);

/// Runtime-local diagnostics only. Never add these reasons (or sampled state)
/// to the readiness wire reply. No variant carries caller or runtime bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleFailure {
    MapBusy,
    MapPoisoned,
    TargetAbsent,
    ServiceBusy,
    ServicePoisoned,
    OriginAbsent,
    PolicyUnavailable,
    OriginConflict,
    IdentityAbsent,
    LifecycleUnavailable,
    ServingPoisoned,
    ServingAbsent,
    BindingUnavailable,
    OriginEncoding,
}
impl SampleFailure {
    fn wire_code(self) -> &'static str {
        match self {
            Self::OriginConflict => "conflict",
            _ => "unavailable",
        }
    }
}
/// `attempt` must be one nonblocking try-lock, never an authorization callback.
/// The caller supplies the SAME deadline for each lock in the sample. Nothing
/// read before acquiring a lock is reused as a readiness or disclosure lease.
fn wait_for_lock<T>(
    mut attempt: impl FnMut() -> std::result::Result<T, std::sync::TryLockError<T>>,
    deadline: Instant,
    busy: SampleFailure,
    poisoned: SampleFailure,
) -> std::result::Result<T, SampleFailure> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(busy);
        };
        match attempt() {
            Ok(locked) => return Ok(locked),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned),
        }
    }
}

/// Local connect either establishes immediately or fails closed. In particular,
/// never wait behind a saturated legitimate listener's accept backlog.
pub(super) fn connect_now(path: &Path) -> std::io::Result<UnixStream> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: sockaddr_un accepts zero initialization; accessed fields are set below.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid Unix path",
        ));
    }
    address.sun_family = libc::AF_UNIX as _;
    for (dest, source) in address.sun_path.iter_mut().zip(bytes) {
        *dest = *source as _;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        address.sun_len = std::mem::size_of::<libc::sockaddr_un>() as _;
    }
    // SAFETY: socket has no pointer arguments; ownership is immediately transferred.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd is uniquely owned and stream closes it on every return path.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    // SAFETY: fd is live and F_SETFD accepts integer flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    stream.set_nonblocking(true)?;
    // SAFETY: address is initialized and its full size is valid for the call.
    if unsafe {
        libc::connect(
            fd,
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of::<libc::sockaddr_un>() as _,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// Stable lock inode serializes bind/stale reclamation through endpoint Drop.
/// Never unlink it. The owner-only parent is a trusted provisioning boundary.
pub(super) fn ownership_lock(path: &Path, uid: u32) -> Result<File> {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(Path::new(&name))
        .map_err(|_| "readiness ownership lock unavailable")?;
    let meta = file
        .metadata()
        .map_err(|_| "readiness lock metadata unavailable")?;
    let current = std::fs::symlink_metadata(Path::new(&name))
        .map_err(|_| "readiness lock path unavailable")?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || meta.dev() != current.dev()
        || meta.ino() != current.ino()
    {
        return Err("readiness ownership lock must be a private unaliased file".into());
    }
    // SAFETY: file owns a valid descriptor; LOCK_NB never waits for another owner.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("readiness endpoint already owned".into());
    }
    Ok(file)
}

/// Operator-configured private readiness endpoint. Absent = no socket.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadinessProfile {
    /// Absolute socket path; its parent is an owner-only (0700) directory.
    pub socket: PathBuf,
    /// The one trusted local caller UID (kernel peer credentials).
    pub uid: u32,
    /// Exactly one pinned target that must carry `gateway_origin`.
    pub target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u64,
    method: String,
    target: String,
    challenge: String,
    #[serde(default)]
    expect_instance: Option<String>,
}

fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn failure(code: &str) -> Value {
    json!({"version":READINESS_VERSION,"ok":false,"challenge":Value::Null,
        "error":{"code":code,"retryable":matches!(code,"unavailable")}})
}

/// Marks the authenticated hub connection as serving; dropping it (serve ended
/// or connection replaced) makes readiness fail closed.
#[derive(Clone)]
pub(super) struct ServingSession {
    epoch: String,
    session: coglet_proto::transport::Session,
}

pub struct ServingGuard {
    inner: Arc<Inner>,
    epoch: String,
}
impl Drop for ServingGuard {
    fn drop(&mut self) {
        if let Ok(mut serving) = self.inner.serving.lock()
            && serving.as_ref().is_some_and(|s| s.epoch == self.epoch)
        {
            *serving = None;
        }
    }
}

/// Bound but not accepting. Dropping unlinks only the inode this startup made.
pub struct ReadinessEndpoint {
    _ownership: File,
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
    device: u64,
    handler: DeviceHandler,
    uid: u32,
    target: String,
}
impl Drop for ReadinessEndpoint {
    fn drop(&mut self) {
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.ino() == self.inode && m.dev() == self.device)
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl DeviceHandler {
    /// Mint a fresh serving epoch after the hub connection is authenticated.
    /// Replaces any earlier epoch (an old guard can no longer clear the new one).
    pub fn begin_serving(
        &self,
        session: &coglet_proto::transport::Session,
    ) -> Result<ServingGuard> {
        if session.local() != self.inner.config.device || session.peer() != self.inner.config.hub {
            return Err("serving session identity mismatch".into());
        }
        session.channel_binding().map_err(|e| e.to_string())?;
        let epoch = producer_ops::random_hex32()?;
        *self
            .inner
            .serving
            .lock()
            .map_err(|_| "unavailable".to_owned())? = Some(ServingSession {
            epoch: epoch.clone(),
            session: session.clone(),
        });
        Ok(ServingGuard {
            inner: self.inner.clone(),
            epoch,
        })
    }

    /// Validate and bind the readiness socket. Startup fails (never silently
    /// disabled) on a bad path/parent, a live foreign listener, an unpinned
    /// target or a target without a configured fixed origin.
    pub fn bind_readiness_endpoint(&self, profile: &ReadinessProfile) -> Result<ReadinessEndpoint> {
        let target = self.inner.config.targets.get(&profile.target);
        if target.is_none_or(|t| t.gateway_origin.is_none()) {
            return Err("readiness target needs a configured gateway_origin".into());
        }
        if !profile.socket.is_absolute() {
            return Err("readiness socket path must be absolute".into());
        }
        let parent = profile
            .socket
            .parent()
            .ok_or("readiness socket no parent")?;
        match std::fs::DirBuilder::new().mode(0o700).create(parent) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
        // SAFETY: geteuid has no preconditions.
        let euid = unsafe { libc::geteuid() };
        let meta = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
        if !meta.is_dir() || meta.uid() != euid || meta.mode() & 0o7777 != 0o700 {
            return Err("readiness parent must be an owned directory mode 0700".into());
        }
        let ownership = ownership_lock(&profile.socket, euid)?;
        // SAFETY: sockaddr_un is plain old data; only the field size is read.
        let bound = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
            .sun_path
            .len();
        {
            use std::os::unix::ffi::OsStrExt;
            if profile.socket.as_os_str().as_bytes().len() >= bound {
                return Err("readiness socket path exceeds the Unix socket bound".into());
            }
        }
        if let Ok(existing) = std::fs::symlink_metadata(&profile.socket) {
            if !existing.file_type().is_socket() || existing.uid() != euid {
                return Err("refusing to replace a non-socket or foreign path".into());
            }
            match connect_now(&profile.socket) {
                Ok(_) => return Err("readiness socket already has a live listener".into()),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    let current = std::fs::symlink_metadata(&profile.socket)
                        .map_err(|_| "readiness stale path changed")?;
                    if current.ino() != existing.ino() || current.dev() != existing.dev() {
                        return Err("readiness stale path changed".into());
                    }
                    std::fs::remove_file(&profile.socket).map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        let listener = UnixListener::bind(&profile.socket).map_err(|e| e.to_string())?;
        let meta = std::fs::symlink_metadata(&profile.socket).map_err(|e| e.to_string())?;
        let endpoint = ReadinessEndpoint {
            _ownership: ownership,
            listener,
            path: profile.socket.clone(),
            inode: meta.ino(),
            device: meta.dev(),
            handler: self.clone(),
            uid: profile.uid,
            target: profile.target.clone(),
        };
        std::fs::set_permissions(&endpoint.path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
        Ok(endpoint)
    }

    /// One serialized sample under the existing service mutex. Never opens or
    /// creates a service and never reads offline WAL bytes or echoes config.
    fn gateway_readiness(&self, target: &str) -> std::result::Result<Value, SampleFailure> {
        let deadline = Instant::now() + LOCK_WAIT;
        let service = wait_for_lock(
            || self.inner.services.try_lock(),
            deadline,
            SampleFailure::MapBusy,
            SampleFailure::MapPoisoned,
        )?
        .get(target)
        .cloned()
        .ok_or(SampleFailure::TargetAbsent)?;
        // The registry guard above is gone before waiting on the target. Both
        // acquisitions consume the original sample's single bounded window.
        let locked = wait_for_lock(
            || service.try_lock(),
            deadline,
            SampleFailure::ServiceBusy,
            SampleFailure::ServicePoisoned,
        )?;
        // The live service's adopted policy must be present AND equal the
        // configured pin; absent or different policy fails closed.
        let adopted = locked.gateway_origin().ok_or(SampleFailure::OriginAbsent)?;
        let configured = self
            .gateway_policy(target)
            .map_err(|_| SampleFailure::PolicyUnavailable)?;
        if configured.as_ref() != Some(adopted) {
            return Err(SampleFailure::OriginConflict);
        }
        if locked.managed_identity().is_none() {
            return Err(SampleFailure::IdentityAbsent);
        }
        let status = locked.managed_status();
        let lifecycle = match status["state"].as_str() {
            Some(state @ ("running" | "paused")) => state.to_owned(),
            _ => return Err(SampleFailure::LifecycleUnavailable),
        };
        // Serving state is read while the service mutex is still held so an
        // answer cannot straddle a connection change by more than this sample.
        let epoch = self
            .inner
            .serving
            .lock()
            .map_err(|_| SampleFailure::ServingPoisoned)?
            .clone()
            .ok_or(SampleFailure::ServingAbsent)?;
        Ok(
            json!({"target":target,"lifecycle":lifecycle,"session_epoch":epoch.epoch,
            "session_binding":hex::encode(epoch.session.channel_binding().map_err(|_| SampleFailure::BindingUnavailable)?),
            "gateway_origin":serde_json::to_value(adopted).map_err(|_| SampleFailure::OriginEncoding)?}),
        )
    }

    /// Read-only clock metadata on the EXISTING private readiness socket. This
    /// does not establish gateway readiness, a cross-host mapping or a lease.
    fn runtime_clock_sample(&self, target: &str) -> std::result::Result<Value, SampleFailure> {
        let deadline = Instant::now() + LOCK_WAIT;
        let service = wait_for_lock(
            || self.inner.services.try_lock(),
            deadline,
            SampleFailure::MapBusy,
            SampleFailure::MapPoisoned,
        )?
        .get(target)
        .cloned()
        .ok_or(SampleFailure::TargetAbsent)?;
        let locked = wait_for_lock(
            || service.try_lock(),
            deadline,
            SampleFailure::ServiceBusy,
            SampleFailure::ServicePoisoned,
        )?;
        let sample = locked
            .watched_clock_observation()
            .map_err(|_| SampleFailure::LifecycleUnavailable)?;
        if sample.coglet() != target {
            return Err(SampleFailure::IdentityAbsent);
        }
        Ok(
            json!({"runtime_id":sample.coglet(),"instance":sample.instance(),
            "anchor":sample.anchor(),"logical_us":sample.logical_us(),
            "continuous_us":sample.continuous_us()}),
        )
    }

    fn readiness_reply(&self, bound_target: &str, line: &[u8]) -> Value {
        let Ok(text) = std::str::from_utf8(line) else {
            return failure("invalid_argument");
        };
        let Ok(request) = serde_json::from_str::<Request>(text) else {
            return failure("invalid_argument");
        };
        if request.version != READINESS_VERSION
            || !matches!(request.method.as_str(), METHOD | CLOCK_METHOD)
            || !hex64(&request.challenge)
            || request
                .expect_instance
                .as_deref()
                .is_some_and(|i| !hex64(i))
        {
            return failure("invalid_argument");
        }
        if request.target != bound_target {
            return failure("permission_denied");
        }
        if request
            .expect_instance
            .as_deref()
            .is_some_and(|i| i != self.inner.daemon_instance)
        {
            // The caller's earlier process is gone: a restart, not readiness.
            return failure("conflict");
        }
        let sampled = if request.method == CLOCK_METHOD {
            self.runtime_clock_sample(bound_target)
        } else {
            self.gateway_readiness(bound_target)
        };
        match sampled {
            Ok(mut sample) => {
                sample["version"] = json!(READINESS_VERSION);
                sample["ok"] = json!(true);
                sample["challenge"] = json!(request.challenge);
                sample["daemon_instance"] = json!(self.inner.daemon_instance);
                sample
            }
            Err(reason) => {
                // Sampling has returned, so no service/serving lock is held.
                // Bound diagnostics to one line per closed reason per process;
                // never print the target, request, origin or arbitrary errors.
                static SEEN: AtomicUsize = AtomicUsize::new(0);
                let bit = 1usize << (reason as usize);
                if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
                    eprintln!("gateway readiness refused: {reason:?}");
                }
                failure(reason.wire_code())
            }
        }
    }
}

fn serve_one(endpoint: &ReadinessEndpoint, mut stream: UnixStream, accepted: Instant) {
    let reply = (|| -> Option<Value> {
        stream.set_write_timeout(Some(WRITE_DEADLINE)).ok()?;
        let mut buffer = Vec::new();
        loop {
            if let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                // Exactly one frame; trailing bytes after the newline are refused.
                if end > MAX_REQUEST || end + 1 != buffer.len() {
                    return Some(failure("invalid_argument"));
                }
                return Some(
                    endpoint
                        .handler
                        .readiness_reply(&endpoint.target, &buffer[..end]),
                );
            }
            if buffer.len() > MAX_REQUEST {
                return Some(failure("invalid_argument"));
            }
            let remaining = (accepted + REQUEST_DEADLINE).checked_duration_since(Instant::now())?;
            stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
                .ok()?;
            let mut chunk = [0u8; 512];
            match stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return None,
            }
        }
    })();
    if let Some(reply) = reply
        && let Ok(mut bytes) = serde_json::to_vec(&reply)
        && bytes.len() < MAX_REPLY
    {
        bytes.push(b'\n');
        let _ = stream.write_all(&bytes);
    }
}

/// Owned listener lifetime. Drop stops acceptance, joins bounded in-flight
/// readers and releases both the socket and exclusive lock before returning.
pub struct ReadinessWorker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ReadinessWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl ReadinessEndpoint {
    /// Start the bounded accept worker. Retain the returned owner for the entire
    /// serving lifetime. Kernel UID is checked before reading any request bytes.
    pub fn start(self) -> Result<ReadinessWorker> {
        self.listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        let endpoint = Arc::new(self);
        let active = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("cogletd-readiness".into())
            .spawn(move || {
                let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();
                while !stopped.load(Ordering::SeqCst) {
                    let mut i = 0;
                    while i < workers.len() {
                        if workers[i].is_finished() {
                            let _ = workers.swap_remove(i).join();
                        } else {
                            i += 1;
                        }
                    }
                    let stream = match endpoint.listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let accepted = Instant::now();
                    if !matches!(crate::socket::peer_uid(&stream), Ok(uid) if uid == endpoint.uid) {
                        continue;
                    }
                    if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        active.fetch_sub(1, Ordering::SeqCst);
                        continue;
                    }
                    let slot = Slot(active.clone());
                    let worker = endpoint.clone();
                    if let Ok(thread) = std::thread::Builder::new()
                        .name("cogletd-readiness-conn".into())
                        .spawn(move || {
                            let _slot = slot;
                            serve_one(&worker, stream, accepted);
                        })
                    {
                        workers.push(thread);
                    }
                }
                for worker in workers {
                    let _ = worker.join();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(ReadinessWorker {
            stop,
            thread: Some(thread),
        })
    }
}

/// Verified live sample returned to a trusted local host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayReadiness {
    pub daemon_instance: String,
    pub session_epoch: String,
    pub session_binding: String,
    pub target: String,
    pub lifecycle: String,
    pub gateway_origin: GatewayOriginPin,
}

impl GatewayReadiness {
    /// Fresh 256-bit challenge from OS entropy.
    pub fn fresh_challenge() -> Result<String> {
        producer_ops::random_hex32()
    }

    /// Ask the daemon at `socket`. `server_uid` is the UID the daemon must run
    /// as (checked on the socket inode and the kernel peer credentials of the
    /// connected server), so a planted look-alike socket is refused. The reply
    /// must echo this exact challenge and target; `expect_instance` pins the
    /// earlier process (a restart yields `conflict`). The caller still compares
    /// `gateway_origin` with its own expected tuple via [`Self::require_origin`].
    pub fn query(
        socket: &Path,
        server_uid: u32,
        target: &str,
        challenge: &str,
        expect_instance: Option<&str>,
        session: &coglet_proto::transport::Session,
    ) -> Result<Self> {
        let binding = hex::encode(session.channel_binding().map_err(|e| e.to_string())?);
        if !hex64(challenge) {
            return Err("invalid challenge".into());
        }
        let meta = std::fs::symlink_metadata(socket).map_err(|e| e.to_string())?;
        if !meta.file_type().is_socket() || meta.uid() != server_uid {
            return Err("readiness socket is not the expected owner's socket".into());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = connect_now(socket).map_err(|e| e.to_string())?;
        if crate::socket::peer_uid(&stream)? != server_uid {
            return Err("readiness server UID mismatch".into());
        }
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        let mut frame = serde_json::to_vec(&json!({"version":READINESS_VERSION,"method":METHOD,
            "target":target,"challenge":challenge,"expect_instance":expect_instance}))
        .map_err(|e| e.to_string())?;
        frame.push(b'\n');
        if frame.len() > MAX_REQUEST + 1 {
            return Err("readiness request exceeds bound".into());
        }
        stream.write_all(&frame).map_err(|e| e.to_string())?;
        let mut buffer = Vec::new();
        let end = loop {
            if let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                break end;
            }
            if buffer.len() > MAX_REPLY {
                return Err("readiness reply exceeds bound".into());
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("readiness reply timeout")?;
            stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
                .map_err(|e| e.to_string())?;
            let mut chunk = [0u8; 1024];
            match stream.read(&mut chunk) {
                Ok(0) => return Err("readiness server closed without a reply".into()),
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
        if end > MAX_REPLY || end + 1 != buffer.len() {
            return Err("trailing bytes after readiness reply".into());
        }
        let reply = Self::parse(&buffer[..end], target, challenge, expect_instance)?;
        if reply.session_binding != binding
            || hex::encode(session.channel_binding().map_err(|e| e.to_string())?) != binding
        {
            return Err("readiness session binding mismatch".into());
        }
        Ok(reply)
    }

    fn parse(
        line: &[u8],
        target: &str,
        challenge: &str,
        expect_instance: Option<&str>,
    ) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reply {
            version: u64,
            ok: bool,
            challenge: String,
            daemon_instance: String,
            session_epoch: String,
            session_binding: String,
            target: String,
            lifecycle: String,
            gateway_origin: GatewayOriginPin,
        }
        // Parse original bytes directly, retaining duplicate-member rejection.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Failure {
            version: u64,
            ok: bool,
            challenge: Option<String>,
            error: FailureCode,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct FailureCode {
            code: String,
            retryable: bool,
        }
        let reply: Reply = match serde_json::from_slice(line) {
            Ok(reply) => reply,
            Err(error) => {
                if let Ok(failure) = serde_json::from_slice::<Failure>(line)
                    && failure.version == READINESS_VERSION
                    && !failure.ok
                    && failure.challenge.is_none()
                    && matches!(
                        failure.error.code.as_str(),
                        "unavailable" | "conflict" | "permission_denied" | "invalid_argument"
                    )
                    && failure.error.retryable == (failure.error.code == "unavailable")
                {
                    return Err(format!("readiness refused: {}", failure.error.code));
                }
                return Err(error.to_string());
            }
        };
        if reply.version != READINESS_VERSION
            || !reply.ok
            || reply.challenge != challenge
            || reply.target != target
            || !hex64(&reply.daemon_instance)
            || !hex64(&reply.session_epoch)
            || !hex64(&reply.session_binding)
            || !matches!(reply.lifecycle.as_str(), "running" | "paused")
            || expect_instance.is_some_and(|i| i != reply.daemon_instance)
        {
            return Err("readiness reply failed challenge/instance binding".into());
        }
        Ok(Self {
            daemon_instance: reply.daemon_instance,
            session_epoch: reply.session_epoch,
            session_binding: reply.session_binding,
            target: reply.target,
            lifecycle: reply.lifecycle,
            gateway_origin: reply.gateway_origin,
        })
    }

    /// The actually adopted tuple must equal the host's independently derived pin.
    pub fn require_origin(&self, expected: &GatewayOriginPin) -> Result<()> {
        if &self.gateway_origin != expected || expected.coglet != self.target {
            return Err("adopted gateway origin differs from the expected tuple".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn empty_handler(root: &Path) -> DeviceHandler {
        let config = DeviceConfig {
            hub: iroh::SecretKey::from_bytes(&[71; 32]).public(),
            device: iroh::SecretKey::from_bytes(&[72; 32]).public(),
            wal_root: root.join("wal"),
            quarantine: root.join("quarantine"),
            catalog: json!([]),
            grants: json!({}),
            kill_switch: None,
            targets: BTreeMap::new(),
            adapter: None,
            profile: None,
        };
        let authority = Authority::open(root.join("authority.sqlite")).unwrap();
        DeviceHandler::new(
            config,
            authority,
            root.join("no-validator"),
            Arc::new(|| Some(100)),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn readiness_sample_distinguishes_map_contention_absence_and_poison() {
        let dir = tempfile::tempdir().unwrap();
        let handler = empty_handler(dir.path());
        let held = handler.inner.services.lock().unwrap();
        let started = Instant::now();
        assert_eq!(
            handler.gateway_readiness("private-target"),
            Err(SampleFailure::MapBusy)
        );
        assert!(
            started.elapsed() >= LOCK_WAIT,
            "a transient registry collision must receive the bounded acquisition window"
        );
        assert!(started.elapsed() < LOCK_WAIT + Duration::from_secs(2));
        drop(held);
        assert_eq!(
            handler.gateway_readiness("private-target"),
            Err(SampleFailure::TargetAbsent)
        );
        let other = handler.clone();
        assert!(
            std::thread::spawn(move || {
                let _held = other.inner.services.lock().unwrap();
                panic!("intentional synthetic mutex poisoning");
            })
            .join()
            .is_err()
        );
        assert_eq!(
            handler.gateway_readiness("private-target"),
            Err(SampleFailure::MapPoisoned)
        );
        let request = serde_json::to_vec(&json!({"version":2,"method":METHOD,
            "target":"private-target","challenge":C,"expect_instance":null}))
        .unwrap();
        assert_eq!(
            handler.readiness_reply("private-target", &request),
            failure("unavailable")
        );
    }

    #[tokio::test]
    async fn clock_query_samples_open_service_without_wal_writes_and_fences_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let handler = empty_handler(dir.path());
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let target = setup["manifest"]["id"].as_str().unwrap();
        let path = dir.path().join("clock-wal");
        let mut runtime = crate::RuntimeService::open(&path, &setup, 128).unwrap();
        runtime.supervised_now().unwrap();
        handler
            .inner
            .services
            .lock()
            .unwrap()
            .insert(target.into(), Arc::new(std::sync::Mutex::new(runtime)));
        let before = std::fs::read(&path).unwrap();
        let query = |instance: Option<&str>| {
            serde_json::to_vec(&json!({"version":2,"method":CLOCK_METHOD,
            "target":target,"challenge":C,"expect_instance":instance}))
            .unwrap()
        };
        // Exercise the actual framed server path, not only reply construction.
        let socket = dir.path().join("clock.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let metadata = std::fs::symlink_metadata(&socket).unwrap();
        let endpoint = ReadinessEndpoint {
            _ownership: ownership_lock(&socket, unsafe { libc::geteuid() }).unwrap(),
            listener,
            path: socket.clone(),
            inode: metadata.ino(),
            device: metadata.dev(),
            handler: handler.clone(),
            uid: unsafe { libc::geteuid() },
            target: target.into(),
        };
        let frame = query(None);
        let client = std::thread::spawn(move || {
            let mut stream = UnixStream::connect(socket).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream.write_all(&[frame, b"\n".to_vec()].concat()).unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        });
        let (stream, _) = endpoint.listener.accept().unwrap();
        serve_one(&endpoint, stream, Instant::now());
        let first = client.join().unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["runtime_id"], target);
        assert_eq!(first["challenge"], C);
        assert!(first["logical_us"].is_u64());
        assert!(first["continuous_us"].is_u64());
        assert!(
            first.get("gateway_origin").is_none(),
            "clock is not provider readiness"
        );
        let second = handler.readiness_reply(target, &query(first["daemon_instance"].as_str()));
        assert_eq!(second["instance"], first["instance"]);
        assert!(second["logical_us"].as_u64() >= first["logical_us"].as_u64());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "sampling never writes WAL"
        );
        assert_eq!(
            handler.readiness_reply("different-target", &query(None)),
            failure("permission_denied")
        );
        assert_eq!(
            handler.readiness_reply(target, &query(Some(&"b".repeat(64)))),
            failure("conflict")
        );
        // Reopen retained state: anchor is stable but live instance MUST change.
        handler.inner.services.lock().unwrap().remove(target);
        let recovered = crate::RuntimeService::open(&path, &setup, 128).unwrap();
        handler
            .inner
            .services
            .lock()
            .unwrap()
            .insert(target.into(), Arc::new(std::sync::Mutex::new(recovered)));
        let after = handler.readiness_reply(target, &query(None));
        assert_eq!(after["ok"], true);
        assert_eq!(after["anchor"], first["anchor"]);
        assert_ne!(after["instance"], first["instance"]);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn readiness_lock_wait_observes_real_contention_then_reads_current_value() {
        use std::sync::{Mutex, mpsc};
        let lock = Arc::new(Mutex::new(7));
        let mut held = lock.lock().unwrap();
        let (observed_tx, observed_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let other = lock.clone();
        let worker = std::thread::spawn(move || {
            let mut first = true;
            let result = wait_for_lock(
                || {
                    let result = other.try_lock();
                    if first && matches!(&result, Err(std::sync::TryLockError::WouldBlock)) {
                        first = false;
                        observed_tx.send(()).unwrap();
                    }
                    result
                },
                Instant::now() + Duration::from_secs(2),
                SampleFailure::MapBusy,
                SampleFailure::MapPoisoned,
            )
            .map(|value| *value);
            done_tx.send(result).unwrap();
        });
        // Actual failed try_lock, not a sleep or a "thread started" signal.
        observed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        *held = 9;
        drop(held);
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)).unwrap(), Ok(9));
        worker.join().unwrap();
    }

    #[test]
    fn readiness_lock_wait_does_not_renew_exhausted_budget_or_hide_poison() {
        use std::sync::Mutex;
        let lock = Mutex::new(7);
        let mut attempted = false;
        let expired = Instant::now() - Duration::from_millis(1);
        let result = wait_for_lock(
            || {
                attempted = true;
                lock.try_lock()
            },
            expired,
            SampleFailure::ServiceBusy,
            SampleFailure::ServicePoisoned,
        );
        assert!(matches!(result, Err(SampleFailure::ServiceBusy)));
        assert!(
            !attempted,
            "the second lock cannot renew an exhausted budget"
        );
        let poisoned = Arc::new(Mutex::new(0));
        let other = poisoned.clone();
        assert!(
            std::thread::spawn(move || {
                let _held = other.lock().unwrap();
                panic!("intentional synthetic mutex poisoning");
            })
            .join()
            .is_err()
        );
        assert!(matches!(
            wait_for_lock(
                || poisoned.try_lock(),
                Instant::now() + LOCK_WAIT,
                SampleFailure::ServiceBusy,
                SampleFailure::ServicePoisoned,
            ),
            Err(SampleFailure::ServicePoisoned)
        ));
    }

    #[test]
    fn readiness_diagnostic_reasons_do_not_expand_wire_disclosure() {
        use SampleFailure::*;
        let reasons = [
            MapBusy,
            MapPoisoned,
            TargetAbsent,
            ServiceBusy,
            ServicePoisoned,
            OriginAbsent,
            PolicyUnavailable,
            OriginConflict,
            IdentityAbsent,
            LifecycleUnavailable,
            ServingPoisoned,
            ServingAbsent,
            BindingUnavailable,
            OriginEncoding,
        ];
        let mut bits = 0usize;
        for reason in reasons {
            let bit = 1usize << (reason as usize);
            assert_eq!(bits & bit, 0, "each diagnostic has a unique bounded bit");
            bits |= bit;
            let expected = if reason == OriginConflict {
                "conflict"
            } else {
                "unavailable"
            };
            assert_eq!(failure(reason.wire_code()), failure(expected));
        }
    }

    #[test]
    fn reply_binding_rejects_wrong_challenge_target_instance_and_unknown_members() {
        let pin = json!({"trace_id":"11".repeat(16),"coglet":"t","code_hash":"a".repeat(64),
            "manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(40)});
        let good = json!({"version":2,"ok":true,"challenge":C,"daemon_instance":"d".repeat(64),
            "session_epoch":"e".repeat(64),"session_binding":"f".repeat(64),"target":"t","lifecycle":"running","gateway_origin":pin});
        let parse = |v: &Value, c: &str, t: &str, i: Option<&str>| {
            GatewayReadiness::parse(&serde_json::to_vec(v).unwrap(), t, c, i)
        };
        let ok = parse(&good, C, "t", None).unwrap();
        assert_eq!(ok.gateway_origin.coglet, "t");
        assert!(parse(&good, &"b".repeat(64), "t", None).is_err());
        assert!(parse(&good, C, "u", None).is_err());
        assert!(parse(&good, C, "t", Some(&"f".repeat(64))).is_err());
        let mut extra = good.clone();
        extra["extra"] = json!(1);
        assert!(parse(&extra, C, "t", None).is_err());
        let mut stopped = good.clone();
        stopped["lifecycle"] = json!("stopped");
        assert!(parse(&stopped, C, "t", None).is_err());
        assert!(parse(&failure("unavailable"), C, "t", None).is_err());
        let mut other = ok.clone();
        other.gateway_origin.code_hash = "0".repeat(64);
        assert!(other.require_origin(&ok.gateway_origin).is_err());
        assert!(ok.require_origin(&ok.gateway_origin).is_ok());
    }
}
