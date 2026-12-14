//! Sole inherited original-control dispatcher. No listener, reconnect or adoption.
use super::browser_original_control::NativeBrowserChildControl;
use crate::Result;
use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};
const MAX: usize = 1_048_577; // one operation byte + original request
const FRAME_BUDGET: Duration = Duration::from_millis(500);

fn prepare_inherited_stream(stream: &UnixStream) -> Result<()> {
    // posix_spawn dup2 clears CLOEXEC on the destination (production fd 5).
    // Restore it before dispatch so later exec children cannot retain custody.
    let fd = stream.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err("unavailable: original control descriptor flags".into());
    }
    stream
        .set_nonblocking(true)
        .map_err(|_| "unavailable".into())
}

fn wait(stream: &UnixStream, events: i16, until: Option<Instant>) -> Result<()> {
    if until.is_some_and(|t| Instant::now() >= t) {
        return Err("unavailable: original control expired".into());
    }
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut fd, 1, 5) };
    if rc < 0 && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
        return Err("unavailable: original control poll".into());
    }
    Ok(())
}
fn read_frame(stream: &mut UnixStream, mut alive: impl FnMut() -> bool) -> Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    let mut until = None;
    loop {
        if !alive() {
            return Err("unavailable: original owner fenced".into());
        }
        let target = if data.len() < 4 {
            4
        } else {
            let length = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
            if !(1..=MAX).contains(&length) {
                return Err("invalid_argument".into());
            }
            4 + length
        };
        if data.len() == target && target > 4 {
            return Ok(Some(data.split_off(4)));
        }
        let mut bytes = [0; 8192];
        let n = bytes.len().min(target - data.len());
        match stream.read(&mut bytes[..n]) {
            Ok(0) if data.is_empty() => return Ok(None),
            Ok(0) => return Err("unavailable: partial original control EOF".into()),
            Ok(n) => {
                until.get_or_insert_with(|| Instant::now() + FRAME_BUDGET);
                data.extend_from_slice(&bytes[..n]);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                wait(stream, libc::POLLIN, until)?;
            }
            Err(_) => return Err("unavailable: original control read".into()),
        }
        if until.is_some_and(|t| Instant::now() >= t) {
            return Err("unavailable: partial original control expired".into());
        }
    }
}
fn write_reply(stream: &mut UnixStream, reply: &[u8]) -> Result<()> {
    if reply.is_empty() || reply.len() > 16_384 {
        return Err("resource_exhausted".into());
    }
    let bytes = [(reply.len() as u32).to_be_bytes().as_slice(), reply].concat();
    let until = Instant::now() + FRAME_BUDGET;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if Instant::now() >= until {
            return Err("unavailable: original control reply expired".into());
        }
        match stream.write(&bytes[cursor..]) {
            Ok(0) => return Err("unavailable: original control closed".into()),
            Ok(n) => cursor += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                wait(stream, libc::POLLOUT, Some(until))?;
            }
            Err(_) => return Err("unavailable: original control write".into()),
        }
    }
    Ok(())
}
impl NativeBrowserChildControl {
    /// Consume the original inherited anonymous socketpair endpoint once. The
    /// trusted process supervisor must create/transfer it at spawn, not accept a
    /// wire pathname/descriptor. UID is supplementary, never browser enrollment.
    /// R replies only after actual recipient consumption; F replies after the
    /// synchronous provider/session fence. Any error/EOF drops this owner and
    /// fences unsent ciphertext. No descriptor or pointer is returned to the app.
    pub fn serve(mut self, mut stream: UnixStream) -> Result<()> {
        prepare_inherited_stream(&stream)?;
        if !stream.local_addr().is_ok_and(|a| a.is_unnamed())
            || !stream.peer_addr().is_ok_and(|a| a.is_unnamed())
            || crate::socket::peer_uid(&stream)? != unsafe { libc::geteuid() }
        {
            return Err("permission_denied: inherited original control required".into());
        }
        while let Some(frame) = read_frame(&mut stream, || !self.is_fenced())? {
            match frame.as_slice() {
                [b'R', input @ ..] => write_reply(&mut stream, &self.request(input)?)?,
                [b'F'] => {
                    self.fence();
                    write_reply(&mut stream, b"F")?;
                    return Ok(());
                }
                _ => return Err("invalid_argument".into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inherited_original_control_is_closed_in_exec_child() {
        const KEY: &str = "COGLET_TEST_ORIGINAL_CONTROL_FD";
        if let Ok(value) = std::env::var(KEY) {
            let fd: i32 = value.parse().unwrap();
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::EBADF)
            );
            return;
        }
        use std::os::fd::FromRawFd;
        let (_parent, original) = UnixStream::pair().unwrap();
        // Model spawn's dup2 destination: a real socket with CLOEXEC cleared.
        let fd = unsafe { libc::fcntl(original.as_raw_fd(), libc::F_DUPFD, 64) };
        assert!(fd >= 64);
        let inherited = unsafe { UnixStream::from_raw_fd(fd) };
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC,
            0
        );
        prepare_inherited_stream(&inherited).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "execution::browser_child_control::tests::inherited_original_control_is_closed_in_exec_child", "--nocapture"])
            .env(KEY, fd.to_string())
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    #[test]
    fn original_control_partial_and_oversized_frames_refuse() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        client.write_all(&((MAX + 1) as u32).to_be_bytes()).unwrap();
        assert!(read_frame(&mut server, || true).is_err());
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        client.write_all(&[0, 0]).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(read_frame(&mut server, || true).is_err());
    }
    #[test]
    fn original_control_exact_frames_preserve_fifo_and_fence_marker() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        client
            .write_all(&[0, 0, 0, 2, b'R', b'x', 0, 0, 0, 1, b'F'])
            .unwrap();
        assert_eq!(read_frame(&mut server, || true).unwrap().unwrap(), b"Rx");
        assert_eq!(read_frame(&mut server, || true).unwrap().unwrap(), b"F");
        write_reply(&mut server, b"null").unwrap();
        let mut actual = [0; 8];
        client.read_exact(&mut actual).unwrap();
        assert_eq!(&actual, b"\0\0\0\x04null");
    }
}
