//! Finite SDK socket driver with write-half-close then EOF drain. Closing both
//! directions while the runtime emits periodic health can cause a teardown-only
//! BrokenPipe; do not normalize that failure or race it against qualification.
use coglet_surface_rust::{
    ControlPeer, Surface,
    transport::{FrameDecoder, write_frame},
};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn authenticated_uid(stream: &UnixStream, expected: u32) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let uid = {
        let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: kernel receives a valid socket FD and aligned writable output.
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
            return Err("SDK peer credential lookup".into());
        }
        // SAFETY: successful getsockopt returned the complete object.
        unsafe { cred.assume_init() }.uid
    };
    #[cfg(not(target_os = "linux"))]
    let uid = {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid socket FD and writable UID/GID outputs.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err("SDK peer credential lookup".into());
        }
        uid
    };
    if uid != expected {
        return Err("SDK runtime UID mismatch".into());
    }
    Ok(())
}
fn send(stream: &mut UnixStream, frames: Vec<Vec<u8>>) -> Result<(), String> {
    for frame in frames {
        write_frame(stream, &frame).map_err(|e| e.to_string())?;
    }
    stream.flush().map_err(|e| e.to_string())
}
pub fn connect(path: &Path, uid: u32) -> Result<UnixStream, String> {
    let stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
    authenticated_uid(&stream, uid)?;
    Ok(stream)
}

pub fn drive(
    mut stream: UnixStream,
    mut peer: Surface,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_millis(50)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    send(&mut stream, peer.start()?)?;
    let mut decoder = FrameDecoder::default();
    let mut buffer = [0; 8192];
    while !stop.load(Ordering::Acquire) {
        match stream.read(&mut buffer) {
            Ok(0) => return Err("SDK socket closed before intentional retirement".into()),
            Ok(n) => {
                for frame in decoder.push(&buffer[..n]).map_err(|e| e.to_string())? {
                    send(&mut stream, peer.receive(&frame, 0)?)?;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e.to_string()),
        }
        send(&mut stream, peer.tick(0)?)?;
    }
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if Instant::now() >= deadline {
            return Err("SDK runtime EOF drain timed out".into());
        }
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                for frame in decoder.push(&buffer[..n]).map_err(|e| e.to_string())? {
                    let frame: Value = coglet_types::decode_profile(&frame)
                        .map_err(|e| e.to_string())?
                        .deserialized()
                        .map_err(|e| e.to_string())?;
                    if frame["type"] != "health" {
                        return Err(format!(
                            "unexpected runtime frame after effects retired: {frame}"
                        ));
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    decoder.finish().map_err(|e| e.to_string())?;
    peer.disconnect(0)
}
