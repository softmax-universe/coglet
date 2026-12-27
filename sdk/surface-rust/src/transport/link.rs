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

    /// Queues one batch from the peer and writes as much as the socket takes.
    /// Waits for room only if nothing was queued already, so that a stalled peer
    /// does not cost every reply another wait.
    pub(super) fn write(&mut self, frames: Vec<Vec<u8>>) -> Result<(), String> {
        let wait = if self.output.is_empty() {
            FLUSH_SLICE
        } else {
            Duration::ZERO
        };
        self.queue(frames)?;
        self.flush_within(wait)
    }

    pub(super) fn queue(&mut self, frames: Vec<Vec<u8>>) -> Result<(), String> {
        if frames.len() > QUEUE_BOUND.saturating_sub(self.output.len()) {
            return Err("resource_exhausted: control queue".into());
        }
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
        if grants || kill {
            let revoked = |p: &Pending| p.private || (kill && p.authority);
            if self.sent > 0 && self.output.front().is_some_and(revoked) {
                return Err("revoked partial private frame".into());
            }
            self.output.retain(|p| !revoked(p));
        }
        self.output.extend(batch);
        if !self.output.is_empty() {
            self.stalled.get_or_insert_with(Instant::now);
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> Result<(), String> {
        self.flush_within(FLUSH_SLICE)
    }

    /// Writes pending output for about `slice`, reading meanwhile. What is left
    /// stays queued; no progress for `STALL_LIMIT` is an error.
    fn flush_within(&mut self, slice: Duration) -> Result<(), String> {
        let started = Instant::now();
        let mut open = true;
        while !self.output.is_empty() {
            let left = slice.saturating_sub(started.elapsed());
            let reading = open && self.received.len() < QUEUE_BOUND;
            let (readable, writable) = self.ready(reading, true, left)?;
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
                    }
                    Err(e) if retry(&e) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            if readable {
                // EOF is reported by `receive`, after the frames read before it.
                open = self.read()?;
            }
            if left.is_zero() {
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
    use super::super::{MAX_FRAME, read_frame};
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
        link.write(vec![vec![7; MAX_FRAME]]).unwrap();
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
            link.write(held.to_vec()).unwrap();
            link.write(vec![message(next, "")]).unwrap();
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
        let error = link.write(vec![message("kill", "")]).unwrap_err();
        assert!(error.contains("revoked partial"), "{error}");
    }
}
