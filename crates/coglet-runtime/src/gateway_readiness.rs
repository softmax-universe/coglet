//! Trusted-local LIVE gateway-origin readiness seam (`coglet-gateway-readiness/1`).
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
//! What it does NOT prove (explicit limits): the epoch is not cryptographically
//! bound to the hub host's own transport connection (that needs a channel
//! binding accessor on `coglet_proto::Session`, a separate reviewed change);
//! nothing authenticates a same-UID local process beyond kernel peer
//! credentials plus the owner-only directory; and a reply is a point-in-time
//! sample. A host MUST re-check after every reconnect and must not treat an
//! older reply as live. Never a mutating probe: no successor patch or
//! challenge-bearing write exists here.
use super::*;
use crate::GatewayOriginPin;
use std::{
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};

pub const READINESS_VERSION: u64 = 1;
const METHOD: &str = "gateway_origin_ready";
/// Request and reply frames are far below this; anything larger is refused.
const MAX_REQUEST: usize = 1024;
const MAX_REPLY: usize = 8192;
const MAX_CONNECTIONS: usize = 4;
const REQUEST_DEADLINE: Duration = Duration::from_secs(2);
const WRITE_DEADLINE: Duration = Duration::from_secs(2);
/// Bounded wait for the service mutex: a long guest call must not wedge a
/// worker; contention is `unavailable`, never a stale answer.
const LOCK_WAIT: Duration = Duration::from_millis(500);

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
pub struct ServingGuard {
    inner: Arc<Inner>,
    epoch: String,
}
impl Drop for ServingGuard {
    fn drop(&mut self) {
        if let Ok(mut serving) = self.inner.serving.lock()
            && serving.as_deref() == Some(self.epoch.as_str())
        {
            *serving = None;
        }
    }
}

/// Bound but not accepting. Dropping unlinks only the inode this startup made.
pub struct ReadinessEndpoint {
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
    pub fn begin_serving(&self) -> Result<ServingGuard> {
        let epoch = producer_ops::random_hex32()?;
        *self
            .inner
            .serving
            .lock()
            .map_err(|_| "unavailable".to_owned())? = Some(epoch.clone());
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
            match UnixStream::connect(&profile.socket) {
                Ok(_) => return Err("readiness socket already has a live listener".into()),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&profile.socket).map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        let listener = UnixListener::bind(&profile.socket).map_err(|e| e.to_string())?;
        let meta = std::fs::symlink_metadata(&profile.socket).map_err(|e| e.to_string())?;
        let endpoint = ReadinessEndpoint {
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
    fn gateway_readiness(&self, target: &str) -> std::result::Result<Value, &'static str> {
        let service = self
            .inner
            .services
            .try_lock()
            .map_err(|_| "unavailable")?
            .get(target)
            .cloned()
            .ok_or("unavailable")?;
        let deadline = Instant::now() + LOCK_WAIT;
        let locked = loop {
            match service.try_lock() {
                Ok(locked) => break locked,
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err("unavailable"),
            }
        };
        // The live service's adopted policy must be present AND equal the
        // configured pin; absent or different policy fails closed.
        let (Some(adopted), Ok(configured)) =
            (locked.gateway_origin(), self.gateway_policy(target))
        else {
            return Err("unavailable");
        };
        if configured.as_ref() != Some(adopted) {
            return Err("conflict");
        }
        if locked.managed_identity().is_none() {
            return Err("unavailable");
        }
        let status = locked.managed_status();
        let lifecycle = match status["state"].as_str() {
            Some(state @ ("running" | "paused")) => state.to_owned(),
            _ => return Err("unavailable"),
        };
        // Serving state is read while the service mutex is still held so an
        // answer cannot straddle a connection change by more than this sample.
        let epoch = self
            .inner
            .serving
            .lock()
            .map_err(|_| "unavailable")?
            .clone()
            .ok_or("unavailable")?;
        Ok(
            json!({"target":target,"lifecycle":lifecycle,"session_epoch":epoch,
            "gateway_origin":serde_json::to_value(adopted).map_err(|_| "unavailable")?}),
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
            || request.method != METHOD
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
        match self.gateway_readiness(bound_target) {
            Ok(mut sample) => {
                sample["version"] = json!(READINESS_VERSION);
                sample["ok"] = json!(true);
                sample["challenge"] = json!(request.challenge);
                sample["daemon_instance"] = json!(self.inner.daemon_instance);
                sample
            }
            Err(code) => failure(code),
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
                if end + 1 != buffer.len() {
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

impl ReadinessEndpoint {
    /// Start the accept worker. A peer whose kernel UID differs from the
    /// configured one is closed before a byte is read; at most four concurrent
    /// workers, further connections are closed unserved.
    pub fn start(self) -> Result<()> {
        let endpoint = Arc::new(self);
        let active = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new()
            .name("cogletd-readiness".into())
            .spawn(move || {
                loop {
                    let stream = match endpoint.listener.accept() {
                        Ok((stream, _)) => stream,
                        Err(error) => {
                            eprintln!("cogletd readiness accept: {error}");
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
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
                    // A failed spawn drops the closure, releasing the slot.
                    let _ = std::thread::Builder::new()
                        .name("cogletd-readiness-conn".into())
                        .spawn(move || {
                            let _slot = slot;
                            serve_one(&worker, stream, accepted);
                        });
                }
            })
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Verified live sample returned to a trusted local host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayReadiness {
    pub daemon_instance: String,
    pub session_epoch: String,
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
    ) -> Result<Self> {
        if !hex64(challenge) {
            return Err("invalid challenge".into());
        }
        let meta = std::fs::symlink_metadata(socket).map_err(|e| e.to_string())?;
        if !meta.file_type().is_socket() || meta.uid() != server_uid {
            return Err("readiness socket is not the expected owner's socket".into());
        }
        let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
        if crate::socket::peer_uid(&stream)? != server_uid {
            return Err("readiness server UID mismatch".into());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        let mut frame = serde_json::to_vec(&json!({"version":READINESS_VERSION,"method":METHOD,
            "target":target,"challenge":challenge,"expect_instance":expect_instance}))
        .map_err(|e| e.to_string())?;
        frame.push(b'\n');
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
        if end + 1 != buffer.len() {
            return Err("trailing bytes after readiness reply".into());
        }
        Self::parse(&buffer[..end], target, challenge, expect_instance)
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
            target: String,
            lifecycle: String,
            gateway_origin: GatewayOriginPin,
        }
        let value: Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        if value["ok"] == false {
            let code = value["error"]["code"].as_str().unwrap_or("unknown");
            return Err(format!("readiness refused: {code}"));
        }
        let reply: Reply = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if reply.version != READINESS_VERSION
            || !reply.ok
            || reply.challenge != challenge
            || reply.target != target
            || !hex64(&reply.daemon_instance)
            || !hex64(&reply.session_epoch)
            || !matches!(reply.lifecycle.as_str(), "running" | "paused")
            || expect_instance.is_some_and(|i| i != reply.daemon_instance)
        {
            return Err("readiness reply failed challenge/instance binding".into());
        }
        Ok(Self {
            daemon_instance: reply.daemon_instance,
            session_epoch: reply.session_epoch,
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

    #[test]
    fn reply_binding_rejects_wrong_challenge_target_instance_and_unknown_members() {
        let pin = json!({"trace_id":"11".repeat(16),"coglet":"t","code_hash":"a".repeat(64),
            "manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(40)});
        let good = json!({"version":1,"ok":true,"challenge":C,"daemon_instance":"d".repeat(64),
            "session_epoch":"e".repeat(64),"target":"t","lifecycle":"running","gateway_origin":pin});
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
