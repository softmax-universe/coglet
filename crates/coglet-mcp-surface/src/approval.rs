//! The per-invocation `"person"` approval channel. Nothing is remembered.
use coglet_surface_rust::ids::random_id;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Mutex;

/// Exactly what one write will do. `args` is the scrubbed argument preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub server: String,
    pub account: Option<String>,
    pub tool: String,
    pub summary: String,
    pub args: String,
}

pub trait Approver: Send + Sync {
    /// True only if a person approved this exact invocation. Return false as
    /// soon as `expired` does.
    fn approve(&self, request: &Request, expired: &dyn Fn() -> bool) -> bool;
}

/// The default: no approval channel, so every write is refused.
pub struct Denied;
impl Approver for Denied {
    fn approve(&self, _: &Request, _: &dyn Fn() -> bool) -> bool {
        false
    }
}

/// An operator at the controlling terminal types a fresh code per invocation.
#[derive(Default)]
pub struct Tty(Mutex<()>);

impl Approver for Tty {
    fn approve(&self, r: &Request, expired: &dyn Fn() -> bool) -> bool {
        // Waiting behind another prompt still honours this request's expiry.
        let _one_at_a_time = loop {
            match self.0.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) if expired() => return false,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        };
        let (Ok(mut tty), Ok(id)) = (
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/tty"),
            random_id(),
        ) else {
            return false;
        };
        if expired() {
            return false;
        }
        let code = &id[..6];
        // escape_default keeps control and bidi characters off the terminal.
        let prompt = format!(
            "\nMCP write approval\n  server:  {}\n  account: {}\n  tool:    {}\n  summary: {}\n  args:    {}\nType {code} to approve, anything else to refuse: ",
            r.server.escape_default(),
            r.account.as_deref().unwrap_or("(none)").escape_default(),
            r.tool.escape_default(),
            r.summary.escape_default(),
            r.args.escape_default(),
        );
        // SAFETY: a valid terminal descriptor; drop anything typed before the prompt.
        unsafe { libc::tcflush(tty.as_raw_fd(), libc::TCIFLUSH) };
        if tty.write_all(prompt.as_bytes()).is_err() {
            return false;
        }
        loop {
            if expired() {
                let _ = tty.write_all(b"\nexpired; refused\n");
                return false;
            }
            let mut poll = libc::pollfd {
                fd: tty.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one live pollfd.
            match unsafe { libc::poll(&mut poll, 1, 100) } {
                0 => continue,
                1 => break,
                _ => return false,
            }
        }
        let mut line = [0; 64];
        tty.read(&mut line)
            .is_ok_and(|n| line[..n].trim_ascii() == code.as_bytes())
            && !expired()
    }
}
