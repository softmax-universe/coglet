//! Transport-only adapters around the same production router policy.
use coglet_hub::Kernel;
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
    sessions: Sessions,
    task: tokio::task::JoinHandle<()>,
    state: tempfile::TempDir,
}
impl Reference {
    pub async fn start() -> Result<Self> {
        let state = tempfile::tempdir()?;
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
        let sessions = Sessions::default();
        let active = sessions.clone();
        let server = endpoint.clone();
        let handler = kernel.clone();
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
                        let sessions = active.clone();
                        let local = server.id();
                        tasks.spawn(async move {
                            let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(5), incoming).await else { return };
                            let Ok(session) = Session::new(connection.clone(), local, Role::Hub) else { return };
                            let peer = session.peer();
                            let Ok(token) = kernel.transport_connected(peer).await else { return };
                            sessions.lock().await.insert(peer, (token, session.clone(), connection));
                            let _ = session.serve(Arc::new(kernel.clone())).await;
                            let mut active = sessions.lock().await;
                            if active.get(&peer).is_some_and(|(current, _, _)| *current == token) { active.remove(&peer); }
                            drop(active);
                            let _ = kernel.transport_disconnected(peer, token).await;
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
            sessions,
            task,
            state,
        })
    }
}
impl Drop for Reference {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub enum Backend {
    Reference(Reference),
    Mock(MockHub),
}
impl Backend {
    pub async fn start() -> Result<Self> {
        match std::env::var("COGLET_FIXTURE_IMPLEMENTATION")?.as_str() {
            "reference" => Ok(Self::Reference(Reference::start().await?)),
            "mock" => Ok(Self::Mock(MockHub::start().await?)),
            _ => Err("unknown router implementation".into()),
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
            }
            Self::Mock(m) => m.shutdown_checked().await?,
        }
        Ok(())
    }
}
