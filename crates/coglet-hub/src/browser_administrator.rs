//! Private spawn-time administrator IPC, NOT a native/browser/provider ingress.
//! Parent creates a THIRD anonymous socketpair, passes child endpoint as fd7,
//! retains its peer for this original child only, and never reconnects it.
//! Newline JSON, <=1024 bytes excluding newline; one in-flight request/reply.
//! `pending`, `execution` and `disclosure` are the only operations. Decisions
//! contain exactly `request` (32 lowercase hex) and `allow` (boolean). No args,
//! destinations, assignments, credentials or pointers cross this boundary.
//! Positive ack means synchronous supervisor application, not effect completion.
use super::{BrowserInstalledSupervisor, Result, denied};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const MAX_REQUEST: usize = 1024;
const MAX_REPLY: usize = 8192;
const RECORD_BUDGET: Duration = Duration::from_secs(1);

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Pending {},
    Execution { request: String, allow: bool },
    Disclosure { request: String, allow: bool },
}
impl Request {
    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_REQUEST
            || bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
        {
            return Err(denied());
        }
        // Original bytes preserve duplicate keys, unlike Value round-tripping.
        let request: Self = serde_json::from_slice(bytes).map_err(|_| denied())?;
        match &request {
            Self::Execution { request, .. } | Self::Disclosure { request, .. }
                if !coglet_types_current::browser_work::hex(request, 32) =>
            {
                Err(denied())
            }
            _ => Ok(request),
        }
    }
    fn apply(self, supervisor: &mut BrowserInstalledSupervisor) -> Result<Value> {
        match self {
            Self::Pending {} => supervisor.administrator_pending().map_err(|_| denied()),
            Self::Execution { request, allow } => supervisor
                .administrator_decide(&request, false, allow)
                .map(|()| Value::Null)
                .map_err(|_| denied()),
            Self::Disclosure { request, allow } => supervisor
                .administrator_decide(&request, true, allow)
                .map(|()| Value::Null)
                .map_err(|_| denied()),
        }
    }
}

/// No worker/queue/second Store: the process loop services at most one request
/// directly against its SAME supervisor. Pending output suppresses further input.
/// Partial/stalled records and replies never renew the original one-second budget.
pub(super) struct Channel {
    socket: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    written: usize,
    record_until: Option<Instant>,
    until: Instant,
    closed: bool,
}
impl Channel {
    pub(super) fn new(socket: UnixStream, until: Instant) -> Result<Self> {
        socket.set_nonblocking(true).map_err(|_| denied())?;
        Ok(Self {
            socket,
            input: Vec::new(),
            output: Vec::new(),
            written: 0,
            record_until: None,
            until,
            closed: false,
        })
    }
    pub(super) fn poll(&mut self, supervisor: &mut BrowserInstalledSupervisor) -> Result<()> {
        self.poll_apply(|request| request.apply(supervisor))
    }
    fn poll_apply(&mut self, apply: impl FnOnce(Request) -> Result<Value>) -> Result<()> {
        if self.closed {
            return Err(denied());
        }
        let result = self.poll_inner(apply);
        if result.is_err() {
            self.closed = true;
            self.input.clear();
            self.output.clear();
            let _ = self.socket.shutdown(std::net::Shutdown::Both);
        }
        result
    }
    fn poll_inner(&mut self, apply: impl FnOnce(Request) -> Result<Value>) -> Result<()> {
        let now = Instant::now();
        if now >= self.until || self.record_until.is_some_and(|until| now >= until) {
            return Err(denied());
        }
        if self.output.is_empty() {
            // Bytewise bounded read avoids consuming a second pipelined request
            // before the first actual supervisor response has been delivered.
            for _ in 0..=MAX_REQUEST {
                let mut byte = [0];
                match self.socket.read(&mut byte) {
                    Ok(0) => return Err(denied()),
                    Ok(_) => {
                        self.record_until.get_or_insert(now + RECORD_BUDGET);
                        if byte[0] == b'\n' {
                            let request = Request::parse(&self.input)?;
                            self.input.clear();
                            // Apply synchronously BEFORE constructing any ack.
                            // The API may fail its post-application currentness
                            // check after a durable decision was applied. Never
                            // classify ANY apply error as a definitive refusal:
                            // close, retire and let the parent synchronously reap.
                            let result = apply(request)?;
                            let reply = json!({"ok":true,"result":result});
                            self.output = serde_json::to_vec(&reply).map_err(|_| denied())?;
                            if self.output.len() > MAX_REPLY {
                                return Err(denied());
                            }
                            self.output.push(b'\n');
                            break;
                        }
                        self.input.push(byte[0]);
                        if self.input.len() > MAX_REQUEST {
                            return Err(denied());
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                    Err(_) => return Err(denied()),
                }
            }
        }
        if Instant::now() >= self.until
            || self
                .record_until
                .is_some_and(|until| Instant::now() >= until)
        {
            // A slow durable apply is not permission to acknowledge a retired
            // lifetime; the process fences the supervisor on this error.
            return Err(denied());
        }
        if !self.output.is_empty() {
            // One finite write attempt. A blocked reader cannot block health or
            // retain queued consent beyond the original record/lifetime budget.
            match self.socket.write(&self.output[self.written..]) {
                Ok(0) => return Err(denied()),
                Ok(n) => self.written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(());
                }
                Err(_) => return Err(denied()),
            }
            if self.written == self.output.len() {
                self.output.clear();
                self.written = 0;
                self.record_until = None;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "browser_administrator_tests.rs"]
mod tests;
