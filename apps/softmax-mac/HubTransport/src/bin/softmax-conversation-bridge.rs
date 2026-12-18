//! Operator-started thin companion bridge; stdout contains only HubPairing JSON.
use iroh::{Endpoint, EndpointId, endpoint::presets};
use softmax_hub_link::{Result, companion, conversation};

async fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: softmax-conversation-bridge DEVICE_ID http://127.0.0.1:PORT".into());
    }
    let device: EndpointId = args[0].parse()?;
    let base = companion::loopback_url(&args[1])?;
    let endpoint = Endpoint::builder(presets::Minimal)
        .alpns(vec![conversation::ALPN.to_vec()])
        // bind_addr replaces only its own family's default. Remove both
        // wildcard transports before opting into this local-only listener.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>()?)?
        .bind()
        .await?;
    println!(
        "{}",
        serde_json::json!({"name":"Local companion", "hub":endpoint.id().to_string(),
        "device":device.to_string(), "addresses":endpoint.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()})
    );
    // One operator-pinned device, one connection at a time, ephemeral router key.
    while let Some(incoming) = endpoint.accept().await {
        if let Ok(connection) = incoming.await {
            let _ = companion::serve(connection.clone(), device, &base).await;
            connection.close(0u32.into(), b"conversation ended");
        }
    }
    Ok(())
}
#[tokio::main]
async fn main() {
    if run().await.is_err() {
        eprintln!(
            "Conversation bridge stopped. Usage: softmax-conversation-bridge DEVICE_ID http://127.0.0.1:PORT"
        );
        std::process::exit(1);
    }
}
