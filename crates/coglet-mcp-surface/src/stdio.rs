//! A supervised local server: newline-delimited JSON-RPC over pipes, scrubbed
//! environment, and stdin EOF as the shutdown signal.
use crate::rpc::{self, Error, Incoming, MAX_MESSAGE, Wire};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

pub struct Server {
    child: Child,
    input: Option<Sender<Vec<u8>>>,
    output: Receiver<Value>,
    next: u64,
    changed: bool,
}

impl Server {
    /// The caller has already verified the executable against its allowlist pin.
    pub fn spawn(
        command: &Path,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<Self, Error> {
        let broken = |e: std::io::Error| Error::Broken(e.to_string());
        let mut spawn = Command::new(command);
        spawn
            .args(args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Server logs may carry secrets; they are not ours to store.
            .stderr(Stdio::null());
        // A new session: no controlling terminal to spoof or inject into the
        // operator approval prompt, and its own process group to reap.
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            spawn.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        };
        let mut child = spawn.spawn().map_err(broken)?;
        let (mut stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let (input, lines) = channel::<Vec<u8>>();
        let (messages, output) = sync_channel(64);
        std::thread::spawn(move || {
            for line in lines {
                let Some(pipe) = stdin.as_mut() else { break };
                if pipe.write_all(&line).and_then(|()| pipe.flush()).is_err() {
                    break;
                }
            }
            // Dropping stdin here is the clean shutdown signal.
        });
        std::thread::spawn(move || {
            let Some(stdout) = stdout else { return };
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                let read = (&mut reader)
                    .take(MAX_MESSAGE as u64 + 1)
                    .read_until(b'\n', &mut line);
                if !matches!(read, Ok(n) if n > 0) || line.last() != Some(&b'\n') {
                    break;
                }
                let Ok(value) = serde_json::from_slice(&line) else {
                    break;
                };
                if messages.send(value).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            output,
            next: 0,
            changed: false,
        })
    }

    fn send(&self, message: &Value) -> Result<(), Error> {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        self.input
            .as_ref()
            .and_then(|input| input.send(line).ok())
            .ok_or_else(|| Error::Broken("server input closed".into()))
    }

    /// Returns the response to `want`, handling everything else.
    fn handle(&mut self, message: Value, want: Option<u64>) -> Option<Result<Value, Error>> {
        match rpc::classify(message) {
            Incoming::Response(id, result) if id.is_some() && id == want => return Some(result),
            Incoming::Request(reply) => {
                let _ = self.send(&reply);
            }
            Incoming::ListChanged => self.changed = true,
            _ => {}
        }
        None
    }
}

impl Wire for Server {
    fn start(&mut self, method: &str, params: Value) -> Result<u64, Error> {
        self.next += 1;
        self.send(&rpc::request(self.next, method, params))?;
        Ok(self.next)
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
            match self.output.recv_timeout(Duration::from_millis(20)) {
                Ok(message) => {
                    if let Some(result) = self.handle(message, Some(id)) {
                        return result;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::Broken("server closed its output".into()));
                }
            }
        }
    }

    fn notify(&mut self, method: &str, _: Instant) -> Result<(), Error> {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
    }

    fn drain(&mut self) -> bool {
        // Bounded, so a chatty server cannot hold the caller.
        for _ in 0..256 {
            match self.output.try_recv() {
                Ok(message) => {
                    self.handle(message, None);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        true
    }

    fn take_list_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

/// Whether the child has exited, leaving it unreaped so its group id stays ours.
fn exited(pid: u32) -> bool {
    // SAFETY: a zeroed siginfo_t is valid, and waitid only writes into it.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) != 0 || info.si_pid() != 0
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.input = None;
        // Unblock a reader stuck on a full queue.
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            while self.output.try_recv().is_ok() {}
            if exited(self.child.id()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // Also after a clean exit: a wrapper may leave its own children behind.
        // SAFETY: the unreaped child leads its own process group.
        unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_exit_still_reaps_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived");
        let script = "(sleep 1; : > \"$MARKER\") </dev/null >/dev/null 2>&1 & echo '{}'; read -r _";
        let env = BTreeMap::from([
            ("PATH".to_owned(), "/bin:/usr/bin".to_owned()),
            ("MARKER".to_owned(), marker.display().to_string()),
        ]);
        let args = ["-c".to_owned(), script.to_owned()];
        let server = Server::spawn(Path::new("/bin/sh"), &args, &env).unwrap();
        server.output.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(server);
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists());
    }
}
