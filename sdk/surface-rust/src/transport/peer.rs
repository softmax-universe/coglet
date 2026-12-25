//! Kernel-supplied identity of the process on the other end of a Unix socket.
use std::io;
use std::os::unix::net::UnixStream;

pub(super) fn runtime_uid(stream: &UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: output points to correctly sized writable ucred storage; len is
        // initialized and live; getsockopt initializes storage on success.
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                credentials.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        if len as usize != std::mem::size_of::<libc::ucred>() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad peer credential size",
            ));
        }
        // SAFETY: successful getsockopt with exact ucred length initialized it.
        Ok(unsafe { credentials.assume_init() }.uid)
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        let mut uid = 0;
        let mut gid = 0;
        // SAFETY: both output pointers reference live uid_t/gid_t storage.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    {
        let _ = stream;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "peer credentials unavailable",
        ))
    }
}

/// PID of the process that owns the other end, from the kernel.
pub(super) fn peer_pid(stream: &UnixStream) -> io::Result<u32> {
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    {
        use std::os::fd::AsRawFd;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let (level, name, mut value) = (
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            libc::ucred {
                pid: 0,
                uid: 0,
                gid: 0,
            },
        );
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let (level, name, mut value) = (libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0 as libc::pid_t);
        let size = std::mem::size_of_val(&value) as libc::socklen_t;
        let mut len = size;
        // SAFETY: value is live writable storage of exactly len bytes.
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                level,
                name,
                (&raw mut value).cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let pid = value.pid;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let pid = value;
        u32::try_from(pid)
            .ok()
            .filter(|pid| len == size && *pid != 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad peer pid"))
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        let _ = stream;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "peer pid unavailable",
        ))
    }
}
