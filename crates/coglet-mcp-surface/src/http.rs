//! MCP Streamable HTTP: each message is a POST answered by JSON or an SSE
//! stream. No redirects, so a bearer token never leaves its configured origin.
use crate::rpc::{self, Error, Incoming, MAX_MESSAGE, Wire};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

/// Upper bound for one POST; callers give up earlier at their own deadline.
const REQUEST_LIMIT: Duration = Duration::from_secs(60);
/// Answers to pings in flight at once, so that a flood costs few threads.
const MAX_PONGS: usize = 4;

/// What the thread of one POST reports.
enum Event {
    /// A `ping` on the stream, with the session this response named.
    Ping(Value, Option<String>),
    Done(Result<Reply, Error>),
}

struct Reply {
    session: Option<String>,
    result: Option<Result<Value, Error>>,
    changed: bool,
}

pub struct Server {
    client: Client,
    url: String,
    bearer: Option<String>,
    session: Option<String>,
    next: u64,
    changed: bool,
    pending: Option<(u64, Receiver<Event>)>,
    /// One more owner for each answer to a ping still being sent.
    pongs: Arc<()>,
}

/// Unit tests serve plain HTTP from these exact URLs. No other build has this.
#[cfg(test)]
pub(crate) static TEST_SERVERS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// TLS only. A server on this host without TLS could run as this user, read the
/// secrets and rewrite the pins, so loopback is no exception.
pub fn allowed(url: &str) -> bool {
    #[cfg(test)]
    if TEST_SERVERS.lock().unwrap().iter().any(|test| test == url) {
        return true;
    }
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    })
}

fn exchange(
    request: reqwest::blocking::RequestBuilder,
    want: Option<u64>,
    in_session: bool,
    ping: &dyn Fn(Value, Option<String>),
) -> Result<Reply, Error> {
    let broken = |e: &dyn std::fmt::Display| Error::Broken(e.to_string());
    let response = request.send().map_err(|e| broken(&e.without_url()))?;
    if in_session && response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::Gone);
    }
    if !response.status().is_success() {
        return Err(Error::Broken(format!(
            "HTTP {}",
            response.status().as_u16()
        )));
    }
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let mut reply = Reply {
        session: header("mcp-session-id"),
        result: None,
        changed: false,
    };
    let Some(want) = want else {
        return Ok(reply);
    };
    let stream = header("content-type").is_some_and(|t| t.starts_with("text/event-stream"));
    // SSE has no cumulative body limit: comments and earlier messages may
    // precede the response. `events` bounds each line and assembled message.
    let body = BufReader::new(response);
    let accept = |reply: &mut Reply, text: &str| -> Result<(), Error> {
        match rpc::classify(serde_json::from_str(text).map_err(|e| broken(&e))?) {
            Incoming::Response(id, result) if id == Some(want) => reply.result = Some(result),
            Incoming::ListChanged => reply.changed = true,
            Incoming::Ping(id) => ping(id, reply.session.clone()),
            _ => {}
        }
        Ok(())
    };
    if stream {
        events(body, |data| {
            accept(&mut reply, data)?;
            Ok(reply.result.is_some())
        })?;
    } else {
        let mut text = String::new();
        body.take(MAX_MESSAGE as u64 + 1)
            .read_to_string(&mut text)
            .map_err(|e| broken(&e))?;
        if text.len() > MAX_MESSAGE {
            return Err(Error::Broken("oversized JSON response".into()));
        }
        accept(&mut reply, &text)?;
    }
    Ok(reply)
}

/// Hand each SSE event's data to `event` until it returns true or the stream
/// ends. The `data:` lines of one event are joined with newlines.
fn events(
    mut body: impl BufRead,
    mut event: impl FnMut(&str) -> Result<bool, Error>,
) -> Result<(), Error> {
    let (mut line, mut data) = (String::new(), None::<String>);
    loop {
        line.clear();
        // `read_line` alone can allocate without limit before seeing a newline.
        let read = (&mut body)
            .take(MAX_MESSAGE as u64 + 1)
            .read_line(&mut line);
        if read.map_err(|e| Error::Broken(e.to_string()))? == 0 {
            return Ok(());
        }
        if line.len() > MAX_MESSAGE {
            return Err(Error::Broken("oversized SSE line".into()));
        }
        let text = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = text.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            let used = data.as_ref().map_or(0, |data| data.len() + 1);
            if used + rest.len() > MAX_MESSAGE {
                return Err(Error::Broken("oversized SSE data event".into()));
            }
            match &mut data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(rest);
                }
                None => data = Some(rest.to_owned()),
            }
        } else if text.is_empty()
            && let Some(data) = data.take().filter(|d| !d.is_empty())
            && event(&data)?
        {
            return Ok(());
        }
    }
}

impl Server {
    pub fn connect(url: &str, bearer: Option<String>) -> Result<Self, Error> {
        if !allowed(url) {
            return Err(Error::Broken("URL must be https".into()));
        }
        let client = coglet_common::http::direct_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_LIMIT)
            .build()
            .map_err(|e| Error::Broken(e.to_string()))?;
        Ok(Self {
            client,
            url: url.to_owned(),
            bearer,
            session: None,
            next: 0,
            changed: false,
            pending: None,
            pongs: Arc::new(()),
        })
    }

    fn request(&self, message: &Value) -> reqwest::blocking::RequestBuilder {
        let mut request = self
            .client
            .post(&self.url)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(message);
        if let Some(bearer) = &self.bearer {
            request = request.bearer_auth(bearer);
        }
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        request
    }

    fn post(&self, message: &Value, want: Option<u64>) -> Receiver<Event> {
        let request = self.request(message);
        // Backpressure pings instead of retaining an unbounded stream of them.
        let (send, receive) = sync_channel(MAX_PONGS);
        let in_session = self.session.is_some();
        std::thread::spawn(move || {
            let done = exchange(request, want, in_session, &|id, session| {
                let _ = send.send(Event::Ping(id, session));
            });
            let _ = send.send(Event::Done(done));
        });
        receive
    }

    /// Answer a ping without waiting for the server to take the answer.
    fn pong(&self, id: Value) {
        if Arc::strong_count(&self.pongs) > MAX_PONGS {
            return;
        }
        let request = self.request(&rpc::pong(id));
        let sending = self.pongs.clone();
        std::thread::spawn(move || {
            let _ = request.send();
            drop(sending);
        });
    }

    fn finish(
        &mut self,
        receive: &Receiver<Event>,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<Result<Value, Error>>, Error> {
        loop {
            if stop() {
                return Err(Error::Stopped);
            }
            if Instant::now() >= deadline {
                return Err(Error::Expired);
            }
            match receive.recv_timeout(Duration::from_millis(20)) {
                Ok(Event::Ping(id, session)) => {
                    // The first response of a session names it.
                    self.session = session.or(self.session.take());
                    if !stop() {
                        self.pong(id);
                    }
                }
                Ok(Event::Done(reply)) => {
                    let reply = reply?;
                    self.session = reply.session.or(self.session.take());
                    self.changed |= reply.changed;
                    return Ok(reply.result);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::Broken("HTTP request failed".into()));
                }
            }
        }
    }
}

impl Wire for Server {
    fn start(&mut self, method: &str, params: Value) -> Result<u64, Error> {
        self.next += 1;
        let message = rpc::request(self.next, method, params);
        self.pending = Some((self.next, self.post(&message, Some(self.next))));
        Ok(self.next)
    }

    fn wait(
        &mut self,
        id: u64,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<Value, Error> {
        let Some((_, receive)) = self.pending.take().filter(|(pending, _)| *pending == id) else {
            return Err(Error::Broken("no such request".into()));
        };
        self.finish(&receive, deadline, stop)?
            .unwrap_or_else(|| Err(Error::Broken("stream ended without a response".into())))
    }

    fn notify(
        &mut self,
        method: &str,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), Error> {
        let receive = self.post(&json!({"jsonrpc": "2.0", "method": method}), None);
        self.finish(&receive, deadline, stop).map(drop)
    }

    fn take_list_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod bounds_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn the_data_lines_of_an_event_are_joined_with_newlines() {
        let stream = b"data: [1,\r\ndata:2,\ndata: 3]\n\ndata: 1\ndata: 2\n\n";
        let mut seen = Vec::new();
        super::events(&stream[..], |data| {
            seen.push(data.to_owned());
            Ok(false)
        })
        .unwrap();
        assert_eq!(seen, ["[1,\n2,\n3]", "1\n2"]);
    }

    #[test]
    fn only_https_urls() {
        assert!(super::allowed("https://mcp.example.com/x"));
        for bad in [
            "http://mcp.example.com",
            "http://127.0.0.1:9/x",
            "HTTP://[::1]:9/x",
            "http://localhost:9/x",
            "https://u:p@example.com",
            "file:///etc/passwd",
            "nonsense",
        ] {
            assert!(!super::allowed(bad), "{bad}");
        }
    }
}
