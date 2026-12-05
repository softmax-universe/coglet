#[cfg(target_os = "macos")]
use super::service::installed_binding;
#[cfg(target_os = "macos")]
use coglet_runtime::mcp_connector::{
    MCPPeerPolicy, MCPProcessCustody, NativeMcpApproval, authenticate_app_control,
    connect_native_mcp,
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

const CONTROL_FD: i32 = 4;
const MAX_COMMAND: usize = 2048;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_MS: i32 = 10;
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

enum Command {
    Attach(Attach),
    Disable,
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
    stop: Option<AdapterSessionStop>,
}

struct Driver {
    cutoff: Instant,
    establishment: Instant,
    notified: bool,
    ready: Arc<AtomicBool>,
    revoker: NativeMcpRevoker,
    socket: Arc<Mutex<DriverSocket>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.revoker.revoke();
        {
            let mut socket = self.socket.lock().unwrap_or_else(|e| e.into_inner());
            socket.cancelled = true;
            if let Some(stop) = socket.stop.take() {
                let _ = stop.cancel();
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Driver {
    #[cfg(target_os = "macos")]
    fn start(
        cutoff: Instant,
        revoker: NativeMcpRevoker,
        run: impl FnOnce(Arc<Mutex<DriverSocket>>, Arc<AtomicBool>) + Send + 'static,
    ) -> Result<Self, String> {
        let mut driver = Self {
            cutoff,
            establishment: Instant::now() + CONTROL_TIMEOUT,
            notified: false,
            ready: Arc::default(),
            revoker,
            socket: Arc::default(),
            thread: None,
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
    installed: Option<&SurfaceBinding>,
    catalog: Option<&TrustedExtensionCatalog>,
    service: Arc<Mutex<RuntimeService>>,
    policy: MCPPeerPolicy,
) -> Result<Driver, String> {
    let (binding, operations) = prepare(&request, installed, catalog)?;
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
    let (approval, revoker) =
        NativeMcpApproval::from_trusted_supervisor_until(binding.clone(), &operations, cutoff)?;
    Driver::start(cutoff, revoker, move |socket, ready| {
        let run = || -> Result<(), String> {
            {
                let service = service.lock().map_err(|_| "MCP runtime service poisoned")?;
                approval.check_runtime(&service)?;
            }
            // Retrieve the cached initial-thread witness within this same PID.
            let custody = coglet_runtime::mcp_connector::install_process_custody()?;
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
                if socket.cancelled {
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
    #[cfg(target_os = "macos")] custody: &MCPProcessCustody,
) -> Result<(), String> {
    supervise(&mut stream, |request| {
        #[cfg(target_os = "macos")]
        {
            let policy = authenticate_app_control(custody, &request.1)?;
            start_native(
                request.0,
                installed.as_ref(),
                catalog.as_ref(),
                service.clone(),
                policy,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (&request, &service, &catalog, &installed);
            Err("app control signing provenance requires macOS".into())
        }
    })
}

fn supervise(
    stream: &mut UnixStream,
    mut attach: impl FnMut((Attach, &UnixStream)) -> Result<Driver, String>,
) -> Result<(), String> {
    let mut inbox = Inbox::default();
    let mut driver: Option<Driver> = None;
    while !STOPPING.load(Ordering::Relaxed) {
        // Check parent EOF/control before replying readiness, including when a
        // setup worker just finished or an expiry/disable is simultaneously due.
        match inbox.read(stream)? {
            Some(Command::ParentClosed) => break,
            Some(Command::Disable) => {
                drop(driver.take());
                reply(stream, DISABLED)?;
            }
            Some(Command::Attach(request)) => {
                if driver.is_some() {
                    // No implicit replacement or retry of a consumed approval.
                    return Err("app sent overlapping MCP attachments".into());
                }
                match attach((request, stream)) {
                    Ok(started) => driver = Some(started),
                    Err(_) => reply(stream, OFF)?,
                }
            }
            None => {}
        }
        if let Some(running) = &mut driver {
            if running.finished() {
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
    drop(driver);
    Ok(())
}

fn reply(stream: &mut UnixStream, code: u8) -> Result<(), String> {
    // One nonblocking byte. A non-reading supervisor loses its authority.
    stream
        .write_all(&[code])
        .map_err(|_| "app control reply failed".into())
}
