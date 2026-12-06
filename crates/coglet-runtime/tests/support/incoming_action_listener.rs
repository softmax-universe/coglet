//! Alternate real reference listener around the same production router policy.
use super::*;
#[allow(dead_code)]
#[path = "../../../coglet-mock/examples/support/router2_backend.rs"]
mod backend;
pub(super) use backend::{Backend, Reference};

pub(super) async fn attach_reference(
    hub: &Backend,
    endpoint: &Endpoint,
    handler: &DeviceHandler,
    target: &str,
) -> Result<(Session, Session, JoinHandle<()>)> {
    hub.kernel().open_window(Duration::from_secs(60)).await?;
    let invite = hub
        .kernel()
        .invite(
            endpoint.id(),
            Duration::from_secs(60),
            std::iter::once(Grant {
                method: "hub.health".into(),
                target: None,
                expires: u64::MAX,
                generation: 0,
            })
            .chain(
                ["hub.actions", "hub.events"]
                    .into_iter()
                    .map(|method| Grant {
                        method: method.into(),
                        target: Some(target.into()),
                        expires: T0 + 1000,
                        generation: GRANT_GEN,
                    }),
            )
            .collect(),
        )
        .await?;
    let device = Session::new(
        endpoint.connect(hub.addr(), ALPN).await?,
        endpoint.id(),
        Role::Device,
    )?;
    let reply = device
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
        "correlation_id":"ab".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        )
        .await?;
    if reply["type"] != "reply" {
        return Err(format!("reference enrollment: {reply}").into());
    }
    let job = tokio::spawn(serve(device.clone(), handler.clone()));
    let router = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(session) = hub.session(endpoint.id()).await {
                return session;
            }
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok((device, router, job))
}
