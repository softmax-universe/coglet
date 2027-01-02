//! One JSON line per request: what was asked, where it went, what the model was
//! given and did, and how it ended. Off unless the person names a folder in
//! `<hub root>/conversation-log-dir`; read again for every line, so it can be
//! switched without a restart. Files stay on this Mac, and no entry reaches 30
//! days while the hub runs. One thread of its own cleans and writes, so neither
//! a slow disk nor a fault here reaches the conversation. Only the summary that `stream` makes
//! can be sent to the person's cogent, if they turned that on.
//! See `docs/conversation-log.md`.
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant, SystemTime},
};

mod stream;

pub const SWITCH: &str = "conversation-log-dir";
/// A day's file goes 29 days after the day began, so before any entry is 30.
const KEEP: Duration = Duration::from_secs(29 * 24 * 3600);
const HOUR: Duration = Duration::from_secs(3600);
/// Longest text kept in one field, in bytes.
const TEXT: usize = 16 * 1024;
/// Longest line. Later steps are counted instead of kept.
const LINE: usize = 2 * 1024 * 1024;
/// Lines waiting for the disk. More are lost rather than waited for.
const WAITING: usize = 16;
const HIDDEN: &str = "[redacted]";

/// Starts entries and hands finished ones to the writer.
#[derive(Clone)]
pub struct Logs {
    writer: SyncSender<Message>,
    open: Arc<Mutex<Vec<Weak<Entry>>>>,
}
enum Message {
    Entry(Body),
    /// Answered once everything sent before it is written.
    Written(SyncSender<()>),
}
impl Logs {
    pub(super) fn start(
        root: PathBuf,
        cogent: Option<Arc<super::cogent::Cogent>>,
    ) -> std::io::Result<Self> {
        let upload = cogent.and_then(|c| c.log_sender());
        Self::with(move |body| match body {
            Some(body) => {
                let summary = upload.as_ref().map(|_| stream::summary(&body));
                write(&root, body);
                if let (Some(send), Some(summary)) = (&upload, summary)
                    && send.try_send(summary).is_err()
                {
                    eprintln!("turn log: upload queue full; dropped");
                }
            }
            None => expire(&root, SystemTime::now()),
        })
    }
    /// `work` gets each finished entry, and `None` at the start and every hour.
    fn with(mut work: impl FnMut(Option<Body>) + Send + 'static) -> std::io::Result<Self> {
        let (send, entries) = sync_channel(WAITING);
        std::thread::Builder::new()
            .name("conversation-log".into())
            .spawn(move || {
                let mut run = |body| {
                    if catch_unwind(AssertUnwindSafe(|| work(body))).is_err() {
                        eprintln!("conversation log: an entry was lost");
                    }
                };
                let mut swept: Option<Instant> = None;
                loop {
                    if swept.is_none_or(|at| at.elapsed() >= HOUR) {
                        run(None);
                        swept = Some(Instant::now());
                    }
                    match entries.recv_timeout(HOUR) {
                        Ok(Message::Entry(body)) => run(Some(body)),
                        Ok(Message::Written(done)) => {
                            let _ = done.try_send(());
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            writer: send,
            open: Arc::default(),
        })
    }
    /// Writes the requests that are still running, for a hub that is stopping: their
    /// own threads may outlive it. Waits at most `wait` for the disk.
    pub fn finish(&self, wait: Duration) {
        let open = std::mem::take(&mut *self.open.lock().unwrap_or_else(|e| e.into_inner()));
        for entry in open.iter().filter_map(Weak::upgrade) {
            entry.hand_over("interrupted");
        }
        let (done, written) = sync_channel(1);
        if self.writer.try_send(Message::Written(done)).is_err()
            || written.recv_timeout(wait).is_err()
        {
            eprintln!("conversation log: the disk is behind; an entry may be lost");
        }
    }
    pub fn begin(&self, turn: &str) -> TurnLog {
        let log = TurnLog(Arc::new(Entry {
            writer: self.writer.clone(),
            began: Instant::now(),
            body: Mutex::default(),
        }));
        let at = coglet_llm::computer::local_stamp(SystemTime::now());
        log.set("at", json!(at));
        log.set("turn", json!(turn));
        log.set("hub", json!(env!("CARGO_PKG_VERSION")));
        log.set("timing_version", json!(1));
        // Only now, because `finish` may write it from here on.
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|entry| entry.strong_count() > 0);
        open.push(Arc::downgrade(&log.0));
        drop(open);
        log
    }
}

/// Clones share one entry, handed over when the last of them is dropped, so a
/// turn that is cancelled or abandoned is logged too.
#[derive(Clone)]
pub struct TurnLog(Arc<Entry>);
struct Entry {
    writer: SyncSender<Message>,
    began: Instant,
    body: Mutex<Body>,
}
#[derive(Default)]
struct Body {
    fields: Map<String, Value>,
    steps: Vec<Value>,
    bytes: usize,
    dropped: usize,
    /// How many steps were kept when one that read private things was dropped.
    private_from: Option<usize>,
    /// Whether an App Bridge took part. Its words can then be anywhere in what the model
    /// writes, also as the name of a field, so nothing is outlined by its fields.
    bridged: bool,
    handed_over: bool,
}

impl TurnLog {
    pub fn set(&self, name: &str, value: Value) {
        let mut body = self.0.body.lock().unwrap_or_else(|e| e.into_inner());
        body.fields.insert(name.into(), value);
    }
    /// Whether the turn read private things, so that its answer can repeat them. Once the entry
    /// is handed over nobody can tell, so that counts as yes.
    pub fn read_private(&self) -> bool {
        let body = self.0.body.lock().unwrap_or_else(|e| e.into_inner());
        body.handed_over || body.private_from.is_some() || body.steps.iter().any(reads_private)
    }
    /// Optional workers may outlive a turn, but must not prolong its log lifetime.
    pub fn observer(&self) -> impl Fn(&'static str, Instant) + Send + 'static {
        let entry = Arc::downgrade(&self.0);
        move |name, began| {
            if let Some(entry) = entry.upgrade() {
                TurnLog(entry).phase(name, began);
            }
        }
    }
    /// Numeric-only phase observation; names are fixed at the call sites.
    pub fn phase(&self, name: &'static str, began: Instant) {
        let completed = Instant::now();
        self.step_at(
            name,
            completed,
            json!({"took_ms": completed.duration_since(began).as_millis() as u64}),
        );
    }
    /// Adds a step, with the time since the turn began.
    pub fn step(&self, kind: &str, value: Value) {
        self.step_at(kind, Instant::now(), value);
    }
    /// A domain's report of one of its own steps, kept like a tool call. Only two short codes
    /// and a time are taken from it, and a frame of any other shape is dropped.
    pub fn domain_step(&self, frame: &Value) {
        let code = |value: &Value| {
            value.as_str().is_some_and(|code| {
                (1..=64).contains(&code.len())
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.".contains(&b))
            })
        };
        let (tool, error, took) = (&frame["tool"], &frame["error"], &frame["took_ms"]);
        if !code(tool) || !(error.is_null() || code(error)) || !(took.is_null() || took.is_u64()) {
            return;
        }
        let result = match error {
            Value::Null => json!({}),
            error => json!({"error": error}),
        };
        self.step(
            "tool",
            json!({"tool": tool, "result": result, "took_ms": took}),
        );
    }
    /// A producer's monotonic completion, not the later channel receipt.
    pub fn step_at(&self, kind: &str, completed: Instant, value: Value) {
        let at = completed
            .saturating_duration_since(self.0.began)
            .as_millis() as u64;
        let mut step = json!({"step": kind, "at_ms": at});
        if let (Some(step), Value::Object(value)) = (step.as_object_mut(), value) {
            step.extend(value);
        }
        let bytes = kept_bytes(&step);
        let mut body = self.0.body.lock().unwrap_or_else(|e| e.into_inner());
        body.bridged |= step["bridge"].as_bool() == Some(true);
        if body.bytes + bytes > LINE {
            body.dropped += 1;
            if reads_private(&step) && body.private_from.is_none() {
                body.private_from = Some(body.steps.len());
            }
        } else {
            body.bytes += bytes;
            body.steps.push(step);
        }
    }
}

impl Entry {
    /// Sends the entry to the writer, once. `ending` is its outcome if it has none yet.
    fn hand_over(&self, ending: &str) {
        let mut held = self.body.lock().unwrap_or_else(|e| e.into_inner());
        if held.handed_over {
            return;
        }
        let rest = Body {
            handed_over: true,
            ..Body::default()
        };
        let mut body = std::mem::replace(&mut *held, rest);
        drop(held);
        let ms = self.began.elapsed().as_millis() as u64;
        body.fields.insert("ms".into(), json!(ms));
        body.fields
            .entry("outcome")
            .or_insert_with(|| json!(ending));
        if self.writer.try_send(Message::Entry(body)).is_err() {
            eprintln!("conversation log: the disk is behind; an entry was lost");
        }
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.hand_over("not_finished");
    }
}

fn folder(root: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(fs::read_to_string(root.join(SWITCH)).ok()?.trim());
    dir.is_absolute().then_some(dir)
}

fn write(root: &Path, body: Body) {
    let Some(dir) = folder(root) else { return };
    if let Err(error) = append(&dir, &line(body)) {
        eprintln!("conversation log: {error}");
    }
}

fn line(body: Body) -> Value {
    let mut fields = body.fields;
    let (mut steps, mut private) = (Vec::new(), false);
    for (n, mut step) in body.steps.into_iter().enumerate() {
        private |= body.private_from.is_some_and(|from| n >= from);
        private |= hide_private(&mut step, private, body.bridged);
        steps.push(clean(step));
    }
    private |= body.private_from.is_some();
    if private && let Some(reply) = fields.get_mut("reply") {
        *reply = outline(reply);
    }
    let Value::Object(mut line) = clean(Value::Object(fields)) else {
        return Value::Null;
    };
    line.insert("steps".into(), Value::Array(steps));
    if body.dropped > 0 {
        line.insert("steps_dropped".into(), json!(body.dropped));
    }
    Value::Object(line)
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
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(format!("softmax-{day}.jsonl")))?
        .write_all(format!("{line}\n").as_bytes())
}

/// Deletes each day's file before its first entry can be 30 days old.
fn expire(root: &Path, now: SystemTime) {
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

/// About how long a step's line is once `clean` has cut its texts.
fn kept_bytes(value: &Value) -> usize {
    match value {
        Value::Object(fields) => {
            let sizes = fields
                .iter()
                .map(|(name, v)| name.len() + 4 + kept_bytes(v));
            2 + sizes.sum::<usize>()
        }
        Value::Array(items) => 2 + items.iter().map(|v| 1 + kept_bytes(v)).sum::<usize>(),
        Value::String(text) if text.len() > TEXT => TEXT + 32,
        other => other.to_string().len(),
    }
}

fn reads_private(step: &Value) -> bool {
    const PRIVATE: [&str; 3] = [
        "browser.history",
        "browser.cookies",
        "browser.delete_cookies",
    ];
    // The planner marks the tools of App Bridges, which hold another app's words.
    step["bridge"].as_bool() == Some(true)
        || step["tool"].as_str().is_some_and(|t| {
            PRIVATE.contains(&t)
                || super::media::handles(t)
                || coglet_llm::computer::private::TOOLS.contains(&t)
                || coglet_llm::computer::private::COMPUTER_READERS.contains(&t)
        })
}

/// Visits, cookies, calendar events, file names and what accounts hold are asked for one task, and do not outlive it here. Once
/// a turn has read them (`already`), the model's words can repeat them, so those
/// are outlined too. Says whether this step read or named any.
fn hide_private(step: &mut Value, already: bool, bridged: bool) -> bool {
    let reads = reads_private(step);
    let hidden: &[&str] = match (reads, already) {
        (true, _) => &["args", "result"],
        // A task's answer comes from everything that the coglets read, and tools outside
        // Chrome, such as a new reminder, say back what they were given.
        (_, true) if repeats(step) => &["args", "result", "text"],
        (_, true) => &["args", "text"],
        _ => &[],
    };
    for name in hidden {
        if let Some(value) = step.get_mut(*name) {
            // Why a call failed stays. With a bridge, only the host's own word for it does.
            let error = value.get("error").filter(|_| {
                !bridged || *name == "result" && coglet_llm::computer::bridges::host_failed(value)
            });
            *value = match error {
                Some(error) => json!({"error": error}),
                None if bridged => json!({"bytes": value.to_string().len()}),
                None => outline(value),
            };
        }
    }
    reads
}

fn repeats(step: &Value) -> bool {
    use coglet_llm::computer::browser::TASK;
    step["tool"]
        .as_str()
        .is_some_and(|tool| tool == TASK || !tool.starts_with("browser."))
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
            let text = scrub(&text);
            let kept = coglet_llm::computer::browser::clip(&text, TEXT);
            Value::String(match text.len() - kept.len() {
                0 => text,
                cut => format!("{kept} [{cut} more bytes]"),
            })
        }
        other => other,
    }
}

/// Whether this word looks like a key or token.
pub(super) fn shaped(word: &str) -> bool {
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
    word.len() >= 16 && SHAPES.iter().any(|s| word.starts_with(s))
}

/// Takes out anything shaped like a key or token, and what follows a secret's
/// name: `password=...`, `"token": "..."`, `Authorization: ...`, "password is ...".
pub(super) fn scrub(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '%');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let (this, tail) = rest.split_at(rest.find(|c| !word(c)).unwrap_or(rest.len()));
        out += if shaped(this) { HIDDEN } else { this };
        // "API key" is two words, and one name.
        let named = secret_name(this)
            || this.eq_ignore_ascii_case("key") && out.to_ascii_lowercase().ends_with("api key");
        let bearer = this.eq_ignore_ascii_case("bearer");
        if let Some(gap) = (named || bearer).then(|| value_at(this, tail)).flatten() {
            let value = &tail[gap..];
            let header = tail[..gap].contains([':', '=']);
            let whole = header
                && ["authorization", "cookie"]
                    .iter()
                    .any(|n| this.to_ascii_lowercase().ends_with(n));
            let end = value.find(|c: char| match c {
                '"' | '\'' | '\n' | '\r' => true,
                '&' | ',' | ';' | ')' | '}' => !whole,
                c => c.is_whitespace() && !whole,
            });
            out += &tail[..gap];
            out += HIDDEN;
            rest = &value[end.unwrap_or(value.len())..];
            continue;
        }
        let next = tail.find(word).unwrap_or(tail.len());
        out += &tail[..next];
        rest = &tail[next..];
    }
    out
}

/// Where the value that belongs to `name` starts in the text after it.
fn value_at(name: &str, tail: &str) -> Option<usize> {
    let skip = |from: usize| {
        let after = &tail[from..];
        from + after.len() - after.trim_start_matches([' ', '"', '\'', ':', '=']).len()
    };
    let start = skip(0);
    let gap = &tail[..start];
    let value = &tail[start..];
    let at = if name.eq_ignore_ascii_case("bearer") {
        // Only a credential, not "bearer of news".
        let len = value.find(char::is_whitespace).unwrap_or(value.len());
        (gap == " " && len >= 16).then_some(start)?
    } else if gap.contains('=') || gap.contains(':') && !name.eq_ignore_ascii_case("code") {
        start
    } else if gap == " "
        && value
            .get(..3)
            .is_some_and(|w| w.eq_ignore_ascii_case("is "))
    {
        skip(start + 2)
    } else {
        return None;
    };
    (at < tail.len()).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_receipts_preserve_overlapping_producer_intervals() {
        let (writer, _) = sync_channel(WAITING);
        let began = Instant::now() - Duration::from_secs(10);
        let log = TurnLog(Arc::new(Entry {
            writer,
            began,
            body: Mutex::default(),
        }));
        let (send, receive) = std::sync::mpsc::channel();
        // Calls ran at [100, 300] and [200, 400], received after 10 s.
        for (end, took) in [(300, 200), (400, 200)] {
            send.send((began + Duration::from_millis(end), json!({"took_ms": took})))
                .unwrap();
        }
        for (completed, value) in receive.try_iter() {
            log.step_at("chrome_model", completed, value);
        }
        let body = log.0.body.lock().unwrap();
        let intervals: Vec<_> = body
            .steps
            .iter()
            .map(|s| {
                let end = s["at_ms"].as_u64().unwrap();
                (end - s["took_ms"].as_u64().unwrap(), end)
            })
            .collect();
        assert_eq!(intervals, [(100, 300), (200, 400)]);
        // Union, not the sum (400), is the covered time (300).
        let covered =
            intervals[0].1 - intervals[0].0 + intervals[1].1 - intervals[1].0.max(intervals[0].1);
        assert_eq!(covered, 300);
        assert!(body.steps.iter().all(|s| {
            s.as_object()
                .unwrap()
                .keys()
                .all(|key| ["step", "at_ms", "took_ms"].contains(&key.as_str()))
        }));
    }

    #[test]
    fn optional_observers_do_not_hold_a_finished_log_open() {
        let written = logged(|logs| {
            let log = logs.begin("synthetic");
            let observe = log.observer();
            drop(log);
            observe("catch_up", Instant::now());
        });
        assert_eq!(written.len(), 1);
        assert_eq!(written[0]["timing_version"], 1);
        assert_eq!(written[0]["steps"], json!([]));
    }

    #[test]
    fn phase_observations_are_fixed_numeric_fields() {
        let written = logged(|logs| {
            let log = logs.begin("synthetic");
            log.phase("turn_custody", Instant::now());
        });
        let step = &written[0]["steps"][0];
        assert_eq!(step["step"], "turn_custody");
        assert!(step["at_ms"].is_u64() && step["took_ms"].is_u64());
        assert_eq!(step.as_object().unwrap().len(), 3);
    }

    pub(super) fn lines(dir: &Path) -> Vec<Value> {
        let mut out = Vec::new();
        for file in fs::read_dir(dir).unwrap().flatten() {
            let text = fs::read_to_string(file.path()).unwrap();
            out.extend(text.lines().map(|l| serde_json::from_str(l).unwrap()));
        }
        out
    }

    /// Runs `turn` with logging into `dir` and returns what was written.
    pub(super) fn logged(turn: impl FnOnce(Logs)) -> Vec<Value> {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), format!("{}\n", dir.display())).unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let path = root.path().to_owned();
        turn(
            Logs::with(move |body| {
                if let Some(body) = body {
                    write(&path, body);
                    done.send(()).unwrap();
                }
            })
            .unwrap(),
        );
        // The writer ends, and lets go of `done`, once every entry is written.
        while finished.recv().is_ok() {}
        lines(&dir)
    }

    #[test]
    fn nothing_is_written_until_a_folder_is_named() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), Body::default());
        fs::write(root.path().join(SWITCH), "relative/folder").unwrap();
        write(root.path(), Body::default());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_abandoned_turn_is_written_once_by_its_last_holder() {
        let lines = logged(|logs| {
            let log = logs.begin("turn-1");
            let late = log.clone();
            log.set("text", json!("remove the ads"));
            drop(log);
            late.step(
                "tool",
                json!({"tool":"browser.snapshot","result":{"nodes":[1]}}),
            );
        });
        let [line] = &lines[..] else {
            panic!("one line")
        };
        assert_eq!(line["turn"], "turn-1");
        assert_eq!(line["outcome"], "not_finished");
        assert_eq!(line["steps"][0]["result"]["nodes"], json!([1]));
    }

    #[test]
    fn a_line_is_private_to_the_person() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        append(dir.path(), &json!({"at":"2026-12-23T00:00:00-0800"})).unwrap();
        let file = dir.path().join("softmax-2026-12-23.jsonl");
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    /// Softmax was quit two seconds after a request, whose own thread was still busy
    /// when the hub ended, so nothing of it was logged.
    #[test]
    fn a_request_that_runs_when_the_hub_stops_is_written_once() {
        let written = logged(|logs| {
            let busy = logs.begin("busy");
            busy.set("heard", json!("what is this"));
            busy.step("context", json!({}));
            let ended = logs.begin("ended");
            ended.set("outcome", json!("done"));
            drop(ended);
            logs.finish(Duration::from_secs(5));
            busy.step("tool", json!({}));
            busy.set("outcome", json!("done"));
            logs.finish(Duration::from_secs(5));
        });
        assert_eq!(written.len(), 2);
        let busy = written.iter().find(|l| l["turn"] == "busy").unwrap();
        assert_eq!(busy["outcome"], "interrupted");
        assert_eq!(busy["heard"], "what is this");
        assert_eq!(busy["steps"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_stopping_hub_does_not_wait_for_a_hung_disk() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let logs = Logs::with(move |_| {
            let _ = held.recv();
        })
        .unwrap();
        let _busy = logs.begin("busy");
        let began = Instant::now();
        logs.finish(Duration::from_millis(100));
        assert!(began.elapsed() < Duration::from_secs(2));
        drop(release);
    }

    #[test]
    fn a_writer_that_panics_or_hangs_does_not_hold_up_a_turn() {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (seen, saw) = std::sync::mpsc::channel();
        let mut first = true;
        let logs = Logs::with(move |body| {
            if body.is_none() {
                return;
            }
            if std::mem::take(&mut first) {
                panic!("injected");
            }
            seen.send(()).unwrap();
            let _ = held.recv();
        })
        .unwrap();
        drop(logs.begin("panics"));
        drop(logs.begin("hangs"));
        saw.recv_timeout(Duration::from_secs(5)).unwrap();
        let began = Instant::now();
        for _ in 0..WAITING * 2 {
            logs.begin("later").step("tool", json!({}));
        }
        assert!(began.elapsed() < Duration::from_secs(1));
        drop(release);
    }

    #[test]
    fn secrets_stay_out() {
        for (text, gone, kept) in [
            ("https://a.example/?token=abc123&page=2", "abc123", "page=2"),
            (
                "my password is hunter2 and the sky is blue",
                "hunter2",
                "sky",
            ),
            ("password=hunter!2long and more", "2long", "and more"),
            ("password=\"hunter2\" ok", "hunter2", "ok"),
            ("token: abc123 ok", "abc123", "ok"),
            ("{\"token\":\"abc123\",\"n\":1}", "abc123", "\"n\":1"),
            ("the API key is abcd1234 ok", "abcd1234", "ok"),
            ("Authorization: Basic dXNlcjpw\nnext", "dXNl", "next"),
            ("Cookie: sid=abcdef; b=c\nnext", "abcdef", "next"),
            ("Bearer abcdefghijklmnopqrstuvwxyz ok", "abcdefg", "ok"),
            ("use sk-proj-abcdefghijklmnop ok", "abcdefg", "ok"),
        ] {
            let seen = scrub(text);
            assert!(!seen.contains(gone), "{seen}");
            assert!(seen.contains(kept), "{seen}");
        }
        for text in [
            "error code: stale_page",
            "reset my password on GitHub",
            "Ärger: ok",
        ] {
            assert_eq!(scrub(text), text);
        }
        let seen = clean(json!({"password":"hunter2","error":{"code":"stale_page"},
            "attention":{"selected":"a private note"}}))
        .to_string();
        assert!(!seen.contains("hunter2") && !seen.contains("private note"));
        assert!(seen.contains("stale_page") && seen.contains("\"selected\":16"));
        // A key that straddles the cut leaves nothing behind.
        let long = format!("{} ghp_{}", "a".repeat(TEXT - 10), "b".repeat(30));
        assert!(!clean(json!(long)).to_string().contains("ghp_"));
    }

    #[test]
    fn visits_and_cookies_stay_out_of_everything_after_them() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            log.set("text", json!("where was I yesterday?"));
            log.step(
                "tool",
                json!({"tool":"browser.history","args":{"text":"clinic"},
                "result":{"items":["clinic.example"]}}),
            );
            log.step("model", json!({"text":"You read clinic.example"}));
            log.set("reply", json!("You read clinic.example"));
        });
        assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
        assert_eq!(lines[0]["text"], "where was I yesterday?");
    }

    #[test]
    fn calendar_events_stay_out_of_everything_after_them() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            log.step(
                "tool",
                json!({"tool":"calendar.events","args":{},
                "result":{"events":[{"untrusted_title":"clinic"}]}}),
            );
            log.step(
                "tool",
                json!({"tool":"reminders.set","args":{"text":"clinic","in_seconds":60},
                "result":{"id":1,"text":"clinic"}}),
            );
            log.step("model", json!({"text":"Next is the clinic"}));
            log.set("reply", json!("Next is the clinic"));
        });
        assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
    }

    #[test]
    fn found_file_names_stay_out_of_everything_after_them() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            log.step(
                "tool",
                json!({"tool":"files.find","args":{"query":"clinic"},
                "result":{"files":[{"untrusted_name":"clinic.pdf"}]}}),
            );
            assert!(log.read_private());
            log.step("model", json!({"text":"clinic.pdf is in Downloads"}));
            log.set("reply", json!("clinic.pdf is in Downloads"));
        });
        assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
    }

    #[test]
    fn a_turn_knows_whether_it_read_private_things() {
        logged(|logs| {
            let log = logs.begin("t");
            log.step("tool", json!({"tool":"reminders.set","result":{"id":1}}));
            assert!(!log.read_private());
            log.step("tool", json!({"tool":"calendar.events","result":{}}));
            assert!(log.read_private());
            for tool in ["slack.search", "github.notifications", "gmail.search"] {
                let account = logs.begin(tool);
                account.step("tool", json!({"tool":tool,"result":{}}));
                assert!(account.read_private(), "{tool}");
            }

            let long = logs.begin("u");
            for _ in 0..200 {
                long.step(
                    "chrome",
                    json!({"tool":"browser.extract","result":"x".repeat(TEXT)}),
                );
            }
            assert!(!long.read_private());
            long.step(
                "chrome",
                json!({"tool":"browser.history","result":"y".repeat(TEXT)}),
            );
            assert!(long.read_private(), "a dropped step counts too");

            let late = logs.begin("v");
            late.0.hand_over("hub_stopped");
            assert!(late.read_private());
        });
    }

    #[test]
    fn what_an_account_holds_stays_out_of_everything_after_it() {
        for tool in ["slack.search", "github.notifications", "gmail.search"] {
            let lines = logged(|logs| {
                let log = logs.begin("t");
                log.step(
                    "tool",
                    json!({"tool":tool,"args":{"query":"clinic"},"result":{"messages":["clinic"]}}),
                );
                log.step("model", json!({"text":"About the clinic"}));
                log.set("reply", json!("About the clinic"));
            });
            assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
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
        for path in [&file(0), &file(27), &file(29), &file(45), &notes] {
            fs::write(path, "").unwrap();
        }
        expire(root.path(), now);
        assert!(file(0).exists() && file(27).exists() && notes.exists());
        assert!(!file(29).exists() && !file(45).exists());
    }

    #[test]
    fn a_long_turn_stays_bounded() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            for _ in 0..200 {
                log.step("tool", json!({"result": "é".repeat(TEXT)}));
            }
        });
        assert!(lines[0].to_string().len() < LINE + 4096);
        assert!(lines[0]["steps_dropped"].as_u64().unwrap() > 0);
    }

    #[test]
    fn a_dropped_step_still_hides_what_came_of_it() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            log.step("model", json!({"text": "Looking."}));
            for _ in 0..200 {
                log.step(
                    "chrome",
                    json!({"tool": "browser.extract", "result": "x".repeat(TEXT)}),
                );
            }
            log.step(
                "chrome",
                json!({"tool": "browser.history", "result": "y".repeat(TEXT)}),
            );
            log.step("model", json!({"text": "You visited secret.example"}));
            log.set("reply", json!("You visited secret.example"));
        });
        let line = lines[0].to_string();
        assert!(line.contains("Looking."));
        assert!(
            !line.contains("secret.example") && !line.contains("yyyy"),
            "a visit is in the log"
        );
    }

    /// Only the start of a long text is kept, so only that counts.
    #[test]
    fn long_results_do_not_push_out_later_steps() {
        let lines = logged(|logs| {
            let log = logs.begin("t");
            for _ in 0..80 {
                log.step(
                    "chrome",
                    json!({"tool": "browser.extract", "result": "x".repeat(20 * TEXT)}),
                );
            }
        });
        assert_eq!(lines[0]["steps_dropped"], Value::Null);
        assert_eq!(lines[0]["steps"].as_array().unwrap().len(), 80);
    }
}
#[cfg(test)]
#[path = "turn_log/bridge_tests.rs"]
mod bridge_tests;
