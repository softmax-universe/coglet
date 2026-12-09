//! Trusted-local composition of the original receiver with a sole Store.
//! This is not a transferable publication lease or a wire extension.
use crate::Result;
use coglet_proto::authority::Scope;
use iroh::EndpointId;
use serde_json::Value;

/// Exact runtime WAL classification: source, event kind, ownership epoch and
/// export revision. These identify contributions, not Store ownership grants.
pub type PublicationSource = (String, String, u64, u64);

/// Borrowed identity from the original authenticated receiver invocation.
/// The embedding must verify this identity under its own sole writer fence.
pub struct ReceiverPublicationRequest<'a> {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub target: &'a str,
    pub scope: &'a Scope,
    pub request: &'a Value,
    pub method: &'a str,
    pub original_method: Option<&'a str>,
    pub grant_generation: u64,
    pub delegation_generation: u64,
}

/// The callback runs while the Store writer remains owned. Its argument checks
/// the exact freshly classified WAL sources and resamples trusted time without
/// SQL or locks. The runtime retains its existing WAL and per-target custody
/// across that check and ONE physical poll (or a no-I/O Pending/FIN recheck).
/// No await, guest, RPC, Store/Authority reentry, or cached permission is allowed.
pub type ReceiverPublicationApply<'a> =
    dyn FnMut(&dyn Fn(&[PublicationSource]) -> Result<()>) -> Result<()> + 'a;

/// Additional trusted-local ownership/audience composition; never provisioned
/// remotely. Implementations must intersect current receiver Authority and
/// current source/audience grants in ONE existing sole-Store writer transaction.
/// Refusals must not invoke `apply`. No guard escapes this synchronous call.
pub trait ReceiverPublicationAuthority: Send + Sync {
    fn with_current(
        &self,
        request: &ReceiverPublicationRequest<'_>,
        apply: &mut ReceiverPublicationApply<'_>,
    ) -> Result<()>;
}
