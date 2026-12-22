//! One browser tab's authenticated connection to a Coglet router.
//!
//! It runs the same `coglet_proto` session code as `cogletd`, over iroh. A
//! browser cannot send UDP, so every byte goes through a relay WebSocket. The
//! relay sees ciphertext: QUIC ends in this module and in the router.
use coglet_proto::transport::{ALPN, Role, Session};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

const VERSIONS: [&str; 4] = ["2.3", "2.2", "2.1", "2.0"];

fn fail(error: impl std::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

fn key(secret: &[u8]) -> Result<SecretKey, JsError> {
    Ok(SecretKey::from_bytes(
        secret
            .try_into()
            .map_err(|_| fail("device key must be 32 bytes"))?,
    ))
}

/// A new device key. The caller stores it; it never leaves the browser.
#[wasm_bindgen]
pub fn generate_key() -> Vec<u8> {
    SecretKey::generate().to_bytes().to_vec()
}

/// The public device ID that the router enrolls.
#[wasm_bindgen]
pub fn device_id(secret: &[u8]) -> Result<String, JsError> {
    Ok(key(secret)?.public().to_string())
}

#[wasm_bindgen]
pub struct Link {
    // Dropping the endpoint would end the session.
    _endpoint: Endpoint,
    session: Session,
    version: String,
}

#[wasm_bindgen]
impl Link {
    /// Connect and enroll. `invite` is the one-use secret the router issued for
    /// this device key, or undefined once the device is enrolled.
    pub async fn connect(
        secret: Vec<u8>,
        router: String,
        relay: String,
        invite: Option<String>,
    ) -> Result<Link, JsError> {
        let relay: RelayUrl = relay.parse().map_err(fail)?;
        let router: iroh::EndpointId = router.parse().map_err(fail)?;
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(key(&secret)?)
            .relay_mode(RelayMode::Custom(RelayMap::from(relay.clone())))
            .bind()
            .await
            .map_err(fail)?;
        let connection = endpoint
            .connect(EndpointAddr::new(router).with_relay_url(relay), ALPN)
            .await
            .map_err(fail)?;
        let session = Session::new(connection, endpoint.id(), Role::Device).map_err(fail)?;
        let result = call(
            &session,
            "hub.enroll",
            json!({"offer":{"versions":VERSIONS},"invite":invite}),
        )
        .await?;
        if result["hub"] != session.peer().to_string() {
            return Err(fail("enrollment answered for a different router"));
        }
        let version = session
            .selected_version()
            .ok_or_else(|| fail("no version"))?;
        Ok(Link {
            _endpoint: endpoint,
            version: version.into(),
            session,
        })
    }

    /// The hub protocol version that both ends selected.
    #[wasm_bindgen(getter)]
    pub fn version(&self) -> String {
        self.version.clone()
    }

    /// Report that this device is alive. Fails once the router revokes it.
    pub async fn health(&self, uptime_ms: f64, available_bytes: f64) -> Result<(), JsError> {
        let params = json!({"device":self.session.local().to_string(),
            "uptime_ms":uptime_ms as u64,"queue_depth":0,
            "available_bytes":available_bytes as u64,"coglets":[]});
        call(&self.session, "hub.health", params).await.map(drop)
    }

    pub fn close(self) {
        self.session.close(0, b"signed out");
    }
}

async fn call(session: &Session, method: &str, params: Value) -> Result<Value, JsError> {
    let id = hex::encode(&SecretKey::generate().to_bytes()[..16]);
    let reply = session
        .request(json!({"method":method,"correlation_id":id,"target":null,
            "timeout_ms":5000,"params":params}))
        .await
        .map_err(fail)?;
    if reply["type"] == "reply" {
        Ok(reply["result"].clone())
    } else {
        let code = reply["error"]["code"].as_str().unwrap_or("unknown");
        Err(fail(format!("{method}: {code}")))
    }
}
