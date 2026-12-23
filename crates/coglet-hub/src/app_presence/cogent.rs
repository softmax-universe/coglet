//! Shares the conversation with the person's own cogent on Cogora (ADR-0072), so that it goes
//! on in whichever face they talk to next. The app still answers by itself, so a turn waits
//! for this only briefly, and works without it.
//!
//! The sign-in is the one that `cloudflared` keeps. Nothing here opens a browser to get one,
//! and the token stays in memory.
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
/// After a failure, such as a missing sign-in, nothing is tried for so long.
const PAUSE: Duration = Duration::from_secs(60);
/// Exchanges that wait while the cogent can't be reached. It takes 8 at once.
const MAX_WAITING: usize = 8;
const MAX_REPLY: u64 = 512 * 1024;

/// Present only once the person chose to share the conversation.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Prints the token of the person's sign-in.
    pub cloudflared: PathBuf,
    #[serde(default = "default_url")]
    pub url: String,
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

#[derive(Default)]
struct State {
    client: Option<reqwest::blocking::Client>,
    token: Option<String>,
    home: Option<String>,
    waiting: VecDeque<Value>,
    paused: Option<Instant>,
    number: u64,
}

pub(super) struct Cogent {
    settings: Settings,
    /// One request at a time, so that exchanges arrive in order.
    state: Mutex<State>,
    /// The latest exchanges as the cogent last told them.
    known: Mutex<Past>,
}

impl Cogent {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            state: Mutex::default(),
            known: Mutex::default(),
        }
    }
    pub fn known(&self) -> Past {
        self.known.lock().unwrap().clone()
    }
    /// Tells the cogent about a finished exchange. Blocks; call it on a blocking worker.
    /// `id` must be new for each exchange, because the cogent keeps each id once.
    pub fn tell(&self, id: &str, said: &str, answer: &str) -> Result<(), &'static str> {
        let mut state = self.state.lock().unwrap();
        if state.waiting.len() == MAX_WAITING {
            state.waiting.pop_front();
        }
        let told = json!({"id": id, "said": said, "answer": answer});
        state.waiting.push_back(told);
        self.exchange(&mut state)
    }
    /// Gets what was said in other faces. Blocks; call it on a blocking worker.
    pub fn catch_up(&self) -> Result<(), &'static str> {
        self.exchange(&mut self.state.lock().unwrap())
    }
    fn exchange(&self, state: &mut State) -> Result<(), &'static str> {
        if state.paused.is_some_and(|at| at.elapsed() < PAUSE) {
            return Err("paused");
        }
        let result = self.try_exchange(state);
        state.paused = result.is_err().then(Instant::now);
        result
    }
    fn try_exchange(&self, state: &mut State) -> Result<(), &'static str> {
        // A token that ran out is replaced once. cloudflared may hold a newer one.
        let past = match self.ask(state) {
            Err("signed_out") if state.token.take().is_some() => {
                state.home = None;
                self.ask(state)
            }
            other => other,
        }?;
        state.waiting.clear();
        *self.known.lock().unwrap() = past;
        Ok(())
    }
    fn ask(&self, state: &mut State) -> Result<Past, &'static str> {
        if state.token.is_none() {
            state.token = Some(self.token()?);
        }
        if state.home.is_none() {
            let body = json!({"command": "pwd"});
            let answer = self.post(state, "/v1/commands", &body)?;
            let answer: Value = answer.json().map_err(|_| "invalid_answer")?;
            let home = answer["cwd"].as_str().filter(|path| valid_home(path));
            state.home = Some(home.ok_or("nobody")?.to_owned());
        }
        state.number += 1;
        let number = state.number;
        let path = format!(
            "/v1/coglets{}/cogent:ask",
            state.home.as_deref().unwrap_or_default()
        );
        let body = json!({"kind": "cogent.ask", "timeout_ms": REQUEST.as_millis() as u64,
            "body": {"catch_up": {"told": state.waiting}, "number": number}});
        let answer = self.post(state, &path, &body)?;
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
    fn post(
        &self,
        state: &mut State,
        path: &str,
        body: &Value,
    ) -> Result<reqwest::blocking::Response, &'static str> {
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
        let client = state.client.as_ref().ok_or("unreachable")?;
        let response = client
            .post(format!("{}{path}", self.settings.url))
            .header(
                "cf-access-token",
                state.token.as_deref().unwrap_or_default(),
            )
            .json(body)
            .send()
            .map_err(|_| "unreachable")?;
        match response.status().as_u16() {
            200 => Ok(response),
            300..=399 | 401 => Err("signed_out"),
            403 => Err("denied"),
            404 | 409 => Err("nobody"),
            _ => Err("unreachable"),
        }
    }
    fn token(&self) -> Result<String, &'static str> {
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

/// `/user/NAME`, and nothing that would lead elsewhere in an address.
fn valid_home(path: &str) -> bool {
    path.strip_prefix("/user/").is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

/// The conversation for the planner: the cogent's exchanges, then those of this app that it
/// has not told back yet. The second list says where the person was, as far as this app knows.
pub(super) fn joined(
    past: Past,
    here: Vec<(String, String)>,
    places: Vec<Option<Value>>,
) -> (Past, Vec<Option<Value>>) {
    let mut here: Vec<_> = here.into_iter().zip(places).map(Some).collect();
    let (mut all, mut where_) = (Vec::new(), Vec::new());
    for (said, answer) in past {
        // The cogent puts a note in front of the app's answers, which can cut off their end.
        let same = here.iter_mut().find(|own| {
            own.as_ref().is_some_and(|((s, a), _)| {
                *s == said && (answer.ends_with(a.as_str()) || cut_end(&answer, a))
            })
        });
        match same.and_then(Option::take) {
            Some((own, place)) => {
                all.push(own);
                where_.push(place);
            }
            None => {
                all.push((said, answer));
                where_.push(None);
            }
        }
    }
    for (own, place) in here.into_iter().flatten() {
        all.push(own);
        where_.push(place);
    }
    let old = all
        .len()
        .saturating_sub(coglet_llm::computer::HISTORY_TURNS);
    (all.split_off(old), where_.split_off(old))
}

/// Whether `told` ends in the middle of `answer`.
fn cut_end(told: &str, answer: &str) -> bool {
    told.find(") ")
        .is_some_and(|at| !told[at + 2..].is_empty() && answer.starts_with(&told[at + 2..]))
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
    fn cogora(replies: Vec<(u16, String)>) -> (String, mpsc::Receiver<(String, Value)>) {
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
                let body: Value = serde_json::from_slice(&body).unwrap();
                let reply = reply.replace("NUMBER", &body["body"]["number"].to_string());
                write!(stream, "HTTP/1.1 {status} X\r\nconnection: close\r\nlocation: /login\r\ncontent-length: {}\r\n\r\n{reply}", reply.len()).unwrap();
                tell.send((head, body)).unwrap();
            }
        });
        (url, told)
    }
    fn tool(dir: &tempfile::TempDir, script: &str) -> PathBuf {
        let path = dir.path().join("cloudflared");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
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
    fn home() -> (u16, String) {
        (200, json!({"cwd": "/user/dana"}).to_string())
    }

    #[test]
    fn exchanges_reach_the_cogent_once_it_can_be_reached() {
        let dir = tempfile::tempdir().unwrap();
        let (url, told) = cogora(vec![
            home(),
            (503, String::new()),
            past(json!([["Hi", "Hello."]])),
        ]);
        let cogent = Cogent::new(Settings {
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        assert_eq!(cogent.tell("1", "Open it", "Done."), Err("unreachable"));
        assert_eq!(cogent.catch_up(), Err("paused"), "not again at once");
        assert!(cogent.known().is_empty());
        cogent.state.lock().unwrap().paused = None;
        cogent.tell("2", "And that", "Done too.").unwrap();
        assert_eq!(cogent.known(), [pair("Hi", "Hello.")]);
        assert!(cogent.state.lock().unwrap().waiting.is_empty());

        let (head, _) = told.recv().unwrap();
        assert!(head.starts_with("post /v1/commands "));
        assert!(head.contains("cf-access-token: aa.bb.cc"));
        told.recv().unwrap();
        let (head, body) = told.recv().unwrap();
        assert!(head.starts_with("post /v1/coglets/user/dana/cogent:ask "));
        let ids = body["body"]["catch_up"]["told"].as_array().unwrap().iter();
        assert_eq!(
            ids.map(|t| t["id"].as_str().unwrap()).collect::<Vec<_>>(),
            ["1", "2"]
        );
    }

    #[test]
    fn a_token_that_ran_out_is_replaced_once_and_follows_no_redirect() {
        let dir = tempfile::tempdir().unwrap();
        let (url, told) = cogora(vec![
            home(),
            (302, String::new()),
            home(),
            past(json!([])),
            (302, String::new()),
            (302, String::new()),
        ]);
        let cogent = Cogent::new(Settings {
            cloudflared: tool(&dir, "echo aa.bb.cc"),
            url,
        });
        cogent.catch_up().unwrap();
        assert_eq!(cogent.catch_up(), Err("signed_out"));
        for path in [
            "commands", "coglets", "commands", "coglets", "coglets", "commands",
        ] {
            assert!(
                told.recv()
                    .unwrap()
                    .0
                    .starts_with(&format!("post /v1/{path}"))
            );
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
                cloudflared: tool(&dir, script),
                url: "http://127.0.0.1:9".into(),
            });
            assert_eq!(cogent.catch_up(), Err("signed_out"));
        }
        let missing = Cogent::new(Settings {
            cloudflared: "/nowhere/cloudflared".into(),
            url: "http://127.0.0.1:9".into(),
        });
        assert_eq!(missing.catch_up(), Err("no_tool"));
    }

    #[test]
    fn both_conversations_become_one() {
        let place = json!({"site": "shop.example"});
        let past = vec![
            pair("In Chrome", "Yes."),
            pair("On the Mac", "(From the Mac.) Done."),
        ];
        let here = vec![pair("On the Mac", "Done."), pair("Just now", "Sure.")];
        let (all, places) = joined(past, here, vec![Some(place.clone()), None]);
        assert_eq!(
            all,
            [
                pair("In Chrome", "Yes."),
                pair("On the Mac", "Done."),
                pair("Just now", "Sure.")
            ]
        );
        assert_eq!(places, [None, Some(place), None]);

        let many: Past = (0..8).map(|n| pair(&n.to_string(), "a")).collect();
        let (all, places) = joined(many, vec![pair("new", "b")], vec![None]);
        assert_eq!((all.len(), places.len()), (8, 8));
        assert_eq!(all.last(), Some(&pair("new", "b")));
        let long = "x".repeat(4096);
        let told = format!("(Note.) {}", &long[..4000]);
        let (all, _) = joined(vec![pair("q", &told)], vec![pair("q", &long)], vec![None]);
        assert_eq!(all, [pair("q", &long)]);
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
}
