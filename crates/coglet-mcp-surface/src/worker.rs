//! One thread owns each (server, account) connection, so the control link never
//! waits on a server.
use crate::approval::{Approver, Request};
use crate::config::{self, Account, Effect, Pin, Server, Transport};
use crate::paths::Guard;
use crate::rpc::{Error, Wire};
use crate::scrub::Scrubber;
use crate::{http, schema};
use coglet_surface_rust::backend::{KillFence, Native, Sink};
use coglet_surface_rust::{ApiError, Code};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const MAX_JSON: usize = 65_536;
const SETUP_LIMIT: Duration = Duration::from_secs(10);
/// Also catches changes a server does not announce.
const REFRESH: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(5);

pub struct Tool {
    pub digest: String,
    pub schema: Value,
}
pub type Tools = BTreeMap<String, Tool>;

#[derive(Default)]
pub struct Conn {
    pub status: Option<bool>,
    /// Last discovery; `None` until the first one.
    pub tools: Option<Tools>,
}

pub struct View {
    pub revision: u64,
    pub conns: BTreeMap<(String, Option<String>), Conn>,
}

pub struct Shared {
    pub pins: BTreeMap<String, BTreeMap<String, Pin>>,
    pub view: Mutex<View>,
    /// Cancel flags by dispatch token. This lock is also the effect gate: it is
    /// held while a call starts and while `stop_all` raises the flags.
    pub jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub sink: Mutex<Option<Sink>>,
    pub scrub: Scrubber,
    pub approver: Box<dyn Approver>,
    /// What no local server may reach.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub guard: Guard,
    /// The operator's off-switch file.
    pub kill_file: Option<PathBuf>,
    /// Set by `close`, to end a discovery in progress.
    pub closing: AtomicBool,
}

impl Shared {
    /// No server is contacted until a surface has bound a clear kill fence, nor
    /// while the kill file exists or cannot be checked.
    pub fn killed(&self) -> bool {
        let file = self.kill_file.as_ref();
        file.is_some_and(|path| path.try_exists().unwrap_or(true))
            || lock(&self.sink)
                .as_ref()
                .is_none_or(|sink| sink.kill_fence().is_stopped())
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Job {
    pub token: String,
    pub effect: Effect,
    pub tool: String,
    pub arguments: Value,
    pub summary: String,
    pub deadline: Instant,
    pub fence: KillFence,
    pub cancelled: Arc<AtomicBool>,
}

impl Job {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || self.fence.is_stopped()
    }
    fn over(&self) -> bool {
        self.stopped() || Instant::now() >= self.deadline
    }
}

/// The pin for `tool`, only if the discovered schema is the pinned one.
pub fn pinned<'a>(
    pin: Option<&Pin>,
    effect: Effect,
    tools: &'a Tools,
    tool: &str,
) -> Result<&'a Tool, ApiError> {
    let pin = pin
        .filter(|p| p.effect == effect)
        .ok_or_else(|| ApiError::denied("tool is not pinned for this operation"))?;
    tools
        .get(tool)
        .filter(|t| t.digest == pin.schema_sha256)
        .ok_or_else(|| ApiError::denied("tool is missing or its schema changed"))
}

fn failure(error: Error) -> ApiError {
    match error {
        Error::Stopped => ApiError::new(Code::Cancelled, "cancelled"),
        Error::Expired => ApiError::new(Code::DeadlineExceeded, "deadline reached"),
        Error::Server(_) | Error::Broken(_) | Error::Gone => {
            ApiError::unavailable("MCP server request failed")
        }
    }
}

pub struct Worker {
    pub shared: Arc<Shared>,
    pub server: Server,
    pub account: Option<Account>,
    pub(crate) wire: Option<Box<dyn Wire>>,
    pub(crate) refreshed: Instant,
    /// When to reconnect while there is no connection.
    pub(crate) retry_at: Instant,
}

impl Worker {
    pub fn new(shared: Arc<Shared>, server: Server, account: Option<Account>) -> Self {
        let now = Instant::now();
        Self {
            shared,
            server,
            account,
            wire: None,
            refreshed: now,
            retry_at: now,
        }
    }

    fn key(&self) -> (String, Option<String>) {
        let account = self.account.as_ref().map(|a| a.id.clone());
        (self.server.server.clone(), account)
    }

    fn status(&self, up: bool) {
        if let Some(conn) = lock(&self.shared.view).conns.get_mut(&self.key()) {
            conn.status = Some(up);
        }
    }

    fn drop_wire(&mut self) {
        self.wire = None;
        self.retry_at = Instant::now() + RETRY;
    }

    fn open(&self) -> Result<Box<dyn Wire>, Error> {
        match &self.server.transport {
            Transport::RemoteHttp { url } => {
                let file = self.account.as_ref().and_then(|a| a.bearer_file.as_deref());
                let bearer = file
                    .map(|path| {
                        let value = config::read_secret(path).map_err(Error::Broken)?;
                        self.shared.scrub.lease(&value).map_err(Error::Broken)?;
                        Ok::<_, Error>(value)
                    })
                    .transpose()?;
                let server = http::Server::connect(url, bearer)?;
                Ok(Box::new(server))
            }
            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            Transport::LocalStdio {
                command,
                args,
                cwd,
                allow_read,
                allow_write,
                env,
            } => {
                let launch = crate::stdio::Launch {
                    command,
                    args,
                    cwd: cwd.as_deref(),
                    allow_read,
                    allow_write,
                    env,
                };
                // Nothing is launched while the off-switch is on.
                if self.shared.killed() {
                    return Err(Error::Stopped);
                }
                let server = crate::stdio::Server::spawn(&launch, &self.shared.guard)?;
                Ok(Box::new(server))
            }
            #[cfg(not(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            )))]
            Transport::LocalStdio { .. } => Err(Error::Broken("local_stdio needs Linux".into())),
        }
    }

    fn connect(&mut self, deadline: Instant, stop: &dyn Fn() -> bool) -> Result<(), Error> {
        if stop() {
            return Err(Error::Stopped);
        }
        if self.wire.is_some() {
            return Ok(());
        }
        let mut wire = self.open()?;
        let id = wire.start(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "coglet-mcp-surface", "version": "0.1"}}),
        )?;
        wire.wait(id, deadline, stop)?;
        wire.notify("notifications/initialized", deadline, stop)?;
        self.wire = Some(wire);
        Ok(())
    }

    /// Re-read the tool list, record it and announce changes.
    fn refresh(&mut self, deadline: Instant, stop: &dyn Fn() -> bool) -> Result<(), Error> {
        self.connect(deadline, stop)?;
        let wire = self.wire.as_mut().ok_or(Error::Stopped)?;
        // A notification arriving during the listing schedules another one.
        wire.take_list_changed();
        let (mut tools, mut cursor) = (Tools::new(), None::<Value>);
        for page in 0.. {
            let params = cursor.map_or_else(|| json!({}), |c| json!({ "cursor": c }));
            let id = wire.start("tools/list", params)?;
            let mut result = wire.wait(id, deadline, stop)?;
            let broken = || Error::Broken("invalid tool list".into());
            for tool in result["tools"].as_array().ok_or_else(broken)? {
                let name = tool["name"].as_str().ok_or_else(broken)?.to_owned();
                // Only the name and input schema are read: annotations such as
                // readOnlyHint never influence classification.
                let schema = tool["inputSchema"].clone();
                let entry = Tool {
                    digest: schema::digest(&schema),
                    schema,
                };
                if tools.len() >= 4096 || tools.insert(name, entry).is_some() {
                    return Err(broken());
                }
            }
            cursor = result
                .get_mut("nextCursor")
                .filter(|c| c.is_string())
                .map(Value::take);
            if cursor.is_none() {
                break;
            }
            if page >= 64 {
                return Err(broken());
            }
        }
        self.refreshed = Instant::now();
        self.record(tools);
        Ok(())
    }

    fn record(&self, tools: Tools) {
        let pins = self.shared.pins.get(&self.server.server);
        let changed = {
            let mut view = lock(&self.shared.view);
            let View { revision, conns } = &mut *view;
            let Some(conn) = conns.get_mut(&self.key()) else {
                return;
            };
            conn.status = Some(true);
            // Say why a pinned tool is left out of the catalog.
            for (name, tool) in &tools {
                let pin = pins.and_then(|p| p.get(name));
                let old = conn.tools.as_ref().and_then(|t| t.get(name));
                if pin.is_some_and(|p| p.schema_sha256 == tool.digest)
                    && old.is_none_or(|t| t.digest != tool.digest)
                    && let Err(why) = schema::check(&tool.schema, 0)
                {
                    let server = &self.server.server;
                    eprintln!("coglet-mcp-surface: {server}: refusing tool {name:?}: {why}");
                }
            }
            let digest = |t: &Tools, n: &str| t.get(n).map(|t| t.digest.clone());
            let changed = match &conn.tools {
                None => None,
                Some(old) => {
                    let (mut reads, mut writes) = (0u64, 0u64);
                    for (name, tool) in &tools {
                        if digest(old, name).as_ref() == Some(&tool.digest) {
                            continue;
                        }
                        let read = pins.and_then(|p| p.get(name)).is_some_and(|p| {
                            p.effect == Effect::Read && p.schema_sha256 == tool.digest
                        });
                        if read { reads += 1 } else { writes += 1 }
                    }
                    let removed = old.keys().any(|name| !tools.contains_key(name));
                    (removed || reads + writes > 0).then_some((reads, writes))
                }
            };
            if conn.tools.is_none() || changed.is_some() {
                *revision += 1;
            }
            conn.tools = Some(tools);
            changed.map(|(reads, writes)| (*revision, reads, writes))
        };
        let sink = lock(&self.shared.sink).clone();
        if let Some((revision, reads, writes)) = changed
            && let Some(sink) = sink
        {
            sink.native(Native::Extension {
                kind: "mcp.catalog_changed".into(),
                payload: json!({"server": self.server.server, "revision": revision,
                    "added_reads": reads, "added_writes": writes}),
            });
        }
    }

    pub(crate) fn call(&mut self, job: &Job) -> Result<Value, ApiError> {
        // A job that ended while queued must not touch a healthy connection.
        if job.stopped() || self.shared.killed() {
            return Err(ApiError::new(Code::Cancelled, "cancelled before dispatch"));
        }
        if job.over() {
            return Err(failure(Error::Expired));
        }
        if job.effect == Effect::Write {
            let request = Request {
                server: self.server.server.clone(),
                account: self.account.as_ref().map(|a| a.id.clone()),
                tool: job.tool.clone(),
                // Only leased secrets are hidden: the person must see
                // everything else that will be sent.
                summary: self.shared.scrub.leased(&job.summary),
                args: self.shared.scrub.leased_json(&job.arguments).to_string(),
            };
            if !self.shared.approver.approve(&request, &|| job.over()) || job.over() {
                return Err(ApiError::denied("write was not approved by a person"));
            }
        }
        // Verified after any approval wait, immediately before dispatch.
        let shared = self.shared.clone();
        let stop = || job.stopped() || shared.killed();
        let reused = self.wire.is_some();
        let mut listed = self.refresh(job.deadline, &stop);
        // The server restarted or expired the session, and MCP expects a new
        // one. Only the listing was sent, so open one, once.
        if reused && matches!(listed, Err(Error::Gone)) {
            self.wire = None;
            listed = self.refresh(job.deadline, &stop);
        }
        listed.map_err(|e| self.broken(e))?;
        {
            let view = lock(&self.shared.view);
            let tools = view.conns.get(&self.key()).and_then(|c| c.tools.as_ref());
            let pin = self
                .shared
                .pins
                .get(&self.server.server)
                .and_then(|p| p.get(&job.tool));
            let tool = pinned(
                pin,
                job.effect,
                tools.ok_or_else(|| ApiError::unavailable("not discovered"))?,
                &job.tool,
            )?;
            schema::check(&tool.schema, 0).map_err(ApiError::denied)?;
            schema::validate(&job.arguments, &tool.schema).map_err(ApiError::invalid)?;
        }
        let wire = self.wire.as_mut().ok_or_else(|| failure(Error::Stopped))?;
        let killed = shared.killed();
        let id = {
            let _gate = lock(&self.shared.jobs);
            if killed || job.over() {
                return Err(ApiError::new(Code::Cancelled, "cancelled before dispatch"));
            }
            wire.start(
                "tools/call",
                json!({"name": job.tool, "arguments": job.arguments}),
            )
        };
        match id.and_then(|id| wire.wait(id, job.deadline, &stop)) {
            Ok(result) => {
                let is_error = result["isError"] == true;
                self.outcome(job.effect, is_error, &result)
            }
            Err(Error::Server(message)) => {
                self.outcome(job.effect, true, &json!({ "error": message }))
            }
            Err(error) => {
                // The server may still be acting on it: abandon the connection.
                self.drop_wire();
                Err(match error {
                    // Never invite a retry of a write whose effect is unknown.
                    Error::Broken(_) | Error::Gone if job.effect == Effect::Write => {
                        ApiError::internal("connection lost; the write outcome is unknown")
                    }
                    other => failure(other),
                })
            }
        }
    }

    pub(crate) fn outcome(
        &self,
        effect: Effect,
        is_error: bool,
        result: &Value,
    ) -> Result<Value, ApiError> {
        let too_large = || {
            if effect == Effect::Read {
                return ApiError::exhausted("result exceeds 64 KiB");
            }
            // The effect has happened: never invite a retry of it.
            let mut error = ApiError::exhausted("write was sent; its result exceeds 64 KiB");
            error.retryable = false;
            error
        };
        // The raw size is checked first, to bound the scrubbing work, and the
        // scrubbed size too, as redaction can lengthen a result.
        if result.to_string().len() > MAX_JSON {
            return Err(too_large());
        }
        let clean = self.shared.scrub.json(result).to_string();
        if clean.len() > MAX_JSON {
            return Err(too_large());
        }
        Ok(json!({"is_error": is_error, "result_json": clean}))
    }

    fn broken(&mut self, error: Error) -> ApiError {
        let why = match &error {
            Error::Broken(why) => Some(why.as_str()),
            Error::Gone => Some("the session or server is gone"),
            _ => None,
        };
        if let Some(why) = why {
            let why = self.shared.scrub.text(why);
            eprintln!("coglet-mcp-surface: {}: {why}", self.server.server);
        }
        self.drop_wire();
        if matches!(error, Error::Server(_) | Error::Broken(_) | Error::Gone) {
            self.status(false);
        }
        failure(error)
    }

    pub(crate) fn idle(&mut self) {
        let shared = self.shared.clone();
        if shared.killed() {
            self.wire = None;
            return;
        }
        // A local server that has exited is reaped, and started again later.
        if self.wire.as_mut().is_some_and(|wire| wire.closed()) {
            self.drop_wire();
            self.status(false);
        }
        let now = Instant::now();
        // A session is kept while unused: re-listing on it keeps tools and
        // status current.
        let due = match self.wire.as_mut() {
            Some(wire) => wire.take_list_changed() || self.refreshed.elapsed() >= REFRESH,
            None => now >= self.retry_at,
        };
        let stop = move || shared.closing.load(Ordering::SeqCst) || shared.killed();
        if due && let Err(error) = self.refresh(now + SETUP_LIMIT, &stop) {
            // A server that hangs here is as unreachable as one that fails.
            if !matches!(error, Error::Stopped) {
                self.status(false);
            }
            self.broken(error);
        }
    }

    pub fn run(mut self, jobs: Receiver<Job>) {
        self.idle();
        loop {
            match jobs.recv_timeout(Duration::from_millis(50)) {
                Ok(job) => {
                    let result = self.call(&job);
                    lock(&self.shared.jobs).remove(&job.token);
                    let sink = lock(&self.shared.sink).clone();
                    if let Some(sink) = sink {
                        sink.complete_value(&job.token, result);
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.idle(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}
