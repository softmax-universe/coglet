//! One JSON line per request: what was asked, where it went, what the model was
//! given and did, and how it ended. Off unless the person names a folder in
//! `<hub root>/conversation-log-dir`; read again for every turn, so it can be
//! switched without a restart. Files stay on this Mac, and no entry outlives
//! 30 days while the hub runs.
//! See `docs/conversation-log.md`.
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

pub const SWITCH: &str = "conversation-log-dir";
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);
/// Longest text kept in one field, in bytes.
const TEXT: usize = 16 * 1024;
/// Longest line. Later steps are counted instead of kept.
const LINE: usize = 2 * 1024 * 1024;
const HIDDEN: &str = "[redacted]";

/// Clones share one entry, written when the last of them is dropped, so a turn
/// that is cancelled or abandoned is logged too.
#[derive(Clone)]
pub struct TurnLog(Option<Arc<Entry>>);
struct Entry {
    dir: PathBuf,
    began: Instant,
    body: Mutex<Body>,
}
#[derive(Default)]
struct Body {
    fields: Map<String, Value>,
    steps: Vec<Value>,
    bytes: usize,
    dropped: usize,
}

impl TurnLog {
    pub fn begin(root: &Path, turn: &str) -> Self {
        let Some(dir) = folder(root) else {
            return Self(None);
        };
        let log = Self(Some(Arc::new(Entry {
            dir,
            began: Instant::now(),
            body: Mutex::default(),
        })));
        let at = coglet_llm::computer::local_stamp(SystemTime::now());
        log.set("at", json!(at));
        log.set("turn", json!(turn));
        log.set("hub", json!(env!("CARGO_PKG_VERSION")));
        log.set("outcome", json!("not_finished"));
        log
    }
    pub fn set(&self, name: &str, value: Value) {
        if let Some(entry) = &self.0 {
            let mut body = entry.body.lock().unwrap_or_else(|e| e.into_inner());
            body.fields.insert(name.into(), clean(value));
        }
    }
    /// Adds a step, with the time since the turn began.
    pub fn step(&self, kind: &str, value: Value) {
        let Some(entry) = &self.0 else { return };
        let mut step = json!({"step": kind, "at_ms": entry.began.elapsed().as_millis() as u64});
        if let (Some(step), Value::Object(value)) = (step.as_object_mut(), clean(private(value))) {
            step.extend(value);
        }
        let bytes = step.to_string().len();
        let mut body = entry.body.lock().unwrap_or_else(|e| e.into_inner());
        if body.bytes + bytes > LINE {
            body.dropped += 1;
        } else {
            body.bytes += bytes;
            body.steps.push(step);
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        let body = std::mem::take(self.body.get_mut().unwrap_or_else(|e| e.into_inner()));
        let mut line = body.fields;
        line.insert("ms".into(), json!(self.began.elapsed().as_millis() as u64));
        line.insert("steps".into(), Value::Array(body.steps));
        if body.dropped > 0 {
            line.insert("steps_dropped".into(), json!(body.dropped));
        }
        // A full disk or a missing folder must not disturb the conversation.
        if let Err(error) = append(&self.dir, &Value::Object(line)) {
            eprintln!("conversation log: {error}");
        }
    }
}

fn folder(root: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(fs::read_to_string(root.join(SWITCH)).ok()?.trim());
    dir.is_absolute().then_some(dir)
}

fn append(dir: &Path, line: &Value) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // An entry without a date could never expire, so it is not kept.
    let Some(day) = line["at"].as_str().and_then(|at| at.get(..10)) else {
        return Err(std::io::Error::other("no local time"));
    };
    let file = dir.join(format!("softmax-{day}.jsonl"));
    // One write, so that two turns ending together cannot mix.
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file)?
        .write_all(format!("{line}\n").as_bytes())
}

/// Deletes each day's file once its first entry could be 30 days old. The hub
/// calls this when it starts and every hour.
pub fn expire(root: &Path, now: SystemTime) {
    let last = now
        .checked_sub(KEEP)
        .and_then(coglet_llm::computer::local_stamp);
    let (Some(dir), Some(last)) = (folder(root), last) else {
        return;
    };
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = file.file_name();
        let day = name
            .to_str()
            .and_then(|n| n.strip_prefix("softmax-")?.strip_suffix(".jsonl"));
        if day.is_some_and(|day| day.len() == 10 && day <= &last[..10]) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Which fields a value had and how large they were, without what they said.
fn outline(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, v)| (name.clone(), json!(v.to_string().len())))
            .collect::<Map<_, _>>()
            .into(),
        Value::Array(items) => json!({"items": items.len()}),
        other => json!({"bytes": other.to_string().len()}),
    }
}

/// Visits and cookies are asked for one task, and do not outlive it here.
fn private(mut step: Value) -> Value {
    let tool = step["tool"].as_str().unwrap_or_default();
    if matches!(tool, "browser.history" | "browser.cookies") && step["result"].is_object() {
        step["result"] = match step["result"].get("error") {
            Some(error) => json!({"error": error}),
            None => outline(&step["result"]),
        };
    }
    step
}

fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "password",
        "passwd",
        "passcode",
        "passphrase",
        "secret",
        "apikey",
        "authorization",
        "cookie",
        "accesstoken",
        "refreshtoken",
        "idtoken",
        "authtoken",
        "sessionid",
        "signature",
    ]
    .iter()
    .any(|s| name.contains(s))
        || matches!(name.as_str(), "token" | "sig" | "auth" | "code" | "otp")
}

/// Takes out secrets, and what the person was looking at or clicking: that is
/// kept in memory for minutes only, so just its outline is logged.
fn clean(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .map(|(name, v)| {
                let v = match name.as_str() {
                    "attention" | "clicks" => outline(&v),
                    // Error codes are not one-time codes.
                    "code" => clean(v),
                    _ if secret_name(&name) && (v.is_string() || v.is_number()) => json!(HIDDEN),
                    _ => clean(v),
                };
                (name, v)
            })
            .collect::<Map<_, _>>()
            .into(),
        Value::Array(items) => items.into_iter().map(clean).collect(),
        Value::String(text) => {
            let kept = coglet_llm::computer::browser::clip(&text, TEXT);
            let cut = text.len() - kept.len();
            let mut kept = scrub(kept);
            if cut > 0 {
                kept += &format!(" [{cut} more bytes]");
            }
            Value::String(kept)
        }
        other => other,
    }
}

/// Takes out anything shaped like a key or token, the value in `password=...`,
/// and the word after "password is".
fn scrub(text: &str) -> String {
    const SHAPES: [&str; 12] = [
        "sk-",
        "sk_",
        "pk_live",
        "rk_live",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "xox",
        "AKIA",
        "AIza",
        "eyJ",
    ];
    let mut out = String::with_capacity(text.len());
    // The last two words, and what stood between the last one and this one.
    let (mut before, mut last, mut gap) = ("", "", String::new());
    let mut rest = text;
    let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '%');
    while !rest.is_empty() {
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let (this, tail) = rest.split_at(end);
        if !this.is_empty() {
            let shaped = this.len() >= 16 && SHAPES.iter().any(|s| this.starts_with(s));
            let named = secret_name(last) && (gap == "=" || last.len() > 5);
            let assigned = named && matches!(gap.trim(), "=" | ":" | "\":\"" | "\": \"");
            let told = last.eq_ignore_ascii_case("is") && secret_name(before) && before.len() > 5;
            let bearer = last.eq_ignore_ascii_case("bearer") && this.len() >= 16;
            out += if shaped || assigned || told || bearer {
                HIDDEN
            } else {
                this
            };
            (before, last) = (last, this);
            gap.clear();
        }
        let next = tail.find(word).unwrap_or(tail.len());
        out += &tail[..next];
        gap += &tail[..next];
        rest = &tail[next..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(dir: &Path) -> Vec<Value> {
        let mut out = Vec::new();
        for file in fs::read_dir(dir).unwrap().flatten() {
            let text = fs::read_to_string(file.path()).unwrap();
            out.extend(text.lines().map(|l| serde_json::from_str(l).unwrap()));
        }
        out
    }

    #[test]
    fn nothing_is_written_until_a_folder_is_named() {
        let root = tempfile::tempdir().unwrap();
        TurnLog::begin(root.path(), "t").step("tool", json!({}));
        fs::write(root.path().join(SWITCH), "relative/folder").unwrap();
        drop(TurnLog::begin(root.path(), "t"));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_abandoned_turn_is_written_once_by_its_last_holder() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), format!("{}\n", dir.display())).unwrap();
        let log = TurnLog::begin(root.path(), "turn-1");
        let late = log.clone();
        log.set("text", json!("remove the ads"));
        drop(log);
        assert!(!dir.exists());
        late.step(
            "tool",
            json!({"tool":"browser.snapshot","result":{"nodes":[1]}}),
        );
        drop(late);
        let [line] = &lines(&dir)[..] else {
            panic!("one line")
        };
        assert_eq!(line["turn"], "turn-1");
        assert_eq!(line["outcome"], "not_finished");
        assert_eq!(line["steps"][0]["result"]["nodes"], json!([1]));
        let file = fs::read_dir(&dir).unwrap().flatten().next().unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn secrets_and_private_lists_stay_out() {
        let seen = clean(private(json!({
            "tool":"browser.cookies",
            "result":{"cookies":[{"name":"sid"}]},
            "args":{"password":"hunter2","url":"https://a.example/?token=abc123&page=2"},
            "attention":{"selected":"a private note","clicks":[1,2]},
            "note":"Authorization: Bearer abcdefghijklmnopqrstuvwxyz, key sk-proj-abcdefghijklmnop",
            "said":"my password is hunter2 and the sky is blue",
            "error":{"code":"stale_page"}
        })))
        .to_string();
        for gone in ["sid\"", "hunter2", "abc123", "private note", "abcdefghij"] {
            assert!(!seen.contains(gone), "{gone} in {seen}");
        }
        for kept in ["page=2", "sky is blue", "stale_page", "\"selected\":16"] {
            assert!(seen.contains(kept), "{kept} not in {seen}");
        }
    }

    #[test]
    fn a_day_goes_before_any_of_it_is_older_than_30_days() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::create_dir(&dir).unwrap();
        fs::write(root.path().join(SWITCH), dir.to_str().unwrap()).unwrap();
        let now = SystemTime::now();
        let file = |days: u64| {
            let at = now - Duration::from_secs(days * 24 * 3600);
            let day = coglet_llm::computer::local_stamp(at).unwrap();
            dir.join(format!("softmax-{}.jsonl", &day[..10]))
        };
        let notes = dir.join("notes.txt");
        for path in [&file(0), &file(28), &file(30), &file(45), &notes] {
            fs::write(path, "").unwrap();
        }
        expire(root.path(), now);
        assert!(file(0).exists() && file(28).exists() && notes.exists());
        assert!(!file(30).exists() && !file(45).exists());
    }

    #[test]
    fn a_long_turn_stays_bounded() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), dir.to_str().unwrap()).unwrap();
        let log = TurnLog::begin(root.path(), "t");
        for _ in 0..200 {
            log.step("tool", json!({"result": "é".repeat(TEXT)}));
        }
        drop(log);
        let line = &lines(&dir)[0];
        assert!(line.to_string().len() < LINE + 4096);
        assert!(line["steps_dropped"].as_u64().unwrap() > 0);
    }
}
