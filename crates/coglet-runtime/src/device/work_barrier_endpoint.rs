//! ADR-0053 local positive barrier verification. No mutation or guest RPC.
//! Kernel UID + private socket provisioning is the trusted-local boundary, as
//! for Work transport; mutually hostile processes sharing that UID are excluded.
use super::*;
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkBarrierEndpoint {
    pub socket: PathBuf,
    pub uid: u32,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkBarrierProfile {
    pub socket: PathBuf,
    pub uid: u32,
    pub target: String,
}
#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    version: u64,
    challenge: String,
    binding: crate::WorkRetirementBinding,
    #[serde(default)]
    custodian: Option<(String, String)>,
}
const LIMIT: usize = crate::MAX_WORK_RECOVERY_BYTES;
const BUDGET: Duration = Duration::from_secs(5);
fn io(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn frame(stream: &mut UnixStream, until: Instant) -> Result<Vec<u8>> {
    let mut head = [0; 4];
    read(stream, &mut head, until)?;
    let n = u32::from_be_bytes(head) as usize;
    if n == 0 || n > LIMIT {
        return Err("invalid Work barrier frame".into());
    }
    let mut bytes = vec![0; n];
    read(stream, &mut bytes, until)?;
    Ok(bytes)
}
fn read(s: &mut UnixStream, mut b: &mut [u8], until: Instant) -> Result<()> {
    while !b.is_empty() {
        s.set_read_timeout(Some(
            until
                .checked_duration_since(Instant::now())
                .ok_or("Work barrier timeout")?,
        ))
        .map_err(io)?;
        match s.read(b) {
            Ok(0) => return Err("Work barrier EOF".into()),
            Ok(n) => b = &mut b[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}
fn send(s: &mut UnixStream, bytes: &[u8], until: Instant) -> Result<()> {
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err("invalid Work barrier frame".into());
    }
    let frame = [&(bytes.len() as u32).to_be_bytes()[..], bytes].concat();
    let mut pending = frame.as_slice();
    while !pending.is_empty() {
        s.set_write_timeout(Some(
            until
                .checked_duration_since(Instant::now())
                .ok_or("Work barrier timeout")?,
        ))
        .map_err(io)?;
        match s.write(pending) {
            Ok(0) => return Err("Work barrier closed".into()),
            Ok(n) => pending = &pending[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}
fn parent(path: &Path, uid: u32) -> Result<()> {
    let p = path.parent().ok_or("Work barrier socket parent")?;
    let m = std::fs::symlink_metadata(p).map_err(io)?;
    if !path.is_absolute()
        || !m.is_dir()
        || m.uid() != uid
        || m.mode() & 0o7777 != 0o700
        || std::fs::canonicalize(p).map_err(io)? != p
    {
        return Err("Work barrier requires canonical owned private parent".into());
    }
    Ok(())
}
/// Nonserializable authenticated live session; original coordinator/WAL owner
/// remains retained by the server until `finish`, EOF or the bounded deadline.
pub struct VerifiedWorkBarrier {
    stream: UnixStream,
    challenge: String,
    until: Instant,
}
impl VerifiedWorkBarrier {
    pub fn acquire(
        endpoint: &WorkBarrierEndpoint,
        binding: &crate::WorkRetirementBinding,
    ) -> Result<Self> {
        Self::acquire_mapped(endpoint, binding, None)
    }
    /// Verify an independently pinned native custodian as well as exact WAL data.
    pub fn acquire_mapped(
        endpoint: &WorkBarrierEndpoint,
        binding: &crate::WorkRetirementBinding,
        custodian: Option<(&str, &str)>,
    ) -> Result<Self> {
        parent(&endpoint.socket, endpoint.uid)?;
        let m = std::fs::symlink_metadata(&endpoint.socket).map_err(io)?;
        if !m.file_type().is_socket() || m.uid() != endpoint.uid || m.mode() & 0o777 != 0o600 {
            return Err("foreign Work barrier endpoint".into());
        }
        let until = Instant::now() + BUDGET;
        let mut stream = gateway_readiness::connect_now(&endpoint.socket).map_err(io)?;
        if crate::socket::peer_uid(&stream)? != endpoint.uid {
            return Err("foreign Work barrier server".into());
        }
        let challenge = producer_ops::random_hex32()?;
        send(
            &mut stream,
            &serde_json::to_vec(&Query {
                version: 1,
                challenge: challenge.clone(),
                binding: binding.clone(),
                custodian: custodian.map(|(h, d)| (h.to_owned(), d.to_owned())),
            })
            .map_err(io)?,
            until,
        )?;
        let response: Value = serde_json::from_slice(&frame(&mut stream, until)?).map_err(io)?;
        if response != json!({"version":1,"verified":challenge,"binding":binding}) {
            return Err("Work barrier verification refused".into());
        }
        Ok(Self {
            stream,
            challenge,
            until,
        })
    }
    /// Call only after the Store epoch commit, before exposing listeners. Lost
    /// custody fails startup; an already committed epoch remains burned.
    pub fn finish(mut self) -> Result<()> {
        send(&mut self.stream, self.challenge.as_bytes(), self.until)?;
        if frame(&mut self.stream, self.until)? != self.challenge.as_bytes() {
            return Err("Work barrier custody lost".into());
        }
        Ok(())
    }
}
struct Bound {
    listener: UnixListener,
    path: PathBuf,
    dev: u64,
    ino: u64,
    _lock: File,
    handler: DeviceHandler,
    profile: WorkBarrierProfile,
}
impl Drop for Bound {
    fn drop(&mut self) {
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.dev() == self.dev && m.ino() == self.ino)
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
pub struct WorkBarrierWorker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for WorkBarrierWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
impl DeviceHandler {
    /// Start only after normal authenticated managed recovery, before router
    /// enrollment. Missing/closed/unopened original services always refuse.
    pub async fn start_work_barrier_endpoint(
        &self,
        profile: WorkBarrierProfile,
    ) -> Result<WorkBarrierWorker> {
        self.pin(&profile.target)?;
        let service = self
            .share_service(&profile.target)
            .ok_or("original coordinator unavailable")?;
        let history = service
            .lock()
            .map_err(|_| "unavailable")?
            .managed_code_history()?;
        let authenticated = self
            .authenticate_code_history(&profile.target, &history)
            .await?;
        {
            let locked = service.lock().map_err(|_| "unavailable")?;
            locked.managed_verify_code(&authenticated)?;
            if locked
                .managed_identity()
                .ok_or("missing managed identity")?["config"]["grants"]
                != *self.effective_grants(&profile.target)?
            {
                return Err("foreign effective grants".into());
            }
        }
        let uid = unsafe { libc::geteuid() };
        parent(&profile.socket, uid)?;
        let ownership = gateway_readiness::ownership_lock(&profile.socket, uid)?;
        if let Ok(m) = std::fs::symlink_metadata(&profile.socket) {
            if !m.file_type().is_socket() || m.uid() != uid {
                return Err("foreign Work barrier socket".into());
            }
            match gateway_readiness::connect_now(&profile.socket) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
                _ => return Err("Work barrier listener already present".into()),
            }
            let current = std::fs::symlink_metadata(&profile.socket).map_err(io)?;
            if current.dev() != m.dev() || current.ino() != m.ino() {
                return Err("Work barrier path changed".into());
            }
            std::fs::remove_file(&profile.socket).map_err(io)?;
        }
        let listener = UnixListener::bind(&profile.socket).map_err(io)?;
        std::fs::set_permissions(&profile.socket, std::fs::Permissions::from_mode(0o600))
            .map_err(io)?;
        let m = std::fs::symlink_metadata(&profile.socket).map_err(io)?;
        listener.set_nonblocking(true).map_err(io)?;
        let bound = Bound {
            listener,
            path: profile.socket.clone(),
            dev: m.dev(),
            ino: m.ino(),
            _lock: ownership,
            handler: self.clone(),
            profile,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("work-barrier-verifier".into())
            .spawn(move || {
                while !stopped.load(Ordering::SeqCst) {
                    match bound.listener.accept() {
                        Ok((mut s, _))
                            if crate::socket::peer_uid(&s).ok() == Some(bound.profile.uid) =>
                        {
                            let _ = serve(&bound, &mut s);
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(io)?;
        Ok(WorkBarrierWorker {
            stop,
            thread: Some(thread),
        })
    }
}
fn lock_before<T>(m: &Mutex<T>, until: Instant) -> Result<std::sync::MutexGuard<'_, T>> {
    loop {
        if Instant::now() >= until {
            return Err("Work barrier lock timeout".into());
        }
        match m.try_lock() {
            Ok(g) => return Ok(g),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(1))
            }
            Err(_) => return Err("Work barrier lock poisoned".into()),
        }
    }
}
#[cfg(test)]
#[test]
fn work_barrier_large_original_binding_frame_keeps_finite_ceiling() {
    // Real retained signed-install bindings can exceed 14 MiB. Exercise both
    // directions at the exact ceiling, not merely a larger length declaration.
    assert_eq!(LIMIT, 32 * 1024 * 1024);
    let (mut a, mut b) = UnixStream::pair().unwrap();
    let sender = std::thread::spawn(move || {
        let bytes = vec![b'x'; LIMIT];
        send(&mut b, &bytes, Instant::now() + BUDGET).unwrap();
        assert_eq!(frame(&mut b, Instant::now() + BUDGET).unwrap(), bytes);
        assert!(send(&mut b, &vec![0; LIMIT + 1], Instant::now() + BUDGET).is_err());
        b.write_all(&((LIMIT as u32) + 1).to_be_bytes()).unwrap();
    });
    let bytes = frame(&mut a, Instant::now() + BUDGET).unwrap();
    assert_eq!(bytes.len(), LIMIT);
    assert!(bytes.iter().all(|b| *b == b'x'));
    send(&mut a, &bytes, Instant::now() + BUDGET).unwrap();
    assert!(frame(&mut a, Instant::now() + BUDGET).is_err());
    sender.join().unwrap();
}

#[cfg(test)]
#[test]
fn work_barrier_registry_and_coordinator_contention_are_bounded() {
    let m = Mutex::new(());
    let held = m.lock().unwrap();
    let started = Instant::now();
    assert!(lock_before(&m, started + Duration::from_millis(20)).is_err());
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(held);
    assert!(lock_before(&m, Instant::now() + Duration::from_secs(1)).is_ok());
    let (mut a, mut b) = UnixStream::pair().unwrap();
    b.write_all(&((LIMIT as u32) + 1).to_be_bytes()).unwrap();
    assert!(frame(&mut a, Instant::now() + Duration::from_secs(1)).is_err());
    drop(b);
    assert!(frame(&mut a, Instant::now() + Duration::from_secs(1)).is_err());
}
fn serve(b: &Bound, s: &mut UnixStream) -> Result<()> {
    let until = Instant::now() + BUDGET;
    let bytes = frame(s, until)?;
    if bytes.iter().copied().find(|c| !c.is_ascii_whitespace()) != Some(b'{') {
        return Err("invalid query".into());
    }
    let q: Query = serde_json::from_slice(&bytes).map_err(io)?;
    if q.version != 1
        || q.challenge.len() != 64
        || !q.challenge.bytes().all(|c| c.is_ascii_hexdigit())
        || q.binding.request["executor"] != b.profile.target
        || q.custodian.as_ref().is_some_and(|(h, d)| {
            h != &b.handler.inner.config.hub.to_string()
                || d != &b.handler.inner.config.device.to_string()
        })
    {
        return Err("invalid query".into());
    }
    let service = lock_before(&b.handler.inner.services, until)?
        .get(&b.profile.target)
        .cloned()
        .ok_or("original coordinator unavailable")?;
    // Retaining this Arc continuously retains the original exclusive WAL owner.
    // The registry cannot make a different coordinator own that same WAL.
    let locked = lock_before(&service, until)?;
    b.handler.check_gateway_policy(&b.profile.target, &locked)?;
    b.handler.verify_install_identity(
        &b.profile.target,
        locked
            .managed_identity()
            .ok_or("missing managed identity")?,
    )?;
    if locked
        .managed_identity()
        .ok_or("missing managed identity")?["config"]["grants"]
        != *b.handler.effective_grants(&b.profile.target)?
    {
        return Err("foreign effective grants".into());
    }
    let receipt = locked.work_retirement_receipt(
        q.binding.request["request"]
            .as_str()
            .ok_or("missing request")?,
    )?;
    if receipt.binding() != &q.binding {
        return Err("foreign original barrier".into());
    }
    send(
        s,
        &serde_json::to_vec(&json!({"version":1,"verified":q.challenge,"binding":q.binding}))
            .map_err(io)?,
        until,
    )?;
    // Hold original coordinator lock through Store commit/ack. No scheduler,
    // replacement, output or repair can cross this verified interval.
    if frame(s, until)? != q.challenge.as_bytes() {
        return Err("invalid custody finish".into());
    }
    send(s, q.challenge.as_bytes(), until)
}
