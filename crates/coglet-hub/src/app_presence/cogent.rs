//! Shares the conversation with the person's own cogent on Cogora (ADR-0072), so that it goes
//! on in whichever face they talk to next. The app still answers by itself, so a turn waits
//! for this only briefly, and works without it.
//!
//! The sign-in is the one that `cloudflared` keeps. Nothing here opens a browser to get one,
//! and the token stays in memory.
mod upload;

use super::turn_log::scrub;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const COGORA: &str = "https://cogora.nexus.softmax.com";
/// How long a turn waits, counted from when the person asked.
pub(super) const WAIT: Duration = Duration::from_millis(1500);
const REQUEST: Duration = Duration::from_secs(6);
const TOOL: Duration = Duration::from_secs(5);
/// After a failure no turn asks for so long, and what waits is told again.
pub(super) const PAUSE: Duration = Duration::from_secs(60);
/// The same for a failure that will hardly pass by itself, such as a cogent with older code.
const LONG_PAUSE: Duration = Duration::from_secs(600);
/// Exchanges that wait while the cogent can't be reached. It takes 8 at once.
const MAX_WAITING: usize = 8;
/// How long the answer to who their cogent is counts before anything is told to it. They
/// can pick another one.
const WHOSE: Duration = Duration::from_secs(300);
/// The same when nothing is told, so that a turn after an idle time doesn't wait to ask
/// again. Telling what was said, after that turn, asks again.
const WHOSE_TO_READ: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_REPLY: u64 = 512 * 1024;

/// Present only once the person chose to share the conversation.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Prints the token of the person's sign-in.
    pub cloudflared: PathBuf,
    #[serde(default = "default_url")]
    pub url: String,
    /// Upload bounded, content-free turn summaries. Off unless explicitly enabled.
    #[serde(default)]
    pub stream_turn_logs: bool,
}
fn default_url() -> String {
    COGORA.into()
}
impl Settings {
    pub(super) fn valid(&self) -> bool {
        self.cloudflared.is_absolute() && super::valid_endpoint(&self.url, COGORA)
    }
}

pub(super) type Past = Vec<(String, String)>;

#[derive(Clone)]
struct Exchange {
    id: String,
    said: String,
    answer: String,
}

#[derive(Default)]
struct Talk {
    /// The latest exchanges as the cogent last told them, once it has.
    known: Option<Past>,
    /// Those that it has not confirmed yet, the latest last.
    waiting: VecDeque<Exchange>,
    paused: Option<(Instant, Duration)>,
}

#[derive(Default)]
struct State {
    client: Option<reqwest::blocking::Client>,
    token: Option<String>,
    /// The path of their cogent, and when Cogora said so.
    path: Option<(String, Instant)>,
    number: u64,
}

pub(super) struct Cogent {
    settings: Settings,
    /// Held during a request, so there is one at a time.
    state: Mutex<State>,
    /// Never held for longer than a moment.
    talk: Mutex<Talk>,
}

impl Cogent {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            state: Mutex::default(),
            talk: Mutex::default(),
        }
    }
    /// Notes a finished exchange, without what looks like a secret. `tell` sends it. `id` must
    /// be new for each, because the cogent keeps each id once.
    pub fn note(&self, id: String, said: &str, answer: &str) {
        let mut talk = self.talk.lock().unwrap();
        if talk.waiting.len() == MAX_WAITING {
            talk.waiting.pop_front();
        }
        let (said, answer) = (scrub(said), scrub(answer));
        talk.waiting.push_back(Exchange { id, said, answer });
    }
    /// Tells the cogent what waits. Blocks; call it on a blocking worker.
    pub fn tell(&self) -> Result<(), &'static str> {
        // No turn waits for this, so it is worth a try unless it can hardly work.
        self.exchange(true, |talk| match talk.paused {
            Some((at, long)) if long == LONG_PAUSE && at.elapsed() < long => Some(Err("paused")),
            _ => talk.waiting.is_empty().then_some(Ok(())),
        })
    }
    /// Gets what was said in other faces. Blocks; call it on a blocking worker.
    pub fn catch_up(&self) -> Result<(), &'static str> {
        self.exchange(true, |talk| match talk.paused {
            Some((at, long)) if at.elapsed() < long => Some(Err("paused")),
            _ => None,
        })
    }
    /// Warms token, path, and initial history at startup without arming pause backoff
    /// on transient boot failures. Blocks; call it on a blocking worker.
    pub fn warm(&self) -> Result<(), &'static str> {
        self.exchange(false, |talk| match talk.paused {
            Some((at, long)) if at.elapsed() < long => Some(Err("paused")),
            _ => None,
        })
    }
    /// The conversation for the planner. `here` is what this app remembers by itself, and says
    /// where the person was. Before the cogent has answered once, that is all there is. `withheld`
    /// says which of `here` the cogent was never told, so they stay next to what came before them.
    pub fn joined(
        &self,
        here: Past,
        places: Vec<Option<Value>>,
        withheld: &[bool],
    ) -> (Past, Vec<Option<Value>>) {
        let talk = self.talk.lock().unwrap();
        let Some(known) = &talk.known else {
            return (here, places);
        };
        let waiting = talk.waiting.iter();
        let waiting = waiting.map(|e| (e.said.clone(), e.answer.clone()));
        let all: Past = known.iter().cloned().chain(waiting).collect();
        let old = all
            .len()
            .saturating_sub(coglet_llm::computer::HISTORY_TURNS);
        let mut here: Vec<_> = here.into_iter().zip(places).map(Some).collect();
        // From the end, because the same words can come twice.
        let mut joined: Vec<_> = all.into_iter().skip(old).rev().collect();
        let joined = joined.drain(..).map(|(said, answer)| {
            let own = here.iter_mut().enumerate().rev().find(|(n, own)| {
                withheld.get(*n) != Some(&true)
                    && own
                        .as_ref()
                        .is_some_and(|((s, a), _)| is_cut(&said, s) && is_cut(&answer, a))
            });
            match own.and_then(|(n, own)| own.take().map(|own| (Some(n), own))) {
                Some(own) => own,
                None => (None, ((said, answer), None)),
            }
        });
        let mut joined: Vec<_> = joined.collect();
        joined.reverse();
        for (n, own) in here.into_iter().enumerate() {
            let Some(own) = own.filter(|_| withheld.get(n) == Some(&true)) else {
                continue;
            };
            let before = joined
                .iter()
                .rposition(|(at, _)| at.is_some_and(|at| at < n));
            let after = || {
                joined
                    .iter()
                    .position(|(at, _)| at.is_some_and(|at| at > n))
            };
            let at = before
                .map(|at| at + 1)
                .or_else(after)
                .unwrap_or(joined.len());
            joined.insert(at, (Some(n), own));
        }
        let old = joined
            .len()
            .saturating_sub(coglet_llm::computer::HISTORY_TURNS);
        joined.into_iter().skip(old).map(|(_, own)| own).unzip()
    }
    pub(super) fn url(&self) -> &str {
        &self.settings.url
    }
    /// Asks the app at `path` through the cogent, and returns what the cogent says. Without
    /// `text` it only asks whether the app answers. Blocks for up to `wait`, without holding
    /// back the conversation.
    pub(super) fn ask_app(
        &self,
        path: &str,
        text: Option<&str>,
        voice: bool,
        wait: Duration,
        current: impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let mut retried = false;
        loop {
            if !current() {
                return Err("stopped");
            }
            let (request, number) = {
                let mut state = self.state.lock().unwrap();
                if !current() {
                    return Err("stopped");
                }
                let to = match self.signed_in(&mut state) {
                    Err("signed_out") if !retried && state.token.take().is_some() => {
                        retried = true;
                        continue;
                    }
                    other => other?,
                };
                state.number += 1;
                let number = state.number;
                let mut app = json!({"path": path});
                if let Some(text) = text {
                    app["text"] = json!(text);
                    app["voice"] = json!(voice);
                }
                let body = json!({"kind": "cogent.ask", "timeout_ms": wait.as_millis() as u64,
                    "body": {"app_ask": app, "number": number}});
                let client = state.client.as_ref().ok_or("unreachable")?;
                let request = client
                    .post(format!("{}/v1/coglets{to}:ask", self.settings.url))
                    .header(
                        "cf-access-token",
                        state.token.as_deref().unwrap_or_default(),
                    )
                    .timeout(wait + Duration::from_secs(1))
                    .json(&body);
                (request, number)
            };
            // Setup can block on sign-in, discovery or another request. Fence the send
            // after all of it, including each refused-token retry.
            if !current() {
                return Err("stopped");
            }
            let response = request.send().map_err(|_| "unreachable")?;
            match response.status().as_u16() {
                200 => return answered(response, number),
                status => match refused(status) {
                    // Refused at the door, so nobody was asked.
                    "signed_out" if !retried => {
                        retried = true;
                        let mut state = self.state.lock().unwrap();
                        state.token = None;
                        state.path = None;
                    }
                    why => return Err(why),
                },
            }
        }
    }
    /// The path of their cogent, with a token and a client ready for it.
    fn signed_in(&self, state: &mut State) -> Result<String, &'static str> {
        self.client(state)?;
        if state.token.is_none() {
            state.token = Some(self.token()?);
        }
        match &state.path {
            Some((path, at)) if at.elapsed() < WHOSE => Ok(path.clone()),
            _ => {
                let path = self.whose(state)?;
                state.path = Some((path.clone(), Instant::now()));
                Ok(path)
            }
        }
    }
    /// One request, unless `done` says that none is needed.
    fn exchange(
        &self,
        arm_pause: bool,
        done: impl Fn(&Talk) -> Option<Result<(), &'static str>>,
    ) -> Result<(), &'static str> {
        // Before waiting for another request, and again after it.
        if let Some(result) = done(&self.talk.lock().unwrap()) {
            return result;
        }
        let mut state = self.state.lock().unwrap();
        let told: Vec<_> = {
            let talk = self.talk.lock().unwrap();
            if let Some(result) = done(&talk) {
                return result;
            }
            talk.waiting.iter().cloned().collect()
        };
        // A token that ran out is replaced once. cloudflared may hold a newer one.
        let past = match self.ask(&mut state, &told) {
            Err("signed_out") if state.token.take().is_some() => {
                state.path = None;
                self.ask(&mut state, &told)
            }
            other => other,
        };
        let mut talk = self.talk.lock().unwrap();
        match past {
            Ok(past) => {
                talk.waiting
                    .retain(|waits| told.iter().all(|t| t.id != waits.id));
                talk.known = Some(past);
                talk.paused = None;
                Ok(())
            }
            Err(why) => {
                if arm_pause {
                    // One that has answered before is only busy or away for a while.
                    let long = talk.known.is_none()
                        && matches!(why, "no_answer" | "no_tool" | "nobody" | "denied");
                    // A sign-in can finish between turns. Never hide that recovery behind
                    // a failure backoff: the next turn must read cloudflared's new token.
                    talk.paused = (why != "signed_out")
                        .then(|| (Instant::now(), if long { LONG_PAUSE } else { PAUSE }));
                }
                Err(why)
            }
        }
    }
    fn ask(&self, state: &mut State, told: &[Exchange]) -> Result<Past, &'static str> {
        if state.token.is_none() {
            state.token = Some(self.token()?);
        }
        let counts = if told.is_empty() {
            WHOSE_TO_READ
        } else {
            WHOSE
        };
        let path = match &state.path {
            Some((path, at)) if at.elapsed() < counts => path.clone(),
            _ => {
                let path = self.whose(state)?;
                state.path = Some((path.clone(), Instant::now()));
                path
            }
        };
        state.number += 1;
        let number = state.number;
        let path = format!("/v1/coglets{path}:ask");
        let told: Vec<_> = told
            .iter()
            .map(|e| json!({"id": e.id, "said": e.said, "answer": e.answer}))
            .collect();
        let body = json!({"kind": "cogent.ask", "timeout_ms": REQUEST.as_millis() as u64,
            "body": {"catch_up": {"told": told}, "number": number}});
        let answer = self.post(state, &path, &body).inspect_err(|why| {
            if *why == "nobody" {
                state.path = None;
            }
        })?;
        // A cogent with older code says nothing to this, and the stream ends.
        for line in BufReader::new(answer.take(MAX_REPLY)).lines() {
            let line = line.map_err(|_| "unreachable")?;
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let said: Value = serde_json::from_str(data).unwrap_or_default();
            let body = &said["body"];
            if body["number"] == number && !body["past"].is_null() {
                return Past::deserialize(&body["past"]).map_err(|_| "invalid_answer");
            }
        }
        Err("no_answer")
    }
    /// The path of the person's own cogent.
    fn whose(&self, state: &mut State) -> Result<String, &'static str> {
        let answer = self.send(state, "/v1/connect/cogent", None)?;
        let found = answer.status().is_success();
        if !found && answer.status().as_u16() != 404 {
            return Err(refused(answer.status().as_u16()));
        }
        let answer: Value = answer.json().unwrap_or_default();
        if found {
            let path = answer["path"].as_str().filter(|path| valid_cogent(path));
            return Ok(path.ok_or("invalid_answer")?.to_owned());
        }
        if answer["code"] == "no_cogent" {
            return Err("nobody");
        }
        // An older Cogora doesn't say, and there it has this name.
        let answer = self.post(state, "/v1/commands", &json!({"command": "pwd"}))?;
        let answer: Value = answer.json().map_err(|_| "invalid_answer")?;
        let home = answer["cwd"].as_str().filter(|path| valid_home(path));
        Ok(format!("{}/cogent", home.ok_or("nobody")?))
    }
    fn post(
        &self,
        state: &mut State,
        path: &str,
        body: &Value,
    ) -> Result<reqwest::blocking::Response, &'static str> {
        let response = self.send(state, path, Some(body))?;
        match response.status().as_u16() {
            200 => Ok(response),
            status => Err(refused(status)),
        }
    }
    /// A `POST` if there is a body, and a `GET` if there is none.
    fn send(
        &self,
        state: &mut State,
        path: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::blocking::Response, &'static str> {
        self.client(state)?;
        let client = state.client.as_ref().ok_or("unreachable")?;
        let url = format!("{}{path}", self.settings.url);
        let request = match body {
            Some(body) => client.post(url).json(body),
            None => client.get(url),
        };
        request
            .header(
                "cf-access-token",
                state.token.as_deref().unwrap_or_default(),
            )
            .send()
            .map_err(|_| "unreachable")
    }
    fn client(&self, state: &mut State) -> Result<(), &'static str> {
        if state.client.is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
            // Cloudflare redirects to its sign-in page, and the token must not follow.
            let client = reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .timeout(REQUEST + Duration::from_secs(1))
                .build();
            state.client = Some(client.map_err(|_| "unreachable")?);
        }
        Ok(())
    }
    pub(super) fn token(&self) -> Result<String, &'static str> {
        let app = format!("--app={}", self.settings.url);
        let mut child = Command::new(&self.settings.cloudflared)
            .args(["access", "token", &app])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "no_tool")?;
        let ends = Instant::now() + TOOL;
        // A token is far smaller than a pipe, so the tool never waits for a reader.
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < ends => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("signed_out");
                }
            }
        };
        let mut printed = String::new();
        if let Some(out) = child.stdout.take() {
            let _ = out.take(16 * 1024).read_to_string(&mut printed);
        }
        let token = printed.trim();
        let parts: Vec<_> = token.split('.').collect();
        let letters = |part: &&str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if status.success() && parts.len() == 3 && parts.iter().all(letters) {
            Ok(token.to_owned())
        } else {
            Err("signed_out")
        }
    }
}

/// The answer to question `number` in an `:ask` stream.
fn answered(answer: reqwest::blocking::Response, number: u64) -> Result<Value, &'static str> {
    for line in BufReader::new(answer.take(MAX_REPLY)).lines() {
        let line = line.map_err(|_| "unreachable")?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let mut said: Value = serde_json::from_str(data).unwrap_or_default();
        if said["body"]["number"] == number {
            return Ok(said["body"].take());
        }
    }
    Err("no_answer")
}

fn refused(status: u16) -> &'static str {
    match status {
        300..=399 | 401 => "signed_out",
        403 => "denied",
        404 | 409 => "nobody",
        _ => "unreachable",
    }
}

/// `/user/NAME`, and nothing that would lead elsewhere in an address.
fn valid_home(path: &str) -> bool {
    path.strip_prefix("/user/").is_some_and(valid_name)
}
/// `/user/NAME/NAME` or `/user/NAME/cogent/babybear`, in the same way.
fn valid_cogent(path: &str) -> bool {
    path.strip_suffix("/cogent/babybear")
        .is_some_and(valid_home)
        || path
            .rsplit_once('/')
            .is_some_and(|(home, name)| valid_home(home) && valid_name(name))
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Whether the cogent's `told` is this app's `own` text, or the start of it if that is long.
fn is_cut(told: &str, own: &str) -> bool {
    let own = scrub(own);
    let own = own.trim();
    told == own || told.len() > 1024 && own.starts_with(told)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc;

    fn pair(said: &str, answer: &str) -> (String, String) {
        (said.into(), answer.into())
    }

    /// Answers each request with the next reply, and passes on what was asked.
    pub(super) fn cogora(replies: Vec<(u16, String)>) -> (String, mpsc::Receiver<(String, Value)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            for (status, reply) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let line = line.to_ascii_lowercase();
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    head += &line;
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                let reply = reply.replace("NUMBER", &body["body"]["number"].to_string());
                write!(stream, "HTTP/1.1 {status} X\r\nconnection: close\r\nlocation: /login\r\ncontent-length: {}\r\n\r\n{reply}", reply.len()).unwrap();
                tell.send((head, body)).unwrap();
            }
        });
        (url, told)
    }
    pub(super) fn tool(dir: &tempfile::TempDir, script: &str) -> PathBuf {
        let path = dir.path().join("cloudflared");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A process that another test starts meanwhile holds the file open for a moment, and
        // until then it can't run.
        while let Err(e) = Command::new(&path).stdout(Stdio::null()).status() {
            assert_eq!(e.kind(), std::io::ErrorKind::ExecutableFileBusy);
            std::thread::sleep(Duration::from_millis(5));
        }
        path
    }
    fn past(pairs: Value) -> (u16, String) {
        let old = json!({"kind": "cogent.answer", "body": {"past": [["old", "old"]], "number": 0}});
        (
            200,
            format!(
                ": waiting\n\ndata: {old}\n\ndata: {{\"kind\":\"cogent.answer\",\"body\":{{\"past\":{pairs},\"number\":NUMBER}}}}\n\n"
            ),
        )
    }
    pub(super) fn whose() -> (u16, String) {
        (200, json!({"path": "/user/dana/cogent-web"}).to_string())
    }

    #[test]
    fn exchanges_reach_the_cogent_once_it_can_be_reached() {
        let dir = tempfile::tempdir().unwrap();
        let (url, told) = cogora(vec![
            whose(),
            (503, String::new()),
            past(json!([["Hi", "Hello."]])),
        ]);
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        cogent.note("1".into(), "Open it", "Done.");
        assert_eq!(cogent.tell(), Err("unreachable"));
        assert_eq!(
            cogent.catch_up(),
            Err("paused"),
            "no turn waits again at once"
        );
        let own = vec![pair("Open it", "Done.")];
        assert_eq!(cogent.joined(own.clone(), vec![None], &[]).0, own);
        let secret = "sk-abcdefghijklmnopqrstuvwxyz";
        cogent.note("2".into(), "And that", &format!("It is {secret}."));
        cogent.tell().unwrap();
        cogent.tell().unwrap(); // Nothing waits, so nothing is sent.
        assert_eq!(cogent.joined(vec![], vec![], &[]).0, [pair("Hi", "Hello.")]);

        let (head, _) = told.recv().unwrap();
        assert!(head.starts_with("get /v1/connect/cogent "));
        assert!(head.contains("cf-access-token: aa.bb.cc"));
        told.recv().unwrap();
        let (head, body) = told.recv().unwrap();
        assert!(head.starts_with("post /v1/coglets/user/dana/cogent-web:ask "));
        let ids = body["body"]["catch_up"]["told"].as_array().unwrap().iter();
        assert_eq!(
            ids.map(|t| t["id"].as_str().unwrap()).collect::<Vec<_>>(),
            ["1", "2"]
        );
        assert!(!body.to_string().contains(secret));
    }

    #[test]
    fn a_token_that_ran_out_is_replaced_once_and_follows_no_redirect() {
        let dir = tempfile::tempdir().unwrap();
        let (url, told) = cogora(vec![
            whose(),
            (302, String::new()),
            whose(),
            past(json!([])),
            (302, String::new()),
            (302, String::new()),
        ]);
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        cogent.catch_up().unwrap();
        assert_eq!(cogent.catch_up(), Err("signed_out"));
        for path in [
            "get /v1/connect/cogent ",
            "post /v1/coglets/",
            "get /v1/connect/cogent ",
            "post /v1/coglets/",
            "post /v1/coglets/",
            "get /v1/connect/cogent ",
        ] {
            assert!(told.recv().unwrap().0.starts_with(path));
        }
    }

    #[test]
    fn nothing_is_sent_without_a_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        for script in [
            "echo 'Unable to find token'; exit 1",
            "echo no token here",
            ":",
        ] {
            let cogent = Cogent::new(Settings {
                stream_turn_logs: false,
                cloudflared: tool(&dir, script),
                url: "http://127.0.0.1:9".into(),
            });
            assert_eq!(cogent.catch_up(), Err("signed_out"));
        }
        let missing = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: "/nowhere/cloudflared".into(),
            url: "http://127.0.0.1:9".into(),
        });
        assert_eq!(missing.catch_up(), Err("no_tool"));
    }

    #[test]
    fn signing_in_recovers_on_the_very_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _told) = cogora(vec![
            whose(),
            past(json!([["From Chrome", "Shared reply"]])),
        ]);
        let ready = dir.path().join("signed-in");
        let script = format!("test -f '{}' && echo aa.bb.cc", ready.display());
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: tool(&dir, &script),
            url,
        });
        assert_eq!(cogent.catch_up(), Err("signed_out"));
        assert!(cogent.talk.lock().unwrap().paused.is_none());
        std::fs::write(ready, "").unwrap();
        cogent.catch_up().unwrap();
        assert_eq!(
            cogent.joined(vec![], vec![], &[]).0,
            [pair("From Chrome", "Shared reply")]
        );
    }

    /// A cogent that said `known`, and has not heard `waiting` yet.
    fn cogent(known: Past, waiting: &[(&str, &str)]) -> Cogent {
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: "/nowhere".into(),
            url: COGORA.into(),
        });
        cogent.talk.lock().unwrap().known = Some(known);
        for (said, answer) in waiting {
            cogent.note((*said).into(), said, answer);
        }
        cogent
    }

    #[test]
    fn both_conversations_become_one_in_their_order() {
        let place = Some(json!({"site": "shop.example"}));
        let known = vec![pair("In Chrome", "Yes."), pair("On the Mac", "Done.")];
        let here = vec![pair("On the Mac", "Done."), pair("Just now", "Sure.")];
        let (all, places) =
            cogent(known, &[("Just now", "Sure.")]).joined(here, vec![place.clone(), None], &[]);
        assert_eq!(
            all,
            [
                pair("In Chrome", "Yes."),
                pair("On the Mac", "Done."),
                pair("Just now", "Sure.")
            ]
        );
        assert_eq!(places, [None, place.clone(), None]);

        // What the cogent has confirmed and no longer lists is old, and must not look new.
        let app: Past = (1..9).map(|n| pair(&format!("A{n}"), "a")).collect();
        let mut known = app[1..5].to_vec();
        known.push(pair("C1", "c"));
        known.extend_from_slice(&app[5..]);
        let (all, places) = cogent(known.clone(), &[]).joined(app, vec![place; 8], &[]);
        assert_eq!(all, known);
        assert_eq!((places.len(), places[4].is_none()), (8, true));
        let elsewhere: Past = (0..8).map(|n| pair(&format!("C{n}"), "c")).collect();
        let (all, _) =
            cogent(elsewhere.clone(), &[]).joined(vec![pair("A1", "a")], vec![None], &[]);
        assert_eq!(all, elsewhere);
        let (all, _) = cogent(elsewhere, &[("new", "b")]).joined(vec![], vec![], &[]);
        assert_eq!((all.len(), all.last()), (8, Some(&pair("new", "b"))));

        let long = "x".repeat(4096);
        let (all, _) = cogent(vec![pair("q", &long[..4000])], &[]).joined(
            vec![pair("q", &long)],
            vec![None],
            &[],
        );
        assert_eq!(all, [pair("q", &long)]);
    }

    #[test]
    fn an_app_is_asked_through_the_cogent_and_only_its_number_counts() {
        let dir = tempfile::tempdir().unwrap();
        let stale = json!({"kind": "cogent.answer", "body": {"say": "old", "number": 0}});
        let said = format!(
            "data: {stale}\n\ndata: {{\"kind\":\"cogent.answer\",\"body\":{{\"say\":\"A list.\",\"number\":NUMBER}}}}\n\n"
        );
        let (url, told) = cogora(vec![
            whose(),
            (302, String::new()),
            whose(),
            (200, said),
            (403, String::new()),
        ]);
        let cogent = Cogent::new(Settings {
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        let app = "/user/dana/runtimes/w1";
        let ask = || {
            cogent.ask_app(
                app,
                Some("What is open?"),
                false,
                Duration::from_secs(5),
                || true,
            )
        };
        assert_eq!(ask().unwrap()["say"], "A list.");
        assert_eq!(ask(), Err("denied"));
        for _ in 0..3 {
            told.recv().unwrap();
        }
        let (head, body) = told.recv().unwrap();
        assert!(head.starts_with("post /v1/coglets/user/dana/cogent-web:ask "));
        assert_eq!(body["body"]["app_ask"]["path"], app);
        assert_eq!(body["body"]["app_ask"]["text"], "What is open?");
    }

    include!("cogent/app_cancel_test.rs");

    #[test]
    fn a_cogent_with_older_code_is_left_alone_for_longer() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _told) = cogora(vec![whose(), (200, "event: end\ndata: {}\n\n".into())]);
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        cogent.note("1".into(), "Hi", "Hello.");
        assert_eq!(cogent.catch_up(), Err("no_answer"));
        assert_eq!(cogent.tell(), Err("paused"));
        assert_eq!(cogent.talk.lock().unwrap().waiting.len(), 1);

        // One that has answered before is asked again soon.
        let (url, _told) = cogora(vec![whose(), past(json!([])), (409, String::new())]);
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        cogent.catch_up().unwrap();
        cogent.note("1".into(), "Hi", "Hello.");
        assert_eq!(cogent.tell(), Err("nobody"));
        assert_ne!(cogent.tell(), Err("paused"));
    }

    #[test]
    fn it_talks_to_the_cogent_that_they_picked() {
        let dir = tempfile::tempdir().unwrap();
        let start = |replies| {
            let (url, told) = cogora(replies);
            let cloudflared = tool(&dir, "echo aa.bb.cc");
            (
                Cogent::new(Settings {
                    cloudflared,
                    url,
                    stream_turn_logs: false,
                }),
                told,
            )
        };
        // One without that route, and a pick that is asked for again after a while.
        let home = (200, json!({"cwd": "/user/dana"}).to_string());
        let old = (404, String::new());
        let (cogent, told) = start(vec![old, home, past(json!([])), whose(), past(json!([]))]);
        cogent.catch_up().unwrap();
        let ago = Instant::now().checked_sub(WHOSE).unwrap();
        cogent.state.lock().unwrap().path.as_mut().unwrap().1 = ago;
        cogent.note("1".into(), "Hi", "Hello.");
        cogent.catch_up().unwrap();
        for path in [
            "get /v1/connect/cogent ",
            "post /v1/commands ",
            "post /v1/coglets/user/dana/cogent:ask ",
            "get /v1/connect/cogent ",
            "post /v1/coglets/user/dana/cogent-web:ask ",
        ] {
            assert!(told.recv().unwrap().0.starts_with(path), "{path}");
        }

        // Without a cogent nothing is made up.
        let nobody = json!({"error": "no Cogent yet", "code": "no_cogent"});
        let (cogent, _told) = start(vec![(404, nobody.to_string())]);
        assert_eq!(cogent.catch_up(), Err("nobody"));
        let elsewhere = json!({"path": "/user/dana/../sam/cogent"});
        let (cogent, _told) = start(vec![(200, elsewhere.to_string())]);
        assert_eq!(cogent.catch_up(), Err("invalid_answer"));

        // One that is gone is looked for again.
        let (cogent, _told) = start(vec![whose(), past(json!([])), (404, String::new())]);
        cogent.catch_up().unwrap();
        assert_eq!(cogent.catch_up(), Err("nobody"));
        assert!(cogent.state.lock().unwrap().path.is_none());
    }

    #[test]
    fn a_cogent_may_be_one_level_further_down() {
        assert!(valid_cogent("/user/dana/cogent/babybear"));
        for path in [
            "/user/dana/x/babybear",
            "/user/../cogent/babybear",
            "/user/dana/cogent/x",
        ] {
            assert!(!valid_cogent(path), "{path}");
        }
    }

    #[test]
    fn only_a_home_of_a_person_is_used() {
        for path in ["/user/dana", "/user/d.b-c_1"] {
            assert!(valid_home(path));
        }
        for path in [
            "/",
            "/user/",
            "/user/..",
            "/user/a/b",
            "/user/a?b",
            "/sys/x",
        ] {
            assert!(!valid_home(path), "{path}");
        }
    }

    #[test]
    fn what_the_cogent_was_not_told_stays_in_the_conversation() {
        let known = vec![pair("Hi", "Hello."), pair("Web", "w"), pair("Bye", "b")];
        let here = vec![
            pair("Hi", "Hello."),
            pair("What's next?", "The clinic."),
            pair("Bye", "b"),
            pair("And then?", "Lunch."),
            pair("Gone there", "g"),
        ];
        let place = json!({"app": "Mail"});
        let mut places = vec![None; 5];
        places[1] = Some(place.clone());
        let withheld = [false, true, false, true, false];
        let (all, places) = cogent(known, &[]).joined(here, places, &withheld);
        assert_eq!(
            all.iter()
                .map(|(said, _)| said.as_str())
                .collect::<Vec<_>>(),
            ["Hi", "What's next?", "Web", "Bye", "And then?"]
        );
        assert_eq!(places, [None, Some(place), None, None, None]);

        // The same words can be withheld later.
        let (song, q) = (pair("Next song", "Done."), pair("Q", "a"));
        let here = vec![song.clone(), q.clone(), song.clone()];
        let known = cogent(vec![song, q], &[]);
        let (all, _) = known.joined(here.clone(), vec![None; 3], &[false, false, true]);
        assert_eq!(all, here);

        let full = (0..8).map(|n| pair(&n.to_string(), "a")).collect();
        let (all, places) = cogent(full, &[]).joined(vec![pair("Mine", "m")], vec![None], &[true]);
        assert_eq!((all.len(), places.len()), (8, 8));
        assert_eq!(all[7], pair("Mine", "m"));
    }

    #[test]
    fn a_turn_after_an_idle_time_reads_without_asking_whose_cogent() {
        let dir = tempfile::tempdir().unwrap();
        let picked = (200, json!({"path": "/user/dana/other"}).to_string());
        let replies = vec![
            whose(),
            past(json!([])),
            past(json!([])),
            picked,
            past(json!([])),
        ];
        let (url, told) = cogora(replies);
        let cloudflared = tool(&dir, "echo aa.bb.cc");
        let cogent = Cogent::new(Settings {
            cloudflared,
            url,
            stream_turn_logs: false,
        });
        cogent.warm().unwrap();
        let ago = Instant::now().checked_sub(WHOSE).unwrap();
        cogent.state.lock().unwrap().path.as_mut().unwrap().1 = ago;
        cogent.catch_up().unwrap();
        cogent.note("1".into(), "Hi", "Hello.");
        cogent.tell().unwrap();
        for path in [
            "get /v1/connect/cogent ",
            "post /v1/coglets/user/dana/cogent-web:ask ",
            "post /v1/coglets/user/dana/cogent-web:ask ",
            "get /v1/connect/cogent ",
            "post /v1/coglets/user/dana/other:ask ",
        ] {
            assert!(told.recv().unwrap().0.starts_with(path), "{path}");
        }
    }

    #[test]
    fn warm_populates_history_and_does_not_pause_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let start = |replies| {
            let (url, told) = cogora(replies);
            let cloudflared = tool(&dir, "echo aa.bb.cc");
            (
                Cogent::new(Settings {
                    cloudflared,
                    url,
                    stream_turn_logs: false,
                }),
                told,
            )
        };
        let (cogent, _told) = start(vec![whose(), past(json!([["Earlier", "Done."]]))]);
        cogent.warm().unwrap();
        let (all, _) = cogent.joined(vec![], vec![], &[]);
        assert_eq!(all, vec![pair("Earlier", "Done.")]);

        // A transient startup failure during warm() must not arm pause backoff.
        let (cogent, _told) = start(vec![
            (503, String::new()),
            whose(),
            past(json!([["Recovered", "Yes."]])),
        ]);
        assert_eq!(cogent.warm(), Err("unreachable"));
        cogent.catch_up().unwrap();
        let (all, _) = cogent.joined(vec![], vec![], &[]);
        assert_eq!(all, vec![pair("Recovered", "Yes.")]);
    }
}
