//! Transport adapter for durable peering.
use super::*;

#[derive(Clone)]
pub struct PeeringRouter {
    local: EndpointId,
    store: Arc<Mutex<Store>>,
    logical_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
    limits: PeeringLimits,
}

impl PeeringRouter {
    pub fn new(
        local: EndpointId,
        store: Arc<Mutex<Store>>,
        logical_clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        authority_current: Arc<dyn Fn() -> bool + Send + Sync>,
        limits: PeeringLimits,
    ) -> Self {
        Self {
            local,
            store,
            logical_clock,
            authority_current,
            limits,
        }
    }

    pub fn store(&self) -> &Arc<Mutex<Store>> {
        &self.store
    }
}

fn map_peering_error(corr: &str, err: Error) -> Value {
    // Non-disclosing bounded common errors: unknown, cross-owner, and fenced
    // private records receive indistinguishable `permission_denied`.
    match err {
        Error::Unauthenticated => peer_failure(corr, "unauthenticated", false),
        Error::UnsupportedVersion => peer_failure(corr, "unsupported_version", false),
        Error::DeadlineExceeded => peer_failure(corr, "deadline_exceeded", false),
        Error::Conflict(_) => peer_failure(corr, "conflict", false),
        Error::Full => peer_failure(corr, "resource_exhausted", true),
        Error::Invalid => peer_failure(corr, "invalid_argument", false),
        Error::Unavailable | Error::Storage(_) => peer_failure(corr, "unavailable", true),
        _ => peer_failure(corr, "permission_denied", false),
    }
}

impl PeeringHandler for PeeringRouter {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let peer_hub = format!("hub:{}", ctx.peer);
            let local_hub = format!("hub:{}", self.local);
            let store = self.store.clone();
            let result = tokio::task::spawn_blocking(move || {
                let guard = store.lock().map_err(|_| Error::Unavailable)?;
                guard.peering_verify_enroll(&peer_hub, &local_hub, &request)
            })
            .await
            .unwrap_or(Err(Error::Unavailable));
            match result {
                Ok(reply) => reply,
                Err(e) => map_peering_error(&corr, e),
            }
        })
    }

    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let input = RouteAdmissionInput {
                mutual_enrollment: ctx.mutual_enrolled,
                transport_peer_hub: format!("hub:{}", ctx.peer),
                local_router_hub: format!("hub:{}", self.local),
                authority_current: (self.authority_current)(),
                receiver_logical_now: (self.logical_clock)(),
                limits: self.limits.clone(),
            };
            let store = self.store.clone();
            let result = tokio::task::spawn_blocking(move || {
                let mut guard = store.lock().map_err(|_| Error::Unavailable)?;
                guard.peering_admit_route(&input, &request)
            })
            .await
            .unwrap_or(Err(Error::Unavailable));
            match result {
                Ok(reply) => reply,
                Err(e) => map_peering_error(&corr, e),
            }
        })
    }
}
