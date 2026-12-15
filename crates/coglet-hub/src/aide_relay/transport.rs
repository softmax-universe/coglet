//! One explicitly dialed backend connection; no listener, reconnect or action retry.
use super::{Action, Boundary, Error, Grants, Result, RouterEvent, contract::MAX_BYTES};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

pub struct Relay {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    boundary: Boundary,
}
impl Relay {
    /// Trusted host URL and secret; errors never contain credentials or frames.
    /// Cleartext is allowed only for loopback mock relays. Hosted endpoints use TLS.
    pub async fn connect(
        base: &str,
        workspace: &str,
        token: &str,
        grants: Grants,
        seq: u64,
    ) -> Result<Self> {
        if workspace.is_empty()
            || !workspace
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err(Error::Invalid);
        }
        let url = format!(
            "{}/v2/workspaces/{workspace}/aide/1.0.0/backend",
            base.trim_end_matches('/')
        );
        let mut request = url.into_client_request().map_err(|_| Error::Invalid)?;
        let uri = request.uri();
        if !matches!(uri.scheme_str(), Some("wss"))
            && !(uri.scheme_str() == Some("ws")
                && matches!(uri.host(), Some("127.0.0.1" | "localhost" | "[::1]")))
        {
            return Err(Error::Invalid);
        }
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {token}")
                .parse()
                .map_err(|_| Error::Invalid)?,
        );
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", "aide.1.0.0".parse().unwrap());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Unavailable)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_BYTES))
            .max_frame_size(Some(MAX_BYTES));
        let (socket, response) = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tungstenite::connect_async_tls_with_config(
                request,
                Some(config),
                false,
                Some(Connector::Rustls(Arc::new(tls))),
            ),
        )
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)?;
        if response
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|h| h.to_str().ok())
            != Some("aide.1.0.0")
        {
            return Err(Error::Invalid);
        }
        let mut relay = Self {
            socket,
            boundary: Boundary::new(grants, seq)?,
        };
        let frame = relay.read().await?;
        relay.boundary.bind(&frame)?;
        Ok(relay)
    }
    async fn read(&mut self) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(35), async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Text(t))) => {
                        return serde_json::from_str(&t).map_err(|_| Error::Invalid);
                    }
                    Some(Ok(Message::Ping(v))) => self
                        .socket
                        .send(Message::Pong(v))
                        .await
                        .map_err(|_| Error::Unavailable)?,
                    Some(Ok(Message::Pong(_))) => (),
                    _ => return Err(Error::Unavailable),
                }
            }
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
    pub async fn receive(&mut self, logical_time: u64) -> Result<RouterEvent> {
        let frame = self.read().await?;
        self.boundary.receive(&frame, logical_time)
    }
    pub async fn send(&mut self, action: &Action) -> Result<()> {
        let frame = self.boundary.send(action)?;
        let text = serde_json::to_string(&frame).map_err(|_| Error::Invalid)?;
        tokio::time::timeout(
            Duration::from_secs(10),
            self.socket.send(Message::Text(text.into())),
        )
        .await
        .map_err(|_| Error::Unavailable)?
        .map_err(|_| Error::Unavailable)
    }
    pub async fn close(mut self) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(10), self.socket.close(None))
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)
    }
}
