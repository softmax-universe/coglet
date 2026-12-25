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
        let prompt = prompt(r, code);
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

/// Text in any script stays readable; control, format, bidi and other invisible
/// characters are shown as escapes.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.escape_debug() {
        // Printable to `escape_debug`, yet they draw nothing.
        if matches!(c, '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}'
            | '\u{e0000}'..='\u{e0fff}')
        {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

fn prompt(r: &Request, code: &str) -> String {
    let server = visible(&r.server);
    let account = visible(r.account.as_deref().unwrap_or("(none)"));
    let tool = visible(&r.tool);
    let summary = visible(&r.summary);
    let args = visible(&r.args);
    // The last line names the target again: long arguments scroll the first away.
    format!(
        "\nMCP write approval\n  server:  {server}\n  account: {account}\n  tool:    {tool}\n  \
         summary: {summary}\n  args:    {args}\n\
         Type {code} to approve {tool} on {server} (account {account}), anything else to refuse: "
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn any_script_is_readable_and_hidden_characters_are_not() {
        let request = super::Request {
            server: "mail".into(),
            account: None,
            tool: "send".into(),
            summary: "Привет, café 日本".into(),
            args: "a\u{202e}b\u{200b}c\u{2066}d\ne\u{9b}f\u{fe0f}g\u{e0101}h\u{3164}".into(),
        };
        let prompt = super::prompt(&request, "abc123");
        assert!(prompt.contains("Привет, café 日本"), "{prompt}");
        let shown = r"a\u{202e}b\u{200b}c\u{2066}d\ne\u{9b}f\u{fe0f}g\u{e0101}h\u{3164}";
        assert!(prompt.contains(shown), "{prompt}");
    }

    #[test]
    fn the_line_asking_for_the_code_names_the_target() {
        let request = super::Request {
            server: "mail".into(),
            account: Some("work".into()),
            tool: "send\u{1b}".into(),
            summary: "s".into(),
            args: "a".repeat(65_536),
        };
        let prompt = super::prompt(&request, "abc123");
        assert_eq!(
            prompt.lines().last().unwrap(),
            "Type abc123 to approve send\\u{1b} on mail (account work), anything else to refuse: "
        );
    }
}
