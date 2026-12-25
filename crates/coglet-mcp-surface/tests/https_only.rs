//! Built against the library as shipped, without its unit tests' HTTP allowance.
#![cfg(unix)]
use coglet_mcp_surface::{McpBackend, config::Config};
use serde_json::{Value, json};

fn refusal(transport: Value) -> String {
    let config =
        json!({"servers": [{"server": "s", "pins": "/nonexistent", "transport": transport}]});
    match serde_json::from_value::<Config>(config) {
        Ok(config) => McpBackend::new(config, None).err().unwrap(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn plain_http_is_refused_to_every_address() {
    for host in [
        "127.0.0.1:9",
        "[::1]:9",
        "localhost:9",
        "192.168.1.2",
        "mcp.example.com",
    ] {
        let url = format!("http://{host}/mcp");
        let why = refusal(json!({"kind": "remote_http", "url": url}));
        assert!(why.contains("url must be https"), "{url}: {why}");
    }
}

#[test]
fn there_is_no_local_transport() {
    let why = refusal(json!({"kind": "local_stdio", "command": "/bin/sh", "sha256": ""}));
    assert!(why.contains("unknown variant"), "{why}");
}
