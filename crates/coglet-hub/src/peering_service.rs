//! Opt-in daemon ingress only. No executor, outbound replay or private transport.
use crate::{
    Error, Store,
    peering::{PeerLinkPin, PeeringLimits, PeeringRouter},
    work_router::Ingested,
};
use coglet_proto::peering::{PeeringContext, PeeringHandler, PeeringSession, peer_failure};
use iroh::{EndpointId, endpoint::Connection};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Exact transport pins only; never installs Authority or capability grants.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub links: Vec<Link>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub household: String,
    pub local_router: String,
    pub remote_router: String,
    pub attending: String,
}
#[derive(Clone)]
pub struct Service {
    local: EndpointId,
    links: Arc<BTreeMap<EndpointId, PeerLinkPin>>,
    router: PeeringRouter,
    operations: Arc<tokio::sync::Semaphore>,
}
impl Service {
    pub fn open(root: &Path, local: EndpointId, settings: Settings) -> crate::Result<Self> {
        if settings.links.is_empty() || settings.links.len() > 64 {
            return Err(Error::Invalid);
        }
        let store = Store::open(root.join("kernel.db"))?;
        let mut links = BTreeMap::new();
        for link in settings.links {
            let remote: EndpointId = link
                .remote_router
                .strip_prefix("hub:")
                .ok_or(Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?;
            if link.local_router != format!("hub:{local}") || remote == local {
                return Err(Error::Invalid);
            }
            let pin = PeerLinkPin {
                household: link.household,
                local_router: link.local_router,
                remote_router: link.remote_router,
                attending: link.attending,
            };
            // Validate against durable operator pins; configuration cannot reactivate revoked pins.
            store.peering_verify_enroll(
                &pin.remote_router,
                &pin.local_router,
                &enrollment(&pin, false),
            )?;
            if links.insert(remote, pin).is_some() {
                return Err(Error::Invalid);
            }
        }
        // Receiver-local logical clock, NEVER Unix time. Senders must already
        // possess this process epoch's explicit clock mapping; ingress does not
        // discover a runtime map or authorize replay across receiver restart.
        let started = Instant::now();
        let router = PeeringRouter::new(
            local,
            Arc::new(Mutex::new(store)),
            Arc::new(move || u64::try_from(started.elapsed().as_micros()).ok()),
            Arc::new(|| true),
            PeeringLimits::default(),
        );
        Ok(Self {
            local,
            links: Arc::new(links),
            router,
            operations: Arc::new(tokio::sync::Semaphore::new(32)),
        })
    }
    pub async fn serve(self: Arc<Self>, connection: Connection) {
        let Some(pin) = self.links.get(&connection.remote_id()).cloned() else {
            connection.close(1u32.into(), b"unprovisioned peer");
            return;
        };
        let Ok(session) = PeeringSession::new(connection.clone(), self.local) else {
            return;
        };
        let serving = session.clone().serve(self.clone());
        let enroll = async {
            let result = tokio::time::timeout(
                Duration::from_secs(10),
                session.enroll(enrollment(&pin, true)),
            )
            .await;
            if !matches!(result, Ok(Ok(ref reply)) if reply["method"] == "peer.enrolled") {
                session.revoke();
                connection.close(1u32.into(), b"enrollment refused");
            }
        };
        let _ = tokio::join!(serving, enroll);
    }
}
fn enrollment(pin: &PeerLinkPin, outbound: bool) -> Value {
    let (sender, receiver) = if outbound {
        (&pin.local_router, &pin.remote_router)
    } else {
        (&pin.remote_router, &pin.local_router)
    };
    json!({"method":"peer.enroll","correlation_id":"dddddddddddddddddddddddddddddddd","household":pin.household,"sender":sender,"receiver":receiver,"attending":pin.attending,"offer":{"versions":["0.1"]}})
}
impl PeeringHandler for Service {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let Ok(_permit) = self.operations.try_acquire() else {
                return peer_failure(
                    request["correlation_id"].as_str().unwrap_or_default(),
                    "resource_exhausted",
                    true,
                );
            };
            self.router.handle_enroll(ctx, request).await
        })
    }
    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"].as_str().unwrap_or_default();
            // Installed private ingress stays disabled until synchronous revoke/write fencing is qualified.
            // An omitted claim on a retained private route is independently refused by PeeringRouter.
            if request.get("private").is_some() {
                return peer_failure(corr, "permission_denied", false);
            }
            let Ok(_permit) = self.operations.try_acquire() else {
                return peer_failure(corr, "resource_exhausted", true);
            };
            let reply = self.router.handle_route(ctx, request).await;
            if reply["method"] == "peer.accepted" {
                let store = self.router.store().clone();
                // Bounded off-reactor custody only. Never assign/complete without a real consumer.
                // Unrelated heads remain untouched; poison/error stops this pass, never clears/replays.
                let _ = tokio::task::spawn_blocking(move || {
                    let mut store = store.lock().map_err(|_| Error::Unavailable)?;
                    for _ in 0..64 {
                        use rusqlite::OptionalExtension;
                        let public_head: Option<bool> = store.db.query_row("SELECT private_json IS NULL FROM peering_inbox ORDER BY id LIMIT 1", [], |r| r.get(0)).optional()?;
                        if public_head != Some(true) { break; }
                        if matches!(store.work_router_ingest_inbox(true)?, Ingested::Nothing) { break; }
                    }
                    Ok::<_, Error>(())
                }).await;
            }
            reply
        })
    }
}
