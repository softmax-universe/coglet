#[cfg(target_os = "macos")]
use super::service::installed_binding;
#[cfg(target_os = "macos")]
use coglet_runtime::mcp_connector::{
    NativeMcpApproval, authenticate_app_control, connect_native_mcp,
};
#[cfg(target_os = "macos")]
use coglet_runtime::socket::NativeMcpAdapterSession;
use coglet_runtime::{
    RuntimeService, SurfaceBinding, TrustedExtensionCatalog, mcp_connector::NativeMcpRevoker,
    socket::AdapterSessionStop,
};
use serde::Deserialize;
use std::{
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::net::{SocketAddr, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "control_driver_shutdown_tests.rs"]
mod driver_shutdown_tests;
#[cfg(test)]
#[path = "control_shutdown_tests.rs"]
mod shutdown_tests;

const CONTROL_FD: i32 = 4;
const MAX_COMMAND: usize = 2048;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_MS: i32 = 10;
// Keep this below the app's one-second revoke acknowledgement deadline.
const DRIVER_JOIN_GRACE: Duration = Duration::from_millis(250);
const STUCK_DRIVER_EXIT: libc::c_int = 70;
const ATTACHED: u8 = b'A';
const OFF: u8 = b'X';
const DISABLED: u8 = b'D';

static STOPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn terminate(_: libc::c_int) {
    STOPPING.store(true, Ordering::Relaxed);
}

pub(super) fn inherited_socket() -> Result<UnixStream, String> {
    // fd 3 remains the RuntimeHost flock, using the inherited open description.
    let mut info: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstat(3, &mut info) != 0
            || info.st_mode & libc::S_IFMT != libc::S_IFREG
            || info.st_uid != libc::getuid()
            || info.st_mode & 0o7777 != 0o600
            || libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) < 0
            || libc::fcntl(CONTROL_FD, libc::F_SETFD, libc::FD_CLOEXEC) < 0
    } {
        return Err("missing app runtime supervision descriptors".into());
    }
    // Check the actual socket type before constructing an owned UnixStream.
    let mut kind: libc::c_int = 0;
    let mut len = std::mem::size_of_val(&kind) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            CONTROL_FD,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut kind as *mut libc::c_int).cast(),
            &mut len,
        )
    } != 0
        || kind != libc::SOCK_STREAM
    {
        return Err("invalid app control socket type".into());
    }
    let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
    let anonymous =
        |address: std::io::Result<SocketAddr>| address.is_ok_and(|addr| addr.is_unnamed());
    if !anonymous(stream.local_addr()) || !anonymous(stream.peer_addr()) {
        return Err("expected inherited anonymous app socketpair".into());
    }
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    // SIGTERM can arrive independently of AppKit. Keep the handler minimal and
    // revoke on the supervisor thread, where no service mutex is held.
    if unsafe { libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t) }
        == libc::SIG_ERR
    {
        return Err("cannot install app runtime termination handler".into());
    }
    Ok(stream)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Attach {
    surface: String,
    owner: String,
    operations: Vec<String>,
    catalog_pin: String,
    deadline_ns: u64,
    socket: PathBuf,
    token: [u8; 32],
}

#[derive(Clone, Copy)]
enum WorkPinKind {
    Action,
    Binding,
}
impl WorkPinKind {
    fn marker(self) -> u8 {
        match self {
            Self::Action => b'W',
            Self::Binding => b'T',
        }
    }
}
enum Command {
    Attach(Attach),
    Disable,
    Clock,
    WorkPin(String, String, WorkPinKind),
    ParentClosed,
}

#[derive(Default)]
struct Inbox {
    bytes: Vec<u8>,
    started: Option<Instant>,
}

impl Inbox {
    fn read(&mut self, stream: &mut UnixStream) -> Result<Option<Command>, String> {
        if self
            .started
            .is_some_and(|start| start.elapsed() >= CONTROL_TIMEOUT)
        {
            return Err("partial app control command expired".into());
        }
        let mut chunk = [0; MAX_COMMAND + 4];
        let capacity = MAX_COMMAND + 4 - self.bytes.len();
        let count = if capacity == 0 {
            0
        } else {
            match stream.read(&mut chunk[..capacity]) {
                Ok(0) => return Ok(Some(Command::ParentClosed)),
                Ok(count) => count,
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
                {
                    0
                }
                Err(_) => return Err("app control read failed".into()),
            }
        };
        if count > 0 {
            self.started.get_or_insert_with(Instant::now);
            self.bytes.extend_from_slice(&chunk[..count]);
        }
        let Some(header) = self.bytes.get(..4) else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(header.try_into().unwrap()) as usize;
        if !(1..=MAX_COMMAND).contains(&length) {
            return Err("app control command length refused".into());
        }
        let Some(frame) = self.bytes.get(4..4 + length) else {
            return Ok(None);
        };
        let command = match frame {
            [b'D'] => Command::Disable,
            [b'C'] => Command::Clock,
            [marker @ (b'W' | b'T'), body @ ..]
                if body.len() == 96
                    && body
                        .iter()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b)) =>
            {
                Command::WorkPin(
                    String::from_utf8(body[..32].to_vec()).unwrap(),
                    String::from_utf8(body[32..].to_vec()).unwrap(),
                    if *marker == b'T' {
                        WorkPinKind::Binding
                    } else {
                        WorkPinKind::Action
                    },
                )
            }
            [b'A', body @ ..] => Command::Attach(
                serde_json::from_slice(body).map_err(|_| "invalid app attach command")?,
            ),
            _ => return Err("invalid app control command".into()),
        };
        self.bytes.drain(..4 + length);
        if self.bytes.is_empty() {
            self.started = None;
        }
        Ok(Some(command))
    }
}

#[derive(Default)]
struct DriverSocket {
    cancelled: bool,
    revoking: bool,
    stop: Option<AdapterSessionStop>,
    revoker: Option<NativeMcpRevoker>,
}

struct Driver {
    cutoff: Instant,
    establishment: Instant,
    notified: bool,
    ready: Arc<AtomicBool>,
    socket: Arc<Mutex<DriverSocket>>,
    thread: Option<JoinHandle<()>>,
    reap_deadline: Option<Instant>,
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let deadline = self
                .reap_deadline
                .unwrap_or_else(|| Instant::now() + DRIVER_JOIN_GRACE);
            while !thread.is_finished() {
                if Instant::now() >= deadline {
                    unsafe { libc::_exit(STUCK_DRIVER_EXIT) };
                }
                thread::sleep(Duration::from_millis(5));
            }
            let _ = thread.join();
        }
    }
}

impl Driver {
    fn cancel(&self) {
        let (revoker, stop) = {
            let mut socket = self.socket.lock().unwrap_or_else(|e| e.into_inner());
            socket.cancelled = true;
            (socket.revoker.take(), socket.stop.take())
        };
        if let Some(revoker) = revoker {
            revoker.begin_revocation();
        }
        if let Some(stop) = stop {
            let _ = stop.cancel();
        }
    }
    fn retire(&mut self) -> Result<(), String> {
        self.cancel();
        let deadline = *self
            .reap_deadline
            .get_or_insert_with(|| Instant::now() + DRIVER_JOIN_GRACE);
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            if STOPPING.load(Ordering::Relaxed) || Instant::now() >= deadline {
                // Keep ownership for the outer native fence/drain before Drop
                // can force process exit. Do not renew the driver's reap budget.
                return Err("MCP driver reap requires runtime shutdown".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
    fn begin_revocation(&self) {
        let mut socket = self.socket.lock().unwrap_or_else(|e| e.into_inner());
        // Fence both an existing approval and setup still in progress. Do not
        // cancel the transport until the original worker has had its drain.
        socket.revoking = true;
        if let Some(revoker) = &socket.revoker {
            revoker.begin_revocation();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn start(
        cutoff: Instant,
        run: impl FnOnce(Arc<Mutex<DriverSocket>>, Arc<AtomicBool>) + Send + 'static,
    ) -> Result<Self, String> {
        let mut driver = Self {
            cutoff,
            establishment: Instant::now() + CONTROL_TIMEOUT,
            notified: false,
            ready: Arc::default(),
            socket: Arc::default(),
            thread: None,
            reap_deadline: None,
        };
        let socket = driver.socket.clone();
        let ready = driver.ready.clone();
        driver.thread = Some(
            thread::Builder::new()
                .name("app-mcp".into())
                .spawn(move || run(socket, ready))
                .map_err(|e| e.to_string())?,
        );
        Ok(driver)
    }

    fn finished(&self) -> bool {
        self.thread.as_ref().is_some_and(JoinHandle::is_finished)
            || Instant::now() >= self.cutoff
            || (!self.notified && Instant::now() >= self.establishment)
    }
}

#[cfg(target_os = "macos")]
fn prepare<'a>(
    request: &'a Attach,
    installed: Option<&SurfaceBinding>,
    catalog: Option<&TrustedExtensionCatalog>,
) -> Result<(SurfaceBinding, Vec<&'a str>), String> {
    let binding = SurfaceBinding::from_config(
        &serde_json::to_vec(&serde_json::json!({
            "surface": request.surface, "permitted_coglets": [&request.owner],
        }))
        .map_err(|e| e.to_string())?,
    )?;
    if installed != Some(&binding) || installed_binding()? != binding {
        return Err("different installed MCP binding".into());
    }
    let catalog = catalog.ok_or("no installed MCP catalog")?;
    let operations: Vec<_> = request.operations.iter().map(String::as_str).collect();
    if operations.is_empty()
        || operations
            .iter()
            .any(|op| catalog.operation_pin(op) != Some(&request.catalog_pin))
    {
        return Err("different installed MCP catalog pin".into());
    }
    Ok((binding, operations))
}

#[cfg(target_os = "macos")]
fn start_native(
    request: Attach,
    installed: Option<SurfaceBinding>,
    catalog: Option<TrustedExtensionCatalog>,
    service: Arc<Mutex<RuntimeService>>,
    app_control: UnixStream,
) -> Result<Driver, String> {
    let sampled = Instant::now();
    let mut clock = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut clock) } != 0 {
        return Err("MCP approval clock unavailable".into());
    }
    let uptime = clock.tv_sec as u64 * 1_000_000_000 + clock.tv_nsec as u64;
    let remaining = request
        .deadline_ns
        .checked_sub(uptime)
        .ok_or("expired MCP approval")?;
    if remaining > 300_000_000_000 {
        return Err("MCP approval deadline exceeds five minutes".into());
    }
    let cutoff = sampled + Duration::from_nanos(remaining);
    Driver::start(cutoff, move |socket, ready| {
        let run = || -> Result<(), String> {
            // Security.framework and libproc can block. Keep authentication
            // off the thread that owns SIGTERM, app EOF and driver shutdown.
            let custody = coglet_runtime::mcp_connector::install_process_custody()?;
            let policy = authenticate_app_control(&custody, &app_control)?;
            let (binding, operations) = prepare(&request, installed.as_ref(), catalog.as_ref())?;
            let (approval, revoker) = NativeMcpApproval::from_trusted_supervisor_until(
                binding.clone(),
                &operations,
                cutoff,
            )?;
            {
                let mut slot = socket.lock().map_err(|_| "MCP stop custody poisoned")?;
                if slot.cancelled || slot.revoking {
                    revoker.revoke();
                    return Err("MCP driver cancelled during startup".into());
                }
                slot.revoker = Some(revoker);
            }
            {
                let service = service.lock().map_err(|_| "MCP runtime service poisoned")?;
                approval.check_runtime(&service)?;
            }
            let connection = connect_native_mcp(
                &custody,
                &request.socket,
                &request.token,
                &policy,
                approval,
                CONTROL_TIMEOUT,
            )?;
            let operations: Vec<_> = request.operations.iter().map(String::as_str).collect();
            let (session, stop) = NativeMcpAdapterSession::from_connection(
                connection,
                binding,
                &operations,
                service,
            )?;
            {
                let mut socket = socket.lock().map_err(|_| "MCP stop custody poisoned")?;
                if socket.cancelled || socket.revoking {
                    return Err("MCP driver cancelled during attachment".into());
                }
                socket.stop = Some(stop);
            }
            session.run_with_ready(|| ready.store(true, Ordering::Release))
        };
        if run().is_err() {
            eprintln!("Softmax runtime: MCP attachment ended");
        }
    })
}

pub(super) fn serve(
    mut stream: UnixStream,
    service: Arc<Mutex<RuntimeService>>,
    catalog: Option<TrustedExtensionCatalog>,
    installed: Option<SurfaceBinding>,
    stop_native: impl Fn(),
) -> Result<(), String> {
    let clock_service = service.clone();
    supervise_shutdown(
        &mut stream,
        |request| {
            #[cfg(target_os = "macos")]
            {
                start_native(
                    request.0,
                    installed.clone(),
                    catalog.clone(),
                    service.clone(),
                    request.1.try_clone().map_err(|e| e.to_string())?,
                )
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (&request, &service, &catalog, &installed);
                Err("app control signing provenance requires macOS".into())
            }
        },
        || sample_clock(&clock_service),
        |id, pin, kind| sample_work(&service, id, pin, kind),
        || {
            // Fire before any driver teardown, without waiting on the coordinator.
            // The ORIGINAL worker may reconcile during this bounded grace. Keep
            // drain + the existing 250ms driver reap below the app's two seconds.
            stop_native();
            // 250ms reap + 500ms drain stays below the app's 1s disable deadline.
            drain_native(&service, Duration::from_millis(500))
        },
    )
}

fn drain_native(service: &Mutex<RuntimeService>, grace: Duration) -> Result<(), String> {
    let deadline = Instant::now() + grace;
    loop {
        match service.try_lock() {
            Ok(mut service) => {
                if service.begin_native_shutdown() {
                    return Ok(());
                }
            }
            Err(std::sync::TryLockError::WouldBlock) => {}
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err("runtime shutdown custody poisoned".into());
            }
        }
        if Instant::now() >= deadline {
            return Err(
                "native shutdown reconciliation grace expired; outcome may be unknown".into(),
            );
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn sample_clock(service: &Mutex<RuntimeService>) -> Result<Option<(u64, u64)>, String> {
    // Never block the control/revocation thread behind a native guest.
    match service.try_lock() {
        Ok(service) => service.supervised_clock_mapping().map(Some),
        Err(std::sync::TryLockError::WouldBlock) => Ok(None),
        Err(std::sync::TryLockError::Poisoned(_)) => Err("runtime clock custody poisoned".into()),
    }
}

fn sample_work(
    service: &Mutex<RuntimeService>,
    id: &str,
    pin: &str,
    kind: WorkPinKind,
) -> Result<Option<Vec<u8>>, String> {
    let runtime = match service.try_lock() {
        Ok(service) => service,
        Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
        Err(_) => return Err("runtime Work custody poisoned".into()),
    };
    let observed = match kind {
        WorkPinKind::Action => runtime.supervised_work_request_pin(id, pin),
        WorkPinKind::Binding => runtime.supervised_work_request_binding(id, pin),
    };
    let sample = match observed {
        Ok(sample) => sample,
        // A query refusal is metadata-only; never replay or terminalize work.
        Err(_) => return Ok(Some(vec![b'R'])),
    };
    let mut reply = vec![kind.marker()];
    reply.extend_from_slice(id.as_bytes());
    reply.extend_from_slice(pin.as_bytes());
    reply.extend(hex::decode(sample.anchor()).map_err(|_| "invalid native anchor")?);
    reply.extend(hex::decode(sample.instance()).map_err(|_| "invalid native instance")?);
    reply.extend_from_slice(&sample.logical_us().to_be_bytes());
    reply.extend_from_slice(&sample.continuous_us().to_be_bytes());
    Ok(Some(reply))
}

#[cfg(test)]
fn supervise(
    stream: &mut UnixStream,
    attach: impl FnMut((Attach, &UnixStream)) -> Result<Driver, String>,
    clock: impl FnMut() -> Result<Option<(u64, u64)>, String>,
    work: impl FnMut(&str, &str, WorkPinKind) -> Result<Option<Vec<u8>>, String>,
) -> Result<(), String> {
    supervise_shutdown(stream, attach, clock, work, || Ok(()))
}

fn supervise_shutdown(
    stream: &mut UnixStream,
    attach: impl FnMut((Attach, &UnixStream)) -> Result<Driver, String>,
    clock: impl FnMut() -> Result<Option<(u64, u64)>, String>,
    work: impl FnMut(&str, &str, WorkPinKind) -> Result<Option<Vec<u8>>, String>,
    shutdown: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut driver = None;
    let result = supervise_loop(stream, &mut driver, attach, clock, work);
    if let Some(driver) = &driver {
        driver.begin_revocation();
    }
    let drained = shutdown();
    // Drop can forcibly exit a stuck driver. Entry is already fenced and the
    // original worker has had its grace; never let drop bypass reconciliation.
    drop(driver);
    match (result, drained) {
        (Err(control), Err(drain)) => Err(format!("{control}; {drain}")),
        (control, drain) => control.and(drain),
    }
}

fn supervise_loop(
    stream: &mut UnixStream,
    driver: &mut Option<Driver>,
    mut attach: impl FnMut((Attach, &UnixStream)) -> Result<Driver, String>,
    mut clock: impl FnMut() -> Result<Option<(u64, u64)>, String>,
    mut work: impl FnMut(&str, &str, WorkPinKind) -> Result<Option<Vec<u8>>, String>,
) -> Result<(), String> {
    let mut inbox = Inbox::default();

    let mut clock_requested: Option<Instant> = None;
    let mut work_requested: Option<(Instant, String, String, WorkPinKind)> = None;
    while !STOPPING.load(Ordering::Relaxed) {
        // Check parent EOF/control before replying readiness, including when a
        // setup worker just finished or an expiry/disable is simultaneously due.
        match inbox.read(stream)? {
            Some(Command::ParentClosed) => break,
            Some(Command::Disable) => {
                clock_requested = None;
                work_requested = None;
                if let Some(running) = driver.as_mut() {
                    running.retire()?;
                }
                drop(driver.take());
                reply(stream, DISABLED)?;
            }
            Some(Command::Clock) => {
                // Startup only; never interleave a multi-byte reply with MCP
                // status/revocation. This command grants no surface operation.
                if driver.is_some() || clock_requested.is_some() || work_requested.is_some() {
                    return Err("overlapping runtime clock or MCP request".into());
                }
                clock_requested = Some(Instant::now());
            }
            Some(Command::WorkPin(id, pin, kind)) => {
                if clock_requested.is_some() || work_requested.is_some() {
                    return Err("overlapping runtime Work query".into());
                }
                work_requested = Some((Instant::now(), id, pin, kind));
            }
            Some(Command::Attach(request)) => {
                if driver.is_some() || clock_requested.is_some() || work_requested.is_some() {
                    // No implicit replacement or retry of a consumed approval.
                    return Err("app sent overlapping MCP attachments".into());
                }
                match attach((request, stream)) {
                    Ok(started) => *driver = Some(started),
                    Err(_) => reply(stream, OFF)?,
                }
            }
            None => {}
        }
        if let Some(requested) = clock_requested {
            // A listener/scheduler may briefly own the service immediately
            // after socket readiness. Retry only contention, under the existing
            // control bound, while still polling parent EOF/disable each turn.
            // Invalid epochs and poisoned custody remain fatal. The app's own
            // shorter clock-reply deadline is unchanged.
            if requested.elapsed() >= CONTROL_TIMEOUT {
                return Err("runtime clock custody wait expired".into());
            }
            if let Some((logical, continuous)) = clock()? {
                let mut response = [0; 17];
                response[0] = b'C';
                response[1..9].copy_from_slice(&logical.to_be_bytes());
                response[9..].copy_from_slice(&continuous.to_be_bytes());
                stream
                    .write_all(&response)
                    .map_err(|_| "runtime clock reply failed")?;
                clock_requested = None;
            }
        }
        if let Some((requested, id, pin, kind)) = &work_requested {
            if requested.elapsed() >= CONTROL_TIMEOUT {
                return Err("runtime Work custody wait expired".into());
            }
            if let Some(response) = work(id, pin, *kind)? {
                stream
                    .write_all(&response)
                    .map_err(|_| "runtime Work reply failed")?;
                work_requested = None;
            }
        }
        if let Some(running) = driver.as_mut() {
            if running.finished() {
                running.retire()?;
                drop(driver.take());
                reply(stream, OFF)?;
            } else if !running.notified && running.ready.load(Ordering::Acquire) {
                reply(stream, ATTACHED)?;
                running.notified = true;
            }
        }
        if inbox.bytes.len() < 5 {
            let mut poll = libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut poll, 1, POLL_MS) };
        } else {
            // A fragmented payload may not have any more kernel-ready bytes.
            thread::sleep(Duration::from_millis(POLL_MS as u64));
        }
    }
    Ok(())
}

fn reply(stream: &mut UnixStream, code: u8) -> Result<(), String> {
    // One nonblocking byte. A non-reading supervisor loses its authority.
    stream
        .write_all(&[code])
        .map_err(|_| "app control reply failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const DRIVER_PROBE: &str = "SOFTMAX_TEST_STUCK_CONTROL_DRIVER";
    #[cfg(feature = "native-engine")]
    mod work_clock {
        include!("work_clock_tests.rs");
    }

    #[test]
    fn startup_clock_waits_for_service_custody_without_losing_parent_supervision() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json"))
                .unwrap();
        let setup = &cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "no-effects")
            .unwrap()["steps"][0]["send"];
        let root = tempfile::tempdir().unwrap();
        let mut service = RuntimeService::open(&root.path().join("test.wal"), setup, 128).unwrap();
        service.supervised_now().unwrap();
        let service = Arc::new(Mutex::new(service));
        let held = service.lock().unwrap();
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let (seen, busy) = std::sync::mpsc::channel();
        let server_service = service.clone();
        let server = thread::spawn(move || {
            let mut seen = Some(seen);
            supervise(
                &mut runtime,
                |_| panic!("clock must not attach"),
                || {
                    let sample = sample_clock(&server_service);
                    if let Some(seen) = seen.take() {
                        seen.send(()).unwrap();
                    }
                    sample
                },
                |_, _, _| panic!("unexpected Work query"),
            )
        });
        app.write_all(&[0, 0, 0, 1, b'C']).unwrap();
        busy.recv_timeout(Duration::from_secs(1)).unwrap();
        // The request has actually encountered the held mutex, not merely been
        // written while a delayed worker had yet to start.
        drop(held);
        let mut response = [0; 17];
        let result = app.read_exact(&mut response);
        drop(app);
        let outcome = server.join().unwrap();
        result.unwrap();
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(response[0], b'C');
        let logical = u64::from_be_bytes(response[1..9].try_into().unwrap());
        let continuous = u64::from_be_bytes(response[9..].try_into().unwrap());
        let current = service.lock().unwrap().supervised_clock_mapping().unwrap();
        assert_eq!(current.0 - logical, current.1 - continuous);
    }

    #[test]
    fn busy_clock_keeps_parent_eof_and_disable_live() {
        for disable in [false, true] {
            let (mut app, mut runtime) = UnixStream::pair().unwrap();
            runtime.set_nonblocking(true).unwrap();
            app.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let (seen, busy) = std::sync::mpsc::channel();
            let (done, exited) = std::sync::mpsc::channel();
            let server = thread::spawn(move || {
                let mut seen = Some(seen);
                let result = supervise(
                    &mut runtime,
                    |_| panic!("unexpected attach"),
                    || {
                        if let Some(seen) = seen.take() {
                            seen.send(()).unwrap();
                        }
                        Ok(None)
                    },
                    |_, _, _| panic!("unexpected Work query"),
                );
                done.send(result).unwrap();
            });
            app.write_all(&[0, 0, 0, 1, b'C']).unwrap();
            busy.recv_timeout(Duration::from_secs(1)).unwrap();
            if disable {
                app.write_all(&[0, 0, 0, 1, b'D']).unwrap();
                let mut response = [0];
                app.read_exact(&mut response).unwrap();
                assert_eq!(response, [DISABLED], "no clock data after disable");
            }
            drop(app);
            // Still below both the helper wait and the app reply bounds; EOF
            // must be observed rather than waiting for clock-custody timeout.
            assert!(
                exited
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap()
                    .is_ok()
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn busy_clock_is_bounded_and_overlapping_requests_are_refused() {
        for overlap in [false, true] {
            let (mut app, mut runtime) = UnixStream::pair().unwrap();
            runtime.set_nonblocking(true).unwrap();
            app.write_all(&[0, 0, 0, 1, b'C']).unwrap();
            if overlap {
                app.write_all(&[0, 0, 0, 1, b'C']).unwrap();
            }
            let result = supervise(
                &mut runtime,
                |_| panic!("unexpected attach"),
                || Ok(None),
                |_, _, _| panic!("unexpected Work query"),
            );
            assert_eq!(
                result.unwrap_err(),
                if overlap {
                    "overlapping runtime clock or MCP request"
                } else {
                    "runtime clock custody wait expired"
                }
            );
            app.set_nonblocking(true).unwrap();
            assert_eq!(
                app.read(&mut [0; 17]).unwrap_err().kind(),
                ErrorKind::WouldBlock,
                "busy custody cannot publish guessed clock metadata"
            );
        }
    }

    #[test]
    fn startup_clock_reply_is_exact_and_does_not_attach_a_consumer() {
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let server = thread::spawn(move || {
            supervise(
                &mut runtime,
                |_| panic!("clock must not attach a consumer"),
                || Ok(Some((9_001_000, 50_000_000))),
                |_, _, _| panic!("unexpected Work query"),
            )
        });
        app.write_all(&[0, 0, 0, 1, b'C']).unwrap();
        let mut response = [0; 17];
        app.read_exact(&mut response).unwrap();
        assert_eq!(response[0], b'C');
        assert_eq!(
            u64::from_be_bytes(response[1..9].try_into().unwrap()),
            9_001_000
        );
        assert_eq!(
            u64::from_be_bytes(response[9..].try_into().unwrap()),
            50_000_000
        );
        drop(app);
        assert!(server.join().unwrap().is_ok());
    }

    #[test]
    fn malformed_clock_command_and_unavailable_mapping_fail_closed() {
        for payload in [vec![b'C', 0], vec![b'C']] {
            let (mut app, mut runtime) = UnixStream::pair().unwrap();
            runtime.set_nonblocking(true).unwrap();
            app.write_all(&(payload.len() as u32).to_be_bytes())
                .unwrap();
            app.write_all(&payload).unwrap();
            assert!(
                supervise(
                    &mut runtime,
                    |_| panic!("unexpected attach"),
                    || Err("mapping unavailable".into()),
                    |_, _, _| panic!("unexpected Work query"),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn app_eof_exits_with_blocked_authentication_or_service_custody() {
        if let Some(mode) = std::env::var_os(DRIVER_PROBE) {
            blocked_driver_child(mode == "service");
            panic!("app EOF unexpectedly returned with a blocked driver");
        }
        for mode in ["auth", "service"] {
            let scratch = tempfile::tempdir().unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "control::tests::app_eof_exits_with_blocked_authentication_or_service_custody",
                ])
                .env(DRIVER_PROBE, mode)
                .current_dir(scratch.path())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            // Well below the client's three-second establishment deadline:
            // a timeout-based teardown by itself would fail this regression.
            let deadline = Instant::now() + Duration::from_secs(2);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("driver held the runtime alive after app EOF ({mode})");
                }
                thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(status.code(), Some(STUCK_DRIVER_EXIT), "{mode}");
        }
    }

    fn blocked_driver_child(block_service: bool) {
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let (worker_started, entered) = std::sync::mpsc::channel();
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json"))
                .unwrap();
        let setup = &cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "no-effects")
            .unwrap()["steps"][0]["send"];
        let wal = std::env::current_dir().unwrap().join("test.wal");
        let service = Arc::new(Mutex::new(RuntimeService::open(&wal, setup, 128).unwrap()));
        let _held = service.lock().unwrap();
        let cutoff = Instant::now() + Duration::from_secs(10);
        let mut request = vec![b'A'];
        request.extend(
            serde_json::to_vec(&serde_json::json!({
                "surface": format!("surface:{}", "a".repeat(64)),
                "owner": format!("coglet:{}", "b".repeat(64)),
                "operations": ["mcp.accounts"], "catalog_pin": "0".repeat(64),
                "deadline_ns": 1, "socket": "/unused/mcp.sock", "token": vec![0; 32]
            }))
            .unwrap(),
        );
        let peer = thread::spawn(move || {
            app.write_all(&(request.len() as u32).to_be_bytes())
                .unwrap();
            app.write_all(&request).unwrap();
            entered.recv_timeout(Duration::from_secs(1)).unwrap();
            drop(app);
        });
        let _ = supervise(
            &mut runtime,
            |(request, _)| {
                let worker_started = worker_started.clone();
                let service = service.clone();
                Driver::start(cutoff, move |slot, _| {
                    if block_service {
                        let binding =
                            SurfaceBinding::new(request.surface, vec![request.owner]).unwrap();
                        let (approval, revoke) = coglet_runtime::mcp_connector::NativeMcpApproval::
                        from_trusted_supervisor_until(binding, &["mcp.accounts"], cutoff).unwrap();
                        slot.lock().unwrap().revoker = Some(revoke);
                        worker_started.send(()).unwrap();
                        let service = service.lock().unwrap();
                        let _ = approval.check_runtime(&service);
                    } else {
                        // Stand-in for a synchronous Security.framework call. No
                        // approval or stop handle exists at this stage.
                        worker_started.send(()).unwrap();
                        loop {
                            thread::park();
                        }
                    }
                })
            },
            || Err("unexpected clock request".into()),
            |_, _, _| panic!("unexpected Work query"),
        );
        peer.join().unwrap();
    }
}
