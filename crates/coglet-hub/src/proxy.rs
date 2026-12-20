//! ALPN-to-Unix-socket proxy helpers and endpoint ticket writer for `coglet-hub`.
use crate::Kernel;
use coglet_proto::transport::ALPN;
use serde::Deserialize;
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryMode {
    #[default]
    Minimal,
    N0,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlpnProxyConfig {
    pub alpn: String,
    pub socket: PathBuf,
    pub allowed_roles: Vec<String>,
    #[serde(default)]
    pub require_browser_allowed: bool,
    #[serde(default = "default_preamble_type")]
    pub preamble_type: u8,
}

fn default_preamble_type() -> u8 {
    32
}

pub fn validate_proxies(proxies: &[AlpnProxyConfig]) -> Result<Vec<Vec<u8>>, String> {
    let mut proxy_alpns = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(proxies.len());
    for proxy in proxies {
        let alpn_bytes = proxy.alpn.as_bytes();
        if alpn_bytes.is_empty()
            || alpn_bytes == ALPN
            || alpn_bytes == coglet_proto::conversation::ALPN
            || alpn_bytes == coglet_proto::peering::PEERING_ALPN
            || !proxy_alpns.insert(alpn_bytes.to_vec())
            || !proxy.socket.is_absolute()
            || proxy.allowed_roles.is_empty()
            || proxy
                .allowed_roles
                .iter()
                .any(|r| !matches!(r.as_str(), "pod" | "client" | "hub"))
        {
            return Err("invalid alpn_proxies entry".into());
        }
        out.push(alpn_bytes.to_vec());
    }
    Ok(out)
}

pub fn write_ticket(ticket_path: &Path, ticket: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = ticket_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let pending = ticket_path.with_extension("ticket.pending");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&pending)?;
    f.write_all(ticket.as_bytes())?;
    f.sync_all()?;
    fs::rename(pending, ticket_path)?;
    Ok(())
}

async fn proxy_connection_revoked(
    kernel: &Kernel,
    peer: iroh::EndpointId,
    proxy: &AlpnProxyConfig,
) -> bool {
    if kernel.is_peer_revoked(peer) {
        return true;
    }
    match kernel
        .authorize_alpn_proxy(peer, &proxy.allowed_roles, proxy.require_browser_allowed)
        .await
    {
        Ok(_) => false,
        Err(crate::Error::Denied) => true,
        // Never treat transient Kernel::work saturation (Error::Full) or storage glitches as revocation.
        Err(_) => false,
    }
}

pub async fn proxy_alpn_connection(
    connection: iroh::endpoint::Connection,
    kernel: &Kernel,
    proxy: &AlpnProxyConfig,
) {
    let peer = connection.remote_id();
    let mut changes = kernel.subscribe_changes();
    let Ok(authorized) = kernel
        .authorize_alpn_proxy(peer, &proxy.allowed_roles, proxy.require_browser_allowed)
        .await
    else {
        connection.close(2u32.into(), b"unauthorized");
        return;
    };
    connection.set_max_concurrent_bi_streams(1u32.into());
    connection.set_max_concurrent_uni_streams(0u32.into());
    let Ok(Ok((mut q_send, mut q_recv))) =
        tokio::time::timeout(Duration::from_secs(15), connection.accept_bi()).await
    else {
        connection.close(2u32.into(), b"stream timeout");
        return;
    };
    let Ok(Ok(mut unix)) = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::UnixStream::connect(&proxy.socket),
    )
    .await
    else {
        connection.close(4u32.into(), b"upstream unavailable");
        return;
    };
    let Ok(meta) = serde_json::to_vec(&json!({
        "node": authorized.node_id,
        "role": authorized.role,
        "name": authorized.name,
    })) else {
        connection.close(2u32.into(), b"internal error");
        return;
    };
    let Ok(frame_len) = u32::try_from(1 + meta.len()) else {
        connection.close(2u32.into(), b"internal error");
        return;
    };
    let mut preamble = Vec::with_capacity(5 + meta.len());
    preamble.extend_from_slice(&frame_len.to_be_bytes());
    preamble.push(proxy.preamble_type);
    preamble.extend_from_slice(&meta);
    if unix.write_all(&preamble).await.is_err() || unix.flush().await.is_err() {
        connection.close(4u32.into(), b"upstream unavailable");
        return;
    }
    let (mut u_read, mut u_write) = unix.into_split();
    let up = async {
        let _ = tokio::io::copy(&mut q_recv, &mut u_write).await;
        let _ = u_write.shutdown().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut u_read, &mut q_send).await;
        let _ = q_send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(2), q_send.stopped()).await;
    };
    let pipe = async {
        tokio::join!(up, down);
    };
    tokio::select! {
        _ = pipe => {}
        _ = connection.closed() => {}
        _ = async {
            loop {
                tokio::select! {
                    res = changes.changed() => {
                        if res.is_err() || proxy_connection_revoked(kernel, peer, proxy).await {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if proxy_connection_revoked(kernel, peer, proxy).await {
                            break;
                        }
                    }
                }
            }
            connection.close(2u32.into(), b"peer revoked");
        } => {}
    }
}
