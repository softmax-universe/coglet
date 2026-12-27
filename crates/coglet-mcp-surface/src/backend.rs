//! The surface `Backend`: synchronous checks and reads answer from the last
//! discovery; effects go to the connection's worker.
use crate::approval::{Approver, Denied, Tty};
use crate::config::{self, Config, Effect, Server, Transport};
use crate::paths::ProtectedPaths;
use crate::schema;
use crate::worker::{Conn, Job, MAX_JSON, Shared, View, Worker, lock, pinned};
use coglet_surface_rust::ApiError;
use coglet_surface_rust::backend::{ActionRequest, Backend, ReadSnapshot, Sink};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type Key = (String, Option<String>);

pub struct McpBackend {
    servers: BTreeMap<String, Server>,
    pub(crate) shared: Arc<Shared>,
    workers: Mutex<BTreeMap<Key, Sender<Job>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

struct Call {
    key: Key,
    job: (Effect, String, Value, String),
}

impl McpBackend {
    /// No approval channel: every `mcp.write_call` is refused. No server is
    /// contacted while `kill_file` exists.
    pub fn new(config: Config, kill_file: Option<PathBuf>) -> Result<Arc<Self>, String> {
        Self::with_approver(config, kill_file, Box::new(Denied))
    }

    /// Writes are approved one at a time at this process's terminal.
    pub fn with_terminal_approval(
        config: Config,
        kill_file: Option<PathBuf>,
    ) -> Result<Arc<Self>, String> {
        Self::with_approver(config, kill_file, Box::new(Tty::default()))
    }

    /// `new` or, with `terminal`, `with_terminal_approval`, also keeping local
    /// servers away from all of the adapter's own files.
    pub fn with_protected(
        config: Config,
        protected: ProtectedPaths,
        terminal: bool,
    ) -> Result<Arc<Self>, String> {
        let approver: Box<dyn Approver> = if terminal {
            Box::new(Tty::default())
        } else {
            Box::new(Denied)
        };
        Self::build(config, protected, approver)
    }

    pub(crate) fn with_approver(
        config: Config,
        kill_file: Option<PathBuf>,
        approver: Box<dyn Approver>,
    ) -> Result<Arc<Self>, String> {
        let protected = ProtectedPaths {
            kill_file,
            ..Default::default()
        };
        Self::build(config, protected, approver)
    }

    fn build(
        config: Config,
        protected: ProtectedPaths,
        approver: Box<dyn Approver>,
    ) -> Result<Arc<Self>, String> {
        config.validate_with(&protected)?;
        let guard = config.guard(&protected);
        let mut pins = BTreeMap::new();
        let mut conns = BTreeMap::new();
        for s in &config.servers {
            pins.insert(s.server.clone(), config::load_pins(&s.pins, &s.server)?);
            for account in accounts(s) {
                conns.insert((s.server.clone(), account), Conn::default());
            }
        }
        let shared = Arc::new(Shared {
            pins,
            view: Mutex::new(View { revision: 1, conns }),
            jobs: Mutex::new(HashMap::new()),
            sink: Mutex::new(None),
            scrub: Default::default(),
            approver,
            guard,
            kill_file: protected.kill_file,
            closing: AtomicBool::new(false),
        });
        let (mut workers, mut threads) = (BTreeMap::new(), Vec::new());
        for s in &config.servers {
            for id in accounts(s) {
                let account = s.accounts.iter().find(|a| Some(&a.id) == id.as_ref());
                let worker = Worker::new(shared.clone(), s.clone(), account.cloned());
                let (send, receive) = channel();
                workers.insert((s.server.clone(), id), send);
                threads.push(std::thread::spawn(move || worker.run(receive)));
            }
        }
        Ok(Arc::new(Self {
            servers: config
                .servers
                .into_iter()
                .map(|s| (s.server.clone(), s))
                .collect(),
            shared,
            workers: Mutex::new(workers),
            threads: Mutex::new(threads),
        }))
    }

    /// Cancel everything and wait for every worker to end.
    pub fn close(&self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        self.stop_all();
        lock(&self.workers).clear();
        for thread in lock(&self.threads).drain(..) {
            let _ = thread.join();
        }
    }

    /// Every admission check for a call, with no effect.
    fn admit(&self, req: &ActionRequest) -> Result<Call, ApiError> {
        let effect = match req.op.as_str() {
            "mcp.call" => Effect::Read,
            "mcp.write_call" => Effect::Write,
            _ => return Err(ApiError::invalid("not an MCP action")),
        };
        let text = |k: &str| req.args[k].as_str().unwrap_or_default();
        let (name, tool, args) = (text("server"), text("tool"), text("args_json"));
        let server = self
            .servers
            .get(name)
            .ok_or_else(|| ApiError::denied("unknown MCP server"))?;
        if args.len() > MAX_JSON {
            return Err(ApiError::exhausted("args_json exceeds 64 KiB"));
        }
        let account = match req.args.get("account").and_then(Value::as_str) {
            Some(id) => {
                if !server.accounts.iter().any(|a| a.id == id) {
                    return Err(ApiError::invalid("unknown account"));
                }
                Some(id.to_owned())
            }
            None if server.accounts.len() > 1 => {
                let list: Vec<_> = server
                    .accounts
                    .iter()
                    .map(|a| format!("{} ({})", a.id, a.label))
                    .collect();
                let message = format!("account required; available: {}", list.join(", "));
                return Err(ApiError::invalid(self.shared.scrub.text(&message)));
            }
            None => server.accounts.first().map(|a| a.id.clone()),
        };
        let pin = self.shared.pins.get(name).and_then(|p| p.get(tool));
        if pin.is_none_or(|p| p.effect != effect) {
            return Err(ApiError::denied("tool is not pinned for this operation"));
        }
        let arguments: Value = serde_json::from_str(args)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| ApiError::invalid("args_json is not a JSON object"))?;
        let key = (name.to_owned(), account);
        let view = lock(&self.shared.view);
        // Before the first listing, the worker's check before dispatch decides:
        // a refusal here would be recorded for this action id for good.
        if let Some(tools) = view.conns.get(&key).and_then(|c| c.tools.as_ref()) {
            let found = pinned(pin, effect, tools, tool)?;
            schema::check(&found.schema, 0).map_err(ApiError::denied)?;
            schema::validate(&arguments, &found.schema).map_err(ApiError::invalid)?;
        }
        drop(view);
        Ok(Call {
            key,
            job: (
                effect,
                tool.to_owned(),
                arguments,
                text("summary").to_owned(),
            ),
        })
    }

    fn accounts_read(&self, view: &View) -> Value {
        let servers: Vec<Value> = self
            .servers
            .values()
            .map(|s| {
                let states: Vec<_> = view
                    .conns
                    .iter()
                    .filter(|(k, _)| k.0 == s.server)
                    .map(|(_, c)| c.status)
                    .collect();
                let status = if states.contains(&Some(true)) {
                    "connected"
                } else if states.contains(&Some(false)) {
                    "unreachable"
                } else {
                    "unconfigured"
                };
                let kind = match s.transport {
                    Transport::RemoteHttp { .. } => "remote_http",
                    Transport::LocalStdio { .. } => "local_stdio",
                };
                let accounts: Vec<Value> = s
                    .accounts
                    .iter()
                    .map(|a| json!({"id": a.id, "label": a.label}))
                    .collect();
                json!({"server": s.server, "kind": kind, "status": status, "accounts": accounts})
            })
            .collect();
        json!({ "servers": servers })
    }

    /// Callable pinned tools: some account serves the pinned, supported schema.
    fn catalog_read(&self, view: &View, args: &Value) -> Result<Value, ApiError> {
        let filter = args.get("server").and_then(Value::as_str);
        let scope = filter.unwrap_or("*");
        let offset = match args.get("cursor").and_then(Value::as_str) {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix(&format!("{}:", view.revision))
                .and_then(|rest| rest.rsplit_once(':'))
                .filter(|(server, _)| *server == scope)
                .and_then(|(_, n)| n.parse::<usize>().ok())
                .ok_or_else(|| ApiError::invalid("stale or invalid catalog cursor"))?,
        };
        let limit = args["limit"].as_u64().unwrap_or(1) as usize;
        let mut tools = Vec::new();
        for (server, pins) in &self.shared.pins {
            if filter.is_some_and(|f| f != server) {
                continue;
            }
            for (name, pin) in pins {
                // Only the accounts a call would be admitted for.
                let serving: Vec<&Option<String>> = view
                    .conns
                    .iter()
                    .filter(|(k, c)| {
                        &k.0 == server
                            && c.tools.as_ref().is_some_and(|t| {
                                t.get(name).is_some_and(|t| {
                                    t.digest == pin.schema_sha256
                                        && schema::check(&t.schema, 0).is_ok()
                                })
                            })
                    })
                    .map(|(k, _)| &k.1)
                    .collect();
                if serving.is_empty() {
                    continue;
                }
                let accounts: Vec<&str> = serving.iter().filter_map(|a| a.as_deref()).collect();
                let write = pin.effect == Effect::Write;
                tools.push(json!({"server": server, "tool": name,
                    "effect": if write { "write" } else { "read" },
                    "approval": if write { "person" } else { "none" },
                    "accounts": accounts, "schema_sha256": pin.schema_sha256}));
            }
        }
        let total = tools.len();
        let page: Vec<Value> = tools.into_iter().skip(offset).take(limit).collect();
        let next = offset + page.len();
        let mut result = json!({"revision": view.revision, "tools": page});
        if next < total {
            result["next_cursor"] = json!(format!("{}:{scope}:{next}", view.revision));
        }
        Ok(result)
    }
}

fn accounts(server: &Server) -> Vec<Option<String>> {
    if server.accounts.is_empty() {
        vec![None]
    } else {
        server.accounts.iter().map(|a| Some(a.id.clone())).collect()
    }
}

impl Backend for McpBackend {
    fn operations(&self) -> BTreeSet<String> {
        crate::READ_OPERATIONS
            .iter()
            .chain([&crate::WRITE_OPERATION])
            .map(|o| (*o).to_owned())
            .collect()
    }

    fn returns_result(&self, op: &str) -> bool {
        matches!(op, "mcp.call" | "mcp.write_call")
    }

    fn bind(&self, sink: Sink) {
        *lock(&self.shared.sink) = Some(sink);
    }

    fn preflight(&self, req: &ActionRequest, _now: u64) -> Result<(), ApiError> {
        self.admit(req).map(drop)
    }

    fn execute(&self, req: &ActionRequest, now: u64) -> Result<(), ApiError> {
        let Call {
            key,
            job: (effect, tool, arguments, summary),
        } = self.admit(req)?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let job = Job {
            token: req.id.clone(),
            effect,
            tool,
            arguments,
            summary,
            deadline: Instant::now() + Duration::from_micros(req.deadline.saturating_sub(now)),
            fence: req.kill_fence.clone(),
            cancelled: cancelled.clone(),
        };
        let mut jobs = lock(&self.shared.jobs);
        req.kill_fence.check()?;
        lock(&self.workers)
            .get(&key)
            .and_then(|w| w.send(job).ok())
            .ok_or_else(|| ApiError::unavailable("MCP surface is closing"))?;
        jobs.insert(req.id.clone(), cancelled);
        Ok(())
    }

    fn cancel(&self, token: &str) {
        if let Some(flag) = lock(&self.shared.jobs).get(token) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn read(&self, op: &str, args: &Value, _now: u64) -> Result<ReadSnapshot, ApiError> {
        let view = lock(&self.shared.view);
        let value = match op {
            "mcp.accounts" => self.accounts_read(&view),
            "mcp.catalog" => self.catalog_read(&view, args)?,
            _ => return Err(ApiError::invalid("not an MCP read")),
        };
        Ok(ReadSnapshot {
            value: self.shared.scrub.json(&value),
            snapshot: view.revision,
        })
    }

    fn revoke(&self, _coglet: &str) {
        // One owner per surface: its work is all the work.
        self.stop_all();
    }

    fn stop_all(&self) {
        for flag in lock(&self.shared.jobs).values() {
            flag.store(true, Ordering::SeqCst);
        }
    }
}
