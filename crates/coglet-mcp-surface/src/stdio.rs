//! MCP over a sandboxed child's stdin and stdout, one JSON message per line.
//! Two threads move the bytes, so a wedged server never blocks a caller.
use crate::config::{Transport, executable};
use crate::paths::Guard;
use crate::rpc::{self, Error, Incoming, MAX_MESSAGE, Wire};
mod sandbox;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

/// A line, or why no more can be read.
type Line = Result<Vec<u8>, &'static str>;

pub struct Server {
    child: Child,
    send: SyncSender<Vec<u8>>,
    lines: Receiver<Line>,
    next: u64,
    changed: bool,
    closed: bool,
}

fn write_lines(mut pipe: ChildStdin, messages: Receiver<Vec<u8>>) {
    for message in messages {
        if pipe.write_all(&message).is_err() {
            break;
        }
    }
}

fn read_lines(pipe: ChildStdout, lines: SyncSender<Line>) {
    let mut pipe = BufReader::new(pipe);
    loop {
        let mut line = Vec::new();
        let limit = MAX_MESSAGE as u64 + 1;
        let read = (&mut pipe).take(limit).read_until(b'\n', &mut line);
        let line = match read {
            Ok(0) | Err(_) => return,
            Ok(_) if line.pop() == Some(b'\n') => Ok(line),
            Ok(_) => Err("unterminated or oversized message"),
        };
        let last = line.is_err();
        if lines.send(line).is_err() || last {
            return;
        }
    }
}

impl Server {
    pub fn spawn(transport: &Transport, guard: &Guard) -> Result<Self, Error> {
        let Transport::LocalStdio {
            command: path,
            args,
            cwd,
            allow_read,
            allow_write,
            env,
        } = transport
        else {
            return Err(Error::Broken("not a local server".into()));
        };
        let program = executable(path).map_err(Error::Broken)?;
        let cwd = cwd.as_deref().unwrap_or(Path::new("/"));
        let cwd = cwd
            .canonicalize()
            .map_err(|e| Error::Broken(e.to_string()))?;
        if cwd != Path::new("/") {
            guard.check(&cwd, false).map_err(Error::Broken)?;
        }
        let mut command = Command::new(&program);
        command
            .arg0(path)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = sandbox::spawn(command, &program, allow_read, allow_write, guard)
            .map_err(Error::Broken)?;
        let pipes = (child.stdin.take(), child.stdout.take());
        let (send, messages) = sync_channel(4);
        let (found, lines) = sync_channel(4);
        // From here, dropping the server ends the child.
        let server = Self {
            child,
            send,
            lines,
            next: 0,
            changed: false,
            closed: false,
        };
        let (Some(stdin), Some(stdout)) = pipes else {
            return Err(Error::Broken("no pipes".into()));
        };
        std::thread::spawn(move || write_lines(stdin, messages));
        std::thread::spawn(move || read_lines(stdout, found));
        Ok(server)
    }

    fn queue(&mut self, message: &Value) -> Result<(), Error> {
        let mut bytes = message.to_string().into_bytes();
        bytes.push(b'\n');
        // Full means the server has stopped reading.
        self.send.try_send(bytes).map_err(|_| Error::Gone)
    }

    fn accept(&mut self, line: Line) -> Result<Incoming, Error> {
        let line = line.map_err(|why| Error::Broken(why.into()))?;
        let message = serde_json::from_slice(&line).map_err(|e| Error::Broken(e.to_string()))?;
        let incoming = rpc::classify(message);
        self.changed |= matches!(incoming, Incoming::ListChanged);
        Ok(incoming)
    }

    fn pong(&mut self, id: Value) {
        // A full queue loses the answer: nothing ever waits for room.
        let _ = self.queue(&rpc::pong(id));
    }

    /// Read what arrived while nothing was asked.
    fn drain(&mut self) {
        // Bounded, so a server that never stops talking cannot hold the worker.
        for _ in 0..64 {
            match self.lines.try_recv() {
                Ok(line) => match self.accept(line) {
                    Ok(Incoming::Ping(id)) => self.pong(id),
                    Ok(_) => {}
                    Err(_) => self.closed = true,
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.closed = true;
                    break;
                }
            }
        }
    }
}

impl Wire for Server {
    fn start(&mut self, method: &str, params: Value) -> Result<u64, Error> {
        self.next += 1;
        self.queue(&rpc::request(self.next, method, params))?;
        Ok(self.next)
    }

    fn notify(&mut self, method: &str, _: Instant, _: &dyn Fn() -> bool) -> Result<(), Error> {
        self.queue(&json!({"jsonrpc": "2.0", "method": method}))
    }

    fn wait(
        &mut self,
        id: u64,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<Value, Error> {
        loop {
            if stop() {
                return Err(Error::Stopped);
            }
            if Instant::now() >= deadline {
                return Err(Error::Expired);
            }
            match self.lines.recv_timeout(Duration::from_millis(20)) {
                Ok(line) => match self.accept(line)? {
                    Incoming::Response(found, result) if found == Some(id) => return result,
                    // Asked again: the off-switch may have come on meanwhile.
                    Incoming::Ping(ping) if !stop() => self.pong(ping),
                    _ => {}
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Gone),
            }
        }
    }

    fn take_list_changed(&mut self) -> bool {
        self.drain();
        std::mem::take(&mut self.changed)
    }

    fn closed(&self) -> bool {
        self.closed
    }
}

impl Drop for Server {
    /// Kill the whole process group and reap the child. Its pipes then end,
    /// and with them the two threads.
    fn drop(&mut self) {
        if let Ok(group) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: the child is not yet reaped, so its group id is still its.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
