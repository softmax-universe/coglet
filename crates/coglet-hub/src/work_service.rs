//! Installed, supervised WorkRouter surface adapter (ADR-0051 amendment).
//!
//! Opt-in trusted STARTUP configuration only: no hub wire RPC, no discovery, no
//! guest input. When `work_adapter` is configured the hub binary connects ONCE to
//! one explicitly pinned private Unix socket of a runtime (`cogletd
//! --surface-service-socket`), authenticates the peer, negotiates the surface
//! protocol and then serves exactly one role (origin XOR executor) until the
//! connection fails, the bounded lifetime ends, or the process stops. There is
//! NO reconnect, retry or resurrection: a failure ends this adapter and all
//! future disclosure for the process lifetime; restarting the hub burns a new,
//! strictly higher, persisted grant epoch.
//!
//! Trust and fences:
//! * the socket path must be absolute and free of `.`/`..`, every ancestor must
//!   be a non-symlink directory owned by root or the runtime UID and not
//!   other writable (non-final ancestors may have the socket group writable;
//!   root-owned sticky ancestors such as `/tmp` are also permitted), with a
//!   non-group/other-writable immediate parent, the final node a socket owned by
//!   the runtime UID. After connecting, the kernel `SO_PEERCRED` UID must equal
//!   the configured runtime UID and the path identity must be unchanged.
//! * all I/O is bounded by ABSOLUTE deadlines: one budget per whole frame, not a
//!   timeout that renews per read.
//! * acts use the production durable ledger ([`Store::work_adapter_act`]): exact
//!   envelope retention, original correlation, epoch pins, atomic receipt. A
//!   replayed receipt is lookup metadata, never current execution authority.
//! * every event source sequence is reserved durably BEFORE it is sent.
//!   `action.outcome` has an outcome ledger: after a lost connection the original
//!   action ID/correlation is re-reserved with a FRESH sequence after an unmarked
//!   send or exact action retry. A marked send is NOT durable receiver admission.
//!   `intent.assign`/`intent.report` are at-most-once and can be lost on crash.
//! * assignment/report materialization and EACH nonblocking socket write
//!   recheck exact current Store Authority, Work/adapter pins and original
//!   correlation/payload under the sole IMMEDIATE writer. WouldBlock releases
//!   the writer before readiness waiting; the next syscall reauthorizes.
//!   A send-time refusal permanently shuts down this one-shot connection,
//!   including before its first byte. Previously buffered peer bytes are not
//!   retractable; this is not synchronous private revoke/drain qualification.
//! * private links stay disabled: the Witness is taken from the single active
//!   NON-private pinned link; ledger paths also refuse private links.
//! * the Witness comes from the administrator-pinned `WorkLink`, never the wire.
//!
//! Clocks (all explicit, trusted deployment input; never cross-host discovery):
//! the runtime `hello_reply` carries no clock anchor and the runtime translates
//! only the OUTER `action.deadline`. Three epochs exist and are never conflated:
//! * adapter clock = `adapter_clock_at_start_us` + elapsed. Sent in
//!   hello/capabilities/health, bounds the outer action deadline and grant expiry.
//! * runtime epoch = `runtime_epoch_at_start_us` + elapsed. Handed to the
//!   WorkRouter as `WorkClock::logical_us` because the NESTED `intent.args.deadline`
//!   stays in the runtime's epoch and is never rewritten. The two starting values
//!   are independent and need not be zero or equal.
//! * peering `WorkLink.clock_offset` maps router epochs and is not touched here.
//!
//! The app-owned supervisor may provide a current helper sample paired with
//! native continuous time. This opt-in mapping includes launch delay and sleep;
//! omission retains the historical explicit process-relative configuration.
//!
//! Both clocks run only for `lifetime_s` (bounded by [`MAX_LIFETIME_S`]); after
//! that no sample exists, every operation fails closed and the adapter stops.
//! The operator must re-derive the runtime mapping for each hub start.
//!
//! Caveats: the ordinary intent catalog/grants cover only this role's operations;
//! the combined Face/Fast-loop required grants are NOT provided here and the
//! Softmax app startup guard is unchanged. `authority_current` is `true` as in the
//! installed peering service; Authority and peering are re-checked by the Store.
use crate::{Error, Result, Store, memory_boundary::Witness, work_router::*};
use coglet_proto::{
    authority::{Authority, publication::DurablePublication},
    transport::ReplyPublication,
};
use std::sync::Arc;
mod publication;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_LIFETIME_S: u64 = 86_400;
pub const MAX_FRAME: usize = 1 << 20;
/// Absolute budget for one whole frame (header + body) or one whole send.
pub const FRAME_BUDGET: Duration = Duration::from_secs(3);
/// Absolute budget for the negotiation round trips.
pub const NEGOTIATE_BUDGET: Duration = Duration::from_secs(10);
const MAX_BACKLOG: usize = 256;
const MAX_SKIPPED: usize = 1024;
const PER_TICK: usize = 8;
const INTENT_CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v1.json");
const INTENT_PIN: &str = include_str!("../../../spec/catalogs/intent.catalog.v1.sha256");

/// Trusted startup configuration for ONE adapter (at most one in this version).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub role: WorkRole,
    /// `surface:<64 hex>` identity bound by the runtime service binding.
    pub surface: String,
    /// The one enrolled runtime coglet (Face origin / executor consumer).
    pub coglet: String,
    /// Absolute path of the runtime's private surface socket.
    pub socket: PathBuf,
    /// Exact UID that must own the socket and the peer process.
    pub runtime_uid: u32,
    /// Adapter clock value (microseconds, > 0) at service start.
    pub adapter_clock_at_start_us: u64,
    /// Exclusive adapter-clock expiry of the grant; within the lifetime.
    pub grant_expires_us: u64,
    /// ACTUAL runtime epoch value (microseconds, > 0) at service start: the
    /// epoch of nested `intent.args.deadline`. Independent of the adapter clock.
    pub runtime_epoch_at_start_us: u64,
    /// Optional same-host continuous-time sample paired with the runtime epoch.
    /// Supplied only by the trusted parent over its inherited helper channel.
    /// When present, native sampling accounts for launch delay and suspension.
    #[serde(default)]
    pub runtime_continuous_at_sample_us: Option<u64>,
    /// Bounded service lifetime in seconds (1..=[`MAX_LIFETIME_S`]).
    pub lifetime_s: u64,
}

/// Explicit clock supervision (see module docs).
#[derive(Clone, Copy, Debug)]
pub struct Clocks {
    started: Instant,
    adapter0: u64,
    runtime0: u64,
    lifetime: Duration,
    native: Option<NativeEpoch>,
}

/// Native same-host epoch, not discovery or a cross-host offset. Boot identity
/// and checked continuous time keep launch delay/sleep out of inferred epochs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NativeEpoch {
    boot: [u8; 32],
    continuous: u64,
}
impl NativeEpoch {
    pub(crate) fn new(continuous: u64) -> Result<Self> {
        let (boot, now) =
            coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Unavailable)?;
        let age = now.checked_sub(continuous).ok_or(Error::DeadlineExceeded)?;
        if age >= 3_000_000 {
            return Err(Error::DeadlineExceeded);
        }
        Ok(Self {
            boot: Sha256::digest(boot.as_bytes()).into(),
            continuous,
        })
    }
    fn elapsed_at(&self, boot: &str, now: u64) -> Option<Duration> {
        if <[u8; 32]>::from(Sha256::digest(boot.as_bytes())) != self.boot {
            return None;
        }
        Some(Duration::from_micros(now.checked_sub(self.continuous)?))
    }
    pub(crate) fn elapsed(&self) -> Option<Duration> {
        let (boot, now) = coglet_runtime::supervisor_clock_sample().ok()?;
        self.elapsed_at(&boot, now)
    }
}
impl Clocks {
    pub fn new(s: &Settings) -> Result<Self> {
        let life = s.lifetime_s.checked_mul(1_000_000).ok_or(Error::Invalid)?;
        if s.lifetime_s == 0
            || s.lifetime_s > MAX_LIFETIME_S
            || s.adapter_clock_at_start_us == 0
            || s.runtime_epoch_at_start_us == 0
            || s.grant_expires_us <= s.adapter_clock_at_start_us
            || s.grant_expires_us > s.adapter_clock_at_start_us.saturating_add(life)
            || s.adapter_clock_at_start_us.checked_add(life).is_none()
            || s.runtime_epoch_at_start_us.checked_add(life).is_none()
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            started: Instant::now(),
            adapter0: s.adapter_clock_at_start_us,
            runtime0: s.runtime_epoch_at_start_us,
            lifetime: Duration::from_secs(s.lifetime_s),
            native: s
                .runtime_continuous_at_sample_us
                .map(NativeEpoch::new)
                .transpose()?,
        })
    }
    pub fn adapter_at(&self, elapsed: Duration) -> Option<u64> {
        (elapsed < self.lifetime).then(|| {
            self.adapter0
                .checked_add(u64::try_from(elapsed.as_micros()).ok()?)
        })?
    }
    pub fn runtime_at(&self, elapsed: Duration) -> Option<u64> {
        (elapsed < self.lifetime).then(|| {
            self.runtime0
                .checked_add(u64::try_from(elapsed.as_micros()).ok()?)
        })?
    }
    pub fn now(&self) -> AdapterNow {
        let e = match self.native {
            Some(native) => match native.elapsed() {
                Some(elapsed) => elapsed,
                None => {
                    return AdapterNow {
                        adapter_us: None,
                        work: WorkClock::default(),
                    };
                }
            },
            None => self.started.elapsed(),
        };
        AdapterNow {
            adapter_us: self.adapter_at(e),
            work: WorkClock {
                unix_s: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs()),
                logical_us: self.runtime_at(e),
            },
        }
    }
}

// ------------------------------------------------------------------- socket
/// Path identity checked before and after connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathIdentity {
    dev: u64,
    ino: u64,
}
pub fn check_socket_path(path: &Path, uid: u32) -> Result<PathIdentity> {
    let mut parts = path.components();
    if !path.is_absolute()
        || parts.next() != Some(Component::RootDir)
        || !parts.all(|c| matches!(c, Component::Normal(_)))
        || path.as_os_str().len() >= 104
    {
        return Err(Error::Invalid);
    }
    let fin = std::fs::symlink_metadata(path).map_err(|_| Error::Unavailable)?;
    if !fin.file_type().is_socket() || fin.uid() != uid || fin.mode() & 0o002 != 0 {
        return Err(Error::Unauthenticated);
    }
    let ancestors: Vec<&Path> = path.ancestors().skip(1).collect();
    for (i, dir) in ancestors.iter().enumerate() {
        let m = std::fs::symlink_metadata(dir).map_err(|_| Error::Unavailable)?;
        if !m.is_dir() || (m.uid() != 0 && m.uid() != uid) {
            return Err(Error::Unauthenticated);
        }
        // Immediate parent: nobody but the owner may write. Farther ancestors:
        // never other-writable; group-writable only when that group is the
        // runtime user's own group (already inside the runtime's trust domain);
        // a root-owned sticky directory such as /tmp is the one other exception.
        let sticky_root = m.mode() & 0o1000 != 0 && m.uid() == 0;
        let ok = if i == 0 {
            m.mode() & 0o022 == 0
        } else {
            sticky_root
                || (m.mode() & 0o002 == 0 && (m.mode() & 0o020 == 0 || m.gid() == fin.gid()))
        };
        if !ok {
            return Err(Error::Unauthenticated);
        }
    }
    let m = fin;
    Ok(PathIdentity {
        dev: m.dev(),
        ino: m.ino(),
    })
}
fn connect_nonblocking(path: &Path) -> Result<UnixStream> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: plain libc calls on locally owned storage; the fd is owned at once.
    unsafe {
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        if bytes.contains(&0) || bytes.len() >= addr.sun_path.len() {
            return Err(Error::Invalid);
        }
        addr.sun_family = libc::AF_UNIX as _;
        #[cfg(target_os = "macos")]
        {
            addr.sun_len = std::mem::size_of::<libc::sockaddr_un>() as u8;
        }
        for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *s as _;
        }
        #[cfg(target_os = "linux")]
        let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::SOCK_STREAM;
        let fd = libc::socket(libc::AF_UNIX, flags, 0);
        if fd < 0 {
            return Err(Error::Unavailable);
        }
        let owned = OwnedFd::from_raw_fd(fd);
        #[cfg(not(target_os = "linux"))]
        {
            // Darwin has no SOCK_CLOEXEC/SOCK_NONBLOCK creation flags. Own the
            // descriptor immediately and set both properties before connect.
            let fdflags = libc::fcntl(fd, libc::F_GETFD);
            let status = libc::fcntl(fd, libc::F_GETFL);
            if fdflags < 0
                || status < 0
                || libc::fcntl(fd, libc::F_SETFD, fdflags | libc::FD_CLOEXEC) < 0
                || libc::fcntl(fd, libc::F_SETFL, status | libc::O_NONBLOCK) < 0
            {
                return Err(Error::Unavailable);
            }
        }
        // A full backlog yields EAGAIN immediately: fail, never block.
        if libc::connect(
            owned.as_raw_fd(),
            (&addr as *const libc::sockaddr_un).cast(),
            std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
        ) != 0
        {
            return Err(Error::Unavailable);
        }
        Ok(UnixStream::from(owned))
    }
}
pub fn peer_uid(s: &UnixStream) -> Result<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: kernel writes at most `len` bytes into aligned credential storage.
        let st = unsafe {
            libc::getsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                cred.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if st != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
            return Err(Error::Unauthenticated);
        }
        // SAFETY: complete credential object returned by the successful call.
        Ok(unsafe { cred.assume_init() }.uid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid fd and writable storage.
        if unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(Error::Unauthenticated);
        }
        Ok(uid)
    }
}
/// Connect once to the pinned private socket and authenticate the peer.
pub fn connect_authenticated(path: &Path, uid: u32) -> Result<UnixStream> {
    let before = check_socket_path(path, uid)?;
    let stream = connect_nonblocking(path)?;
    if peer_uid(&stream)? != uid || check_socket_path(path, uid)? != before {
        return Err(Error::Unauthenticated);
    }
    Ok(stream)
}

// --------------------------------------------------------------------- link
#[cfg(test)]
type AfterWrite = dyn FnMut(usize, &std::io::Result<usize>) + Send;

/// Length-prefixed canonical-CBOR `surface-message` frames with ABSOLUTE
/// deadlines: a slow-drip peer cannot extend a frame by sending more bytes.
pub struct Link {
    stream: UnixStream,
    frame_budget: Duration,
    // Field order matters: the actual fd closes BEFORE obligations retire,
    // including if shutdown fails. No per-event AF_UNIX receiver ACK exists.
    publications: Vec<Arc<DurablePublication>>,
    publication_bytes: usize,
    // Observation only, outside the Authority writer. No synthetic write result
    // or authorization substitute; production builds have no hook.
    #[cfg(test)]
    before_report_write: Option<Box<dyn FnMut(usize) + Send>>,
    #[cfg(test)]
    after_write: Option<Box<AfterWrite>>,
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        // UnixStream field destruction then closes before publications drop.
    }
}
fn wait_fd(fd: i32, events: i16, until: Instant) -> Result<bool> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut p = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let n = unsafe { libc::poll(&mut p, 1, ms) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(Error::Unavailable);
        }
        if n > 0 {
            return Ok(true);
        }
    }
}
impl Link {
    pub fn new(stream: UnixStream) -> Result<Self> {
        stream
            .set_nonblocking(true)
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            stream,
            frame_budget: FRAME_BUDGET,
            publications: Vec::new(),
            publication_bytes: 0,
            #[cfg(test)]
            before_report_write: None,
            #[cfg(test)]
            after_write: None,
        })
    }
    pub fn with_frame_budget(mut self, d: Duration) -> Self {
        self.frame_budget = d;
        self
    }
    fn reserve_report(&mut self, bytes: usize) -> Result<()> {
        if bytes > MAX_FRAME
            || self.publications.len() >= 128
            || self
                .publication_bytes
                .checked_add(bytes)
                .is_none_or(|n| n > 4 * MAX_FRAME)
        {
            return Err(Error::Full);
        }
        self.publications.try_reserve(1).map_err(|_| Error::Full)
    }
    fn retain_report(&mut self, publication: Arc<DurablePublication>, bytes: usize) {
        // Capacity was reserved BEFORE registration. Until inserted, the pending
        // object cannot claim transport attachment/retirement if unwinding occurs.
        self.publications.push(publication);
        self.publication_bytes += bytes;
        self.publications.last().unwrap().transport_attached();
    }
    fn check_publications(&self) -> Result<()> {
        for publication in &self.publications {
            publication
                .with_poll(&mut || Ok(()))
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }
    pub fn send(&mut self, message: &Value) -> Result<()> {
        self.send_guarded(message, |poll| Ok(poll()))
    }

    /// One fresh writer-bound authorization per actual nonblocking syscall,
    /// including after WouldBlock/readiness and Interrupted. The gate must run
    /// `poll` exactly once while holding its authority writer, never wait.
    /// Any abandonment shuts down this framed connection: a partial prefix
    /// cannot become a new frame or survive a later authorization attempt.
    pub fn send_guarded(
        &mut self,
        message: &Value,
        mut gate: impl FnMut(
            &mut dyn FnMut() -> std::io::Result<usize>,
        ) -> Result<std::io::Result<usize>>,
    ) -> Result<()> {
        let result = self
            .check_publications()
            .and_then(|_| self.send_guarded_inner(message, &mut gate));
        if result.is_err() {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        result
    }

    fn send_guarded_inner(
        &mut self,
        message: &Value,
        mut gate: impl FnMut(
            &mut dyn FnMut() -> std::io::Result<usize>,
        ) -> Result<std::io::Result<usize>>,
    ) -> Result<()> {
        use std::io::Write;
        let raw = coglet_proto::wire::encode(message).map_err(|_| Error::Invalid)?;
        let cbor = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
        coglet_types_current::validate("surface-message", &cbor).map_err(|_| Error::Invalid)?;
        if raw.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let mut buf = (raw.len() as u32).to_be_bytes().to_vec();
        buf.extend_from_slice(&raw);
        let until = Instant::now() + self.frame_budget;
        let mut off = 0;
        while off < buf.len() {
            if Instant::now() >= until {
                return Err(Error::DeadlineExceeded);
            }
            #[cfg(test)]
            if !self.publications.is_empty()
                && let Some(observe) = &mut self.before_report_write
            {
                observe(off);
            }
            let written = gate(&mut || {
                // SQL/authority queueing consumes the SAME frame budget.
                if Instant::now() >= until {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                (&self.stream).write(&buf[off..])
            })?;
            #[cfg(test)]
            if let Some(observe) = &mut self.after_write {
                observe(off, &written);
            }
            match written {
                Ok(0) => return Err(Error::Unavailable),
                Ok(n) => off += n,
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(Error::DeadlineExceeded);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if !wait_fd(self.stream.as_raw_fd(), libc::POLLOUT, until)? {
                        return Err(Error::DeadlineExceeded);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(Error::Unavailable),
            }
        }
        Ok(())
    }
    fn fill(&mut self, buf: &mut [u8], until: Instant) -> Result<()> {
        use std::io::Read;
        let mut off = 0;
        while off < buf.len() {
            if Instant::now() >= until {
                return Err(Error::DeadlineExceeded);
            }
            match (&self.stream).read(&mut buf[off..]) {
                Ok(0) => return Err(Error::Unavailable),
                Ok(n) => off += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if !wait_fd(self.stream.as_raw_fd(), libc::POLLIN, until)? {
                        return Err(Error::DeadlineExceeded);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(Error::Unavailable),
            }
        }
        Ok(())
    }
    /// `Ok(None)` when nothing began within `idle`. Once a frame begins, the
    /// WHOLE frame must complete within one absolute budget.
    pub fn recv(&mut self, idle: Duration) -> Result<Option<Value>> {
        if !wait_fd(self.stream.as_raw_fd(), libc::POLLIN, Instant::now() + idle)? {
            return Ok(None);
        }
        let until = Instant::now() + self.frame_budget;
        let mut head = [0u8; 4];
        self.fill(&mut head, until)?;
        let n = u32::from_be_bytes(head) as usize;
        if n == 0 || n > MAX_FRAME {
            return Err(Error::Full);
        }
        let mut raw = vec![0; n];
        self.fill(&mut raw, until)?;
        let cbor = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
        coglet_types_current::validate("surface-message", &cbor).map_err(|_| Error::Invalid)?;
        coglet_proto::wire::decode(&raw)
            .map(Some)
            .map_err(|_| Error::Invalid)
    }
}

// ------------------------------------------------------------------ adapter
pub struct Adapter {
    cfg: Settings,
    store: Store,
    publication_authority: Authority,
    incarnation: String,
    witness: Witness,
    link: Link,
    clocks: Clocks,
    epoch: u64,
    nonce: u64,
    skip: BTreeSet<String>,
    backlog: VecDeque<Value>,
    acts: i64,
    last_health: Instant,
}

fn role_ops(role: WorkRole) -> (&'static [&'static str], &'static [&'static str]) {
    match role {
        WorkRole::Executor => (&["intent.assign"], &["intent.complete"]),
        WorkRole::Origin => (&["intent.report"], &["intent.request", "intent.cancel"]),
    }
}
fn catalog() -> Result<Value> {
    if hex::encode(Sha256::digest(INTENT_CATALOG)) != INTENT_PIN.trim() {
        return Err(Error::Unavailable);
    }
    Ok(serde_json::from_slice(INTENT_CATALOG)?)
}

impl Adapter {
    /// Validate, burn a persisted grant epoch, connect once, authenticate the
    /// peer and negotiate. Any failure refuses startup (nothing is retried).
    pub fn open(root: &Path, cfg: Settings) -> Result<Self> {
        let clocks = Clocks::new(&cfg)?;
        if !cfg.surface.starts_with("surface:") || cfg.coglet.is_empty() {
            return Err(Error::Invalid);
        }
        let mut store = Store::open(root.join("kernel.db"))?;
        let witness = store.work_router_pinned_witness(cfg.role, &cfg.coglet)?;
        let epoch = match store.work_adapter_surface_state(&cfg.surface)? {
            Some((e, _)) => e.checked_add(1).ok_or(Error::Full)?,
            None => 1,
        };
        // Durable BEFORE any connection: a failed attempt still consumes it.
        store.work_adapter_pin_epoch(&AdapterEpoch {
            surface: cfg.surface.clone(),
            role: cfg.role,
            coglet: cfg.coglet.clone(),
            grant_epoch: epoch,
            expires_us: cfg.grant_expires_us,
            witness: WitnessPin::of(&witness),
        })?;
        let publication_authority = Authority::open(root.join("kernel.db"))?;
        let incarnation = hex::encode(iroh::SecretKey::generate().to_bytes());
        let link = Link::new(connect_authenticated(&cfg.socket, cfg.runtime_uid)?)?;
        let mut a = Self {
            cfg,
            store,
            publication_authority,
            incarnation,
            witness,
            link,
            clocks,
            epoch,
            nonce: 0,
            skip: BTreeSet::new(),
            backlog: VecDeque::new(),
            acts: 0,
            last_health: Instant::now(),
        };
        a.negotiate()?;
        Ok(a)
    }
    fn corr(&mut self) -> String {
        self.nonce += 1;
        hex::encode(
            &Sha256::digest(format!(
                "work-service/{}/{}/{}/{}",
                self.cfg.surface, self.cfg.coglet, self.epoch, self.nonce
            ))[..16],
        )
    }
    fn adapter_us(&self) -> Result<u64> {
        self.clocks.now().adapter_us.ok_or(Error::DeadlineExceeded)
    }
    fn recv_before(&mut self, until: Instant) -> Result<Value> {
        let left = until.saturating_duration_since(Instant::now());
        self.link.recv(left)?.ok_or(Error::DeadlineExceeded)
    }
    fn negotiate(&mut self) -> Result<()> {
        let until = Instant::now() + NEGOTIATE_BUDGET;
        let c = self.corr();
        let clock = self.adapter_us()?;
        self.link
            .send(&json!({"type":"hello","body":{"surface":self.cfg.surface,
            "offer":{"versions":["0.2","0.1"]},"clock":clock,"correlation_id":c}}))?;
        let m = self.recv_before(until)?;
        if m["type"] != "hello_reply"
            || !matches!(
                m["body"]["selection"]["version"].as_str(),
                Some("0.1" | "0.2")
            )
            || m["body"]["correlation_id"] != json!(c)
        {
            return Err(Error::UnsupportedVersion);
        }
        let cat = catalog()?;
        let mut entries = vec![];
        for (name, resources) in cat["entries"].as_object().ok_or(Error::Invalid)? {
            let mut e = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
            for (op, spec) in cat["operations"].as_object().ok_or(Error::Invalid)? {
                if spec["entry"] != *name {
                    continue;
                }
                let dir = if spec["direction"] == "event" {
                    "events"
                } else {
                    "actions"
                };
                e[dir].as_array_mut().ok_or(Error::Invalid)?.push(json!(op));
                e["schemas"][op] = spec["input"].clone();
            }
            entries.push(e);
        }
        let (c, clock) = (self.corr(), self.adapter_us()?);
        self.link.send(&json!({"type":"capabilities","body":{"revision":1,"clock":clock,"entries":entries,"correlation_id":c}}))?;
        let (events, actions) = role_ops(self.cfg.role);
        let granted: Vec<&str> = events.iter().chain(actions).copied().collect();
        let c = self.corr();
        self.link.send(&json!({"type":"grants","body":{"epoch":self.epoch,"entries":[{"coglet":self.cfg.coglet,
            "operations":granted,"resources":[],"expires":self.cfg.grant_expires_us}],"correlation_id":c}}))?;
        // Barrier: a refused negotiation closes the socket before this returns.
        let (c, clock) = (self.corr(), self.adapter_us()?);
        self.link.send(&json!({"type":"health","body":{"state":"ready","clock":clock,"pending":0,"correlation_id":c}}))?;
        loop {
            let m = self.recv_before(until)?;
            match m["type"].as_str() {
                Some("health") if m["body"]["correlation_id"] == json!(c) => {
                    self.last_health = Instant::now();
                    return Ok(());
                }
                Some("health") => {}
                Some("act") if self.backlog.len() < MAX_BACKLOG => self.backlog.push_back(m),
                _ => return Err(Error::Unauthenticated),
            }
        }
    }

    fn heartbeat(&mut self) -> Result<()> {
        if self.last_health.elapsed() >= Duration::from_millis(500) {
            let (corr, clock) = (self.corr(), self.adapter_us()?);
            self.link
                .send(&json!({"type":"health","body":{"state":"ready",
                "clock":clock,"pending":0,"correlation_id":corr}}))?;
            self.last_health = Instant::now();
        }
        Ok(())
    }
    fn event(&mut self, kind: &str, seq: u64, payload: Value, corr: &str) -> Result<()> {
        self.heartbeat()?;
        let logical_time = self.adapter_us()?;
        self.link.send(
            &json!({"type":"event","body":{"source":self.cfg.surface,"kind":kind,
            "seq":seq,"logical_time":logical_time,"payload":payload,"correlation_id":corr}}),
        )
    }
    fn handle_act(&mut self, body: &Value) -> Result<()> {
        self.acts += 1;
        if self.acts > crate::work_router::MAX_ACTIONS {
            return Err(Error::Full);
        }
        let now = self.clocks.now();
        // Storage/clock/authority failures are fatal and record nothing; only
        // semantic refusals become retained terminal rejections inside the ledger.
        let result = self
            .store
            .work_adapter_act(&self.cfg.surface, &self.witness, body, &now)?;
        self.link
            .send(&json!({"type":"accept","body":result.receipt}))?;
        if result.accepted && result.replayed {
            // A successful write is NOT durable receiver acknowledgement. An
            // exact original-envelope retry must recover the original outcome,
            // even when a previous sender marked it sent. This is metadata only:
            // no work re-admission, execution, or report/result disclosure.
            let id = body["action"]["id"].as_str().ok_or(Error::Invalid)?;
            let corr = body["action"]["correlation_id"]
                .as_str()
                .ok_or(Error::Invalid)?;
            let pending = self
                .store
                .work_adapter_outcome_reserve(&self.cfg.surface, id)?;
            let seq = match pending {
                Some(seq) => seq,
                None => self.store.work_adapter_reserve_seq(&self.cfg.surface, 1)?,
            };
            self.event(
                "action.outcome",
                seq,
                json!({"id":id,"correlation_id":corr,"status":"succeeded","result":{}}),
                corr,
            )?;
            // This records sender completion, NOT receiver acknowledgement.
            if pending.is_some() {
                self.store
                    .work_adapter_outcome_delivered(&self.cfg.surface, id)?;
            }
        }
        Ok(())
    }
    /// Deliver every accepted action's `action.outcome` not yet durably
    /// delivered (new acts and recovery of earlier original IDs alike).
    fn deliver_outcomes(&mut self) -> Result<()> {
        for (id, corr) in self
            .store
            .work_adapter_outcomes_pending(&self.cfg.surface)?
        {
            let Some(seq) = self
                .store
                .work_adapter_outcome_reserve(&self.cfg.surface, &id)?
            else {
                continue;
            };
            self.event(
                "action.outcome",
                seq,
                json!({"id":id,"correlation_id":corr,"status":"succeeded","result":{}}),
                &corr,
            )?;
            self.store
                .work_adapter_outcome_delivered(&self.cfg.surface, &id)?;
        }
        Ok(())
    }
    fn deliver_one(&mut self) -> Result<bool> {
        let (surface, coglet, role) = (
            self.cfg.surface.clone(),
            self.cfg.coglet.clone(),
            self.cfg.role,
        );
        let Some(request) = self
            .store
            .work_adapter_next_delivery(role, &surface, &coglet, &self.skip)?
        else {
            return Ok(false);
        };
        // Reserve BEFORE the state transition so a sequence is never reused.
        // This does NOT give atomic delivery: a crash after the transition can
        // lose assign/report. An event acknowledgement journal remains needed.
        let seq = self.store.work_adapter_reserve_seq(&surface, 1)?;
        let pin = AdapterEpoch {
            surface: surface.clone(),
            role,
            coglet,
            grant_epoch: self.epoch,
            expires_us: self.cfg.grant_expires_us,
            witness: WitnessPin::of(&self.witness),
        };
        let sent = match role {
            WorkRole::Executor => self
                .store
                .work_adapter_assign_for_sampled(&pin, &self.witness, &request, true, || {
                    self.clocks.now()
                })
                .map(|p| ("intent.assign", p, request.clone())),
            WorkRole::Origin => self
                .store
                .work_adapter_disclose_report_for_sampled(
                    &pin,
                    &self.witness,
                    &request,
                    true,
                    || self.clocks.now(),
                )
                .map(|(corr, report)| ("intent.report", report, corr)),
        };
        match sent {
            Ok((kind, payload, corr)) => {
                self.heartbeat()?;
                let logical_time = self.adapter_us()?;
                let frame = json!({"type":"event","body":{"source":self.cfg.surface,"kind":kind,
                    "seq":seq,"logical_time":logical_time,"payload":payload,"correlation_id":corr}});
                if role == WorkRole::Origin {
                    let bytes = coglet_proto::wire::encode(&frame)
                        .map_err(|_| Error::Invalid)?
                        .len();
                    self.link.reserve_report(bytes)?;
                    let publication = publication::register_report(
                        &self.publication_authority,
                        &self.incarnation,
                        pin.clone(),
                        request.clone(),
                        corr.clone(),
                        payload.clone(),
                        self.clocks,
                    )?;
                    self.link.retain_report(publication.clone(), bytes);
                    self.link.send_guarded(&frame, |poll| {
                        let mut result = None;
                        publication
                            .with_poll(&mut || {
                                result = Some(poll());
                                Ok(())
                            })
                            .map_err(|_| Error::Unavailable)?;
                        result.ok_or(Error::Unavailable)
                    })?;
                } else {
                    let bytes = coglet_proto::wire::encode(&frame)
                        .map_err(|_| Error::Invalid)?
                        .len();
                    self.link.reserve_report(bytes)?;
                    let assignment = publication::register_assignment(
                        &self.publication_authority,
                        &self.incarnation,
                        pin,
                        request.clone(),
                        corr,
                        payload,
                        self.clocks,
                    )?;
                    self.link
                        .retain_report(assignment.publication.clone(), bytes);
                    self.link.send_guarded(&frame, |poll| {
                        let mut result = None;
                        assignment
                            .publication
                            .with_poll(&mut || {
                                result = Some(poll());
                                Ok(())
                            })
                            .map_err(|_| Error::Unavailable)?;
                        result.ok_or(Error::Unavailable)
                    })?;
                    // Not a receiver ACK or retirement. Only relax work-state
                    // checks for connection custody AFTER the complete frame and
                    // final Authority commit. No resend API uses this mode.
                    assignment.transmitted();
                }
            }
            // Materialization-only refusals are request-local. Once entering
            // the write path, any failure (even pre-first-byte) deliberately
            // retires the one-shot connection; it never resumes a potentially
            // partial envelope or treats the assigned/reported custody as unsent.
            Err(
                Error::Denied | Error::DeadlineExceeded | Error::Unavailable | Error::Conflict(_),
            ) => {
                if self.skip.len() >= MAX_SKIPPED {
                    return Err(Error::Full);
                }
                self.skip.insert(request);
            }
            Err(e) => return Err(e),
        }
        Ok(true)
    }
    /// Serve until `stop`, lifetime/grant expiry, or ANY failure. Consuming
    /// `self` guarantees no reuse: dropping it closes the connection.
    pub fn run(mut self, stop: &AtomicBool) -> Result<()> {
        loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            if self.adapter_us()? >= self.cfg.grant_expires_us {
                return Err(Error::DeadlineExceeded);
            }
            self.link.check_publications()?;
            self.heartbeat()?;
            let next = match self.backlog.pop_front() {
                Some(m) => Some(m),
                None => self.link.recv(Duration::from_millis(100))?,
            };
            match next {
                Some(m) if m["type"] == "act" => self.handle_act(&m["body"])?,
                Some(m) if m["type"] == "health" => {}
                Some(_) => return Err(Error::Invalid),
                None => {}
            }
            self.deliver_outcomes()?;
            for _ in 0..PER_TICK {
                if !self.deliver_one()? {
                    break;
                }
            }
        }
    }
}

/// Handle owned by the installed binary. Dropping it requests a stop.
pub struct Running {
    stop: std::sync::Arc<AtomicBool>,
    task: Option<tokio::task::JoinHandle<Result<()>>>,
}
impl Running {
    /// Connect and negotiate BEFORE returning (so readiness can follow), then
    /// supervise the loop on a blocking task. Errors refuse startup.
    pub async fn start(root: PathBuf, cfg: Settings) -> Result<Self> {
        let adapter = tokio::task::spawn_blocking(move || Adapter::open(&root, cfg))
            .await
            .map_err(|_| Error::Unavailable)??;
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let task = tokio::task::spawn_blocking(move || {
            let result = adapter.run(&flag);
            if let Err(e) = &result {
                eprintln!("coglet-hub: work adapter stopped, not restarted: {e}");
            }
            result
        });
        Ok(Self {
            stop,
            task: Some(task),
        })
    }
    pub fn finished(&self) -> bool {
        self.task.as_ref().is_none_or(|t| t.is_finished())
    }
    pub async fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.task.take() {
            let _ = t.await;
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod tests;
