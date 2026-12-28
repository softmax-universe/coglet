// Domain harness: keep each former integration binary in its own namespace.
#[path = "integration/binary.rs"]
mod binary;
#[path = "integration/consumption.rs"]
mod consumption;
#[path = "integration/durability.rs"]
mod durability;
#[path = "integration/dynamic_provisioning.rs"]
mod dynamic_provisioning;
#[path = "integration/factory_spawn_hot_load.rs"]
mod factory_spawn_hot_load;
#[path = "integration/gateway_dispatch_guard.rs"]
mod gateway_dispatch_guard;
#[path = "integration/gateway_startup.rs"]
mod gateway_startup;
#[path = "integration/health.rs"]
mod health;
#[path = "integration/home_peering_daemon.rs"]
mod home_peering_daemon;
#[path = "integration/installed_helper_cli.rs"]
mod installed_helper_cli;
#[path = "integration/kernel.rs"]
mod kernel;
#[path = "integration/m1_authority_matrix.rs"]
mod m1_authority_matrix;
#[path = "integration/m1_synthesis.rs"]
mod m1_synthesis;
#[path = "integration/mcp_gateway.rs"]
mod mcp_gateway;
#[path = "integration/mcp_gateway_authority.rs"]
mod mcp_gateway_authority;
#[path = "integration/mcp_gateway_cleanup.rs"]
mod mcp_gateway_cleanup;
#[path = "integration/mcp_gateway_dispatch.rs"]
mod mcp_gateway_dispatch;
#[path = "integration/mcp_gateway_issuance.rs"]
mod mcp_gateway_issuance;
#[path = "integration/mcp_gateway_process.rs"]
mod mcp_gateway_process;
#[path = "integration/mcp_gateway_streaming.rs"]
mod mcp_gateway_streaming;
#[path = "integration/mini_hub.rs"]
mod mini_hub;
#[path = "integration/narrator_gateway.rs"]
mod narrator_gateway;
#[path = "integration/observation_startup.rs"]
mod observation_startup;
#[path = "integration/peer_pin_cli.rs"]
mod peer_pin_cli;
#[path = "integration/peering_authority.rs"]
mod peering_authority;
#[path = "integration/peering_intent_contract.rs"]
mod peering_intent_contract;
#[path = "integration/peering_serve.rs"]
mod peering_serve;
#[path = "integration/pin_work_cli.rs"]
mod pin_work_cli;
#[path = "integration/presence_wire.rs"]
mod presence_wire;
#[path = "integration/private_ownership_disabled.rs"]
mod private_ownership_disabled;
#[path = "integration/provisioning.rs"]
mod provisioning;
#[path = "integration/realtime_token.rs"]
mod realtime_token;
#[path = "integration/registration_cli.rs"]
mod registration_cli;
#[path = "integration/registration_cli_negative.rs"]
mod registration_cli_negative;
#[path = "integration/registration_cli_retained.rs"]
mod registration_cli_retained;
#[path = "integration/registration_rotation.rs"]
mod registration_rotation;
#[path = "integration/relay.rs"]
mod relay;
#[path = "integration/router2_service.rs"]
mod router2_service;
#[path = "integration/rpc_proxy.rs"]
mod rpc_proxy;
#[path = "integration/runtime_entry_authority.rs"]
mod runtime_entry_authority;
#[path = "integration/serve.rs"]
mod serve;
#[path = "integration/store_startup.rs"]
mod store_startup;
#[path = "integration/test_controls.rs"]
mod test_controls;
#[path = "integration/two_devices.rs"]
mod two_devices;
