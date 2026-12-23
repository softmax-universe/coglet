//! Hub owns actual Kernel authority; Runtime owns private execution fixture state.
#![cfg(feature = "browser-installed-router-tests")]
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, OperationHandler, RequestContext},
};
use coglet_runtime::transcript_export_chain_tests::{self as scenario, Kernel as _};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
#[derive(Clone)]
struct Kernel(coglet_hub::Kernel);
impl OperationHandler for Kernel {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.0.handle(context, request)
    }
}
impl scenario::Kernel for Kernel {
    async fn invite(&self, peer: iroh::EndpointId, ttl: Duration, grants: Vec<Grant>) -> String {
        self.0.invite(peer, ttl, grants).await.unwrap()
    }
    async fn register(&self, coglet: String, device: String, delegation: Value, source: String) {
        self.0
            .register(coglet_hub::Registration {
                coglet,
                device,
                delegation,
                grant_generation: 1,
                events: vec![coglet_hub::EventGrant {
                    source,
                    kind: "babybear.transcript_turn".into(),
                }],
                actions: vec![],
            })
            .await
            .unwrap();
    }
    async fn events(&self, target: &str) -> Vec<Value> {
        self.0.events(target).await.unwrap()
    }
    async fn revoke_peer(&self, peer: iroh::EndpointId) {
        self.0.revoke_peer(peer).await.unwrap();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transcript_export_admitted_surface_kernel_disabled_privacy_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let hub_key = iroh::SecretKey::generate();
    let hub = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(iroh::SecretKey::generate())
        .bind()
        .await
        .unwrap();
    let kernel = coglet_hub::Kernel::open(dir.path(), hub.id(), Arc::new(|| Some(1))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    scenario::transcript_export_admitted_surface_kernel_disabled_privacy_and_revocation(
        Kernel(kernel),
        hub_key,
        hub,
        device,
    )
    .await;
}
