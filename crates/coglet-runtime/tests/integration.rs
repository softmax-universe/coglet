// Domain harness: keep each former integration binary in its own namespace.
#[path = "integration/abi_wire.rs"]
mod abi_wire;
#[path = "integration/cbor_borrowed.rs"]
mod cbor_borrowed;
#[path = "integration/companion_catalogs.rs"]
mod companion_catalogs;
#[path = "integration/contract_profile.rs"]
mod contract_profile;
#[path = "integration/database_archive.rs"]
mod database_archive;
#[path = "integration/database_service.rs"]
mod database_service;
#[path = "integration/durability.rs"]
mod durability;
#[path = "integration/execution.rs"]
mod execution;
#[path = "integration/fault_scenarios.rs"]
mod fault_scenarios;
#[path = "integration/ffi_header.rs"]
mod ffi_header;
#[path = "integration/filesystem.rs"]
mod filesystem;
#[path = "integration/heard.rs"]
mod heard;
#[path = "integration/intent_catalog.rs"]
mod intent_catalog;
#[path = "integration/lifecycle.rs"]
mod lifecycle;
#[path = "integration/log_stream.rs"]
mod log_stream;
#[path = "integration/m1_retry_crash.rs"]
mod m1_retry_crash;
#[path = "integration/managed_lifecycle.rs"]
mod managed_lifecycle;
#[path = "integration/many_bodies.rs"]
mod many_bodies;
#[path = "integration/operational_surface.rs"]
mod operational_surface;
#[path = "integration/presence_runtime.rs"]
mod presence_runtime;
#[path = "integration/profile.rs"]
mod profile;
#[path = "integration/profile_execution.rs"]
mod profile_execution;
#[path = "integration/receipt_wal_custody.rs"]
mod receipt_wal_custody;
#[path = "integration/receiver_harness_inputs.rs"]
mod receiver_harness_inputs;
#[path = "integration/recovery.rs"]
mod recovery;
#[path = "integration/retained_archive.rs"]
mod retained_archive;
#[path = "integration/runtime_entry_authority.rs"]
mod runtime_entry_authority;
#[path = "integration/sandbox_binding.rs"]
mod sandbox_binding;
#[path = "integration/service.rs"]
mod service;
#[path = "integration/state_hash.rs"]
mod state_hash;
#[path = "integration/stdio.rs"]
mod stdio;
#[path = "integration/surface_health.rs"]
mod surface_health;
#[path = "integration/surface_transport.rs"]
mod surface_transport;
#[path = "integration/surface_wire_profile.rs"]
mod surface_wire_profile;
#[path = "integration/trace.rs"]
mod trace;
#[path = "integration/trusted_extension_catalog.rs"]
mod trusted_extension_catalog;
#[path = "integration/wal_snapshot.rs"]
mod wal_snapshot;
