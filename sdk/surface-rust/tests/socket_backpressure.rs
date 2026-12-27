//! A runtime does not read while it runs a step: the adapter keeps the link and
//! its unsent bytes, and gives up only after 3 s without write progress.
#![cfg(unix)]
use coglet_surface_rust::transport::{
    ControlPeer, MAX_FRAME, SocketConnection, read_frame, write_frame,
};
use std::{
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

const LARGE: u8 = 8;

/// Sends `LARGE` frames of the maximum size at its first tick, and answers each
/// received frame with its first byte.
#[derive(Default)]
struct Bulk {
    sent: bool,
    received: Vec<(u8, usize)>,
}
impl ControlPeer for Bulk {
    fn start(&mut self) -> Result<Vec<Vec<u8>>, String> {
        Ok(vec![])
    }
    fn receive(&mut self, bytes: &[u8], _: u64) -> Result<Vec<Vec<u8>>, String> {
        self.received.push((bytes[0], bytes.len()));
        Ok(vec![vec![bytes[0]]])
    }
    fn tick(&mut self, _: u64) -> Result<Vec<Vec<u8>>, String> {
        if std::mem::replace(&mut self.sent, true) {
            return Ok(vec![]);
        }
        Ok((0..LARGE).map(|i| vec![i; MAX_FRAME]).collect())
    }
    fn disconnect(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }
}

fn connect(name: &str) -> (PathBuf, SocketConnection<Bulk>, UnixStream) {
    let dir = std::env::temp_dir().join(format!("bp-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.join("control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let uid = std::fs::metadata(&socket).unwrap().uid();
    let link = SocketConnection::connect(&socket, uid, Bulk::default(), 0).unwrap();
    let (runtime, _) = listener.accept().unwrap();
    let limit = Some(Duration::from_secs(5));
    runtime.set_read_timeout(limit).unwrap();
    // The runtime's own write timeout.
    runtime
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    (dir, link, runtime)
}

#[test]
fn a_busy_runtime_gets_every_frame_whole_and_in_order_on_the_same_link() {
    let (dir, mut link, mut runtime) = connect("busy");
    let runtime = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        // Writing before reading: both sides are blocked unless the adapter reads.
        for i in 0..4 {
            write_frame(&mut runtime, &vec![100 + i; MAX_FRAME]).unwrap();
        }
        let mut large = 0;
        let mut replies = Vec::new();
        while large < LARGE || replies.len() < 4 {
            let frame = read_frame(&mut runtime).unwrap().unwrap();
            if frame.len() == 1 {
                replies.push(frame[0]);
            } else {
                assert!(frame == vec![large; MAX_FRAME], "large frame {large}");
                large += 1;
            }
        }
        assert_eq!(replies, [100, 101, 102, 103]);
        write_frame(&mut runtime, &[42]).unwrap();
        assert_eq!(read_frame(&mut runtime).unwrap(), Some(vec![42]));
        runtime // Closing here would race the adapter's last poll.
    });
    // The logical clock stands still, so only the transport's own limit applies.
    let started = Instant::now();
    while !runtime.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "adapter timeout"
        );
        link.poll(1).unwrap();
    }
    let _runtime = runtime.join().unwrap();
    let mut expected: Vec<_> = (100..104).map(|i| (i, MAX_FRAME)).collect();
    expected.push((42, 1));
    assert_eq!(link.peer().received, expected);
    drop(link);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_runtime_that_never_reads_is_disconnected_after_three_seconds() {
    let (dir, mut link, runtime) = connect("deaf");
    let started = Instant::now();
    let error = loop {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "still connected"
        );
        if let Err(error) = link.poll(1) {
            break error;
        }
    };
    assert_eq!(error, "blocked peer output");
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    assert_eq!(link.poll(1).unwrap_err(), "closed");
    drop(runtime);
    std::fs::remove_dir_all(dir).unwrap();
}
