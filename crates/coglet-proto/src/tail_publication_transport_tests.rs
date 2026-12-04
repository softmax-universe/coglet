//! Transport custody only: synthetic publication policy, NOT receiver authority
//! or H-private acceptance. Actual receiver/WAL positives live in runtime tests.
use super::*;
use crate::wire;
use std::sync::atomic::AtomicUsize;

#[derive(Default)]
struct State {
    allowed: std::sync::atomic::AtomicBool,
    terminal_ready: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
    active: AtomicUsize,
    polls: AtomicUsize,
}
struct Fence(Arc<State>);
impl Drop for Fence {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}
impl ReplyPublication for Fence {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        self.0.polls.fetch_add(1, Ordering::SeqCst);
        if !self.0.allowed.load(Ordering::SeqCst) {
            return Err(PublicationRefused);
        }
        poll()
    }
    // Deliberately no cancellation: only actual final publication can refuse.
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::pending())
    }
}
struct Handler {
    state: Arc<State>,
    error_terminal: bool,
}
impl OperationHandler for Handler {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        _req: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.state.active.fetch_add(1, Ordering::SeqCst);
            stream.guard_tail(Arc::new(Fence(self.state.clone())))?;
            let terminal = stream
                .send_tail_log(ctx.deadline, &|from, limit| {
                    let bytes = b"classified";
                    if from > bytes.len() as u64 {
                        return Err("invalid_argument");
                    }
                    let start = from as usize;
                    Ok((
                        bytes.len() as u64,
                        bytes[start..start.saturating_add(limit).min(bytes.len())].to_vec(),
                    ))
                })
                .await?;
            // A real handler-return -> Session-write barrier, with the stream
            // guard already retained outside this consumed ManageStream.
            self.state.terminal_ready.store(true, Ordering::SeqCst);
            self.state.release.notified().await;
            if self.error_terminal {
                Err(ManageError::Rejected("invalid_argument"))
            } else {
                Ok(terminal)
            }
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guarded_tail_terminal_cursor_and_error_share_stream_publication_custody() {
    for (revoke, error_terminal) in [(false, false), (true, false), (true, true)] {
        let state = Arc::new(State::default());
        state.allowed.store(true, Ordering::SeqCst);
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
        let hub_connection = accepted.await.unwrap();
        let hub_session = Session::new(hub_connection.clone(), hub.id(), Role::Hub).unwrap();
        let device_session = Session::new(connection, device.id(), Role::Device).unwrap();
        let handler = Arc::new(Handler {
            state: state.clone(),
            error_terminal,
        });
        let serving_hub = tokio::spawn(hub_session.serve(handler.clone()));
        let serving_device = tokio::spawn(device_session.clone().serve(handler));
        let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":5000});
        assert!(
            device_session
                .request(enroll)
                .await
                .unwrap()
                .get("result")
                .is_some()
        );
        let id = "02".repeat(16);
        let request = json!({"method":"manage.tail_log","target":format!("coglet:{}",iroh::SecretKey::from_bytes(&[7;32]).public()),"correlation_id":id,"params":{"from_offset":0},"context":{"actor":format!("hub:{}",hub.id())},"timeout_ms":200});
        let (mut send, mut recv) = hub_connection.open_bi().await.unwrap();
        wire::write_frame(&mut send, &request).await.unwrap();
        wire::write_frame(
            &mut send,
            &json!({"type":"credit","correlation_id":id,"bytes":65536}),
        )
        .await
        .unwrap();
        let chunk = tokio::time::timeout(Duration::from_secs(3), wire::read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            chunk,
            json!({"type":"log","correlation_id":id,"offset":0,"hex":hex::encode("classified")})
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while !state.terminal_ready.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            state.active.load(Ordering::SeqCst),
            1,
            "registration spans handler return"
        );
        state.allowed.store(!revoke, Ordering::SeqCst);
        state.release.notify_one();
        if revoke {
            let mut byte = [0; 1];
            let result = tokio::time::timeout(Duration::from_secs(3), recv.read(&mut byte))
                .await
                .unwrap();
            assert!(
                matches!(result,Err(iroh::endpoint::ReadError::Reset(code)) if code==1u32.into()),
                "terminal must reset without cursor/error bytes: {result:?}"
            );
        } else {
            let terminal = wire::read_frame(&mut recv).await.unwrap();
            assert_eq!(
                terminal,
                json!({"type":"reply","correlation_id":id,"result":{"next_offset":10}})
            );
            assert_eq!(recv.read(&mut [0; 1]).await.unwrap(), None);
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while state.active.load(Ordering::SeqCst) != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            state.polls.load(Ordering::SeqCst) >= 2,
            "log and terminal each require a fresh poll"
        );
        serving_hub.abort();
        serving_device.abort();
        hub.close().await;
        device.close().await;
    }
}
