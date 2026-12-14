// Former binaries intentionally keep independent fixture modules and state.
#![allow(clippy::duplicate_mod)]
extern crate coglet_types_current as coglet_types;
// Domain harness: keep each former integration binary in its own namespace.
#[path = "promotion/build.rs"]
mod build;
#[path = "promotion/build_compact.rs"]
mod build_compact;
#[path = "promotion/build_compiled.rs"]
mod build_compiled;
#[path = "promotion/build_installed.rs"]
mod build_installed;
#[path = "promotion/build_manifest_versions.rs"]
mod build_manifest_versions;
#[path = "promotion/factory_source.rs"]
mod factory_source;
#[path = "promotion/operator.rs"]
mod operator;
#[path = "promotion/operator_attach.rs"]
mod operator_attach;
#[path = "promotion/operator_attach_private.rs"]
mod operator_attach_private;
#[path = "promotion/operator_attach_service.rs"]
mod operator_attach_service;
#[path = "promotion/operator_authority.rs"]
mod operator_authority;
#[path = "promotion/operator_peer_process.rs"]
mod operator_peer_process;
#[path = "promotion/operator_remote.rs"]
mod operator_remote;
#[path = "promotion/operator_saga.rs"]
mod operator_saga;
#[path = "promotion/operator_server.rs"]
mod operator_server;
#[path = "promotion/operator_service.rs"]
mod operator_service;
#[path = "promotion/operator_socket.rs"]
mod operator_socket;
#[path = "promotion/operator_startup.rs"]
mod operator_startup;
#[path = "promotion/promotion_admission.rs"]
mod promotion_admission;
#[path = "promotion/promotion_dispatch.rs"]
mod promotion_dispatch;
#[path = "promotion/promotion_gates.rs"]
mod promotion_gates;
#[path = "promotion/promotion_installation.rs"]
mod promotion_installation;
#[path = "promotion/promotion_policy.rs"]
mod promotion_policy;
#[path = "promotion/promotion_probation.rs"]
mod promotion_probation;
#[path = "promotion/r3_acquisition_retry.rs"]
mod r3_acquisition_retry;
#[path = "promotion/r3_deadline.rs"]
mod r3_deadline;
#[path = "promotion/r3_diagnostics_controls.rs"]
mod r3_diagnostics_controls;
#[path = "promotion/router2_installed.rs"]
mod router2_installed;
