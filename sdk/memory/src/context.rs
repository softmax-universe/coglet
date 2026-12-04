//! Additive, opt-in context admission. No changes to fast-loop State or guest ABI.
//! Logical time is injected in milliseconds. Expiry removes conversational text,
//! never the target dependency union. This is not a disclosure/authorization gate.
use crate::sleep::{Dependency, Error, union};

pub const HOUR_MS: u64 = 60 * 60 * 1000;
pub const MAX_SUMMARY_CHARS: usize = 6000;
pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;
pub const MAX_POLICY_CHARS: usize = 60_000;
pub const MAX_POLICY_BYTES: usize = 192 * 1024;
pub const MAX_EPHEMERAL_CHARS: usize = 12_000;
pub const MAX_EPHEMERAL_BYTES: usize = 32 * 1024;
pub const MAX_EPHEMERAL_LINES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    StaticSummary,
    CompiledPolicy,
}
/// Admission only; this does not compile, install, rewrite or execute a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedText(String);
impl BoundedText {
    pub fn new(kind: TextKind, text: impl Into<String>) -> Result<Self, Error> {
        let text = text.into();
        let (bytes, chars) = match kind {
            TextKind::StaticSummary => (MAX_SUMMARY_BYTES, MAX_SUMMARY_CHARS),
            TextKind::CompiledPolicy => (MAX_POLICY_BYTES, MAX_POLICY_CHARS),
        };
        if text.len() > bytes {
            return Err(Error::Limit("context bytes"));
        }
        if text.chars().count() > chars {
            return Err(Error::Limit("context chars"));
        }
        Ok(Self(text))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Prompt,
    Factory,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    at: u64,
    text: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextView {
    lines: Vec<String>,
    dependencies: Vec<Dependency>,
}
impl ContextView {
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
    pub fn dependencies(&self) -> &[Dependency] {
        &self.dependencies
    }
}
/// A bounded, single-target conversation buffer. Supply full historical target
/// dependencies, not just the lines' sources. Adding newly readable sources must
/// widen that set first. No method permits narrowing, including after TTL expiry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralLines {
    lines: Vec<Line>,
    dependencies: Vec<Dependency>,
    last_ms: Option<u64>,
}
impl EphemeralLines {
    pub fn new(dependencies: Vec<Dependency>) -> Result<Self, Error> {
        let dependencies = union(dependencies)?;
        if dependencies.is_empty() {
            return Err(Error::UnknownProvenance);
        }
        Ok(Self {
            lines: vec![],
            dependencies,
            last_ms: None,
        })
    }
    pub fn add_dependencies(&mut self, dependencies: Vec<Dependency>) -> Result<(), Error> {
        self.dependencies = union(self.dependencies.iter().cloned().chain(dependencies))?;
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.lines.len()
    }
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
    fn check_clock(&self, now_ms: u64) -> Result<(), Error> {
        if self.last_ms.is_some_and(|last| now_ms < last) {
            return Err(Error::ClockRegressed);
        }
        Ok(())
    }
    /// Refuse atomically instead of silently evicting still-live lines. Prune
    /// expired (>=3h) lines on successful admission or view. Allocation is bounded
    /// by the injected string and at most 256 retained lines.
    pub fn push(&mut self, now_ms: u64, text: &str) -> Result<(), Error> {
        self.check_clock(now_ms)?;
        if text.len() > MAX_EPHEMERAL_BYTES {
            return Err(Error::Limit("context bytes"));
        }
        let mut bytes = text.len();
        let mut chars = text.chars().count();
        let mut count = 1;
        for line in self
            .lines
            .iter()
            .filter(|line| now_ms - line.at < 3 * HOUR_MS)
        {
            bytes += line.text.len();
            chars += line.text.chars().count();
            count += 1;
        }
        if bytes > MAX_EPHEMERAL_BYTES {
            return Err(Error::Limit("context bytes"));
        }
        if chars > MAX_EPHEMERAL_CHARS {
            return Err(Error::Limit("context chars"));
        }
        if count > MAX_EPHEMERAL_LINES {
            return Err(Error::Limit("context lines"));
        }
        self.lines.retain(|line| now_ms - line.at < 3 * HOUR_MS);
        self.lines.push(Line {
            at: now_ms,
            text: text.into(),
        });
        self.last_ms = Some(now_ms);
        Ok(())
    }
    /// Exact TTL boundaries are exclusive: age==1h is absent from prompt and
    /// age==3h is absent from Factory and physically removed. No wall-clock I/O.
    pub fn view(&mut self, now_ms: u64, audience: Audience) -> Result<ContextView, Error> {
        self.check_clock(now_ms)?;
        self.lines.retain(|line| now_ms - line.at < 3 * HOUR_MS);
        self.last_ms = Some(now_ms);
        let ttl = match audience {
            Audience::Prompt => HOUR_MS,
            Audience::Factory => 3 * HOUR_MS,
        };
        Ok(ContextView {
            lines: self
                .lines
                .iter()
                .filter(|line| now_ms - line.at < ttl)
                .map(|line| line.text.clone())
                .collect(),
            dependencies: self.dependencies.clone(),
        })
    }
}
