//! Inspect the real bridge's bound sockets, not just advertised pairing hints.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn companion_binds_only_loopback_udp() {
    use std::{collections::HashSet, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        process::Command,
    };

    let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-conversation-bridge"))
        .args([&"01".repeat(32), "http://127.0.0.1:12345"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let pairing: serde_json::Value = serde_json::from_str(&line).unwrap();
    let addresses = pairing["addresses"].as_array().unwrap();
    assert!(!addresses.is_empty());
    for address in addresses {
        let addr: std::net::SocketAddr = address.as_str().unwrap().parse().unwrap();
        assert!(addr.ip().is_loopback(), "nonlocal pairing hint: {addr}");
    }
    let proc = format!("/proc/{}", child.id().unwrap());
    let sockets: HashSet<String> = std::fs::read_dir(format!("{proc}/fd"))
        .unwrap()
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .filter_map(|path| {
            let text = path.to_string_lossy();
            text.strip_prefix("socket:[")?
                .strip_suffix(']')
                .map(str::to_owned)
        })
        .collect();
    let mut bound = 0;
    let mut nonlocal = Vec::new();
    for family in ["udp", "udp6"] {
        for row in std::fs::read_to_string(format!("{proc}/net/{family}"))
            .unwrap()
            .lines()
            .skip(1)
        {
            let fields: Vec<_> = row.split_whitespace().collect();
            if !sockets.contains(fields[9]) {
                continue;
            }
            bound += 1;
            let ip = fields[1].split(':').next().unwrap();
            // Linux /proc encodes each 32-bit address word in host byte order.
            let loopback = if family == "udp" {
                u32::from_str_radix(ip, 16).unwrap().to_ne_bytes()[0] == 127
            } else {
                let bytes: Vec<_> = (0..32)
                    .step_by(8)
                    .flat_map(|i| {
                        u32::from_str_radix(&ip[i..i + 8], 16)
                            .unwrap()
                            .to_ne_bytes()
                    })
                    .collect();
                bytes == std::net::Ipv6Addr::LOCALHOST.octets()
            };
            if !loopback {
                nonlocal.push(format!("{family} {}", fields[1]));
            }
        }
    }
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    assert!(bound > 0, "no bridge UDP sockets inspected");
    assert!(
        nonlocal.is_empty(),
        "non-loopback bridge sockets: {nonlocal:?}"
    );
}
