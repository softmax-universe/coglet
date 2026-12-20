use coglet_proto::transport::{ALPN, OperationHandler, RequestContext, Role, Session};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};
struct Enroll;
impl OperationHandler for Enroll {
    fn handle<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":r["correlation_id"],"result":{
                "selection":{"version":"2.0"},"hub":c.local.to_string(),"device":c.peer.to_string()}})
        })
    }
}
pub struct Pair {
    pub hub: Session,
    pub device: Session,
    pub connection: iroh::endpoint::Connection,
    pub server: Endpoint,
    pub client: Endpoint,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Pair {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Pair {
    pub async fn new(seed: u8, enrolled: bool) -> Self {
        let server = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[seed; 32]))
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let client = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[seed + 1; 32]))
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let address = EndpointAddr::new(server.id())
            .with_ip_addr(server.addr().ip_addrs().next().copied().unwrap());
        let (outgoing, incoming) = tokio::join!(client.connect(address, ALPN), async {
            server.accept().await.unwrap().await.unwrap()
        });
        let connection = outgoing.unwrap();
        let device = Session::new(connection.clone(), client.id(), Role::Device).unwrap();
        let hub = Session::new(incoming, server.id(), Role::Hub).unwrap();
        let h = hub.clone();
        let task = tokio::spawn(async move {
            let _ = h.serve(Arc::new(Enroll)).await;
        });
        if enrolled {
            let reply = device
                .request(
                    json!({"method":"hub.enroll","correlation_id":"ab".repeat(16),"target":null,
                "timeout_ms":5000,"params":{"offer":{"versions":["2.0"]},"invite":null}}),
                )
                .await
                .unwrap();
            assert_eq!(reply["type"], "reply");
        }
        Self {
            hub,
            device,
            connection,
            server,
            client,
            task,
        }
    }
}
