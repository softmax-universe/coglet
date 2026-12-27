//! Landlock and seccomp for a local server's process. Fails closed: no child
//! starts unless both are in force.
use crate::paths::Guard;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

// Landlock filesystem rights (linux/landlock.h).
const EXECUTE: u64 = 1 << 0;
const WRITE_FILE: u64 = 1 << 1;
const READ_FILE: u64 = 1 << 2;
const READ_DIR: u64 = 1 << 3;
const REMOVE_DIR: u64 = 1 << 4;
const REMOVE_FILE: u64 = 1 << 5;
const MAKE_DIR: u64 = 1 << 7;
const MAKE_REG: u64 = 1 << 8;
const MAKE_FIFO: u64 = 1 << 10;
const MAKE_SYM: u64 = 1 << 12;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
/// Every right of ABI 3: bits 0 to 14.
const ABI3_FS: u64 = (1 << 15) - 1;
const RW_FILE: u64 = READ_FILE | WRITE_FILE | TRUNCATE;
#[rustfmt::skip]
const RW_DIR: u64 =
    RW_FILE | READ_DIR | REMOVE_DIR | REMOVE_FILE | MAKE_DIR | MAKE_REG | MAKE_FIFO | MAKE_SYM | REFER;

const SYSTEM_DIRS: [&str; 4] = ["/lib", "/lib64", "/usr/lib", "/usr/lib64"];
const SYSTEM_FILES: [(&str, u64); 3] = [
    ("/etc/ld.so.cache", READ_FILE),
    ("/dev/null", RW_FILE),
    ("/dev/urandom", READ_FILE),
];

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneath {
    allowed_access: u64,
    parent_fd: i32,
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn owned(fd: libc::c_long) -> io::Result<OwnedFd> {
    let fd = i32::try_from(fd).ok().filter(|fd| *fd >= 0);
    // SAFETY: a non-negative result of these calls is a new descriptor.
    fd.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
        .ok_or_else(io::Error::last_os_error)
}

/// Open a canonical path for a rule, refusing a symlink swapped into it since
/// it was resolved and checked.
fn open_path(path: &Path) -> io::Result<File> {
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let how = OpenHow {
        flags: (libc::O_PATH | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: 0x04, // RESOLVE_NO_SYMLINKS
    };
    // SAFETY: a NUL-terminated path and a live `open_how` of the given size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            name.as_ptr(),
            &how,
            size_of::<OpenHow>(),
        )
    };
    owned(fd).map(File::from)
}

struct Ruleset(OwnedFd);

impl Ruleset {
    fn new() -> Result<Self, String> {
        // SAFETY: the version query takes no attribute.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                1u32, // LANDLOCK_CREATE_RULESET_VERSION
            )
        };
        if abi < 3 {
            return Err(format!("local_stdio needs Landlock ABI 3, found {abi}"));
        }
        let attr = RulesetAttr {
            handled_access_fs: ABI3_FS,
            // TCP bind and connect, with no rule allowing either.
            handled_access_net: if abi >= 4 { 3 } else { 0 },
            // Abstract Unix sockets and signals.
            scoped: if abi >= 6 { 3 } else { 0 },
        };
        // Older kernels know a shorter structure.
        let size: usize = match abi {
            ..4 => 8,
            4 | 5 => 16,
            _ => 24,
        };
        // SAFETY: `attr` is at least `size` bytes.
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr, size, 0u32) };
        owned(fd).map(Self).map_err(|e| format!("landlock: {e}"))
    }

    /// Grant `file` or `dir` rights beneath the canonical `path`.
    fn allow(&self, path: &Path, file: u64, dir: u64) -> Result<(), String> {
        let fail = |e: io::Error| format!("landlock rule for {}: {e}", path.display());
        let opened = open_path(path).map_err(fail)?;
        let is_dir = opened.metadata().map_err(fail)?.is_dir();
        let rule = PathBeneath {
            allowed_access: if is_dir { dir } else { file },
            parent_fd: opened.as_raw_fd(),
        };
        // SAFETY: live descriptors and a `path_beneath` rule (type 1).
        let done = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                self.0.as_raw_fd(),
                1u32,
                &rule,
                0u32,
            )
        };
        if done != 0 {
            return Err(fail(io::Error::last_os_error()));
        }
        // `opened` closes here, before any fork.
        Ok(())
    }
}

fn ruleset(
    program: &Path,
    read: &[PathBuf],
    write: &[PathBuf],
    guard: &Guard,
) -> Result<Ruleset, String> {
    let ruleset = Ruleset::new()?;
    let allow = |path: &Path, write: bool, file: u64, dir: u64| {
        let path = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        guard.check(&path, write)?;
        ruleset.allow(&path, file, dir)
    };
    let run = EXECUTE | READ_FILE;
    allow(program, false, run, run)?;
    for dir in SYSTEM_DIRS.map(Path::new) {
        if dir.exists() {
            allow(dir, false, run, run | READ_DIR)?;
        }
    }
    for (file, rights) in SYSTEM_FILES {
        if Path::new(file).exists() {
            // The device rules hold nothing of the adapter's.
            allow(Path::new(file), false, rights, rights)?;
        }
    }
    for path in read {
        allow(path, false, READ_FILE, run | READ_DIR)?;
    }
    for path in write {
        allow(path, true, RW_FILE, RW_DIR)?;
    }
    Ok(ruleset)
}

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7;

const fn step(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}
/// Load the word at this offset of `seccomp_data`.
const fn load(offset: u32) -> libc::sock_filter {
    step(0x20, offset, 0, 0)
}
/// Jump over `jt` instructions if the word equals `k`, else over `jf`.
const fn jeq(k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    step(0x15, k, jt, jf)
}
/// Refused whatever the arguments. Changes of mode, owner and extended
/// attributes by path are here because Landlock does not cover them.
#[rustfmt::skip]
const REFUSED: &[libc::c_long] = &[
    libc::SYS_ptrace, libc::SYS_process_vm_readv, libc::SYS_process_vm_writev,
    libc::SYS_kill, libc::SYS_tkill, libc::SYS_rt_sigqueueinfo, libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_pidfd_open, libc::SYS_pidfd_getfd, libc::SYS_pidfd_send_signal,
    libc::SYS_setsid, libc::SYS_setpgid, libc::SYS_io_uring_setup,
    libc::SYS_add_key, libc::SYS_request_key, libc::SYS_keyctl,
    libc::SYS_setxattr, libc::SYS_lsetxattr, libc::SYS_removexattr, libc::SYS_lremovexattr,
    // setxattrat, removexattrat, file_setattr, fchmodat2
    463, 466, 469, 452,
    libc::SYS_fchownat, libc::SYS_fchmodat,
    libc::SYS_fchmod, libc::SYS_fchown, libc::SYS_fsetxattr, libc::SYS_fremovexattr,
    #[cfg(target_arch = "x86_64")] libc::SYS_chmod,
    #[cfg(target_arch = "x86_64")] libc::SYS_chown,
    #[cfg(target_arch = "x86_64")] libc::SYS_lchown,
];

/// Run the next `body` instructions only for this system call.
const fn only(call: libc::c_long, body: u8) -> libc::sock_filter {
    jeq(call as u32, 0, body)
}

/// The filter of the process `pid`, and its length. Built on the stack: it runs
/// after `fork`.
///
/// Besides `REFUSED` and the x32 calls: signals and limits of other processes
/// (also through a file's signal owner), and Unix sockets, through which a local
/// service could act outside the sandbox.
fn filter(pid: u32) -> ([libc::sock_filter; 128], u16) {
    let allow = step(0x06, 0x7fff_0000, 0, 0);
    let deny = step(0x06, 0x0005_0000 | libc::EPERM as u32, 0, 0);
    // Offsets of `nr`, `arch` and the low and high words of the arguments.
    let (nr, arch, arg0, arg0_high, arg1) = (0, 4, 16, 20, 24);
    let (mut steps, mut len) = ([deny; 128], 0);
    let mut push = |next: &[libc::sock_filter]| {
        steps[len..len + next.len()].copy_from_slice(next);
        len += next.len();
    };
    push(&[load(arch), jeq(AUDIT_ARCH, 1, 0), deny, load(nr)]);
    push(&[step(0x35, 0x4000_0000, 0, 1), deny]); // nr >= the x32 bit
    for &call in REFUSED {
        push(&[only(call, 1), deny]);
    }
    push(&[
        only(libc::SYS_prlimit64, 5),
        load(arg0),
        jeq(0, 1, 0),
        jeq(pid, 0, 1),
        allow,
        deny,
        only(libc::SYS_tgkill, 6),
        load(arg0),
        jeq(pid, 0, 3),
        load(arg0_high),
        jeq(0, 0, 1),
        allow,
        deny,
        only(libc::SYS_socket, 4),
        load(arg0),
        jeq(libc::AF_UNIX as u32, 0, 1),
        deny,
        allow,
        // A datagram pair can still be aimed at any socket path.
        only(libc::SYS_socketpair, 6),
        load(arg1),
        step(0x54, 0xf, 0, 0), // the type without its flags
        jeq(libc::SOCK_DGRAM as u32, 1, 0),
        jeq(libc::SOCK_RAW as u32, 0, 1),
        deny,
        allow,
        only(libc::SYS_fcntl, 5),
        load(arg1),
        jeq(8, 1, 0),  // F_SETOWN
        jeq(15, 0, 1), // F_SETOWN_EX
        deny,
        allow,
        only(libc::SYS_ioctl, 6),
        load(arg1),
        jeq(0x5412, 2, 0), // TIOCSTI: typing into a terminal
        jeq(0x8901, 1, 0), // FIOSETOWN
        jeq(0x8902, 0, 1), // SIOCSPGRP
        deny,
        allow,
        allow,
    ]);
    (steps, len as u16)
}

fn check(result: libc::c_long) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Runs in the forked child: raw system calls only, no allocation, no lock.
fn enter(ruleset: i32) -> io::Result<()> {
    let zero: libc::c_ulong = 0;
    // SAFETY: system calls on plain integers and on a filter on this stack.
    unsafe {
        check(libc::setpgid(0, 0).into())?;
        let signal = libc::SIGTERM as libc::c_ulong;
        check(libc::prctl(libc::PR_SET_PDEATHSIG, signal).into())?;
        let one: libc::c_ulong = 1;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, zero, zero, zero).into())?;
        check(libc::syscall(
            libc::SYS_landlock_restrict_self,
            ruleset,
            0u32,
        ))?;
        libc::close(ruleset);
        // Nothing the adapter was started with reaches the server
        // (CLOSE_RANGE_CLOEXEC).
        check(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32))?;
        let (mut steps, len) = filter(libc::getpid() as u32);
        let program = libc::sock_fprog {
            len,
            filter: steps.as_mut_ptr(),
        };
        let mode = libc::SECCOMP_MODE_FILTER as libc::c_ulong;
        check(libc::prctl(libc::PR_SET_SECCOMP, mode, &program).into())
    }
}

/// Spawn `command`, confined to `program`, `read` and `write`.
pub fn spawn(
    mut command: Command,
    program: &Path,
    read: &[PathBuf],
    write: &[PathBuf],
    guard: &Guard,
) -> Result<std::process::Child, String> {
    let ruleset = ruleset(program, read, write, guard)?;
    let fd = ruleset.0.as_raw_fd();
    // SAFETY: `enter` is async-signal-safe.
    unsafe { command.pre_exec(move || enter(fd)) };
    // The parent's ruleset descriptor closes on return.
    command.spawn().map_err(|e| format!("cannot start: {e}"))
}
