// Domain harness: keep each former integration binary in its own namespace.
#[path = "native/embedded_instances.rs"]
mod embedded_instances;
#[path = "native/embedded_trusted_catalog.rs"]
mod embedded_trusted_catalog;
#[cfg(feature = "native-engine")]
#[path = "native/executable_archive.rs"]
mod executable_archive;
#[path = "native/face_mac_adapter.rs"]
mod face_mac_adapter;
#[path = "native/factory_database.rs"]
mod factory_database;
#[path = "native/native_operational.rs"]
mod native_operational;
#[path = "native/sim_duplex_heard.rs"]
mod sim_duplex_heard;
