//! Bounded local socket driver. No wire listener or deployment authority lives
//! here: a provisioned kernel service must own admission and durable execution.
use super::{
    PeerIdentity, Request,
    socket::{OperatorSocket, read_request, write_response},
};
use serde_json::Value;
use std::{future::Future, io, pin::Pin, sync::Arc, time::Duration};
use tokio::{net::UnixStream, sync::watch, task::JoinSet, time::Instant};

pub enum Reply {
    /// A common pre-admission error; no operation was admitted.
    Rejected(Value),
    /// Initial value MUST be a committed queued/terminal response. The service
    /// owns execution and recovery independently of this observation channel.
    Admitted(watch::Receiver<Value>),
    /// local-2 shares readiness ONLY. Each socket owns a lazy, original-scope
    /// disclosure gate, evaluated after waiting, never a cached private Value.
    Observation {
        ready: watch::Receiver<bool>,
        disclose: Pin<Box<dyn Future<Output = io::Result<Value>> + Send>>,
    },
    /// Non-persisted async operation (e.g. device.dispatch, device.list, private_row.*).
    Async {
        future: Pin<Box<dyn Future<Output = io::Result<Value>> + Send>>,
        timeout_response: Value,
    },
}
impl Reply {
    pub async fn response(self, deadline: Instant) -> io::Result<Value> {
        match self {
            Self::Rejected(error) => Ok(error),
            Self::Admitted(mut updates) => {
                let wait = async {
                    loop {
                        if updates
                            .borrow()
                            .get("receipt")
                            .and_then(|v| v.get("state"))
                            .and_then(Value::as_str)
                            != Some("queued")
                        {
                            break;
                        }
                        if updates.changed().await.is_err() {
                            break;
                        }
                    }
                };
                let _ = tokio::time::timeout_at(deadline, wait).await;
                Ok(updates.borrow().clone())
            }
            Self::Observation {
                mut ready,
                disclose,
            } => {
                let wait = async {
                    while !*ready.borrow_and_update() {
                        if ready.changed().await.is_err() {
                            break;
                        }
                    }
                };
                let _ = tokio::time::timeout_at(deadline, wait).await;
                disclose.await
            }
            Self::Async {
                future,
                timeout_response,
            } => match tokio::time::timeout_at(deadline, future).await {
                Ok(result) => result,
                Err(_) => Ok(timeout_response),
            },
        }
    }
}
pub trait Handler: Send + Sync + 'static {
    /// Authenticate explicit UID→actor provisioning and local policy before
    /// admission. Never derive an actor from the UID or borrow kernel authority.
    /// Use bounded blocking storage work; publish only committed responses.
    fn admit(
        &self,
        peer: PeerIdentity,
        request: Request,
    ) -> Pin<Box<dyn Future<Output = io::Result<Reply>> + Send + '_>>;
}
async fn connection(
    mut stream: UnixStream,
    peer: PeerIdentity,
    handler: Arc<dyn Handler>,
) -> io::Result<()> {
    let request = read_request(&mut stream).await?;
    let budget = request.value()["timeout_ms"]
        .as_u64()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing wait budget"))?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    // Do not cancel admission at the wait deadline: a transaction may already
    // have committed. The bounded service returns its durable observation first.
    let response = handler
        .admit(peer, request)
        .await?
        .response(deadline)
        .await?;
    write_response(&mut stream, &response).await
}
/// Every accepted client gets at most one parser/waiter. Saturated connections
/// are dropped before JSON allocation/admission. Shutdown drops waiters only;
/// the service's retained operations remain its recovery responsibility.
pub async fn serve(
    socket: OperatorSocket,
    handler: Arc<dyn Handler>,
    capacity: usize,
    shutdown: impl Future<Output = ()> + Send,
) -> io::Result<()> {
    if !(1..=128).contains(&capacity) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid operator capacity",
        ));
    }
    tokio::pin!(shutdown);
    let mut tasks = JoinSet::new();
    let result = loop {
        tokio::select! {
            _ = &mut shutdown => break Ok(()),
            Some(_) = tasks.join_next(), if !tasks.is_empty() => (),
            accepted = socket.accept() => match accepted {
                Ok((stream, peer)) if tasks.len() < capacity => {
                    let handler = handler.clone();
                    tasks.spawn(async move { let _ = connection(stream, peer, handler).await; });
                }
                Ok(_) => (),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::NotConnected
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    ()
                }
                Err(error) => break Err(error),
            }
        }
    };
    tasks.shutdown().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::socket::StateLock;
    use std::os::unix::fs::PermissionsExt;

    struct StubHandler;
    impl Handler for StubHandler {
        fn admit(
            &self,
            _peer: PeerIdentity,
            request: Request,
        ) -> Pin<Box<dyn Future<Output = io::Result<Reply>> + Send + '_>> {
            let id = request.value()["operation_id"].clone();
            let op = request.value()["op"].clone();
            Box::pin(async move {
                Ok(Reply::Rejected(serde_json::json!({
                    "version": "local-1",
                    "operation_id": id,
                    "op": op,
                    "receipt": {"state": "applied"},
                    "result": {"ok": true},
                    "error": null
                })))
            })
        }
    }

    #[tokio::test]
    async fn rapid_disconnect_on_operator_socket_never_terminates_serve() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let lock = StateLock::acquire(dir.path())?;
        let socket = OperatorSocket::bind_locked(&lock).await?;
        let sock_path = dir.path().join("operator.sock");
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(serve(socket, Arc::new(StubHandler), 16, async {
            let _ = stop_rx.await;
        }));
        for _ in 0..16 {
            let stream = tokio::net::UnixStream::connect(&sock_path).await?;
            drop(stream);
        }
        let mut client = tokio::net::UnixStream::connect(&sock_path).await?;
        let req = serde_json::to_vec(&serde_json::json!({
            "version": "local-1",
            "operation_id": "01".repeat(16),
            "op": "device.list",
            "timeout_ms": 2000,
            "params": {}
        }))?;
        tokio::io::AsyncWriteExt::write_u32(&mut client, req.len() as u32).await?;
        tokio::io::AsyncWriteExt::write_all(&mut client, &req).await?;
        let len = tokio::io::AsyncReadExt::read_u32(&mut client).await? as usize;
        let mut buf = vec![0u8; len];
        tokio::io::AsyncReadExt::read_exact(&mut client, &mut buf).await?;
        let reply: Value = serde_json::from_slice(&buf)?;
        assert_eq!(reply["result"]["ok"], true);
        let _ = stop_tx.send(());
        handle.await.unwrap()
    }
}
