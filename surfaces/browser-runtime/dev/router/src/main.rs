//! Development router: `coglet_hub::kernel::Kernel`, the enrollment and
//! authority code of the shipped router, on an endpoint that uses a relay.
//!
//! The parent process is the web server that signed the user in. It writes one
//! JSON line per request and reads one line back:
//!   {"invite": DEVICE} -> {"invite": SECRET}
//!   {"revoke": DEVICE} -> {"revoked": true}
use coglet_hub::kernel::Kernel;
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, EndpointId, RelayMap, RelayMode, RelayUrl, endpoint::presets};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncBufReadExt, BufReader};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Sessions = Arc<Mutex<HashMap<EndpointId, Session>>>;

fn now() -> Option<u64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(elapsed.as_secs())
}

async fn command(kernel: &Kernel, sessions: &Sessions, line: &str) -> Result<Value, Error> {
    let request: Value = serde_json::from_str(line)?;
    if let Some(device) = request["invite"].as_str() {
        // The window is open only while a signed-in user is being enrolled.
        kernel.open_window(Duration::from_secs(30)).await?;
        let health = Grant {
            method: "hub.health".into(),
            target: None,
            expires: now().ok_or("no clock")? + 3600,
            generation: 1,
        };
        let ttl = Duration::from_secs(30);
        let invite = kernel.invite(device.parse()?, ttl, vec![health]).await?;
        return Ok(json!({"invite": invite}));
    }
    if let Some(device) = request["revoke"].as_str() {
        let device = device.parse()?;
        kernel.revoke_peer(device).await?;
        if let Some(session) = sessions.lock().unwrap().remove(&device) {
            session.close(1, b"revoked");
        }
        return Ok(json!({"revoked": true}));
    }
    Err("unknown command".into())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new((Ipv4Addr::LOCALHOST, 0)));
    let relay = Server::spawn(config).await?;
    let relay_url: RelayUrl =
        format!("http://{}", relay.http_addr().ok_or("relay address")?).parse()?;
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(RelayMap::from(relay_url.clone())))
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    endpoint.online().await;
    let state = tempfile::tempdir()?;
    let kernel = Kernel::open(state.path(), endpoint.id(), Arc::new(now))?;
    let sessions = Sessions::default();
    println!(
        "{}",
        json!({"router": endpoint.id().to_string(), "relay": relay_url.to_string()})
    );
    let accept = {
        let (kernel, sessions) = (kernel.clone(), sessions.clone());
        async move {
            while let Some(incoming) = endpoint.accept().await {
                let (kernel, sessions) = (kernel.clone(), sessions.clone());
                let local = endpoint.id();
                tokio::spawn(async move {
                    let Ok(connection) = incoming.await else {
                        return;
                    };
                    let Ok(session) = Session::new(connection, local, Role::Hub) else {
                        return;
                    };
                    sessions
                        .lock()
                        .unwrap()
                        .insert(session.peer(), session.clone());
                    let _ = session.serve(Arc::new(kernel)).await;
                });
            }
        }
    };
    tokio::spawn(accept);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let reply = command(&kernel, &sessions, &line)
            .await
            .unwrap_or_else(|e| json!({"error": e.to_string()}));
        println!("{reply}");
    }
    Ok(())
}
