//! Fixture-local observations of the REAL handler future, not transport failure attribution.
//! No production clock/deadline or callback result is changed. Completion means only that
//! the callback returned: Session validation/publication/transport can still fail afterward.
use coglet_proto::transport::{
    ManageError, ManageStream, OperationHandler, ReplyPublication, RequestContext,
};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio::time::Instant;

#[derive(Default)]
struct State {
    events: Vec<Value>,
    active: usize,
}
#[derive(Clone, Default)]
pub struct Trace {
    state: Arc<Mutex<State>>,
    changed: Arc<tokio::sync::Notify>,
}
impl Trace {
    pub fn snapshot(&self) -> Vec<Value> {
        self.state
            .lock()
            .expect("fixture trace mutex")
            .events
            .clone()
    }
    pub fn active(&self) -> usize {
        self.state.lock().expect("fixture trace mutex").active
    }
    pub async fn drain(&self) -> bool {
        // serve's JoinSet requests cancellation but does not await child destruction.
        // Wait on the actual wrapper guards, NOT only the parent JoinHandle.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.active() == 0 {
                    break;
                }
                changed.await;
            }
        })
        .await
        .is_ok()
    }
    fn record(&self, ctx: &RequestContext, request: &Value, phase: &str, reply: Option<&Value>) {
        let now = Instant::now();
        let event = json!({
            "method": request["method"], "correlation_id": request["correlation_id"],
            "phase": phase, "deadline_elapsed": now >= ctx.deadline,
            "remaining_micros": ctx.deadline.saturating_duration_since(now).as_micros(),
            "reply": reply,
        });
        self.state
            .lock()
            .expect("fixture trace mutex")
            .events
            .push(event);
    }
}

struct Invocation {
    trace: Trace,
    ctx: RequestContext,
    request: Value,
    completed: bool,
}
impl Invocation {
    fn new(trace: Trace, ctx: RequestContext, request: Value) -> Self {
        trace.state.lock().expect("fixture trace mutex").active += 1;
        trace.record(&ctx, &request, "invoked", None);
        Self {
            trace,
            ctx,
            request,
            completed: false,
        }
    }
    fn complete(&mut self, reply: Option<&Value>) {
        self.trace
            .record(&self.ctx, &self.request, "completed", reply);
        self.completed = true;
    }
    fn complete_manage(&mut self, reply: &Result<Value, ManageError>) {
        match reply {
            Ok(value) => self.complete(Some(value)),
            Err(error) => {
                let (phase, detail) = match error {
                    ManageError::Rejected(code) => ("completed_rejected", json!({"code":code})),
                    ManageError::Transport(error) => (
                        "completed_transport_error",
                        json!({"error":error.to_string()}),
                    ),
                };
                self.trace
                    .record(&self.ctx, &self.request, phase, Some(&detail));
                self.completed = true;
            }
        }
    }
}
impl Drop for Invocation {
    fn drop(&mut self) {
        if !self.completed {
            // A dropped callback may leave runtime-owned blocking work in flight.
            // This says nothing about the underlying native worker's retirement.
            self.trace
                .record(&self.ctx, &self.request, "future_dropped", None);
        }
        self.trace.state.lock().expect("fixture trace mutex").active -= 1;
        self.trace.changed.notify_waiters();
    }
}

pub struct Observed {
    pub inner: Arc<dyn OperationHandler>,
    pub trace: Trace,
}
// Rust drops struct fields in declaration order. The underlying callback future
// must be destroyed BEFORE its guard announces that cancellation has drained.
struct Traced<'a, T> {
    future: Pin<Box<dyn Future<Output = T> + Send + 'a>>,
    invocation: Invocation,
    complete: fn(&mut Invocation, &T),
}
impl<T> Future for Traced<'_, T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<T> {
        let this = self.get_mut();
        match this.future.as_mut().poll(cx) {
            std::task::Poll::Ready(reply) => {
                (this.complete)(&mut this.invocation, &reply);
                std::task::Poll::Ready(reply)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}
impl OperationHandler for Observed {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        // Create before returning the future: even cancellation before first poll is retained.
        let invocation = Invocation::new(self.trace.clone(), ctx.clone(), request.clone());
        let future = self.inner.handle(ctx, request);
        Box::pin(Traced {
            future,
            invocation,
            complete: |invocation, reply| invocation.complete(Some(reply)),
        })
    }
    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
        stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        let invocation = Invocation::new(self.trace.clone(), ctx.clone(), request.clone());
        let future = self.inner.handle_manage(ctx, request, stream);
        Box::pin(Traced {
            future,
            invocation,
            complete: Invocation::complete_manage,
        })
    }
    fn publication(
        &self,
        ctx: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        self.trace.record(ctx, request, "publication", Some(reply));
        self.inner.publication(ctx, request, reply)
    }
}

/// Keep original fixture files on every error/panic. Successful runs still clean up.
/// In particular this prevents recovery or tempdir destruction from erasing a failing WAL.
pub struct Custody {
    root: Option<tempfile::TempDir>,
    pub trace: Trace,
    success: bool,
    started: std::time::Instant,
}
impl Custody {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            root: Some(tempfile::tempdir()?),
            trace: Trace::default(),
            success: false,
            started: std::time::Instant::now(),
        })
    }
    pub fn path(&self) -> &std::path::Path {
        self.root.as_ref().expect("fixture root").path()
    }
    pub fn success(&mut self) {
        self.success = true;
    }
    /// Persist before starting work: an externally killed peer cannot run Drop.
    /// This is setup/request progress, never proof that a handler was invoked.
    #[allow(dead_code)] // The action peer currently uses capture directly.
    pub fn phase(&self, phase: &str, request: &Value) -> std::io::Result<()> {
        let elapsed_micros = self.started.elapsed().as_micros();
        let observation = json!({"phase":phase, "request":request, "elapsed_micros":elapsed_micros,
            "events":self.trace.snapshot(), "active_callbacks":self.trace.active()});
        std::fs::write(
            self.path().join("phase-observation.json"),
            serde_json::to_vec_pretty(&observation)?,
        )?;
        eprintln!(
            "COGLET_ROUTER_PHASE {} elapsed_micros={elapsed_micros} {phase} {request}",
            self.path().display()
        );
        Ok(())
    }
    /// Observe the entire real transport operation, including open/write/FIN.
    /// Keep the primary error even if a pre-install WAL does not exist yet.
    #[allow(dead_code)] // The action peer currently uses capture directly.
    pub async fn observe<T>(
        &self,
        wal: &std::path::Path,
        phase: &str,
        request: &Value,
        future: impl Future<Output = Result<T, Box<dyn std::error::Error + Send + Sync>>>,
    ) -> Result<T, Box<dyn std::error::Error + Send + Sync>> {
        self.phase(phase, request)?;
        match future.await {
            Ok(value) => {
                self.phase(&format!("{phase}:completed"), request)?;
                Ok(value)
            }
            Err(error) => {
                if let Err(capture) = self.capture(wal, request, &error.to_string()) {
                    eprintln!("failure snapshot error (original root retained): {capture}");
                }
                Err(error)
            }
        }
    }
    /// Preserve the raw failure first, then await actual callback destruction.
    /// A drained callback still does not establish native worker retirement.
    #[allow(dead_code)]
    pub async fn observe_serving<T, U>(
        &self,
        wal: &std::path::Path,
        phase: &str,
        request: &Value,
        serving: &mut tokio::task::JoinHandle<U>,
        future: impl Future<Output = Result<T, Box<dyn std::error::Error + Send + Sync>>>,
    ) -> Result<T, Box<dyn std::error::Error + Send + Sync>> {
        match self.observe(wal, phase, request, future).await {
            Ok(value) => Ok(value),
            Err(error) => {
                serving.abort();
                let retired = serving.await;
                let drained = self.trace.drain().await;
                eprintln!(
                    "COGLET_ROUTER_FAILURE_DRAIN parent_join_error={} callbacks_drained={drained}; native worker retirement NOT established",
                    retired.is_err()
                );
                Err(error)
            }
        }
    }
    pub fn capture(
        &self,
        wal: &std::path::Path,
        request: &Value,
        error: &str,
    ) -> std::io::Result<()> {
        // Capture immediately, BEFORE abort/recovery. This is a raw byte observation,
        // not a claim of an exclusive-lock-consistent terminal WAL snapshot.
        let copy = std::fs::copy(wal, self.path().join("failure-observed.wal"));
        let bytes = serde_json::to_vec_pretty(&json!({
            "request": request, "error": error, "events": self.trace.snapshot(),
            "active_callbacks": self.trace.active(),
            "wal_copy": match &copy { Ok(bytes) => json!({"bytes":bytes}), Err(error) => json!({"error":error.to_string()}) },
            "wal_observation": "raw pre-retirement copy; not a terminal-state oracle"
        }))?;
        let observation = std::fs::write(self.path().join("failure-observation.json"), bytes);
        observation?;
        copy.map(|_| ())
    }
}
impl Drop for Custody {
    fn drop(&mut self) {
        if !self.success
            && let Some(root) = self.root.take()
        {
            let path = root.keep();
            // Non-read error paths may not have drained. Explicit active count prevents
            // a partial early snapshot from pretending to prove callback retirement.
            let result = serde_json::to_vec_pretty(
                &json!({"events":self.trace.snapshot(), "active_callbacks":self.trace.active()}),
            )
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(path.join("handler-trace.json"), bytes));
            eprintln!(
                "COGLET_ROUTER_FAILURE_CUSTODY {} trace={result:?}",
                path.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn phase_is_retained_before_pending_setup_is_cancelled() {
        let mut root = Custody::new().unwrap();
        let wal = root.path().join("missing-preinstall.wal");
        let request = json!({"method":"manage.patch","correlation_id":"01".repeat(16)});
        let mut operation =
            Box::pin(root.observe::<()>(&wal, "capable:patch", &request, std::future::pending()));
        assert!(
            std::future::poll_fn(|cx| std::task::Poll::Ready(
                operation.as_mut().poll(cx).is_pending()
            ))
            .await
        );
        drop(operation);
        let phase: Value = serde_json::from_slice(
            &std::fs::read(root.path().join("phase-observation.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(phase["phase"], "capable:patch");
        assert_eq!(phase["request"], request);
        assert_eq!(phase["active_callbacks"], 0); // Setup is NOT a handler invocation.
        root.success();
    }
    #[tokio::test]
    async fn observe_keeps_primary_error_when_preinstall_wal_is_absent() {
        let mut root = Custody::new().unwrap();
        let wal = root.path().join("missing-preinstall.wal");
        let request = json!({"method":"manage.patch"});
        let error = root
            .observe::<()>(&wal, "denied:patch", &request, async {
                Err("original transport error".into())
            })
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "original transport error");
        let failure: Value = serde_json::from_slice(
            &std::fs::read(root.path().join("failure-observation.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(failure["request"], request);
        assert_eq!(failure["error"], "original transport error");
        assert!(failure["wal_copy"]["error"].is_string());
        root.success();
    }
    #[tokio::test]
    async fn observe_failure_copies_original_wal_before_returning_error() {
        let mut root = Custody::new().unwrap();
        let wal = root.path().join("original.wal");
        std::fs::write(&wal, b"unaltered raw WAL bytes").unwrap();
        let request = json!({"method":"manage.step"});
        assert!(
            root.observe::<()>(&wal, "native:neutral-request", &request, async {
                Err("reset".into())
            })
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read(root.path().join("failure-observed.wal")).unwrap(),
            std::fs::read(wal).unwrap()
        );
        let reply = root
            .observe(
                &root.path().join("unused"),
                "capable:install",
                &request,
                async { Ok(json!({"state":"applied"})) },
            )
            .await
            .unwrap();
        assert_eq!(reply["state"], "applied");
        let phase: Value = serde_json::from_slice(
            &std::fs::read(root.path().join("phase-observation.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(phase["phase"], "capable:install:completed");
        root.success();
    }
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    struct Handler {
        publications: AtomicUsize,
    }
    impl OperationHandler for Handler {
        fn handle<'a>(
            &'a self,
            _: RequestContext,
            request: Value,
        ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
            Box::pin(async move {
                if request["params"]["hold"] == true {
                    std::future::pending::<()>().await;
                }
                json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"ok":true}})
            })
        }
        fn publication(
            &self,
            _: &RequestContext,
            _: &Value,
            _: &Value,
        ) -> Option<Arc<dyn ReplyPublication>> {
            self.publications.fetch_add(1, Ordering::SeqCst);
            None
        }
    }
    fn context() -> RequestContext {
        let key = iroh::SecretKey::from_bytes(&[4; 32]);
        RequestContext {
            peer: key.public(),
            local: key.public(),
            deadline: Instant::now() + Duration::from_secs(1),
            invocation: Arc::new(()),
        }
    }
    fn fixture() -> (Observed, Arc<Handler>, Value) {
        let inner = Arc::new(Handler {
            publications: AtomicUsize::new(0),
        });
        (
            Observed {
                inner: inner.clone(),
                trace: Trace::default(),
            },
            inner,
            json!({"method":"manage.step","correlation_id":"15".repeat(16),"params":{}}),
        )
    }
    #[tokio::test]
    async fn completed_reply_and_publication_are_forwarded_unchanged() {
        let (observed, inner, request) = fixture();
        let ctx = context();
        let reply = observed.handle(ctx.clone(), request.clone()).await;
        assert_eq!(
            reply,
            json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"ok":true}})
        );
        assert!(observed.publication(&ctx, &request, &reply).is_none());
        assert_eq!(inner.publications.load(Ordering::SeqCst), 1);
        let events = observed.trace.snapshot();
        assert_eq!(
            events
                .iter()
                .map(|v| v["phase"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["invoked", "completed", "publication"]
        );
        assert_eq!(events[1]["reply"], reply);
        assert_eq!(events[1]["deadline_elapsed"], false);
    }
    #[tokio::test]
    async fn actual_timeout_retains_future_drop_and_elapsed_deadline() {
        let (observed, _, mut request) = fixture();
        request["params"]["hold"] = json!(true);
        let mut ctx = context();
        ctx.deadline = Instant::now() + Duration::from_millis(5);
        let deadline = ctx.deadline;
        assert!(
            tokio::time::timeout_at(deadline, observed.handle(ctx, request))
                .await
                .is_err()
        );
        let events = observed.trace.snapshot();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["phase"], "future_dropped");
        assert_eq!(events[1]["deadline_elapsed"], true);
    }
    #[test]
    fn unpolled_cancellation_is_not_completion_or_deadline_expiry() {
        let (observed, _, request) = fixture();
        drop(observed.handle(context(), request));
        let events = observed.trace.snapshot();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["phase"], "future_dropped");
        assert_eq!(events[1]["deadline_elapsed"], false);
    }
    #[tokio::test]
    async fn drain_does_not_report_an_owned_callback_as_retired() {
        let (observed, _, request) = fixture();
        let owned = observed.handle(context(), request);
        assert_eq!(observed.trace.active(), 1);
        assert!(!observed.trace.drain().await);
        assert_eq!(observed.trace.active(), 1);
        drop(owned);
        assert!(observed.trace.drain().await);
        assert_eq!(observed.trace.active(), 0);
    }
    #[test]
    fn failed_fixture_keeps_original_and_pre_retirement_wal() {
        let path;
        {
            let custody = Custody::new().unwrap();
            path = custody.path().to_owned();
            let wal = path.join("original.wal");
            std::fs::write(&wal, b"original unmodified bytes").unwrap();
            custody
                .capture(&wal, &json!({"method":"manage.step"}), "reset1")
                .unwrap();
            std::fs::write(&wal, b"later bytes").unwrap();
        }
        assert_eq!(
            std::fs::read(path.join("failure-observed.wal")).unwrap(),
            b"original unmodified bytes"
        );
        assert_eq!(
            std::fs::read(path.join("original.wal")).unwrap(),
            b"later bytes"
        );
        assert!(path.join("handler-trace.json").is_file());
        std::fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn streaming_error_variants_remain_distinct() {
        let trace = Trace::default();
        let request = json!({"method":"manage.patch","correlation_id":"16".repeat(16)});
        for result in [
            Err(ManageError::Rejected("permission_denied")),
            Err(ManageError::Transport(
                coglet_proto::transport::TransportError("diagnostic reset".into()),
            )),
        ] {
            let mut invocation = Invocation::new(trace.clone(), context(), request.clone());
            invocation.complete_manage(&result);
        }
        let events = trace.snapshot();
        assert_eq!(events[1]["phase"], "completed_rejected");
        assert_eq!(events[1]["reply"]["code"], "permission_denied");
        assert_eq!(events[3]["phase"], "completed_transport_error");
        assert_eq!(
            events[3]["reply"]["error"],
            "hub transport: diagnostic reset"
        );
        assert_eq!(trace.active(), 0);
    }
    #[test]
    fn failed_wal_copy_still_retains_original_request_and_error() {
        let mut custody = Custody::new().unwrap();
        let request = json!({"method":"manage.step","correlation_id":"15".repeat(16)});
        assert!(
            custody
                .capture(
                    &custody.path().join("absent.wal"),
                    &request,
                    "original reset1"
                )
                .is_err()
        );
        let observation: Value = serde_json::from_slice(
            &std::fs::read(custody.path().join("failure-observation.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(observation["request"], request);
        assert_eq!(observation["error"], "original reset1");
        assert!(observation["wal_copy"]["error"].is_string());
        custody.success();
    }
    // Real iroh Session::serve owns responder children in its JoinSet. This
    // proves callback destruction tracking, NOT native blocking-worker retirement.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn actual_session_abort_drains_child_callback_before_final_snapshot() {
        use coglet_proto::transport::{ALPN, Role, Session};
        struct WireHandler {
            entered: tokio::sync::Notify,
            dropped: Arc<AtomicUsize>,
        }
        struct Dropped(Arc<AtomicUsize>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl OperationHandler for WireHandler {
            fn handle<'a>(
                &'a self,
                ctx: RequestContext,
                request: Value,
            ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
                Box::pin(async move {
                    if request["method"] == "hub.enroll" {
                        return json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}});
                    }
                    let _dropped = Dropped(self.dropped.clone());
                    self.entered.notify_one();
                    std::future::pending().await
                })
            }
        }
        let endpoint = |listen: bool| async move {
            let builder = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled);
            if listen {
                builder.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
            } else {
                builder.bind().await.unwrap()
            }
        };
        let hub = endpoint(true).await;
        let device = endpoint(false).await;
        let listener = hub.clone();
        let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
        let connection = device.connect(hub.addr(), ALPN).await.unwrap();
        let server_connection = accepted.await.unwrap();
        let hub_session = Session::new(server_connection.clone(), hub.id(), Role::Hub).unwrap();
        let device_session = Session::new(connection, device.id(), Role::Device).unwrap();
        let inner = Arc::new(WireHandler {
            entered: tokio::sync::Notify::new(),
            dropped: Arc::new(AtomicUsize::new(0)),
        });
        let mut root = Custody::new().unwrap();
        let trace = root.trace.clone();
        let mut serving = tokio::spawn(hub_session.serve(Arc::new(Observed {
            inner: inner.clone(),
            trace: trace.clone(),
        })));
        let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":5000})).await.unwrap();
        assert_eq!(enrolled["result"]["selection"]["version"], "2.0");
        let request = json!({"method":"hub.health","target":null,"correlation_id":"02".repeat(16),"params":{"device":device.id().to_string(),"uptime_ms":1,"queue_depth":0,"available_bytes":1024,"coglets":[]},"timeout_ms":5000});
        let client = tokio::spawn(async move { device_session.request(request).await });
        tokio::time::timeout(Duration::from_secs(2), inner.entered.notified())
            .await
            .unwrap();
        assert_eq!(trace.active(), 1);
        let failure = root
            .observe_serving::<(), _>(
                &root.path().join("absent-preinstall.wal"),
                "actual-session:forced-wire-error",
                &json!({"method":"hub.health"}),
                &mut serving,
                async { Err("original wire failure".into()) },
            )
            .await
            .unwrap_err();
        assert_eq!(failure.to_string(), "original wire failure");
        assert!(trace.drain().await);
        assert_eq!(trace.active(), 0);
        assert_eq!(inner.dropped.load(Ordering::SeqCst), 1);
        let events = trace.snapshot();
        let cancelled = events
            .iter()
            .find(|e| e["method"] == "hub.health" && e["phase"] == "future_dropped")
            .unwrap();
        assert_eq!(cancelled["deadline_elapsed"], false);
        assert!(client.await.unwrap().is_err());
        drop(server_connection);
        device.close().await;
        hub.close().await;
        root.success();
    }
    #[test]
    fn successful_fixture_cleans_up() {
        let mut custody = Custody::new().unwrap();
        let path = custody.path().to_owned();
        custody.success();
        drop(custody);
        assert!(!path.exists());
    }
}
