// Former binaries intentionally keep independent fixture modules and state.
#![allow(clippy::duplicate_mod)]
// Domain harness: keep each former integration binary in its own namespace.
#[path = "device/browser_installed_owner.rs"]
mod browser_installed_owner;
#[path = "device/browser_native_custody.rs"]
mod browser_native_custody;
#[path = "device/daemon_usage.rs"]
mod daemon_usage;
#[cfg(feature = "device")]
#[path = "device/device_lifecycle.rs"]
mod device_lifecycle;
#[path = "device/gateway_origin_daemon.rs"]
mod gateway_origin_daemon;
#[path = "device/gateway_origin_readiness.rs"]
mod gateway_origin_readiness;
#[path = "device/gateway_readiness_controls.rs"]
mod gateway_readiness_controls;
#[path = "device/home_peering_daemon.rs"]
mod home_peering_daemon;
#[path = "device/manage_install_iroh.rs"]
mod manage_install_iroh;
#[path = "device/manage_preinstall_iroh.rs"]
mod manage_preinstall_iroh;
#[path = "device/manage_tail_daemon.rs"]
mod manage_tail_daemon;
#[path = "device/multi_adapter_daemon.rs"]
mod multi_adapter_daemon;
#[path = "device/router.rs"]
mod router;
#[path = "device/router2_service.rs"]
mod router2_service;
#[path = "device/router_identity_stdin.rs"]
mod router_identity_stdin;
#[path = "device/socket_transport.rs"]
mod socket_transport;
#[path = "device/softmax_runtime_bootstrap.rs"]
mod softmax_runtime_bootstrap;
