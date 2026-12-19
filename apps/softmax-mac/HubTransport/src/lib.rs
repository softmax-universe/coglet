//! App-owned transport; protocol validation and negotiation stay in coglet-proto.
use coglet_proto::{
    realtime,
    transport::{ALPN, Role, Session},
};
use iroh::{
    Endpoint, EndpointAddr, SecretKey,
    endpoint::{Connection, presets},
};
use serde_json::json;
use std::time::Duration;
pub mod conversation;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub async fn endpoint(key: SecretKey) -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::N0)
        .secret_key(key)
        .transport_config(coglet_proto::conversation::conversation_transport_config()?)
        .bind()
        .await?)
}

/// An enrolled connection plus the `Session` that carries its negotiated version.
/// Version-gated methods (`hub.realtime_token`, Router 2.2) must be sent through
/// THIS session: a fresh `Session::new` on the same connection has not negotiated
/// anything and (correctly) refuses them.
pub struct Link {
    pub connection: Connection,
    pub session: Session,
}
impl Link {
    /// True only when the router selected Router 2.2 for this connection.
    pub fn realtime_supported(&self) -> bool {
        self.session.selected_version() == Some(realtime::VERSION)
    }
}

/// Offer every version this app can use; the router selects the greatest it
/// serves. An older router selects the frozen `0.1` and the app then simply has
/// no realtime token path (fail closed), rather than failing to enroll.
pub const OFFER: [&str; 2] = [realtime::LEGACY_VERSION, realtime::VERSION];

pub async fn connect(
    device: &Endpoint,
    hub: EndpointAddr,
    invite: Option<String>,
) -> Result<Connection> {
    Ok(connect_link(device, hub, invite).await?.connection)
}

pub async fn connect_link(
    device: &Endpoint,
    hub: EndpointAddr,
    invite: Option<String>,
) -> Result<Link> {
    connect_offering(device, hub, invite, &OFFER).await
}

/// Enroll offering exactly `versions`. Rejects any selection that was not
/// offered or is not served by this client.
pub async fn connect_offering(
    device: &Endpoint,
    hub: EndpointAddr,
    invite: Option<String>,
    versions: &[&str],
) -> Result<Link> {
    tokio::time::timeout(Duration::from_secs(15), async {
        let c = device.connect(hub, ALPN).await?;
        let session = Session::new(c.clone(), device.id(), Role::Device)?;
        let reply = session
            .request(json!({
                "method":"hub.enroll", "target":null, "timeout_ms":10000,
                "correlation_id": SecretKey::generate().public().to_string()[..32],
                "params":{"offer":{"versions":versions},"invite":invite}
            }))
            .await?;
        // Session already verified the selection is offered and served; require a
        // successful enrollment reply and a recorded negotiated version.
        let selected = reply["result"]["selection"]["version"].as_str();
        if reply["type"] != "reply"
            || selected.is_none()
            || session.selected_version() != selected
            || !versions.contains(&selected.unwrap())
        {
            c.close(1u32.into(), b"enrollment refused");
            return Err("enrollment refused".into());
        }
        Ok(Link {
            connection: c,
            session,
        })
    })
    .await?
}
