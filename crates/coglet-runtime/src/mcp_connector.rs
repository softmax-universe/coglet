//! One-shot MCP helper connector. Ancestors of the private immediate parent are
//! supervisor-trusted, as for `SurfaceListener`. No grants or lease enablement
//! are performed here. Native Security calls are synchronous OS operations;
//! deadline expiry during validation prevents publication, not OS-call execution.
pub use crate::native_mcp::{NativeMcpApproval, NativeMcpRevoker};
use crate::native_mcp::{NativeMcpAuthority, Publication};
use crate::{OutputGate, Result};
use std::{
    os::{
        fd::FromRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// Explicit supervisor policy. Team IDs are exactly ten uppercase ASCII letters
/// or digits; validation occurs before connecting, including for struct literals.
#[derive(Clone, Debug)]
pub struct MCPPeerPolicy {
    pub uid: u32,
    pub team_id: String,
}
impl MCPPeerPolicy {
    fn validate(&self) -> Result<()> {
        if self.team_id.len() != 10
            || !self
                .team_id
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Err("invalid MCP peer policy".into());
        }
        Ok(())
    }
}

/// Irreversible, process-wide fork AND exec exclusion installed at executable
/// bootstrap. Not a general sandbox or protection against explicit FD transfer.
/// A successful witness is private and bound to the installing process.
#[derive(Debug)]
pub struct MCPProcessCustody {
    pid: libc::pid_t,
}

/// Explicitly opt this entire executable into lifetime-wide no-fork/no-exec
/// custody. MUST be called on the initial thread at single-threaded bootstrap,
/// before starting any launch-capable runtime. macOS checks the initial thread
/// and exact kernel thread count before installing the irreversible Seatbelt
/// policy. It cannot retroactively fence a launch already in flight.
///
/// Threads, sockets, Security validation and ordinary file IO remain permitted.
/// All later fork/vfork/posix_spawn/exec attempts fail, including SETEXEC. This
/// must never be called by an embedded host that still needs to launch helpers.
/// Failure is cached; it never silently retries or falls back to weaker custody.
/// Off macOS this fails closed. No grants/output gate are enabled by installation.
pub fn install_process_custody() -> Result<MCPProcessCustody> {
    static INSTALLED: std::sync::OnceLock<Result<libc::pid_t>> = std::sync::OnceLock::new();
    let pid = INSTALLED.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            #[link(name = "sandbox")]
            unsafe extern "C" {
                fn coglet_mcp_install_process_custody() -> libc::c_int;
            }
            // SAFETY: no arguments; C checks bootstrap prerequisites and uses a
            // fixed profile with no caller-provided policy text or diagnostics.
            if unsafe { coglet_mcp_install_process_custody() } != 1 {
                return Err("MCP process custody requires single-threaded macOS bootstrap".into());
            }
            Ok(unsafe { libc::getpid() })
        }
        #[cfg(not(target_os = "macos"))]
        Err("MCP process custody requires macOS".into())
    });
    match pid {
        Ok(pid) if *pid == unsafe { libc::getpid() } => Ok(MCPProcessCustody { pid: *pid }),
        Ok(_) => Err("MCP process custody belongs to another process".into()),
        Err(error) => Err(error.clone()),
    }
}

/// Authenticate the exact socket peer before exposing any bearer bytes. The
/// identifier is always `SoftmaxMCPHost`; callers cannot substitute a validator.
/// Returns a blocking stream for `OutboundAdapterSession`. No retry/reconnect.
///
/// Requires the irreversible bootstrap witness from `install_process_custody`:
/// Darwin has no atomic SOCK_CLOEXEC socket creation. The witness is checked
/// before creating ANY descriptor or inspecting the peer path. It does not
/// enable outputs, select installed identities, or supply daemon attachment.
pub fn connect_mcp(
    custody: &MCPProcessCustody,
    path: &Path,
    token: &[u8; 32],
    policy: &MCPPeerPolicy,
    gate: &OutputGate,
    timeout: Duration,
) -> Result<UnixStream> {
    check_custody(custody)?;
    connect_validated(path, token, policy, gate, timeout, native_validate)
}

/// Sealed one-shot authenticated native MCP channel. The outbound native
/// session consumes this witness; it cannot be converted to a public raw stream.
#[must_use]
pub struct NativeMcpConnection {
    stream: UnixStream,
    authority: Arc<NativeMcpAuthority>,
    peer_uid: u32,
}

impl NativeMcpConnection {
    pub(crate) fn into_parts(self) -> (UnixStream, Arc<NativeMcpAuthority>, u32) {
        (self.stream, self.authority, self.peer_uid)
    }
}

/// Connect once using trusted native app approval and PID custody. Uses the
/// same exact-peer code-signing requirements as `connect_mcp`. The bearer send
/// must satisfy both the connection timeout and the original approval cutoff.
/// Consumes the approval even if connection or validation fails.
pub fn connect_native_mcp(
    custody: &MCPProcessCustody,
    path: &Path,
    token: &[u8; 32],
    policy: &MCPPeerPolicy,
    approval: NativeMcpApproval,
    timeout: Duration,
) -> Result<NativeMcpConnection> {
    check_custody(custody)?;
    connect_native_validated(path, token, policy, approval, timeout, native_validate)
}

fn check_custody(custody: &MCPProcessCustody) -> Result<()> {
    if custody.pid <= 0 || custody.pid != unsafe { libc::getpid() } {
        return Err("MCP process custody belongs to another process".into());
    }
    Ok(())
}

fn connect_native_validated(
    path: &Path,
    token: &[u8; 32],
    policy: &MCPPeerPolicy,
    approval: NativeMcpApproval,
    timeout: Duration,
    validate: impl FnOnce(&UnixStream, &MCPPeerPolicy) -> Result<()>,
) -> Result<NativeMcpConnection> {
    let authority = approval.into_authority();
    let stream = connect_with_publication(
        path,
        token,
        policy,
        Publication::Native(&authority),
        timeout,
        validate,
    )?;
    Ok(NativeMcpConnection {
        stream,
        authority,
        peer_uid: policy.uid,
    })
}

fn connect_validated(
    path: &Path,
    token: &[u8; 32],
    policy: &MCPPeerPolicy,
    gate: &OutputGate,
    timeout: Duration,
    validate: impl FnOnce(&UnixStream, &MCPPeerPolicy) -> Result<()>,
) -> Result<UnixStream> {
    connect_with_publication(
        path,
        token,
        policy,
        Publication::Managed(gate),
        timeout,
        validate,
    )
}

// Private injection seam. Production entrypoints always pass native_validate;
// no caller can substitute a peer validator or mint an authenticated stream.
fn connect_with_publication(
    path: &Path,
    token: &[u8; 32],
    policy: &MCPPeerPolicy,
    publication: Publication<'_>,
    timeout: Duration,
    validate: impl FnOnce(&UnixStream, &MCPPeerPolicy) -> Result<()>,
) -> Result<UnixStream> {
    policy.validate()?;
    if timeout.is_zero() {
        return Err("invalid MCP connection timeout".into());
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or("invalid MCP connection timeout")?;
    publication.check_native_live()?;
    let deadline = match publication {
        Publication::Managed(_) => deadline,
        Publication::Native(authority) => deadline.min(authority.cutoff()),
    };
    check_path(path, policy.uid)?;
    let mut stream = connect_before(path, deadline)?;
    publication.check_native_live()?;
    validate(&stream, policy)?;
    // One nonblocking publication, with deadline checked inside custody.
    publication
        .send(&mut stream, token, Some(deadline))
        .map_err(|_| "MCP bearer publication refused".to_string())?;
    stream
        .set_nonblocking(false)
        .map_err(|_| "MCP socket configuration failed")?;
    Ok(stream)
}

fn check_path(path: &Path, uid: u32) -> Result<()> {
    let invalid = || "MCP socket path policy refused".to_string();
    // Do not allow a lexical '.'/'..' to obscure the immediate parent check.
    if !path.is_absolute()
        || path
            .as_os_str()
            .as_bytes()
            .split(|b| *b == b'/')
            .any(|c| c == b"." || c == b"..")
    {
        return Err(invalid());
    }
    let parent = path.parent().ok_or_else(invalid)?;
    let directory = std::fs::symlink_metadata(parent).map_err(|_| invalid())?;
    let socket = std::fs::symlink_metadata(path).map_err(|_| invalid())?;
    if !directory.is_dir()
        || directory.uid() != uid
        || directory.mode() & 0o7777 != 0o700
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || socket.mode() & 0o7777 != 0o600
    {
        return Err(invalid());
    }
    Ok(())
}

fn connect_before(path: &Path, deadline: Instant) -> Result<UnixStream> {
    // SAFETY: socket has no pointer arguments. Owned stream closes on all errors.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err("MCP socket creation failed".into());
    }
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err("MCP socket configuration failed".into());
    }
    stream
        .set_nonblocking(true)
        .map_err(|_| "MCP socket configuration failed")?;
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err("invalid MCP socket path".into());
    }
    for (out, byte) in address.sun_path.iter_mut().zip(bytes) {
        *out = *byte as _;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        address.sun_len = std::mem::size_of_val(&address) as _;
    }
    if Instant::now() >= deadline {
        return Err("MCP connection deadline expired".into());
    }
    let connected = unsafe {
        libc::connect(
            fd,
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as _,
        )
    };
    if connected < 0 {
        let error = std::io::Error::last_os_error().raw_os_error();
        if error != Some(libc::EINPROGRESS) {
            return Err("MCP connection failed".into());
        }
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("MCP connection deadline expired")?;
            let millis = remaining
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32;
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut poll, 1, millis) };
            if ready < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            if ready <= 0 {
                return Err("MCP connection failed or expired".into());
            }
            let mut error: libc::c_int = 0;
            let mut len = std::mem::size_of_val(&error) as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&mut error as *mut libc::c_int).cast(),
                    &mut len,
                )
            } != 0
                || error != 0
            {
                return Err("MCP connection failed".into());
            }
            break;
        }
    }
    if Instant::now() >= deadline {
        return Err("MCP connection deadline expired".into());
    }
    Ok(stream)
}

#[cfg(not(target_os = "macos"))]
fn native_validate(_: &UnixStream, _: &MCPPeerPolicy) -> Result<()> {
    Err("MCP native authentication requires macOS".into())
}
#[cfg(target_os = "macos")]
fn native_validate(stream: &UnixStream, policy: &MCPPeerPolicy) -> Result<()> {
    native::validate(stream, policy)
}

/// Authenticate the app that created the inherited control socketpair.
/// Neither the caller nor the control payload supplies the expected team.
#[cfg(target_os = "macos")]
pub fn authenticate_app_control(
    custody: &MCPProcessCustody,
    stream: &UnixStream,
) -> Result<MCPPeerPolicy> {
    check_custody(custody)?;
    native::validate_app(stream)
}

#[cfg(target_os = "macos")]
/// cbindgen:ignore
mod native {
    use super::*;
    use std::{ffi::c_void, os::fd::AsRawFd};
    type CF = *const c_void;
    unsafe extern "C" {
        fn coglet_mcp_peer_owns_socket(fd: libc::c_int, pid: libc::c_int) -> libc::c_int;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CF);
        fn CFGetTypeID(value: CF) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFStringGetCString(
            value: CF,
            buffer: *mut libc::c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFStringCreateWithBytes(
            allocator: CF,
            bytes: *const u8,
            len: isize,
            encoding: u32,
            external: u8,
        ) -> CF;
        fn CFDataCreate(allocator: CF, bytes: *const u8, len: isize) -> CF;
        fn CFDictionaryCreate(
            allocator: CF,
            keys: *const CF,
            values: *const CF,
            count: isize,
            key_callbacks: CF,
            value_callbacks: CF,
        ) -> CF;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFDictionaryGetCount(dictionary: CF) -> isize;
        fn CFDictionaryGetValue(dictionary: CF, key: CF) -> CF;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: CF, kind: i32, value: *mut c_void) -> u8;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecGuestAttributeAudit: CF;
        static kSecCodeInfoFlags: CF;
        static kSecCodeInfoTeamIdentifier: CF;
        fn SecCodeCopySelf(flags: u32, result: *mut CF) -> i32;
        static kSecCodeInfoEntitlementsDict: CF;
        fn SecCodeCopyGuestWithAttributes(
            host: CF,
            attributes: CF,
            flags: u32,
            result: *mut CF,
        ) -> i32;
        fn SecRequirementCreateWithString(text: CF, flags: u32, result: *mut CF) -> i32;
        fn SecCodeCheckValidity(code: CF, flags: u32, requirement: CF) -> i32;
        fn SecCodeCopyStaticCode(code: CF, flags: u32, result: *mut CF) -> i32;
        fn SecCodeCopySigningInformation(code: CF, flags: u32, result: *mut CF) -> i32;
    }
    struct Owned(CF);
    impl Owned {
        fn new(value: CF) -> Result<Self> {
            if value.is_null() {
                Err(denied())
            } else {
                Ok(Self(value))
            }
        }
        fn copied(call: impl FnOnce(*mut CF) -> i32) -> Result<Self> {
            let mut value = std::ptr::null();
            let status = call(&mut value);
            // Own even a non-null failure result before propagating the error.
            let owned = Self::new(value)?;
            if status != 0 {
                return Err(denied());
            }
            Ok(owned)
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    fn denied() -> String {
        "MCP native peer authentication refused".into()
    }
    fn string(text: &str) -> Result<Owned> {
        Owned::new(unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as isize,
                0x08000100,
                0,
            )
        })
    }
    fn dictionary(keys: &[CF], values: &[CF]) -> Result<Owned> {
        Owned::new(unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        })
    }
    // Unknown CF types fail closed, including booleans masquerading as numbers.
    fn signing_policy(info: CF, app: bool) -> Result<()> {
        unsafe {
            if info.is_null() || CFGetTypeID(info) != CFDictionaryGetTypeID() {
                return Err(denied());
            }
            let flags = CFDictionaryGetValue(info, kSecCodeInfoFlags);
            if flags.is_null() || CFGetTypeID(flags) != CFNumberGetTypeID() {
                return Err(denied());
            }
            let mut bits: i64 = 0;
            if CFNumberGetValue(flags, 4, (&mut bits as *mut i64).cast()) == 0
                || !(0..=u32::MAX as i64).contains(&bits)
                || bits & 0x10000 == 0
            {
                return Err(denied());
            }
            let entitlements = CFDictionaryGetValue(info, kSecCodeInfoEntitlementsDict);
            // Missing entitlements means none, matching the helper's Swift policy.
            if !entitlements.is_null() {
                if CFGetTypeID(entitlements) != CFDictionaryGetTypeID() {
                    return Err(denied());
                }
                let mut allowed = 0;
                if app {
                    for name in [
                        "com.apple.security.device.audio-input",
                        "com.apple.security.network.client",
                        "com.apple.security.network.server",
                        "com.apple.application-identifier",
                        "com.apple.developer.team-identifier",
                    ] {
                        let key = string(name)?;
                        if !CFDictionaryGetValue(entitlements, key.0).is_null() {
                            allowed += 1;
                        }
                    }
                }
                if CFDictionaryGetCount(entitlements) != allowed {
                    return Err(denied());
                }
            }
        }
        Ok(())
    }
    pub(super) fn validate(stream: &UnixStream, policy: &MCPPeerPolicy) -> Result<()> {
        validate_role(stream, policy, None)
    }

    fn signing_info(code: &Owned) -> Result<Owned> {
        let static_code = Owned::copied(|out| unsafe { SecCodeCopyStaticCode(code.0, 0, out) })?;
        // kSecCSSigningInformation = 1 << 1, from Security/CSCommon.h.
        Owned::copied(|out| unsafe { SecCodeCopySigningInformation(static_code.0, 2, out) })
    }

    fn check_requirement(code: &Owned, team: &str, identifier: &str) -> Result<()> {
        let requirement = string(&format!(
            "anchor apple generic and certificate leaf[subject.OU] = \"{team}\" and identifier \"{identifier}\""
        ))?;
        let requirement =
            Owned::copied(|out| unsafe { SecRequirementCreateWithString(requirement.0, 0, out) })?;
        if unsafe { SecCodeCheckValidity(code.0, 0, requirement.0) } != 0 {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn validate_app(stream: &UnixStream) -> Result<MCPPeerPolicy> {
        let parent = unsafe { libc::getppid() };
        if parent <= 1 {
            return Err(denied());
        }
        let own = Owned::copied(|out| unsafe { SecCodeCopySelf(0, out) })?;
        let info = signing_info(&own)?;
        signing_policy(info.0, false)?;
        let mut bytes = [0; 11];
        unsafe {
            let team = CFDictionaryGetValue(info.0, kSecCodeInfoTeamIdentifier);
            if team.is_null()
                || CFGetTypeID(team) != CFStringGetTypeID()
                || CFStringGetCString(team, bytes.as_mut_ptr(), bytes.len() as isize, 0x08000100)
                    == 0
            {
                return Err(denied());
            }
        }
        let team_id = unsafe { std::ffi::CStr::from_ptr(bytes.as_ptr()) }
            .to_str()
            .map_err(|_| denied())?
            .to_owned();
        let policy = MCPPeerPolicy {
            uid: unsafe { libc::getuid() },
            team_id,
        };
        policy.validate()?;
        check_requirement(&own, &policy.team_id, "cogletd")?;
        validate_role(stream, &policy, Some(parent))?;
        if unsafe { libc::getppid() } != parent {
            return Err(denied());
        }
        Ok(policy)
    }

    fn validate_role(
        stream: &UnixStream,
        policy: &MCPPeerPolicy,
        parent: Option<libc::pid_t>,
    ) -> Result<()> {
        policy.validate()?;
        let fd = stream.as_raw_fd();
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 || uid != policy.uid {
            return Err(denied());
        }
        let mut audit = [0u32; 8];
        let mut len = std::mem::size_of_val(&audit) as libc::socklen_t;
        // LOCAL_PEERTOKEN resolves the socket's last PID. It is NOT alone an
        // incarnation proof: require actual accepted-socket ownership below.
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                audit.as_mut_ptr().cast(),
                &mut len,
            )
        } != 0
            || len != 32
        {
            return Err(denied());
        }
        if parent.is_some_and(|pid| audit[5] != pid as u32) {
            return Err(denied());
        }
        let data =
            Owned::new(unsafe { CFDataCreate(std::ptr::null(), audit.as_ptr().cast(), 32) })?;
        let attrs = dictionary(&[unsafe { kSecGuestAttributeAudit }], &[data.0])?;
        let code = Owned::copied(|out| unsafe {
            SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.0, 0, out)
        })?;
        check_requirement(
            &code,
            &policy.team_id,
            if parent.is_some() {
                "com.softmax.app"
            } else {
                "SoftmaxMCPHost"
            },
        )?;
        let info = signing_info(&code)?;
        signing_policy(info.0, parent.is_some())?;
        // A queued connection inherits its listener's old PID. Do not publish
        // until that same authenticated process actually owns our accepted peer.
        // The trusted hardened helper never transfers its accepted descriptor.
        // A stale retained listener cannot pass this reciprocal socket check.
        let accepted_deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if unsafe { coglet_mcp_peer_owns_socket(fd, audit[5] as libc::c_int) } == 1 {
                break;
            }
            if Instant::now() >= accepted_deadline {
                return Err(denied());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut current = [0u32; 8];
        let mut current_len = std::mem::size_of_val(&current) as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                current.as_mut_ptr().cast(),
                &mut current_len,
            )
        } != 0
            || current_len != 32
            || current != audit
        {
            return Err(denied());
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        include!("mcp_connector_native_tests.rs");
    }
}

#[cfg(test)]
#[path = "mcp_connector_tests.rs"]
mod tests;
