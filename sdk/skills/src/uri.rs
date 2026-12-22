//! Skill URI and node command addressing: `<node_path>#<command>[<query>]`.
//!
//! Parsing is pure and fail-closed; resolution against a store lives in
//! [`crate::engine::SkillsEngine::dispatch_uri`].
//!
//! | fragment | command |
//! |---|---|
//! | `!<json object>` | run (`skill:///sys/run`) |
//! | `~<text>` | match (`skill:///sys/match`) |
//! | `/` or `/?<query>` | base (`skill:///sys/base`); also the default when `#` is omitted |
//! | `?<query>` | help (`skill:///sys/help`) |
//! | `/<skill_path>`, `skill:///<skill_path>`, `<scheme>://<rest>` | delegated command |

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{LOCAL_PREFIX, MAX_PATH_BYTES, SkillPath, validate_canonical_path};

pub const MAX_URI_BYTES: usize = 1024;
/// Largest number of command delegations in one chain.
pub const MAX_COMMAND_HOPS: u8 = 2;
const MAX_SCHEME_BYTES: usize = 32;
const SKILL_SCHEME: &str = "skill:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UriError {
    TooLong,
    ControlChar,
    EmptyFragment,
    NestedFragment,
    HopLimit,
    InvalidPath(String),
    InvalidCommand(String),
}

impl fmt::Display for UriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "uri exceeds {MAX_URI_BYTES} bytes"),
            Self::ControlChar => write!(f, "uri contains a control character"),
            Self::EmptyFragment => write!(f, "uri has an empty fragment"),
            Self::NestedFragment => write!(f, "uri command may not contain `#`"),
            Self::HopLimit => write!(f, "command hop limit {MAX_COMMAND_HOPS} exceeded"),
            Self::InvalidPath(m) => write!(f, "invalid node path: {m}"),
            Self::InvalidCommand(m) => write!(f, "invalid node command: {m}"),
        }
    }
}

impl std::error::Error for UriError {}

/// What the caller can do; mirrors the scope fields of [`crate::engine::SearchRequest`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallerScope {
    #[serde(default)]
    pub adapter_kind: Option<String>,
    #[serde(default)]
    pub advertised_ops: Vec<String>,
    #[serde(default)]
    pub domain_tags: Vec<String>,
}

/// A node of the skill tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodePath {
    Root,
    /// `local == false`: 1..=3 segments. `local == true`: 2..=3 segments below `local/`.
    Path {
        local: bool,
        segments: Vec<String>,
    },
}

impl NodePath {
    pub fn parse(raw: &str) -> Result<Self, UriError> {
        let bad = || UriError::InvalidPath(format!("`{raw}`"));
        let rest = raw.strip_prefix('/').ok_or_else(bad)?;
        if rest.is_empty() {
            return Ok(Self::Root);
        }
        let mut segments: Vec<&str> = rest.split('/').collect();
        let local = segments[0] == LOCAL_PREFIX;
        if local {
            segments.remove(0);
        }
        let min = if local { 2 } else { 1 };
        if !(min..=3).contains(&segments.len()) || segments.iter().any(|s| s.is_empty()) {
            return Err(bad());
        }
        let joined = segments.join("/");
        if joined.len() > MAX_PATH_BYTES {
            return Err(bad());
        }
        // A lone category obeys the segment-0 rule of a canonical path.
        let probe = if segments.len() == 1 {
            format!("{joined}/x")
        } else {
            joined
        };
        validate_canonical_path(&probe).map_err(|_| bad())?;
        Ok(Self::Path {
            local,
            segments: segments.into_iter().map(str::to_owned).collect(),
        })
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Path { local: true, .. })
    }

    /// Segments joined without `local/`; `None` on the root.
    pub fn canonical(&self) -> Option<String> {
        match self {
            Self::Root => None,
            Self::Path { segments, .. } => Some(segments.join("/")),
        }
    }

    /// The skill address of this node, when it has enough segments to name one.
    pub fn skill_path(&self) -> Option<SkillPath> {
        let sp = SkillPath::canonical(&self.canonical()?).ok()?;
        Some(if self.is_local() { sp.as_local() } else { sp })
    }
}

impl fmt::Display for NodePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => f.write_str("/"),
            Self::Path { local, segments } => {
                if *local {
                    write!(f, "/{LOCAL_PREFIX}")?;
                }
                segments.iter().try_for_each(|s| write!(f, "/{s}"))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeCommand {
    Run(String),
    Match(String),
    Base(String),
    Help(String),
    /// A command implemented by another skill.
    Skill {
        path: SkillPath,
        query: Option<String>,
    },
    /// A command with an external scheme; `uri` excludes the query.
    External {
        uri: String,
        query: Option<String>,
    },
}

impl NodeCommand {
    fn parse(fragment: &str) -> Result<Self, UriError> {
        // One `?` may separate a sigil from its query.
        let query = |q: &str| q.strip_prefix('?').unwrap_or(q).to_owned();
        if let Some(q) = fragment.strip_prefix('!') {
            return Ok(Self::Run(query(q)));
        }
        if let Some(q) = fragment.strip_prefix('~') {
            return Ok(Self::Match(query(q)));
        }
        if let Some(q) = fragment.strip_prefix('?') {
            return Ok(Self::Help(q.to_owned()));
        }
        if fragment == "/" {
            return Ok(Self::Base(String::new()));
        }
        if let Some(q) = fragment.strip_prefix("/?") {
            return Ok(Self::Base(q.to_owned()));
        }
        let (target, q) = match fragment.split_once('?') {
            Some((t, q)) => (t, Some(q.to_owned())),
            None => (fragment, None),
        };
        // Built-in aliases are normalized before the nested-`#` check and URI validation, so
        // their queries accept exactly what the sigils accept.
        let sys = match target {
            "skill:///sys/run" => Some(Self::Run as fn(String) -> Self),
            "skill:///sys/match" => Some(Self::Match as fn(String) -> Self),
            "skill:///sys/base" => Some(Self::Base as fn(String) -> Self),
            "skill:///sys/help" => Some(Self::Help as fn(String) -> Self),
            _ => None,
        };
        if let Some(build) = sys {
            return Ok(build(q.unwrap_or_default()));
        }
        // Delegated commands may not nest a fragment, in the target or the query.
        if fragment.contains('#') {
            return Err(UriError::NestedFragment);
        }
        let bad = || UriError::InvalidCommand(format!("`{target}`"));
        let local = target
            .strip_prefix("skill:///")
            .or_else(|| target.strip_prefix('/'));
        if let Some(p) = local {
            let path = SkillPath::parse(p).map_err(|_| bad())?;
            return Ok(Self::Skill { path, query: q });
        }
        // `skill:` with any other shape is never an external scheme.
        if target.starts_with(SKILL_SCHEME) {
            return Err(bad());
        }
        let (scheme, hier) = target.split_once("://").ok_or_else(bad)?;
        if !scheme_ok(scheme) || hier.is_empty() || !external_rest_ok(&fragment[scheme.len() + 3..])
        {
            return Err(bad());
        }
        Ok(Self::External {
            uri: target.to_owned(),
            query: q,
        })
    }
}

fn scheme_ok(s: &str) -> bool {
    s.len() <= MAX_SCHEME_BYTES
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b))
}

/// Non-empty RFC 3986 characters and well-formed percent escapes, with no `..` (even encoded).
fn external_rest_ok(rest: &str) -> bool {
    let b = rest.as_bytes();
    let charset = b.iter().enumerate().all(|(i, c)| match c {
        b'%' => b
            .get(i + 1..i + 3)
            .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)),
        _ => c.is_ascii_alphanumeric() || b"-._~:/?[]@!$&'()*+,;=".contains(c),
    });
    !b.is_empty() && charset && !rest.to_ascii_lowercase().replace("%2e", ".").contains("..")
}

fn write_query(f: &mut fmt::Formatter<'_>, query: &Option<String>) -> fmt::Result {
    match query {
        Some(q) => write!(f, "?{q}"),
        None => Ok(()),
    }
}

impl fmt::Display for NodeCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A query that itself starts with `?` needs the separator spelled out.
        let sep = |q: &str| if q.starts_with('?') { "?" } else { "" };
        match self {
            Self::Run(q) => write!(f, "!{}{q}", sep(q)),
            Self::Match(q) => write!(f, "~{}{q}", sep(q)),
            Self::Help(q) => write!(f, "?{q}"),
            Self::Base(q) if q.is_empty() => f.write_str("/"),
            Self::Base(q) => write!(f, "/?{q}"),
            Self::Skill { path, query } => {
                write!(f, "/{}", path.full())?;
                write_query(f, query)
            }
            Self::External { uri, query } => {
                f.write_str(uri)?;
                write_query(f, query)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillUri {
    pub node: NodePath,
    pub command: NodeCommand,
}

impl SkillUri {
    pub fn parse(raw: &str) -> Result<Self, UriError> {
        if raw.len() > MAX_URI_BYTES {
            return Err(UriError::TooLong);
        }
        if raw.chars().any(char::is_control) {
            return Err(UriError::ControlChar);
        }
        let (node, command) = match raw.split_once('#') {
            Some((_, "")) => return Err(UriError::EmptyFragment),
            Some((node, fragment)) => (node, NodeCommand::parse(fragment)?),
            None => (raw, NodeCommand::Base(String::new())),
        };
        Ok(Self {
            node: NodePath::parse(node)?,
            command,
        })
    }
}

impl fmt::Display for SkillUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.node, self.command)
    }
}
