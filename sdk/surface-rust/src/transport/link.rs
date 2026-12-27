//! The socket half of `SocketConnection`: non-blocking I/O that keeps unsent bytes.
//!
//! A runtime does not read while it runs a step, so a full socket buffer is not a
//! lost link. Like the Python and Go transports, this one gives up only after 3 s
//! without write progress, and keeps reading meanwhile: a runtime that is blocked
//! writing to us does not read what we write to it.

use super::{FrameDecoder, QUEUE_BOUND, valid_size};
use coglet_types::Value;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// How long one call may spend writing before the caller gets control back.
const FLUSH_SLICE: Duration = Duration::from_millis(100);
/// How long `receive` waits for the peer to say something.
const READ_WAIT: Duration = Duration::from_millis(50);
const STALL_LIMIT: Duration = Duration::from_secs(3);

struct Pending {
    /// Length prefix and body.
    wire: Vec<u8>,
    /// An observation that must not be sent once its grant is gone.
    private: bool,
    /// A grant or capability statement, which a kill makes void.
    authority: bool,
}

pub(super) struct Link {
    stream: UnixStream,
    decoder: FrameDecoder,
    /// Read, but not yet given to the peer.
    received: VecDeque<Vec<u8>>,
    output: VecDeque<Pending>,
    /// Bytes of the first output frame already written.
    sent: usize,
    /// Last write progress, while output is pending.
    stalled: Option<Instant>,
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let entries = value.as_map()?;
    let entry = entries.iter().find(|(k, _)| k.as_text() == Some(name));
    entry.map(|(_, v)| v)
}

fn retry(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

impl Link {
    pub(super) fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            decoder: FrameDecoder::default(),
            received: VecDeque::new(),
            output: VecDeque::new(),
            sent: 0,
            stalled: None,
        }
    }

    /// Queues one batch from the peer, first dropping what it revokes from the
    /// backlog. Writes nothing: the caller decides when.
    pub(super) fn queue(&mut self, frames: Vec<Vec<u8>>) -> Result<(), String> {
        // Check the entire batch before queueing any of it.
        for frame in &frames {
            valid_size(frame.len()).map_err(|e| e.to_string())?;
        }
        let (mut grants, mut kill) = (false, false);
        let mut batch = Vec::with_capacity(frames.len());
        for body in frames {
            let message = coglet_types::decode_profile(&body).ok();
            let message = message.as_ref();
            let kind = message
                .and_then(|m| field(m, "type"))
                .and_then(Value::as_text);
            grants |= kind == Some("grants");
            kill |= kind == Some("kill");
            let outcome = message
                .and_then(|m| field(m, "body"))
                .and_then(|b| field(b, "kind"))
                .and_then(Value::as_text)
                == Some("action.outcome");
            let private = kind == Some("read_reply") || (kind == Some("event") && !outcome);
            let authority = matches!(kind, Some("grants" | "capabilities"));
            let mut wire = (body.len() as u32).to_be_bytes().to_vec();
            wire.extend_from_slice(&body);
            batch.push(Pending {
                wire,
                private,
                authority,
            });
        }
        // As in Python and Go, what an earlier batch left unsent does not outlive
        // a new grant snapshot or a kill. A frame cannot be taken back half sent.
        let revoked = |p: &Pending| (grants || kill) && (p.private || (kill && p.authority));
        if self.sent > 0 && self.output.front().is_some_and(revoked) {
            return Err("revoked partial private frame".into());
        }
        // The bound applies to what remains after that.
        let remaining = self.output.iter().filter(|p| !revoked(p)).count();
        if batch.len() > QUEUE_BOUND.saturating_sub(remaining) {
            return Err("resource_exhausted: control queue".into());
        }
        self.output.retain(|p| !revoked(p));
        self.output.extend(batch);
        if !self.output.is_empty() {
            self.stalled.get_or_insert_with(Instant::now);
        }
        Ok(())
    }

    /// How long the next replies may wait for room: not at all if something is
    /// queued already, so that a stalled peer does not cost each of them a wait.
    pub(super) fn reply_slice(&self) -> Duration {
        if self.output.is_empty() {
            FLUSH_SLICE
        } else {
            Duration::ZERO
        }
    }

    pub(super) fn flush(&mut self) -> Result<(), String> {
        self.flush_within(FLUSH_SLICE)
    }

    /// Writes pending output until the socket is full for `slice`, reading
    /// meanwhile. What is left
    /// stays queued; no progress for `STALL_LIMIT` is an error.
    pub(super) fn flush_within(&mut self, slice: Duration) -> Result<(), String> {
        let started = Instant::now();
        let mut open = true;
        while !self.output.is_empty() {
            let left = slice.saturating_sub(started.elapsed());
            let reading = open && self.received.len() < QUEUE_BOUND;
            let (readable, writable) = self.ready(reading, true, left)?;
            let mut progressed = false;
            if writable && let Some(front) = self.output.front() {
                match self.stream.write(&front.wire[self.sent..]) {
                    Ok(0) => return Err("closed: write".into()),
                    Ok(n) => {
                        self.sent += n;
                        if self.sent == front.wire.len() {
                            self.output.pop_front();
                            self.sent = 0;
                        }
                        self.stalled = Some(Instant::now());
                        progressed = true;
                    }
                    Err(e) if retry(&e) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            if readable {
                // EOF is reported by `receive`, after the frames read before it.
                open = self.read()?;
            }
            if left.is_zero() && !progressed {
                break;
            }
        }
        if self.output.is_empty() {
            self.stalled = None;
        } else if self.stalled.is_some_and(|at| at.elapsed() >= STALL_LIMIT) {
            return Err("blocked peer output".into());
        }
        Ok(())
    }

    /// One read, waiting briefly if there is nothing else to do.
    pub(super) fn receive(&mut self) -> Result<(), String> {
        if self.received.len() >= QUEUE_BOUND {
            return Ok(());
        }
        let wait = if self.received.is_empty() && self.output.is_empty() {
            READ_WAIT
        } else {
            Duration::ZERO
        };
        if self.ready(true, false, wait)?.0 && !self.read()? && self.received.is_empty() {
            self.decoder.finish().map_err(|e| e.to_string())?;
            return Err("closed: EOF".into());
        }
        Ok(())
    }

    /// How many received frames are waiting for the peer.
    pub(super) fn waiting(&self) -> usize {
        self.received.len()
    }

    /// The next received frame, unless its replies should wait for the output
    /// queue to drain.
    pub(super) fn next_frame(&mut self) -> Option<Vec<u8>> {
        if self.output.len() >= QUEUE_BOUND / 2 {
            return None;
        }
        self.received.pop_front()
    }

    pub(super) fn close(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        self.received.clear();
        self.output.clear();
        self.sent = 0;
        self.stalled = None;
    }

    /// Returns false at EOF.
    fn read(&mut self) -> Result<bool, String> {
        let mut buffer = [0; 8192];
        match self.stream.read(&mut buffer) {
            Ok(0) => return Ok(false),
            Ok(n) => {
                let frames = self.decoder.push(&buffer[..n]);
                self.received.extend(frames.map_err(|e| e.to_string())?);
            }
            Err(e) if retry(&e) => {}
            Err(e) => return Err(e.to_string()),
        }
        Ok(true)
    }

    /// Waits for readiness. Hangup and error count as ready, so that the
    /// following read or write reports them.
    fn ready(&self, read: bool, write: bool, wait: Duration) -> Result<(bool, bool), String> {
        let mut events = 0;
        if read {
            events |= libc::POLLIN;
        }
        if write {
            events |= libc::POLLOUT;
        }
        let mut fd = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events,
            revents: 0,
        };
        let millis = wait.as_micros().div_ceil(1_000) as libc::c_int;
        // SAFETY: one valid, exclusively borrowed pollfd for the duration of the call.
        if unsafe { libc::poll(&mut fd, 1, millis) } < 0 {
            let e = io::Error::last_os_error();
            return if retry(&e) {
                Ok((false, false))
            } else {
                Err(e.to_string())
            };
        }
        let failed = fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
        Ok((
            read && (failed || fd.revents & libc::POLLIN != 0),
            write && (failed || fd.revents & libc::POLLOUT != 0),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ControlPeer, MAX_FRAME, SocketConnection, read_frame, write_frame};
    use super::*;

    fn message(kind: &str, event: &str) -> Vec<u8> {
        let text = |s: &str| Value::Text(s.into());
        let body = Value::Map(vec![(text("kind"), text(event))]);
        coglet_types::encode_profile(&Value::Map(vec![
            (text("type"), text(kind)),
            (text("body"), body),
        ]))
        .unwrap()
    }

    /// A link whose peer is not reading, with one frame half sent.
    fn stalled() -> (Link, UnixStream) {
        let (stream, peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut link = Link::new(stream);
        link.queue(vec![vec![7; MAX_FRAME]]).unwrap();
        link.flush().unwrap();
        assert_eq!(link.output.len(), 1);
        (link, peer)
    }

    fn drain(mut link: Link, mut peer: UnixStream) -> Vec<Vec<u8>> {
        let reader = std::thread::spawn(move || {
            std::iter::from_fn(|| read_frame(&mut peer).unwrap()).collect::<Vec<_>>()
        });
        while !link.output.is_empty() {
            link.flush().unwrap();
        }
        drop(link);
        reader.join().unwrap()
    }

    #[test]
    fn a_later_grant_or_kill_drops_what_it_revokes_from_the_backlog() {
        let held = [
            message("capabilities", ""),
            message("grants", ""),
            message("event", "speech.heard"),
            message("read_reply", ""),
            message("event", "action.outcome"),
            message("health", ""),
        ];
        for (next, kept) in [("grants", &[0, 1, 4, 5][..]), ("kill", &[4, 5][..])] {
            let (mut link, peer) = stalled();
            link.queue(held.to_vec()).unwrap();
            link.queue(vec![message(next, "")]).unwrap();
            let mut expected = vec![vec![7; MAX_FRAME]];
            expected.extend(kept.iter().map(|&i| held[i].clone()));
            expected.push(message(next, ""));
            assert_eq!(drain(link, peer), expected, "{next}");
        }
    }

    #[test]
    fn a_revoked_half_sent_frame_ends_the_link() {
        let (mut link, _peer) = stalled();
        link.output[0].private = true;
        let error = link.queue(vec![message("kill", "")]).unwrap_err();
        assert!(error.contains("revoked partial"), "{error}");
    }

    #[test]
    fn a_full_backlog_of_revoked_frames_makes_room_for_the_revocation() {
        for next in ["grants", "kill"] {
            let (mut link, peer) = stalled();
            let event = message("event", "speech.heard");
            link.queue(vec![event; QUEUE_BOUND - 1]).unwrap();
            assert_eq!(link.output.len(), QUEUE_BOUND);
            link.queue(vec![message(next, "")]).unwrap();
            let expected = vec![vec![7; MAX_FRAME], message(next, "")];
            assert_eq!(drain(link, peer), expected, "{next}");
        }
    }

    /// Answers each frame with health; the first tick reports a kill.
    struct Killing(bool);
    impl ControlPeer for Killing {
        fn start(&mut self) -> Result<Vec<Vec<u8>>, String> {
            Ok(vec![])
        }
        fn receive(&mut self, _: &[u8], _: u64) -> Result<Vec<Vec<u8>>, String> {
            Ok(vec![message("health", "")])
        }
        fn tick(&mut self, _: u64) -> Result<Vec<Vec<u8>>, String> {
            let first = !std::mem::replace(&mut self.0, true);
            Ok(first.then(|| message("kill", "")).into_iter().collect())
        }
        fn disconnect(&mut self, _: u64) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn the_tick_revokes_the_backlog_before_any_of_it_is_written() {
        let (stream, mut runtime) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut link = Link::new(stream);
        let private = vec![message("event", "speech.heard"), message("read_reply", "")];
        link.queue(private).unwrap();
        let mut surface = SocketConnection {
            link,
            peer: Killing(false),
            now: 0,
            last_valid: 0,
            closed: false,
        };
        write_frame(&mut runtime, &message("health", "")).unwrap();
        surface.poll(1).unwrap();
        drop(surface);
        let sent: Vec<_> = std::iter::from_fn(|| read_frame(&mut runtime).unwrap()).collect();
        assert_eq!(sent, [message("health", ""), message("kill", "")]);
    }
}
