//! Enrollment-only Home composition: same native identity, no routing or clocks.
use coglet_proto::{
    authority::{Authority, EnrollmentPin},
    peering::{
        PEERING_ALPN, PeeringContext, PeeringHandler, PeeringSession, peer_enrolled, peer_failure,
    },
    transport::TransportError,
};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use serde::Deserialize;
use serde_json::Value;
use std::{future::Future, net::SocketAddr, pin::Pin, sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub pin: EnrollmentPin,
    pub remote_addr: SocketAddr,
}
struct Handler {
    authority: Authority,
    pin: EnrollmentPin,
}
impl PeeringHandler for Handler {
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"].as_str().unwrap_or_default();
            let expected = self.pin.request(false);
            let exact = ["household", "sender", "receiver", "attending"]
                .iter()
                .all(|field| request[*field] == expected[*field])
                && format!("hub:{}", ctx.local) == self.pin.local_router
                && format!("hub:{}", ctx.peer) == self.pin.remote_router;
            let (authority, pin) = (self.authority.clone(), self.pin.clone());
            let active =
                tokio::task::spawn_blocking(move || authority.verify_enrollment_pin(&pin)).await;
            if exact && matches!(active, Ok(Ok(()))) {
                peer_enrolled(corr)
            } else {
                peer_failure(corr, "permission_denied", false)
            }
        })
    }
    fn handle_route<'a>(
        &'a self,
        _ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            peer_failure(
                request["correlation_id"].as_str().unwrap_or_default(),
                "permission_denied",
                false,
            )
        })
    }
}
impl Settings {
    pub fn verify(&self, authority: &Authority, local: EndpointId) -> Result<(), String> {
        if self.pin.local_router != format!("hub:{local}") {
            return Err("Home peering identity mismatch".into());
        }
        authority
            .verify_enrollment_pin(&self.pin)
            .map_err(|_| "Home peering pin unavailable".into())
    }
    pub async fn run(self, endpoint: Endpoint, authority: Authority) -> Result<(), String> {
        self.verify(&authority, endpoint.id())?;
        let remote: EndpointId = self
            .pin
            .remote_router
            .strip_prefix("hub:")
            .ok_or("invalid Home peer")?
            .parse()
            .map_err(|_| "invalid Home peer")?;
        let connection = tokio::time::timeout(
            Duration::from_secs(15),
            endpoint.connect(
                EndpointAddr::new(remote).with_ip_addr(self.remote_addr),
                PEERING_ALPN,
            ),
        )
        .await
        .map_err(|_| "Home peering connect timed out")?
        .map_err(|_| "Home peering connect failed")?;
        let session = PeeringSession::new(connection, endpoint.id())
            .map_err(|_| "Home peering session failed")?;
        let handler = Arc::new(Handler {
            authority: authority.clone(),
            pin: self.pin.clone(),
        });
        let serving = session.clone().serve(handler);
        let negotiation = async {
            let reply = session
                .enroll(self.pin.request(true))
                .await
                .map_err(|_| "Home enrollment failed")?;
            if reply["method"] != "peer.enrolled" {
                return Err("Home enrollment refused".to_owned());
            }
            tokio::time::timeout(Duration::from_secs(10), async {
                while !session.is_mutually_enrolled() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .map_err(|_| "Home reverse enrollment timed out")?;
            println!(
                "{}",
                serde_json::json!({"home_peering":"mutually_enrolled","local":endpoint.id().to_string(),"remote":remote.to_string()})
            );
            loop {
                let (authority, pin) = (authority.clone(), self.pin.clone());
                if !matches!(
                    tokio::task::spawn_blocking(move || authority.verify_enrollment_pin(&pin))
                        .await,
                    Ok(Ok(()))
                ) {
                    return Err("Home peering revoked".to_owned());
                }
                if !session.is_mutually_enrolled() {
                    return Err("Home peering ended".to_owned());
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let result = tokio::select! {
            result=serving => result.map_err(|_:TransportError| "Home peering listener ended".to_owned()),
            result=negotiation => result,
        };
        session.revoke();
        result
    }
}
