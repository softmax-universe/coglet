//! Actual encrypted Session polling with a test-owned SQL fence. This is NOT
//! scoped-memory authority, runtime custody, provider or deployment qualification.
use super::*;
use coglet_hub::session_inbox::InboxFence;
use rusqlite::{Connection, TransactionBehavior};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::RecvTimeoutError,
    },
    task::Poll,
};

// Explicit: `fenced` is itself a `#[path]` module.
#[cfg(unix)]
#[path = "sqlite_deadlock.rs"]
mod sqlite_deadlock;

struct SqlFence {
    path: PathBuf,
    target: String,
    scope: Scope,
    original: String,
    polls: AtomicUsize,
    pending_count: AtomicUsize,
    returns: AtomicUsize,
    deny_return: AtomicBool,
    // Set only after an actual request future has returned Pending.
    pending: tokio::sync::Notify,
}
impl SqlFence {
    fn new(p: &Pair, ticket: Option<String>) -> Arc<Self> {
        let path = p._root.path().join("transport-fence.db");
        Connection::open(&path).unwrap().execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE enabled(value INTEGER); INSERT INTO enabled VALUES(1)").unwrap();
        Arc::new(Self {
            path,
            target: format!("coglet:{}", "2".repeat(64)),
            scope: Scope {
                actor: format!("hub:{}", p.hub.id()),
                ticket,
            },
            original: "3".repeat(32),
            polls: AtomicUsize::new(0),
            pending_count: AtomicUsize::new(0),
            returns: AtomicUsize::new(0),
            deny_return: AtomicBool::new(false),
            pending: tokio::sync::Notify::new(),
        })
    }
    fn revoke(&self) {
        Connection::open(&self.path)
            .unwrap()
            .execute("UPDATE enabled SET value=0", [])
            .unwrap();
    }
}
impl InboxFence for SqlFence {
    fn poll(
        &self,
        request: &Value,
        poll: &mut dyn FnMut() -> Poll<std::result::Result<Value, InboxError>>,
    ) -> std::result::Result<Poll<std::result::Result<Value, InboxError>>, InboxError> {
        assert!(tokio::runtime::Handle::try_current().is_ok());
        let mut db = Connection::open(&self.path).unwrap();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let enabled: i64 = tx
            .query_row("SELECT value FROM enabled", [], |r| r.get(0))
            .unwrap();
        if enabled != 1 {
            return Err(InboxError::Refused);
        }
        assert_eq!(request["target"], self.target);
        let ticket = match request["method"].as_str().unwrap() {
            "hub.inbox" => {
                assert_eq!(request["correlation_id"], self.original);
                assert_eq!(request["params"]["actor"], self.scope.actor);
                request["params"].get("ticket")
            }
            "hub.receipt" | "manage.read" => {
                assert_eq!(request["context"]["actor"], self.scope.actor);
                if request["method"] == "hub.receipt" {
                    assert_eq!(request["params"]["operation_id"], self.original);
                }
                request["context"].get("ticket")
            }
            _ => panic!("unexpected request"),
        };
        assert_eq!(ticket.and_then(Value::as_str), self.scope.ticket.as_deref());
        // Independently opened writer cannot fit between our read and I/O.
        let other = Connection::open(&self.path).unwrap();
        coglet_hub::sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
        assert!(
            matches!(other.execute("UPDATE enabled SET value=0", []), Err(rusqlite::Error::SqliteFailure(ref e, _)) if e.code == rusqlite::ErrorCode::DatabaseBusy)
        );
        self.polls.fetch_add(1, Ordering::SeqCst);
        let result = poll();
        drop(tx);
        if result.is_pending() {
            self.pending_count.fetch_add(1, Ordering::SeqCst);
            self.pending.notify_one();
        }
        Ok(result)
    }
    fn check_return(
        &self,
        target: &str,
        scope: &Scope,
        id: &str,
    ) -> std::result::Result<(), InboxError> {
        assert_eq!(target, self.target);
        assert_eq!(scope.actor, self.scope.actor);
        assert_eq!(scope.ticket, self.scope.ticket);
        assert_eq!(id, self.original);
        self.returns.fetch_add(1, Ordering::SeqCst);
        if self.deny_return.load(Ordering::SeqCst) {
            return Err(InboxError::Refused);
        }
        let enabled: i64 = Connection::open(&self.path)
            .unwrap()
            .query_row("SELECT value FROM enabled", [], |r| r.get(0))
            .unwrap();
        if enabled == 1 {
            Ok(())
        } else {
            Err(InboxError::Refused)
        }
    }
    fn recheck(&self) -> Duration {
        Duration::from_millis(5)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_actual_session_all_requests_and_final_returns_preserve_scope() {
    for ticket in [None, Some("5".repeat(32))] {
        let p = Pair::new(false, false).await;
        let gate = SqlFence::new(&p, ticket.clone());
        let a = p
            .adapter(ticket, Duration::from_secs(5), 65536)
            .with_fence(gate.clone())
            .unwrap();
        a.deliver(&p.message()).await.unwrap();
        let line = a.inbox_line(&gate.original).await.unwrap().unwrap();
        assert_eq!(line, *p.peer.inbox.lock().unwrap());
        assert_eq!(gate.returns.load(Ordering::SeqCst), 2);
        assert!(gate.polls.load(Ordering::SeqCst) >= p.peer.seen.lock().unwrap().len());
        gate.revoke();
        let before = gate.polls.load(Ordering::SeqCst);
        assert_eq!(a.inbox_line(&gate.original).await, Err(InboxError::Refused));
        assert_eq!(gate.polls.load(Ordering::SeqCst), before);
        p.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_actual_session_final_return_refuses_present_and_absent_lines() {
    let p = Pair::new(false, false).await;
    let gate = SqlFence::new(&p, None);
    let a = p
        .adapter(None, Duration::from_secs(5), 65536)
        .with_fence(gate.clone())
        .unwrap();
    a.deliver(&p.message()).await.unwrap();
    // Complete transport is not permission to return a decoded private result.
    gate.deny_return.store(true, Ordering::SeqCst);
    assert_eq!(a.inbox_line(&gate.original).await, Err(InboxError::Refused));
    *p.peer.inbox.lock().unwrap() = Vec::new();
    assert_eq!(a.inbox_line(&gate.original).await, Err(InboxError::Refused));
    assert_eq!(gate.returns.load(Ordering::SeqCst), 3);
    p.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_actual_session_delivery_final_refusal_does_not_resend_append() {
    let p = Pair::new(false, false).await;
    let gate = SqlFence::new(&p, None);
    gate.deny_return.store(true, Ordering::SeqCst);
    let a = p
        .adapter(None, Duration::from_secs(5), 65536)
        .with_fence(gate.clone())
        .unwrap();
    assert_eq!(a.deliver(&p.message()).await, Err(InboxError::Refused));
    let seen = p.peer.seen.lock().unwrap().clone();
    assert_eq!(
        seen.iter().filter(|r| r["method"] == "hub.inbox").count(),
        1
    );
    assert_eq!(
        seen.iter().filter(|r| r["method"] == "hub.receipt").count(),
        1
    );
    assert!(!p.peer.inbox.lock().unwrap().is_empty());
    assert_eq!(gate.returns.load(Ordering::SeqCst), 1);
    p.close().await;
}

// Bounds for the pending-reply tests, which once held a CI job for 33 minutes.
const WAIT: Duration = Duration::from_secs(3);
// Endpoint setup and teardown do more than one round trip.
const LIFECYCLE: Duration = Duration::from_secs(10);
// Backstop for what a Tokio timer cannot interrupt: a blocked thread or a
// runtime that does not shut down. Longer than any single step limit.
const WATCHDOG: Duration = Duration::from_secs(20);

/// The current step and shared state, printed when a test stalls. Reading it
/// must never wait on anything the stalled test might hold.
#[derive(Clone, Default)]
struct Progress(Arc<Mutex<Stall>>);
#[derive(Default)]
struct Stall {
    step: &'static str,
    gate: Option<Arc<SqlFence>>,
    // None while `deliver` is still pending.
    delivery: Option<std::result::Result<(), InboxError>>,
}
impl Progress {
    fn enter(&self, step: &'static str) {
        self.0.lock().unwrap().step = step;
    }
    fn report(&self) -> String {
        let state = self.0.lock().unwrap();
        let gate = state.gate.as_ref().map(|g| {
            format!(
                "polls={} pending={} returns={}",
                g.polls.load(Ordering::SeqCst),
                g.pending_count.load(Ordering::SeqCst),
                g.returns.load(Ordering::SeqCst),
            )
        });
        format!(
            "stalled at step `{}`; fence: {}; delivery: {:?}",
            state.step,
            gate.as_deref().unwrap_or("not created"),
            state.delivery,
        )
    }
    async fn bounded<T>(
        &self,
        step: &'static str,
        limit: Duration,
        wait: impl Future<Output = T>,
    ) -> T {
        self.enter(step);
        tokio::time::timeout(limit, wait)
            .await
            .unwrap_or_else(|_| panic!("{} (limit {limit:?})", self.report()))
    }
}

/// Each thread's name, state and kernel wait channel. Linux only.
fn threads() -> String {
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return String::new();
    };
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    tasks
        .flatten()
        .map(|task| {
            let stat = read(task.path().join("stat"));
            let state = stat.rsplit_once(") ").and_then(|(_, rest)| rest.get(..1));
            format!(
                "  thread `{}` state={} wchan={}\n",
                read(task.path().join("comm")).trim(),
                state.unwrap_or("?"),
                read(task.path().join("wchan")),
            )
        })
        .collect()
}

/// Run `test` on a two-worker runtime. If it and the runtime's shutdown do not
/// finish within `limit`, print the stall and abort the test process.
fn run_watched(limit: Duration, progress: &Progress, test: impl Future<Output = ()>) {
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let watched = progress.clone();
    let watchdog = std::thread::spawn(move || {
        if finished.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
            // Not `eprintln!`: captured output is lost when the process aborts.
            let _ = writeln!(
                std::io::stderr(),
                "watchdog: {} (limit {limit:?})\n{}",
                watched.report(),
                threads()
            );
            std::process::abort();
        }
    });
    // Declared after `done`, so unwinding also shuts it down while watched.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(test);
    progress.enter("shut down the runtime");
    drop(runtime);
    drop(done);
    watchdog.join().unwrap();
}

async fn paused_reply_stop(mode: u8, progress: Progress) {
    use coglet_proto::wire::read_frame;
    let p = progress
        .bounded(
            "connect and enroll the pair",
            LIFECYCLE,
            Pair::build(false, false, false),
        )
        .await;
    progress.enter("create the fence and adapter");
    let gate = SqlFence::new(&p, None);
    progress.0.lock().unwrap().gate = Some(gate.clone());
    let timeout = if mode != 1 {
        Duration::from_secs(5)
    } else {
        Duration::from_millis(400)
    };
    let a = p
        .adapter(None, timeout, 65536)
        .with_fence(gate.clone())
        .unwrap();
    let message = p.message();
    let delivering = progress.clone();
    let task = tokio::spawn(async move {
        let result = a.deliver(&message).await;
        delivering.0.lock().unwrap().delivery = Some(result);
        result
    });
    let (send, mut recv) = progress
        .bounded("accept the reply stream", WAIT, p.raw.accept_bi())
        .await
        .unwrap();
    let request = progress
        .bounded("read the original request", WAIT, read_frame(&mut recv))
        .await
        .unwrap();
    assert_eq!(request["method"], "hub.inbox");
    assert_eq!(request["correlation_id"], gate.original);
    // Require a later actual Pending after the peer read the original request;
    // an earlier open_bi Pending is not evidence of reply-wait cancellation.
    let before = gate.pending_count.load(Ordering::SeqCst);
    progress
        .bounded("poll Pending after the request", WAIT, async {
            while gate.pending_count.load(Ordering::SeqCst) <= before {
                gate.pending.notified().await;
            }
        })
        .await;
    if mode == 0 {
        // SQLite's busy timeout bounds this write.
        progress.enter("revoke the fence");
        gate.revoke();
    }
    if mode == 2 {
        task.abort();
        let joined = progress
            .bounded("join the aborted delivery", WAIT, task)
            .await;
        assert!(joined.unwrap_err().is_cancelled());
    } else {
        let result = progress
            .bounded("join the delivery", WAIT, task)
            .await
            .unwrap();
        assert_eq!(
            result,
            Err(if mode == 0 {
                InboxError::Refused
            } else {
                InboxError::Deadline
            })
        );
    }
    // The shared transport guard must actually STOP the held reply stream (1),
    // not merely complete the caller while leaving a transport-owned buffer.
    let stopped = progress
        .bounded("observe STOP on the reply stream", WAIT, send.stopped())
        .await
        .unwrap();
    assert_eq!(stopped.map(|code| code.into_inner()), Some(1));
    assert_eq!(gate.returns.load(Ordering::SeqCst), 0);
    progress
        .bounded("close the pair", LIFECYCLE, p.close())
        .await;
}
fn watched_reply_stop(mode: u8) {
    let progress = Progress::default();
    run_watched(
        WATCHDOG,
        &progress,
        paused_reply_stop(mode, progress.clone()),
    );
}
#[test]
fn fenced_actual_pending_reply_revoke_observes_code_one_stop() {
    watched_reply_stop(0);
}
#[test]
fn fenced_actual_pending_reply_deadline_observes_code_one_stop() {
    watched_reply_stop(1);
}
#[test]
fn fenced_actual_pending_reply_caller_drop_observes_code_one_stop() {
    watched_reply_stop(2);
}
#[test]
#[should_panic(expected = "stalled at step `forced stall`")]
fn pending_reply_step_limit_names_the_stalled_step() {
    let progress = Progress::default();
    run_watched(WATCHDOG, &progress, async {
        let never = std::future::pending::<()>();
        progress
            .bounded("forced stall", Duration::from_millis(20), never)
            .await;
    });
}
#[test]
fn pending_reply_watchdog_names_a_blocked_step() {
    const CHILD: &str = "COGLET_TEST_FORCED_BLOCK";
    if std::env::var_os(CHILD).is_some() {
        let progress = Progress::default();
        run_watched(Duration::from_millis(100), &progress, async {
            progress.enter("forced block");
            // Blocks the thread, so no Tokio timer can end this step. Finite,
            // so that a broken watchdog fails the parent instead of hanging it.
            std::thread::sleep(Duration::from_secs(10));
        });
        return;
    }
    let module = module_path!().split_once("::").unwrap().1;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(format!(
            "{module}::pending_reply_watchdog_names_a_blocked_step"
        ))
        .args(["--exact", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("watchdog: stalled at step `forced block`"),
        "{stderr}"
    );
}
