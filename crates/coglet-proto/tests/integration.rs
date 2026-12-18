// Domain harness: keep each former integration binary in its own namespace.
#[path = "integration/authority.rs"]
mod authority;
#[path = "integration/bundle_envelope.rs"]
mod bundle_envelope;
#[path = "integration/bundle_validator.rs"]
mod bundle_validator;
#[path = "integration/channel_binding_iroh.rs"]
mod channel_binding_iroh;
#[path = "integration/classification_iroh.rs"]
mod classification_iroh;
#[path = "integration/client_resets_iroh.rs"]
mod client_resets_iroh;
#[path = "integration/delegation.rs"]
mod delegation;
#[path = "integration/delegation_iroh.rs"]
mod delegation_iroh;
#[path = "integration/enrollment_expiry.rs"]
mod enrollment_expiry;
#[path = "integration/enrollment_iroh.rs"]
mod enrollment_iroh;
#[path = "integration/framing.rs"]
mod framing;
#[path = "integration/git_metadata.rs"]
mod git_metadata;
#[path = "integration/guarded_transfer.rs"]
mod guarded_transfer;
#[path = "integration/json_profile.rs"]
mod json_profile;
#[path = "integration/manage_delegation_aliases.rs"]
mod manage_delegation_aliases;
#[path = "integration/manage_grant_aliases.rs"]
mod manage_grant_aliases;
#[path = "integration/manage_negotiation_iroh.rs"]
mod manage_negotiation_iroh;
#[path = "integration/manage_patch.rs"]
mod manage_patch;
#[path = "integration/manage_session_boundaries.rs"]
mod manage_session_boundaries;
#[path = "integration/manage_store_recovery.rs"]
mod manage_store_recovery;
#[path = "integration/manage_stream_iroh.rs"]
mod manage_stream_iroh;
#[path = "integration/mcp_skill_patch.rs"]
mod mcp_skill_patch;
#[path = "integration/peering_iroh.rs"]
mod peering_iroh;
#[path = "integration/quarantine.rs"]
mod quarantine;
#[path = "integration/quarantine_cancel.rs"]
mod quarantine_cancel;
#[path = "integration/quarantine_sweep.rs"]
mod quarantine_sweep;
#[path = "integration/retained_renewal.rs"]
mod retained_renewal;
#[path = "integration/saturation_iroh.rs"]
mod saturation_iroh;
#[path = "integration/scheduler.rs"]
mod scheduler;
#[path = "integration/scoped_authority.rs"]
mod scoped_authority;
#[path = "integration/signing.rs"]
mod signing;
#[path = "integration/stream_credit_iroh.rs"]
mod stream_credit_iroh;
#[path = "integration/test_controls.rs"]
mod test_controls;
#[path = "integration/ticket_cleanup.rs"]
mod ticket_cleanup;
#[path = "integration/transfer.rs"]
mod transfer;
#[path = "integration/transport.rs"]
mod transport;
#[path = "integration/wire.rs"]
mod wire;
