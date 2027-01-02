//! App-lifetime Cogora participation, separate from conversation sharing and page reports.
//! Only the legacy runtime stream and frame POST transport are used.
use super::cogent::{AuthHeader, Cogent, Settings};
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{sync::oneshot, task::JoinHandle, time::Instant};

const POLL: Duration = Duration::from_secs(4);
const REPLY: Duration = Duration::from_secs(5);
const LEASE: Duration = Duration::from_secs(15);
const MAX_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_LINE: usize = 64 * 1024;
const REGISTER: &str = r#"{"type":"register","compute_mode":"softmax-app-v1","namespaces":[]}"#;

pub(super) struct Participation {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}
impl Participation {
    pub fn start(settings: Settings) -> Self {
        let (stop, stopping) = oneshot::channel();
        Self {
            stop: Some(stop),
            task: tokio::spawn(watch(settings, App::to_app(), stopping)),
        }
    }
    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        // Includes an in-flight POST, then leave. Never hold app shutdown on the network.
        if tokio::time::timeout(Duration::from_millis(2500), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}
impl Drop for Participation {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Tells the app that runs this hub what Cogora says: when another face has the person, so
/// that it stops drawing, listening and speaking (only changes are said), that the appearance
/// changed, and whether the stream that reports such changes is up.
struct App {
    say: Box<dyn FnMut(Value) + Send>,
    quiet: bool,
}
impl App {
    fn new(say: impl FnMut(Value) + Send + 'static) -> Self {
        Self {
            say: Box::new(say),
            quiet: false,
        }
    }
    /// One line on stdout, a pipe that only the app holds.
    fn to_app() -> Self {
        Self::new(|line| {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{line}").and_then(|()| out.flush());
        })
    }
    /// `local` leaves the app to itself.
    fn quiet(&mut self, quiet: bool) {
        if self.quiet != quiet {
            self.quiet = quiet;
            let face = if quiet { "quiet" } else { "local" };
            (self.say)(json!({"face":face}));
        }
    }
    fn appearance_changed(&mut self) {
        (self.say)(json!({"appearance":"changed"}));
    }
    /// `connected` is only said of a Cogora that pushes appearance changes: the app then
    /// stops polling for them.
    fn cogora(&mut self, state: &str) {
        (self.say)(json!({"cogora":state}));
    }
}

async fn watch(settings: Settings, mut app: App, mut stop: oneshot::Receiver<()>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build()
    else {
        return;
    };
    let cogent = Arc::new(Cogent::new(settings.clone()));
    let mut rejected: Option<String> = None;
    loop {
        // Refresh through the configured token reader. Missing sign-in is not
        // a startup error, and no browser or anonymous enrollment is started here.
        let reader = cogent.clone();
        let reject_now = rejected.take();
        let token = tokio::select! {
            _ = &mut stop => return,
            token = tokio::task::spawn_blocking(move || reader.auth_header(reject_now.as_deref())) => token,
        };
        if let Ok(Ok(auth)) = token {
            let open = client
                .post(format!("{}/v1/runtimes/stream", settings.url))
                .header(auth.name, &auth.value)
                .header("content-type", "application/json")
                .body(REGISTER)
                .send();
            let response = tokio::select! {
                _ = &mut stop => return,
                response = tokio::time::timeout(REPLY, open) => response,
            };
            if let Ok(Ok(response)) = response {
                let status = response.status().as_u16();
                if response.status().is_success() {
                    let mut stream = Events {
                        response,
                        buffer: Vec::new(),
                    };
                    let ended = session(
                        &client,
                        &settings.url,
                        &auth,
                        &mut stream,
                        &mut app,
                        &mut stop,
                    );
                    if ended.await.is_ok() {
                        return;
                    }
                } else if status == 401 || (300..400).contains(&status) {
                    rejected = Some(auth.value);
                }
            }
        }
        tokio::select! {
            _ = &mut stop => return,
            () = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

struct Events {
    response: reqwest::Response,
    buffer: Vec<u8>,
}
impl Events {
    // Cancellation safe: partial lines remain in self, not in a cancelled future.
    async fn next(&mut self) -> Result<Value, ()> {
        loop {
            while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                if end > MAX_LINE {
                    return Err(());
                }
                let line: Vec<_> = self.buffer.drain(..=end).collect();
                if let Some(data) = line.strip_prefix(b"data:") {
                    return serde_json::from_slice(data).map_err(|_| ());
                }
            }
            if self.buffer.len() > MAX_LINE {
                return Err(());
            }
            let chunk = self.response.chunk().await.map_err(|_| ())?.ok_or(())?;
            if self.buffer.len() + chunk.len() > MAX_LINE * 2 {
                return Err(());
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }
}

struct Post<'a> {
    client: &'a reqwest::Client,
    url: String,
    auth: &'a AuthHeader,
}
impl Post<'_> {
    async fn send(&self, frames: Value) -> Result<(), ()> {
        let response = self
            .client
            .post(&self.url)
            .header(self.auth.name, &self.auth.value)
            .json(&frames)
            .timeout(Duration::from_secs(1))
            .send()
            .await
            .map_err(|_| ())?;
        response.status().is_success().then_some(()).ok_or(())
    }
    async fn leave(&self, generation: &str) {
        let _ = self
            .send(json!([{"type":"face_leave","generation":generation}]))
            .await;
    }
}
fn hex32(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn supported(v: &Value, feature: &str) -> bool {
    v["features"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == feature))
}

#[derive(Default)]
struct Lease {
    request: u64,
    pending: Option<Instant>,
    revision: u64,
    until: Option<Instant>,
    /// Wall time of the outstanding poll, and of the one that won the held lease.
    asked: Option<SystemTime>,
    held: Option<SystemTime>,
}
impl Lease {
    fn poll(&mut self, now: Instant, generation: &str) -> Result<Value, ()> {
        if self.pending.is_some() || self.request == MAX_INTEGER {
            return Err(());
        }
        self.request += 1;
        self.pending = Some(now);
        self.asked = Some(SystemTime::now());
        Ok(json!([{"type":"face_poll","generation":generation,"request":self.request}]))
    }
    fn state(&mut self, v: &Value, now: Instant, generation: &str) -> Result<(), ()> {
        if v["generation"] != generation || v["request"].as_u64() != Some(self.request) {
            return Ok(());
        }
        let Some(sent) = self.pending else {
            return Ok(());
        };
        let revision = v["revision"]
            .as_u64()
            .filter(|n| (1..=MAX_INTEGER).contains(n))
            .ok_or(())?;
        if revision < self.revision {
            return Ok(());
        }
        let winner = &v["winner_generation"];
        let kind = &v["winner_kind"];
        if !(winner.is_null() && kind.is_null()
            || hex32(winner).is_some()
                && matches!(kind.as_str(), Some("mac_app" | "extension" | "web")))
        {
            return Err(());
        }
        let ms = v["lease_ms"].as_u64().ok_or(())?;
        if ms != 0 && !(ms == 15000 && winner == generation && kind == "mac_app") {
            return Err(());
        }
        self.pending = None;
        self.revision = revision;
        self.until = (ms == 15000 && now < sent + LEASE).then_some(sent + LEASE);
        self.held = self.asked;
        Ok(())
    }
    fn expire(&mut self, now: Instant) {
        // The monotonic clock of a Mac stands still while it sleeps; the wall clock doesn't.
        let slept = self
            .held
            .is_some_and(|at| !at.elapsed().is_ok_and(|gone| gone < LEASE));
        if slept || self.until.is_some_and(|until| now >= until) {
            self.until = None;
        }
    }
}

// Ok means shutdown; Err means reconnect, always with a fresh generation.
async fn session(
    client: &reqwest::Client,
    base: &str,
    auth: &AuthHeader,
    events: &mut Events,
    app: &mut App,
    stop: &mut oneshot::Receiver<()>,
) -> Result<(), ()> {
    let result = follow(client, base, auth, events, app, stop).await;
    // However the session ended, nothing reports changes to the app from here on.
    app.cogora("disconnected");
    result
}

async fn follow(
    client: &reqwest::Client,
    base: &str,
    auth: &AuthHeader,
    events: &mut Events,
    app: &mut App,
    stop: &mut oneshot::Receiver<()>,
) -> Result<(), ()> {
    let registered = tokio::select! {
        _ = &mut *stop => return Ok(()),
        v = tokio::time::timeout(REPLY, events.next()) => v.map_err(|_| ())??,
    };
    if registered["type"] != "registered" {
        return Err(());
    }
    let id = hex32(&registered["runtime_id"]).ok_or(())?;
    let post = Post {
        client,
        url: format!("{base}/v1/runtimes/{id}/frames"),
        auth,
    };
    if supported(&registered, "appearance-v1") {
        app.cogora("connected");
    }
    let mut joining = supported(&registered, "face-arbitration-v1");
    if joining {
        post.send(json!([{"type":"face_join","peer_key":"00000000000000000000000000000000","face_kind":"mac_app"}])).await?;
    }
    // Until its first winning reply this enrolled Mac has no lease to act on.
    app.quiet(joining);
    let mut generation: Option<String> = None;
    let mut lease = Lease::default();
    let mut next = Instant::now();
    let mut heard = Instant::now();
    let mut joined_by = joining.then(|| Instant::now() + REPLY);
    let mut cadence = tokio::time::interval(Duration::from_millis(50));
    cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result = loop {
        let now = Instant::now();
        lease.expire(now);
        // From the first snapshot on, only a lease of our own lets this Mac's face act.
        if lease.revision > 0 {
            app.quiet(lease.until.is_none());
        }
        if lease.pending.is_some_and(|sent| now >= sent + REPLY)
            || joined_by.is_some_and(|by| now >= by)
            || now >= heard + Duration::from_secs(45)
        {
            break Err(());
        }
        tokio::select! {
            _ = &mut *stop => break Ok(()),
            v = events.next() => {
                let Ok(v) = v else { break Err(()) };
                heard = Instant::now();
                match v["type"].as_str() {
                    Some("ping") => if post.send(json!([])).await.is_err() { break Err(()) },
                    Some("face_joined") if joining => {
                        let Some(g) = hex32(&v["generation"]) else { break Err(()) };
                        generation = Some(g.to_owned()); joining = false; joined_by = None;
                        next = Instant::now();
                    }
                    Some("face_refused") if joining => { joining = false; joined_by = None; app.quiet(false); }
                    Some("face_state") => if let Some(g) = &generation
                        && lease.state(&v, Instant::now(), g).is_err() { break Err(()) },
                    Some("appearance") => app.appearance_changed(),
                    Some("error") => break Err(()),
                    _ => {}
                }
            }
            _ = cadence.tick() => {
                if let Some(g) = &generation
                    && lease.pending.is_none() && Instant::now() >= next {
                    let sent = Instant::now();
                    let Ok(frame) = lease.poll(sent, g) else { break Err(()) };
                    if post.send(frame).await.is_err() { break Err(()) }
                    next = sent + POLL;
                }
            }
        }
    };
    // Without a connection the app is on its own again.
    app.quiet(false);
    // Network failures use the same cleanup; a failed leave never keeps a dead
    // connection alive. The next session never reuses this lease or generation.
    if let Some(g) = generation {
        post.leave(&g).await;
    }
    result
}

#[cfg(test)]
#[path = "arbitration_tests.rs"]
mod tests;
