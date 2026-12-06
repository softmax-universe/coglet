//! Test-only hub over real iroh. All wire policy belongs to the shared Kernel.
//!
//! Fixed identity and clock are fixture defaults, not deployment credentials.
//! Enrollment secrets remain OS-random, one-use and bound to a supplied device.
use coglet_hub::Kernel;
use coglet_hub::{
    kernel::saga::Executor,
    operator::service::{Provisioning, Service},
};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, endpoint::presets};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio::task::{JoinHandle, JoinSet};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Sessions = Arc<Mutex<HashMap<EndpointId, (u64, Session, iroh::endpoint::Connection)>>>;

/// Owns a local-only endpoint, shared authority/kernel and bounded serving tasks.
/// Call `shutdown` for an orderly close. Dropping aborts the accept task and its
/// children; the endpoint is not leaked into an independently running server.
pub struct MockHub {
    endpoint: Endpoint,
    kernel: Kernel,
    service: Arc<Service>,
    execution: JoinHandle<()>,
    serving: JoinHandle<()>,
    sessions: Sessions,
    retired: tokio::sync::watch::Receiver<Option<(EndpointId, u64)>>,
    _state: tempfile::TempDir,
}

impl MockHub {
    /// Fresh isolated state, closed enrollment window, fixed test identity/clock.
    pub async fn start() -> Result<Self> {
        Self::with_clock(
            SecretKey::from_bytes(&[2; 32]),
            Arc::new(|| Some(1_800_000_000)),
        )
        .await
    }

    /// Inject identity and trusted Unix clock (e.g. an atomic fixture clock).
    pub async fn with_clock(
        key: SecretKey,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        Self::configured(key, clock, None, None).await
    }

    /// Test-only responder alias clock, independent of Kernel authority time.
    /// The default listener continues to use the production system-clock Session.
    #[cfg(feature = "test-controls")]
    pub async fn with_session_clock(
        key: SecretKey,
        authority_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        session_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        Self::configured(key, authority_clock, None, Some(session_clock)).await
    }

    /// Explicit trusted-local saga configuration. The executor must use this
    /// endpoint's signing identity; no remote method can install configuration.
    pub async fn with_operator(
        key: SecretKey,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        provisioning: Provisioning,
        executor: Executor,
    ) -> Result<Self> {
        if executor.key.public() != key.public() {
            return Err("executor identity differs from router endpoint".into());
        }
        Self::configured(key, clock, Some((provisioning, executor)), None).await
    }

    async fn configured(
        key: SecretKey,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        operator: Option<(Provisioning, Executor)>,
        session_clock: Option<Arc<dyn Fn() -> Option<u64> + Send + Sync>>,
    ) -> Result<Self> {
        let state = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(state.path(), std::fs::Permissions::from_mode(0o700))?;
        }
        // Test-only QUIC idle timeout: keep live peers alive with 500ms pings,
        // while retiring SIGKILL'd peers in ~3s instead of the 30s QUIC default.
        let transport = iroh::endpoint::QuicTransportConfig::builder()
            .max_idle_timeout(Some(Duration::from_secs(3).try_into()?))
            .keep_alive_interval(Duration::from_millis(500))
            .build();
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(key)
            .alpns(vec![ALPN.to_vec()])
            .transport_config(transport)
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
            .bind()
            .await?;
        let root = state.path().to_owned();
        let id = endpoint.id();
        let kernel = tokio::task::spawn_blocking(move || Kernel::open(root, id, clock)).await??;
        let service = Arc::new(match operator {
            Some((p, executor)) => Service::new(kernel.clone(), p.uid, p)?.with_executor(executor),
            None => Service::unprovisioned(kernel.clone()),
        });
        let execution = tokio::spawn(service.clone().run());
        let server = endpoint.clone();
        let handler = kernel.clone();
        let operator = service.clone();
        let sessions = Sessions::default();
        let active = sessions.clone();
        let (retirement, retired) = tokio::sync::watch::channel(None);
        let serving = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                        if let Err(error) = result { panic!("mock router connection task: {error}"); }
                    },
                    incoming = server.accept() => {
                        let Some(incoming) = incoming else { break };
                        if tasks.len() >= 128 { drop(incoming); continue; }
                        let kernel = handler.clone();
                        let service = operator.clone();
                        let active = active.clone();
                        let retirement = retirement.clone();
                        let local = server.id();
                        let session_clock = session_clock.clone();
                        tasks.spawn(async move {
                            if let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(10), incoming).await
                                && let Ok(session) = match session_clock {
                                    Some(clock) => Session::with_clock(connection.clone(), local, Role::Hub, clock),
                                    None => Session::new(connection.clone(), local, Role::Hub),
                                } {
                                let peer = session.peer();
                                if let Ok(token) = kernel.transport_connected(peer).await {
                                    active.lock().await.insert(peer, (token, session.clone(), connection));
                                    let _ = session.clone().serve(service.connection(session, token)).await;
                                    service.detach(peer, token);
                                    let mut sessions = active.lock().await;
                                    if sessions.get(&peer).is_some_and(|(current, _, _)| *current == token) {
                                        sessions.remove(&peer);
                                    }
                                    drop(sessions);
                                    kernel.transport_disconnected(peer, token).await.expect("mock listener transport teardown");
                                    retirement.send_replace(Some((peer, token)));
                                }
                            }
                        });
                    }
                }
            }
            while let Some(result) = tasks.join_next().await {
                if let Err(error) = result {
                    panic!("mock router connection teardown: {error}");
                }
            }
        });
        Ok(Self {
            endpoint,
            kernel,
            service,
            execution,
            serving,
            sessions,
            retired,
            _state: state,
        })
    }

    /// Fixture-only: retire the idle automatic executor BEFORE admission. A
    /// caller may then drive a finite number of real Kernel::saga_pass calls.
    /// This does not cancel or drain an already-running blocking build.
    #[cfg(feature = "test-controls")]
    pub async fn pause_idle_executor(&mut self) -> Result<()> {
        self.execution.abort();
        match (&mut self.execution).await {
            Err(error) if error.is_cancelled() => {}
            _ => return Err("idle operator execution ended unexpectedly".into()),
        }
        // Preserve checked shutdown ownership without repolling a joined task.
        self.execution = tokio::spawn(std::future::pending());
        Ok(())
    }

    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }
    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }
    /// Local test/operator access; never exposed as an ALPN method.
    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }
    /// Trusted-local operator owner, sharing the actual enrolled sessions. Raw
    /// accepted connections never attach themselves or confer saga authority.
    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }
    /// Last completed local listener teardown, for a bounded test barrier. This
    /// is not a protocol receipt or proof that a blocking device worker retired.
    pub fn retirements(&self) -> tokio::sync::watch::Receiver<Option<(EndpointId, u64)>> {
        self.retired.clone()
    }
    /// Trusted local access to the current hub side of a device-opened session.
    /// Useful for reverse-direction session conformance; not a wire method.
    pub async fn session(&self, device: EndpointId) -> Option<Session> {
        self.sessions
            .lock()
            .await
            .get(&device)
            .map(|(_, s, _)| s.clone())
    }
    /// Raw accepted connection for malformed-wire qualification. Never exposed
    /// through a protocol method; caller owns sender-side policy qualification.
    #[cfg(feature = "test-controls")]
    pub async fn test_connection(&self, device: EndpointId) -> Option<iroh::endpoint::Connection> {
        self.sessions
            .lock()
            .await
            .get(&device)
            .map(|(_, _, c)| c.clone())
    }
    /// Trusted local fault injection: close the HUB side, preserving enrollment.
    pub async fn disconnect_device(&self, device: EndpointId) -> bool {
        if let Some((_, _, connection)) = self.sessions.lock().await.get(&device) {
            connection.close(0u32.into(), b"mock hub fault injection");
            true
        } else {
            false
        }
    }
    pub fn state_path(&self) -> &Path {
        self._state.path()
    }

    /// Open an explicit enrollment window and issue a peer-bound one-use secret.
    /// Treat the returned value as private bootstrap output, never as a log.
    pub async fn invite(
        &self,
        device: EndpointId,
        ttl: Duration,
        grants: Vec<Grant>,
    ) -> Result<String> {
        self.kernel.open_window(ttl).await?;
        Ok(self.kernel.invite(device, ttl, grants).await?)
    }

    /// Checked lifecycle boundary for qualification callers. A listener panic,
    /// cancelled task or incomplete teardown cannot be reported as clean exit.
    pub async fn shutdown_checked(mut self) -> Result<()> {
        self.endpoint.close().await;
        join_serving(&mut self.serving, Duration::from_secs(12)).await?;
        self.execution.abort();
        match (&mut self.execution).await {
            Err(error) if error.is_cancelled() => Ok(()),
            _ => Err("operator execution ended unexpectedly".into()),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown_checked().await;
    }
}

async fn join_serving(task: &mut JoinHandle<()>, bound: Duration) -> Result<()> {
    // Borrowing retains the handle for Drop's abort on a teardown timeout.
    tokio::time::timeout(bound, task).await??;
    Ok(())
}

impl Drop for MockHub {
    fn drop(&mut self) {
        self.serving.abort();
        self.execution.abort();
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[tokio::test]
    async fn operator_constructor_rejects_foreign_signer_and_invalid_mapping() {
        let key = SecretKey::from_bytes(&[41; 32]);
        let p = Provisioning {
            uid: 1000,
            actor: format!("hub:{}", key.public()),
            operations: vec!["status".into()],
            max_window_ms: 0,
            grants: vec![],
            memory_sources: vec![],
        };
        assert!(
            MockHub::with_operator(
                key.clone(),
                Arc::new(|| Some(1_800_000_000)),
                p.clone(),
                Executor {
                    key: SecretKey::from_bytes(&[42; 32]),
                    recipes: vec![]
                },
            )
            .await
            .is_err()
        );
        let mut invalid = p;
        invalid.actor = "not-a-source-id".into();
        assert!(
            MockHub::with_operator(
                key.clone(),
                Arc::new(|| Some(1_800_000_000)),
                invalid,
                Executor {
                    key,
                    recipes: vec![]
                },
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn checked_shutdown_rejects_panicked_operator_executor() {
        let mut hub = MockHub::with_clock(
            SecretKey::from_bytes(&[43; 32]),
            Arc::new(|| Some(1_800_000_000)),
        )
        .await
        .unwrap();
        hub.execution.abort();
        let old = std::mem::replace(
            &mut hub.execution,
            tokio::spawn(async {
                panic!("actual operator execution task negative control");
            }),
        );
        let _ = old.await;
        // Ensure the replacement really panicked before checked shutdown tries
        // to cancel it; otherwise cancellation could mask the negative control.
        tokio::time::timeout(Duration::from_secs(2), async {
            while !hub.execution.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(hub.shutdown_checked().await.is_err());
    }

    #[tokio::test]
    async fn checked_shutdown_reports_actual_listener_task_failure() {
        MockHub::start()
            .await
            .unwrap()
            .shutdown_checked()
            .await
            .unwrap();
        let cancelled = MockHub::start().await.unwrap();
        cancelled.serving.abort();
        assert!(cancelled.shutdown_checked().await.is_err());
        let mut panicked = MockHub::start().await.unwrap();
        panicked.serving.abort();
        let old = std::mem::replace(
            &mut panicked.serving,
            tokio::spawn(async {
                panic!("actual listener handle negative control");
            }),
        );
        let _ = old.await;
        assert!(panicked.shutdown_checked().await.is_err());
    }

    #[tokio::test]
    async fn checked_join_rejects_panicked_cancelled_and_stalled_listener() {
        let mut clean = tokio::spawn(async {});
        join_serving(&mut clean, Duration::from_secs(1))
            .await
            .unwrap();
        let mut panicked = tokio::spawn(async { panic!("listener negative control") });
        assert!(
            join_serving(&mut panicked, Duration::from_secs(1))
                .await
                .is_err()
        );
        let mut cancelled = tokio::spawn(std::future::pending::<()>());
        cancelled.abort();
        assert!(
            join_serving(&mut cancelled, Duration::from_secs(1))
                .await
                .is_err()
        );
        let mut stalled = tokio::spawn(std::future::pending::<()>());
        assert!(
            join_serving(&mut stalled, Duration::from_millis(1))
                .await
                .is_err()
        );
        stalled.abort();
        let _ = stalled.await;
    }
}
