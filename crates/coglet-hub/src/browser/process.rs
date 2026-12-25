//! Default-off finite installed owner. No install/start, native enrollment,
//! listener, reconnection, epoch repair or fixture authority is available here.
//! fd6 MUST be the parent's authenticated InstalledBrowserSurfaceStream bridge,
//! never a native-messaging socket. Same-UID transport is not enrollment proof.
use crate::{
    Store,
    browser_supervisor::{BrowserInstalledSupervisor, StopReason},
    memory_boundary::Witness,
    operator::socket::StateLock,
};
use coglet_proto::authority::{Authority, Grant, Scope};
use coglet_runtime::{
    AdapterConfig, DeviceConfig, DeviceHandler, NativeBrowserProviderConnection, TargetPin,
    browser_work::BrowserBinding,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "administrator.rs"]
mod administrator;
#[path = "receiver_process.rs"]
mod receiver;
pub use receiver::run_receiver;

type Result<T> = std::result::Result<T, String>;
const CONFIG_LIMIT: u64 = 1_048_576;
const BOOTSTRAP_LIMIT: usize = 16_384;
fn denied() -> String {
    "installed browser host refused".into()
}
fn unix_now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceFile {
    hub: String,
    device: String,
    wal_root: PathBuf,
    quarantine: PathBuf,
    catalog: Value,
    grants: Value,
    kill_switch: Option<PathBuf>,
    targets: BTreeMap<String, TargetPin>,
    adapters: Vec<AdapterConfig>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WitnessFile {
    target: String,
    actor: String,
    ticket: Option<String>,
    generation: u64,
    expires: u64,
    delegation_generation: u64,
}
impl WitnessFile {
    fn witness(&self, hub: iroh::EndpointId, device: iroh::EndpointId) -> Witness {
        Witness {
            hub,
            device,
            target: self.target.clone(),
            scope: Scope {
                actor: self.actor.clone(),
                ticket: self.ticket.clone(),
            },
            grant: Grant {
                method: "hub.inbox".into(),
                target: Some(self.target.clone()),
                generation: self.generation,
                expires: self.expires,
            },
            delegation_generation: self.delegation_generation,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    hub_root: PathBuf,
    authority_path: PathBuf,
    validator_path: PathBuf,
    device: DeviceFile,
    origin: WitnessFile,
    executor: WitnessFile,
    binding: BrowserBinding,
    household: String,
    lifetime_ms: u64,
}
impl Config {
    fn parse(bytes: &[u8]) -> Result<Self> {
        // Serde struct visitors also accept arrays: reject positional records.
        let v: Value = serde_json::from_slice(bytes).map_err(|_| denied())?;
        if !v.is_object()
            || !v["device"].is_object()
            || !v["origin"].is_object()
            || !v["executor"].is_object()
            || !v["device"]["targets"].is_object()
            || !v["device"]["adapters"]
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_object))
            || !v["device"]["targets"]
                .as_object()
                .is_some_and(|a| a.values().all(Value::is_object))
        {
            return Err(denied());
        }
        // Parse the original stream, not Value: duplicate fields must fail.
        let c: Self = serde_json::from_slice(bytes).map_err(|_| denied())?;
        let d = &c.device;
        let hub: iroh::EndpointId = d.hub.parse().map_err(|_| denied())?;
        let device: iroh::EndpointId = d.device.parse().map_err(|_| denied())?;
        if hub.to_string() != d.hub
            || device.to_string() != d.device
            || !c.binding.valid()
            || c.origin.target == c.executor.target
            || c.executor.target != c.binding.browser_executor
            || !coglet_types::browser_work::hex(&c.household, 32)
            || !(1..=30_000).contains(&c.lifetime_ms)
            || !c.hub_root.is_absolute()
            || !c.authority_path.is_absolute()
            || !c.validator_path.is_absolute()
            || !d.wal_root.is_absolute()
            || !d.quarantine.is_absolute()
            || d.kill_switch.as_ref().is_some_and(|p| !p.is_absolute())
            || d.targets.len() != 2
            || d.adapters.len() != 2
        {
            return Err(denied());
        }
        for w in [&c.origin, &c.executor] {
            let pin = d.targets.get(&w.target).ok_or_else(denied)?;
            if !coglet_types::browser_work::principal(&w.target, "coglet:")
                || w.generation == 0
                || w.delegation_generation == 0
                || w.expires == 0
                || w.delegation_generation != pin.delegation_generation
                || d.adapters.iter().filter(|a| a.coglet == w.target).count() != 1
                || coglet_runtime::validate("hub-context", &serde_json::json!({"actor":w.actor}))
                    .is_err()
                || w.ticket.as_ref().is_some_and(|t| {
                    coglet_runtime::validate("correlation-id", &serde_json::json!(t)).is_err()
                })
            {
                return Err(denied());
            }
        }
        Ok(c)
    }
}
fn protected_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| denied())?;
    let m = file.metadata().map_err(|_| denied())?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
    {
        return Err(denied());
    }
    Ok(file)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    provider: String,
    token: String,
    model: String,
    session: String,
}
impl Bootstrap {
    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > BOOTSTRAP_LIMIT
            || !bytes
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .is_some_and(|b| *b == b'{')
        {
            return Err(denied());
        }
        let b: Self = serde_json::from_slice(bytes).map_err(|_| denied())?;
        if !matches!(b.provider.as_str(), "openai" | "gemini")
            || b.token.is_empty()
            || b.token.len() > 8192
            || !b.token.bytes().all(|b| b.is_ascii_graphic())
            || b.model.is_empty()
            || b.model.len() > 256
            || !b.model.bytes().all(|b| b.is_ascii_graphic())
            || b.session.is_empty()
            || b.session.len() > 256
            || !b
                .session
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
        {
            return Err(denied());
        }
        Ok(b)
    }
    fn connect(self) -> Result<NativeBrowserProviderConnection> {
        // Never stringify provider errors or retain/log the credential record.
        // A rejected credential adds one fixed startup record for the parent.
        match self.provider.as_str() {
            "openai" => NativeBrowserProviderConnection::connect_openai(
                &self.token,
                &self.model,
                &self.session,
            ),
            "gemini" => NativeBrowserProviderConnection::connect_gemini(&self.token, &self.session),
            _ => unreachable!(),
        }
        .map_err(|error| {
            if NativeBrowserProviderConnection::credential_rejected(&error) {
                println!("{}", serde_json::json!({"stage":"credential_rejected"}));
            }
            denied()
        })
    }
}
fn read_bootstrap(fd: RawFd, until: Instant) -> Result<Bootstrap> {
    // One newline-terminated bounded record (EOF is also accepted). No argv/env
    // credential path. Poll before every byte; a stalled writer cannot hang boot.
    let mut bytes = Vec::new();
    loop {
        if Instant::now() >= until {
            return Err(denied());
        }
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut p, 1, 10) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(denied());
        }
        if rc == 0 {
            continue;
        }
        let mut byte = 0u8;
        let n = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
        if n == 0 || (n == 1 && byte == b'\n') {
            return Bootstrap::parse(&bytes);
        }
        if n < 0 {
            return Err(denied());
        }
        bytes.push(byte);
        if bytes.len() > BOOTSTRAP_LIMIT {
            return Err(denied());
        }
    }
}

fn peer_uid(stream: &UnixStream) -> Result<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                cred.as_mut_ptr().cast(),
                &mut len,
            )
        } != 0
            || len as usize != std::mem::size_of::<libc::ucred>()
        {
            return Err(denied());
        }
        Ok(unsafe { cred.assume_init() }.uid)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(denied());
        }
        Ok(uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = stream;
        Err(denied())
    }
}
fn checked_socket(fd: RawFd) -> Result<UnixStream> {
    // Duplicate for inspection without taking ownership of a possibly invalid FD.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 8) };
    if copy < 0 {
        return Err(denied());
    }
    let stream = unsafe { UnixStream::from_raw_fd(copy) };
    if !stream.local_addr().is_ok_and(|a| a.is_unnamed())
        || !stream.peer_addr().is_ok_and(|a| a.is_unnamed())
        || peer_uid(&stream)? != unsafe { libc::geteuid() }
    {
        return Err(denied());
    }
    // SO_TYPE matters: UnixStream::from_raw_fd does not validate stream sockets.
    let (mut ty, mut len) = (0i32, std::mem::size_of::<i32>() as libc::socklen_t);
    if unsafe {
        libc::getsockopt(
            copy,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut ty as *mut i32).cast(),
            &mut len,
        )
    } != 0
        || ty != libc::SOCK_STREAM
    {
        return Err(denied());
    }
    Ok(stream)
}
fn checked_channels(control: RawFd, surface: RawFd) -> Result<(UnixStream, UnixStream)> {
    let a = checked_socket(control)?;
    let b = checked_socket(surface)?;
    let metadata = |fd| -> Result<(libc::dev_t, libc::ino_t)> {
        let mut s = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd, s.as_mut_ptr()) } != 0 {
            return Err(denied());
        }
        let s = unsafe { s.assume_init() };
        Ok((s.st_dev, s.st_ino))
    };
    if control == surface || metadata(a.as_raw_fd())? == metadata(b.as_raw_fd())? {
        return Err(denied());
    }
    Ok((a, b))
}

fn checked_administrator_channels(
    control: RawFd,
    surface: RawFd,
    administrator: RawFd,
) -> Result<(UnixStream, UnixStream, UnixStream)> {
    let (a, b) = checked_channels(control, surface)?;
    // Reuse the alias checks pairwise; no original endpoint may serve two roles.
    let (_, admin) = checked_channels(control, administrator)?;
    let _ = checked_channels(surface, administrator)?;
    Ok((a, b, admin))
}

/// Own the hub's actual root lock and kernel.db, recover the signed installed
/// pair and create the ORIGINAL provider connection. The installed lifetime is
/// <=30 seconds; the executable/parent must additionally bound blocking startup.
/// The trusted caller supplies three original spawn-time anonymous socketpair
/// endpoints: fd5 peer control, fd6 authenticated SDK bridge, fd7 administrator.
/// fd7 is exclusively trusted-parent consent; NEVER expose it to guests/native
/// messaging/provider data. No channel can be replaced or reconnected.
pub fn run(config_path: &Path) -> Result<()> {
    let file = protected_file(config_path)?;
    let mut bytes = Vec::new();
    file.take(CONFIG_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| denied())?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(denied());
    }
    let c = Config::parse(&bytes)?;
    let until = Instant::now() + Duration::from_millis(c.lifetime_ms);
    let (control, surface, administrator) = checked_administrator_channels(5, 6, 7)?;
    // The inspected duplicates are now the sole child owners; never leak the
    // inherited originals into validators/engines or retain a second endpoint.
    unsafe {
        libc::close(5);
        libc::close(6);
        libc::close(7);
    }
    let bootstrap = read_bootstrap(0, until)?;
    let lock = StateLock::acquire(&c.hub_root).map_err(|_| denied())?;
    let database = c.hub_root.join("kernel.db");
    // The 0700 StateLock root protects the existing kernel DB; do not
    // silently chmod or require a different mode than the ordinary hub creates.
    let database_file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&database)
        .map_err(|_| denied())?;
    let m = database_file.metadata().map_err(|_| denied())?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
        return Err(denied());
    }
    if fs::canonicalize(&c.authority_path).map_err(|_| denied())?
        != fs::canonicalize(&database).map_err(|_| denied())?
    {
        return Err(denied());
    }
    let store = Store::open(&database).map_err(|_| denied())?;
    let authority = Authority::open(&database).map_err(|_| denied())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|_| denied())?;
    runtime.block_on(async move {
        let hub = c.device.hub.parse().map_err(|_| denied())?;
        let device = c.device.device.parse().map_err(|_| denied())?;
        let origin = c.origin.witness(hub, device);
        let executor = c.executor.witness(hub, device);
        let handler = DeviceHandler::new_with_browser_original_adapters(
            DeviceConfig {
                hub,
                device,
                wal_root: c.device.wal_root,
                quarantine: c.device.quarantine,
                catalog: c.device.catalog,
                grants: c.device.grants,
                kill_switch: c.device.kill_switch,
                targets: c.device.targets,
                adapter: None,
                profile: None,
            },
            authority,
            &c.validator_path,
            Arc::new(unix_now),
            c.device.adapters,
            c.binding.clone(),
            c.origin.target.clone(),
        )
        .map_err(|_| denied())?;
        // No synthetic RequestContext or start, no clock selection/adoption.
        let prepare = async {
            handler.recover_running().await.map_err(|_| denied())?;
            handler
                .verify_browser_clock_origin(&c.origin.target, &c.binding)
                .await
                .map_err(|_| denied())?;
            let speech = handler
                .attach_browser_original_speech(&c.origin.target, &c.binding)
                .await
                .map_err(|_| denied())?;
            // Complete the potentially slow provider upgrade before starting
            // the SDK browser's three-second peer-health lease.
            let connection = tokio::task::spawn_blocking(move || bootstrap.connect())
                .await
                .map_err(|_| denied())??;
            // The parent must establish the typed SDK stream in THIS actual
            // shared native epoch before open awaits its hello/health. Publishing
            // after open would deadlock startup; these are metadata, not grants.
            let source = handler.share_service(&c.origin.target).ok_or_else(denied)?;
            let clock = source
                .lock()
                .map_err(|_| denied())?
                .supervised_clock_observation()
                .map_err(|_| denied())?;
            println!(
                "{}",
                serde_json::json!({"stage":"clock","origin":c.origin.target,
                "executor":c.executor.target,"speech_source":speech.surface(),
                "browser_source":c.binding.browser_adapter,"anchor":clock.anchor(),
                "instance":clock.instance(),"runtime_us":clock.logical_us(),
                "continuous_us":clock.continuous_us()})
            );
            let remaining = until
                .checked_duration_since(Instant::now())
                .ok_or_else(denied)?;
            let browser = handler
                .attach_browser_work_stream(&c.origin.target, &c.binding, surface, remaining)
                .await
                .map_err(|_| denied())?;
            let remaining = until
                .checked_duration_since(Instant::now())
                .ok_or_else(denied)?;
            BrowserInstalledSupervisor::open(
                store,
                &lock,
                &handler,
                &c.household,
                &c.binding,
                browser,
                origin,
                executor,
                connection,
                speech,
                remaining,
            )
            .await
            .map_err(|_| denied())
        };
        let supervisor = tokio::time::timeout_at(tokio::time::Instant::from_std(until), prepare)
            .await
            .map_err(|_| denied())??;
        tokio::task::spawn_blocking(move || {
            drive_supervisor(supervisor, control, administrator, until, None)
        })
        .await
        .map_err(|_| denied())?
    })
}

fn drive_supervisor(
    mut supervisor: BrowserInstalledSupervisor,
    control: UnixStream,
    administrator: UnixStream,
    until: Instant,
    mut stopped: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<()> {
    std::thread::scope(move |scope| {
        let mut administrator = administrator::Channel::new(administrator, until)?;
        let child = supervisor.handoff_child().map_err(|_| denied())?;
        let worker = std::thread::Builder::new()
            .name("browser-original-control".into())
            .spawn_scoped(scope, move || child.serve(control))
            .map_err(|_| denied())?;
        println!("{}", serde_json::json!({"stage":"ready"}));
        let mut result = Ok(());
        let reason = loop {
            if stopped.as_mut().is_some_and(|stop| {
                !matches!(
                    stop.try_recv(),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                )
            }) {
                break StopReason::Disconnect;
            }
            if worker.is_finished() {
                break StopReason::Disconnect;
            }
            if Instant::now() >= until {
                break StopReason::Expired;
            }
            if administrator.poll(&mut supervisor).is_err() {
                result = Err(denied());
                break StopReason::Disconnect;
            }
            if supervisor.poll().is_err() {
                result = Err(denied());
                break StopReason::DriverFailure;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // Fence synchronously FIRST. The dispatcher sees that fence in its
        // bounded read loop; join it before dropping SDK/actuator/runtime state.
        let control_finished = worker.is_finished();
        let retired = supervisor.retire(reason).map_err(|_| denied());
        let joined = worker.join().map_err(|_| denied())?;
        // Local retirement deliberately interrupts an idle dispatcher with its
        // 'owner fenced' error. A dispatcher that failed first remains a failure.
        let joined = if control_finished {
            joined.map_err(|_| denied())
        } else {
            Ok(())
        };
        result.and(retired).and(joined)
    })
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
