//! Authenticated `hub.rpc` Unix-socket proxy dispatch on `Kernel`.
use super::devices::failure;
use super::*;

impl Kernel {
    /// Install optional local Unix-socket RPC proxy for `hub.rpc`. Without it every
    /// request from a granted peer fails `unavailable`; ungranted peers are denied.
    pub fn with_rpc_proxy(mut self, config: crate::rpc_proxy::RpcProxyConfig) -> Result<Self> {
        config.validate().map_err(|_| Error::Invalid)?;
        self.rpc_proxy = Some(config);
        Ok(self)
    }

    pub(super) async fn rpc_proxy(&self, context: RequestContext, request: Value) -> Value {
        let id = request["correlation_id"].clone();
        let peer = context.peer;
        let config = self.rpc_proxy.clone();
        let boundary = self.boundary.clone();
        let first_context = context.clone();
        let first_request = request.clone();
        let authorized = self
            .work(move |s| {
                if first_context.local != s.hub
                    || coglet_proto::rpc::check_request(&first_request).is_err()
                {
                    return Err(Error::Invalid);
                }
                if first_context.deadline <= tokio::time::Instant::now() {
                    return Err(Error::DeadlineExceeded);
                }
                let fence = boundary.lock().map_err(|_| Error::Denied)?;
                if fence.revoked.contains(&peer) {
                    return Err(Error::Denied);
                }
                drop(fence);
                let generation: String = s
                    .store
                    .db
                    .query_row(
                        "SELECT generation FROM rpc_grants WHERE peer=?1",
                        [peer.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                let generation: u64 = generation.parse().map_err(|_| Error::Denied)?;
                s.authority.authorize(
                    peer,
                    coglet_proto::rpc::METHOD,
                    None,
                    (s.clock)(),
                    generation,
                )?;
                let identity = s.resolve_peer_identity(peer)?;
                let config = config.ok_or(Error::Unavailable)?;
                if !config.allowed_roles.is_empty() {
                    let role_ok = identity
                        .as_ref()
                        .is_some_and(|p| config.allowed_roles.iter().any(|r| r == &p.role));
                    if !role_ok {
                        return Err(Error::Denied);
                    }
                }
                Ok((identity, config))
            })
            .await;
        let (identity, config) = match authorized {
            Ok(v) => v,
            Err(error) => return failure(id, error),
        };
        let remaining = context
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        let timeout = remaining.min(Duration::from_millis(config.timeout_ms));
        if timeout.is_zero() {
            return failure(id, Error::DeadlineExceeded);
        }
        let payload = json!({
            "peer": peer.to_string(),
            "node_id": identity.as_ref().map(|p| p.node_id.as_str()),
            "role": identity.as_ref().map(|p| p.role.as_str()),
            "name": identity.as_ref().map(|p| p.name.as_str()),
            "correlation_id": id,
            "op": request["params"]["op"],
            "args": request["params"].get("args").cloned().unwrap_or_else(|| json!({})),
        });
        let forwarded = crate::rpc_proxy::forward(&config, &payload, timeout).await;
        if self.is_peer_revoked(peer) {
            return failure(id, Error::Denied);
        }
        if context.deadline <= tokio::time::Instant::now() {
            return failure(id, Error::DeadlineExceeded);
        }
        match forwarded {
            Ok(response) => match crate::rpc_proxy::decode_backend_response(id.clone(), response) {
                Ok(frame) => frame,
                Err(error) => failure(id, error),
            },
            Err(crate::rpc_proxy::ForwardError::Timeout) => failure(id, Error::DeadlineExceeded),
            Err(crate::rpc_proxy::ForwardError::PayloadTooLarge) => failure(id, Error::Full),
            Err(crate::rpc_proxy::ForwardError::Unavailable) => failure(id, Error::Unavailable),
        }
    }
}
