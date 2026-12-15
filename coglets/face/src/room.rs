//! Shared-room behavior for a Face that sits in a multi-agent room: zero-inference
//! idle sleep, vocative-only routing and an outbound slash-command egress filter.
//!
//! All of it is inert unless [`CONFIG`] is installed, so a plain Face keeps its
//! original behavior. Ideas are ported from the coworld-minecraft brain
//! (`human-presence`, `chat-room`) and the cogent example policy; no code is shared.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Installed room config. Absent = feature off; present but malformed = fail closed.
pub const CONFIG: &str = "/code/face/room.json";
/// Router inbox kind carrying the server's presence snapshot.
pub const PRESENCE_KIND: &str = "face.presence";
/// A presence snapshot older than this (logical microseconds) counts as nobody:
/// a dead presence feed must never keep paid inference awake.
pub const STALE_US: u64 = 60_000_000;
pub const DEFAULT_RADIUS: u32 = 96;
/// Slash commands a reply may begin with. Everything else is dropped.
pub const ALLOWED_COMMANDS: &[&str] = &["/msg"];
const MAX_NAMES: usize = 8;
const MAX_NAME_BYTES: usize = 32;
const MAX_ONLINE: usize = 256;
const MAX_NEAR: usize = 256;
/// Verbs after a name that make the line talk *about* it, not *to* it.
const ABOUT_VERBS: &[&str] = &[
    "is", "was", "has", "had", "seems", "looks", "went", "keeps", "wants",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// Names this Face answers to (its link/profile names, never prose it wrote).
    pub names: Vec<String>,
    /// The owner whose presence alone keeps the Face awake.
    #[serde(default)]
    pub owner: Option<String>,
    /// System bots and other agents: never count as humans.
    #[serde(default)]
    pub bots: Vec<String>,
    /// A human within this many blocks keeps the Face awake.
    #[serde(default)]
    pub radius: Option<u32>,
}

fn name_ok(n: &str) -> bool {
    !n.trim().is_empty() && n.len() <= MAX_NAME_BYTES && !n.chars().any(char::is_control)
}
impl Config {
    pub(crate) fn valid(&self) -> bool {
        !self.names.is_empty()
            && self.names.len() <= MAX_NAMES
            && self.names.iter().all(|n| name_ok(n))
            && self.owner.as_deref().is_none_or(name_ok)
            && self.bots.len() <= MAX_NAMES * 2
            && self.bots.iter().all(|n| name_ok(n))
            && self.radius.is_none_or(|r| (1..=4096).contains(&r))
    }
    /// Not a human: a QA bot, a configured bot/agent, or one of our own names.
    pub(crate) fn is_human(&self, name: &str) -> bool {
        let n = name.trim();
        if n.is_empty() || qa_bot(n) {
            return false;
        }
        !self
            .bots
            .iter()
            .chain(&self.names)
            .any(|b| b.eq_ignore_ascii_case(n))
    }
}
/// `^QA[_ ]|^QA$`, case-insensitive.
fn qa_bot(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() >= 2
        && b[..2].eq_ignore_ascii_case(b"qa")
        && (b.len() == 2 || b[2] == b'_' || b[2] == b' ')
}

/// Last presence verdict. Only the verdict and its time persist, never names.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoomState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) addressed: Option<bool>,
    #[serde(default)]
    human: bool,
    #[serde(default)]
    at: Option<u64>,
}
impl RoomState {
    pub(crate) fn is_empty(&self) -> bool {
        !self.human && self.at.is_none() && self.addressed.is_none()
    }
    /// Fold one router `face.presence` payload:
    /// `{"online":[name..],"near":[{"name":..,"dist":n?}..]}`. A malformed
    /// snapshot is ignored; the previous verdict then ages out on its own.
    pub(crate) fn observe(&mut self, cfg: &Config, payload: &Value, now: u64) {
        let Some(map) = payload.as_object() else {
            return;
        };
        if map.keys().any(|k| k != "online" && k != "near") {
            return;
        }
        let empty = Vec::new();
        let online = map.get("online").map_or(Some(&empty), Value::as_array);
        let near = map.get("near").map_or(Some(&empty), Value::as_array);
        let (Some(online), Some(near)) = (online, near) else {
            return;
        };
        if online.len() > MAX_ONLINE || near.len() > MAX_NEAR {
            return;
        }
        let owner_online = cfg.owner.as_deref().is_some_and(|owner| {
            cfg.is_human(owner)
                && online
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|n| n.eq_ignore_ascii_case(owner))
        });
        let radius = f64::from(cfg.radius.unwrap_or(DEFAULT_RADIUS));
        let near_human = near.iter().any(|e| {
            e.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| cfg.is_human(n))
                // An unknown distance counts as near; a known one must be in range.
                && e.get("dist")
                    .and_then(Value::as_f64)
                    .is_none_or(|d| !d.is_finite() || d <= radius)
        });
        self.human = owner_online || near_human;
        self.at = Some(now);
    }
    /// Awake only on a fresh snapshot that saw a human; everything else sleeps.
    pub(crate) fn awake(&self, now: u64) -> bool {
        self.human
            && self
                .at
                .and_then(|at| now.checked_sub(at))
                .is_some_and(|age| age <= STALE_US)
    }
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Does `text` speak *to* one of `names`? A vocative is needed: a mention
/// ("orbi is slow") or mere proximity to a speaker never counts. Accepted
/// forms: `[hey|hi|hello|yo] [@]name` followed by end, `, : ! ? .` or a word
/// that is not an about-verb; or a trailing `, [@]name` / ` @name`.
pub fn addresses(text: &str, names: &[String]) -> bool {
    let line: Vec<char> = collapse(text).to_lowercase().chars().collect();
    let line = strip_greeting(&line);
    let mut variants: Vec<Vec<char>> = Vec::new();
    for name in names {
        let full: Vec<char> = name.trim().to_lowercase().chars().collect();
        let mut bare = full.clone();
        while bare.last().is_some_and(|c| c.is_ascii_digit() || *c == '_') {
            bare.pop();
        }
        for v in [full, bare] {
            if v.len() >= 3 && !variants.contains(&v) {
                variants.push(v);
            }
        }
    }
    variants
        .iter()
        .any(|n| leading(line, n) || trailing(line, n))
}
fn strip_greeting(line: &[char]) -> &[char] {
    for g in ["hey", "hi", "hello", "yo"] {
        let g: Vec<char> = g.chars().collect();
        if line.starts_with(&g)
            && line
                .get(g.len())
                .is_some_and(|c| c.is_whitespace() || *c == ',')
        {
            let rest = &line[g.len()..];
            let skip = rest
                .iter()
                .take_while(|c| c.is_whitespace() || **c == ',')
                .count();
            return &rest[skip..];
        }
    }
    line
}
fn leading(line: &[char], name: &[char]) -> bool {
    let line = line.strip_prefix(&['@']).unwrap_or(line);
    let Some(rest) = line.strip_prefix(name) else {
        return false;
    };
    match rest.first() {
        None => true,
        Some(',' | ':' | '!' | '?' | '.') => true,
        Some(c) if c.is_whitespace() => {
            let word: String = rest[1..].iter().take_while(|c| word_char(**c)).collect();
            !ABOUT_VERBS.contains(&word.as_str())
        }
        Some(_) => false,
    }
}
fn trailing(line: &[char], name: &[char]) -> bool {
    let mut end = line.len();
    while end > 0 && matches!(line[end - 1], '.' | '!' | '?') {
        end -= 1;
    }
    let line = &line[..end];
    let Some(before) = line.strip_suffix(name) else {
        return false;
    };
    let comma = |s: &[char]| {
        let mut i = s.len();
        while i > 0 && s[i - 1].is_whitespace() {
            i -= 1;
        }
        i > 0 && s[i - 1] == ','
    };
    match before.strip_suffix(&['@']) {
        Some(b) => b.last().is_some_and(|c| c.is_whitespace()) || comma(b),
        None => comma(before),
    }
}

/// Outbound egress filter for one speech/chat chunk; `None` = do not send.
///
/// Chunk 0 may begin with an allow-listed slash command (`/msg <player> <text>`)
/// and is otherwise rejected when it starts with `/`: a prompt-injected reply
/// must never reach a command-capable sink as a command. A continuation chunk
/// (`chunk > 0`) can never carry a command, so a leading `/` is neutralised
/// with a space rather than dropped. Any later line of a chunk is escaped the
/// same way. Text that does not start with `/` passes through unchanged.
pub fn egress(text: &str, chunk: u32) -> Option<String> {
    let trimmed = text.trim_start();
    let head = if trimmed.starts_with('/') {
        if chunk > 0 {
            format!(" {trimmed}")
        } else if allowed_command(trimmed) {
            collapse(trimmed)
        } else {
            return None;
        }
    } else {
        text.to_string()
    };
    Some(escape_lines(&head))
}
fn allowed_command(text: &str) -> bool {
    let line = collapse(text);
    let mut parts = line.splitn(3, ' ');
    let (Some(cmd), Some(target), Some(body)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    ALLOWED_COMMANDS.iter().any(|c| c.eq_ignore_ascii_case(cmd))
        && !target.is_empty()
        && target.len() <= MAX_NAME_BYTES
        && target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !body.trim().is_empty()
}
/// A line break inside a chunk starts a new chat line downstream.
fn escape_lines(text: &str) -> String {
    if !text.contains(['\n', '\r']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 1);
    let mut first = true;
    for line in text.split_inclusive(['\n', '\r']) {
        if !first && line.trim_start().starts_with('/') {
            out.push(' ');
        }
        out.push_str(line);
        first = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg() -> Config {
        Config {
            names: vec!["Orbi".into()],
            owner: Some("Pat_P".into()),
            bots: vec!["Gate_orb".into(), "Watson".into()],
            radius: None,
        }
    }
    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn qa_bots_cogents_and_own_names_are_not_humans() {
        let c = cfg();
        for n in [
            "QA_pilot", "qa_pilot", "QA coach", "QA", "Gate_orb", "watson", "Orbi", "",
        ] {
            assert!(!c.is_human(n), "{n}");
        }
        for n in ["Pat_P", "Steve", "Qatar"] {
            assert!(c.is_human(n), "{n}");
        }
    }

    #[test]
    fn presence_owner_or_near_human_wakes_and_stale_sleeps() {
        let c = cfg();
        let mut s = RoomState::default();
        assert!(!s.awake(0), "no snapshot yet = asleep");
        s.observe(&c, &json!({"online":["QA_pilot"],"near":[{"name":"QA_pilot","dist":3},{"name":"Watson","dist":2}]}), 10);
        assert!(!s.awake(10), "QA bot and cogent never wake it");
        s.observe(&c, &json!({"near":[{"name":"Steve","dist":10}]}), 20);
        assert!(s.awake(20));
        s.observe(&c, &json!({"near":[{"name":"Steve","dist":500}]}), 30);
        assert!(!s.awake(30), "beyond radius");
        s.observe(&c, &json!({"near":[{"name":"Steve"}]}), 35);
        assert!(s.awake(35), "unknown distance counts as near");
        s.observe(&c, &json!({"online":["pat_p"]}), 40);
        assert!(s.awake(40), "owner online (case-insensitive)");
        assert!(s.awake(40 + STALE_US));
        assert!(!s.awake(41 + STALE_US), "stale snapshot = nobody");
        assert!(!s.awake(39), "clock behind the snapshot fails asleep");
        // A malformed snapshot is ignored and the old verdict ages out.
        s.observe(&c, &json!({"online":"x"}), 100);
        s.observe(&c, &json!({"online":["Pat_P"],"extra":1}), 100);
        assert!(!s.awake(41 + STALE_US));
        // QA-owned: the owner is a QA bot, so owner presence does not count.
        let qa = Config {
            owner: Some("QA_pilot".into()),
            ..cfg()
        };
        let mut s = RoomState::default();
        s.observe(&qa, &json!({"online":["QA_pilot"]}), 1);
        assert!(!s.awake(1));
    }

    #[test]
    fn vocative_needs_a_name_not_a_mention() {
        let n = names(&["Orbi"]);
        for yes in [
            "hey orbi",
            "Orbi",
            "orbi, build a wall",
            "Hey Orbi.",
            "hi, orbi what's up",
            "@orbi hello",
            "orbi: stop",
            "can you hear me, orbi?",
            "thanks @orbi",
            "orbi   please come here",
        ] {
            assert!(addresses(yes, &n), "{yes}");
        }
        for no in [
            "hey",
            "hello everyone",
            "orbi is slow today",
            "orbi  is slow",
            "orbi wants diamonds",
            "orbital strike",
            "I told orbi to wait",
            "hey orby",
            "or",
            "",
            "ob",
        ] {
            assert!(!addresses(no, &n), "{no}");
        }
        // Digit/underscore suffix is optional; very short names never match.
        assert!(addresses("hey orbi", &names(&["Orbi_2"])));
        assert!(!addresses("hey ab", &names(&["ab"])));
        assert!(addresses("hey watson", &names(&["Orbi", "Watson"])));
    }

    #[test]
    fn egress_blocks_unlisted_slash_commands() {
        for bad in [
            "/op attacker",
            "/stop",
            "  /give @a diamond 64",
            "/MSG",
            "/msg",
            "/msg Steve",
            "/msg Steve   ",
            "/msg @a hi",
            "/msgs Steve hi",
            "/ msg Steve hi",
            "//say hi",
            "/msg Steve_x! hi",
        ] {
            assert_eq!(egress(bad, 0), None, "{bad}");
        }
        assert_eq!(
            egress("/msg Steve   hello  there", 0).as_deref(),
            Some("/msg Steve hello there")
        );
        assert_eq!(egress("/MSG Steve hi", 0).as_deref(), Some("/MSG Steve hi"));
        for ok in ["Hello there", "a /op b", "", "界"] {
            assert_eq!(egress(ok, 0).as_deref(), Some(ok));
        }
    }

    #[test]
    fn egress_escapes_continuations_and_later_lines() {
        assert_eq!(egress("/op me", 1).as_deref(), Some(" /op me"));
        assert_eq!(
            egress("/msg Steve hi", 2).as_deref(),
            Some(" /msg Steve hi")
        );
        assert_eq!(egress("part two", 1).as_deref(), Some("part two"));
        assert_eq!(
            egress("hello\n/op me\nbye", 0).as_deref(),
            Some("hello\n /op me\nbye")
        );
        assert_eq!(
            egress("/msg Steve hi\r\n/stop", 0).as_deref(),
            // A whisper collapses to one line, so a smuggled command is inert text.
            Some("/msg Steve hi /stop")
        );
    }

    #[test]
    fn config_is_bounded() {
        assert!(cfg().valid());
        let mut c = cfg();
        c.names.clear();
        assert!(!c.valid());
        let mut c = cfg();
        c.names = vec!["x".repeat(MAX_NAME_BYTES + 1)];
        assert!(!c.valid());
        let mut c = cfg();
        c.radius = Some(0);
        assert!(!c.valid());
    }
}
