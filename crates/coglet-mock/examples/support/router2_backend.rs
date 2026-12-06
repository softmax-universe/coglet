//! Transport-only adapters around the same production router policy.
use coglet_hub::Kernel;
use coglet_hub::{
    kernel::saga::Executor,
    operator::service::{Provisioning, Service},
};
use coglet_mock::hub::{MockHub, Result};
use coglet_proto::transport::{ALPN, Role, Session};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::Mutex, task::JoinSet};

type Sessions = Arc<Mutex<HashMap<EndpointId, (u64, Session, iroh::endpoint::Connection)>>>;

/// Reference adapter only supplies transport around the production Kernel. The
/// alternate backend exercises MockHub's independently owned listener/session
/// lifecycle. Both retain the same production policy and fixture provisioning.
pub struct Reference {
    endpoint: Endpoint,
    kernel: Kernel,
    service: Arc<Service>,
    execution: tokio::task::JoinHandle<()>,
    sessions: Sessions,
    retired: tokio::sync::watch::Receiver<Option<(EndpointId, u64)>>,
    task: tokio::task::JoinHandle<()>,
    state: tempfile::TempDir,
}
impl Reference {
    pub async fn start() -> Result<Self> {
        Self::configured(None, None).await
    }
    pub async fn with_operator(provisioning: Provisioning, executor: Executor) -> Result<Self> {
        if executor.key.public() != SecretKey::from_bytes(&[2; 32]).public() {
            return Err("executor identity differs from router endpoint".into());
        }
        Self::configured(Some((provisioning, executor)), None).await
    }
    async fn configured(
        operator: Option<(Provisioning, Executor)>,
        session_clock: Option<Arc<dyn Fn() -> Option<u64> + Send + Sync>>,
    ) -> Result<Self> {
        let state = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(state.path(), std::fs::Permissions::from_mode(0o700))?;
        }
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[2; 32]))
            .alpns(vec![ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
            .bind()
            .await?;
        let root = state.path().to_owned();
        let id = endpoint.id();
        let kernel = tokio::task::spawn_blocking(move || {
            Kernel::open(root, id, Arc::new(|| Some(1_800_000_000)))
        })
        .await??;
        let service = Arc::new(match operator {
            Some((p, executor)) => Service::new(kernel.clone(), p.uid, p)?.with_executor(executor),
            None => Service::unprovisioned(kernel.clone()),
        });
        let execution = tokio::spawn(service.clone().run());
        let sessions = Sessions::default();
        let active = sessions.clone();
        let (retirement, retired) = tokio::sync::watch::channel(None);
        let server = endpoint.clone();
        let handler = kernel.clone();
        let operator = service.clone();
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                        // Session shutdown is normal; a task panic is not.
                        if let Err(error) = result { panic!("reference connection task: {error}"); }
                    }
                    incoming = server.accept() => {
                        let Some(incoming) = incoming else { break };
                        if tasks.len() >= 16 { drop(incoming); continue; }
                        let kernel = handler.clone();
                        let service = operator.clone();
                        let sessions = active.clone();
                        let retirement = retirement.clone();
                        let local = server.id();
                        let session_clock = session_clock.clone();
                        tasks.spawn(async move {
                            let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(5), incoming).await else { return };
                            let session = match session_clock {
                                Some(clock) => Session::with_clock(connection.clone(), local, Role::Hub, clock),
                                None => Session::new(connection.clone(), local, Role::Hub),
                            };
                            let Ok(session) = session else { return };
                            let peer = session.peer();
                            let Ok(token) = kernel.transport_connected(peer).await else { return };
                            sessions.lock().await.insert(peer, (token, session.clone(), connection));
                            let _ = session.clone().serve(service.connection(session, token)).await;
                            service.detach(peer, token);
                            let mut active = sessions.lock().await;
                            if active.get(&peer).is_some_and(|(current, _, _)| *current == token) { active.remove(&peer); }
                            drop(active);
                            kernel.transport_disconnected(peer, token).await.expect("reference listener transport teardown");
                            retirement.send_replace(Some((peer, token)));
                        });
                    }
                }
            }
            while let Some(result) = tasks.join_next().await {
                if let Err(error) = result {
                    panic!("reference connection teardown: {error}");
                }
            }
        });
        Ok(Self {
            endpoint,
            kernel,
            service,
            execution,
            sessions,
            retired,
            task,
            state,
        })
    }
}
impl Drop for Reference {
    fn drop(&mut self) {
        self.task.abort();
        self.execution.abort();
    }
}

pub enum Backend {
    Reference(Reference),
    Mock(MockHub),
}
impl Backend {
    /// Local responder clock only; Kernel authorization remains at fixture time.
    pub async fn with_session_clock(
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        match std::env::var("COGLET_FIXTURE_IMPLEMENTATION")?.as_str() {
            "reference" => Ok(Self::Reference(
                Reference::configured(None, Some(clock)).await?,
            )),
            "mock" => Ok(Self::Mock(
                MockHub::with_session_clock(
                    SecretKey::from_bytes(&[2; 32]),
                    Arc::new(|| Some(1_800_000_000)),
                    clock,
                )
                .await?,
            )),
            _ => Err("unknown router implementation".into()),
        }
    }
    pub async fn start() -> Result<Self> {
        match std::env::var("COGLET_FIXTURE_IMPLEMENTATION")?.as_str() {
            "reference" => Ok(Self::Reference(Reference::start().await?)),
            "mock" => Ok(Self::Mock(MockHub::start().await?)),
            _ => Err("unknown router implementation".into()),
        }
    }
    pub async fn with_operator(
        implementation: &str,
        provisioning: Provisioning,
        executor: Executor,
    ) -> Result<Self> {
        match implementation {
            "reference" => Ok(Self::Reference(
                Reference::with_operator(provisioning, executor).await?,
            )),
            "mock" => Ok(Self::Mock(
                MockHub::with_operator(
                    SecretKey::from_bytes(&[2; 32]),
                    Arc::new(|| Some(1_800_000_000)),
                    provisioning,
                    executor,
                )
                .await?,
            )),
            _ => Err("unknown router implementation".into()),
        }
    }
    /// Only before admission; finite failure fixtures drive the real kernel.
    pub async fn pause_idle_executor(&mut self) -> Result<()> {
        match self {
            Self::Reference(r) => {
                r.execution.abort();
                match (&mut r.execution).await {
                    Err(error) if error.is_cancelled() => {}
                    _ => return Err("idle operator execution ended unexpectedly".into()),
                }
                r.execution = tokio::spawn(std::future::pending());
                Ok(())
            }
            Self::Mock(m) => m.pause_idle_executor().await,
        }
    }
    pub fn service(&self) -> &Arc<Service> {
        match self {
            Self::Reference(r) => &r.service,
            Self::Mock(m) => m.service(),
        }
    }
    pub fn retirements(&self) -> tokio::sync::watch::Receiver<Option<(EndpointId, u64)>> {
        match self {
            Self::Reference(r) => r.retired.clone(),
            Self::Mock(m) => m.retirements(),
        }
    }
    pub fn kernel(&self) -> &Kernel {
        match self {
            Self::Reference(r) => &r.kernel,
            Self::Mock(m) => m.kernel(),
        }
    }
    pub fn addr(&self) -> iroh::EndpointAddr {
        match self {
            Self::Reference(r) => r.endpoint.addr(),
            Self::Mock(m) => m.addr(),
        }
    }
    pub fn state_path(&self) -> &std::path::Path {
        match self {
            Self::Reference(r) => r.state.path(),
            Self::Mock(m) => m.state_path(),
        }
    }
    pub async fn session(&self, device: EndpointId) -> Option<Session> {
        match self {
            Self::Reference(r) => r
                .sessions
                .lock()
                .await
                .get(&device)
                .map(|(_, s, _)| s.clone()),
            Self::Mock(m) => m.session(device).await,
        }
    }
    /// Trusted-local raw transport access: no client validation may hide malformed
    /// wire vectors. This is not a sender-policy or all-method relay oracle.
    pub async fn connection(&self, device: EndpointId) -> Option<iroh::endpoint::Connection> {
        match self {
            Self::Reference(r) => r
                .sessions
                .lock()
                .await
                .get(&device)
                .map(|(_, _, c)| c.clone()),
            Self::Mock(m) => m.test_connection(device).await,
        }
    }
    pub async fn close(self) -> Result<()> {
        match self {
            Self::Reference(mut r) => {
                r.endpoint.close().await;
                tokio::time::timeout(Duration::from_secs(5), &mut r.task).await??;
                r.execution.abort();
                match (&mut r.execution).await {
                    Err(error) if error.is_cancelled() => {}
                    _ => return Err("operator execution ended unexpectedly".into()),
                }
            }
            Self::Mock(m) => m.shutdown_checked().await?,
        }
        Ok(())
    }
}
