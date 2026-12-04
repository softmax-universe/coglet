//! Actual installed router-service adapter listener control. This negotiates
//! the service's pinned 0.2 profile; it does not claim app event/action or private
//! transport qualification. Each dead subprocess leaves its old socket intact;
//! the next subprocess receives a fresh fixture-only socket path.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) fn configure(rig: &mut Rig, iteration: u8) {
    let binding = rig.root.join("adapter-binding.json");
    let surface = format!("surface:{}", SecretKey::from_bytes(&[0xc1; 32]).public());
    private_json(
        &binding,
        &json!({"surface":surface,"permitted_coglets":[rig.coglet]}),
    );
    rig.config["adapter"] = json!({
        "socket":rig.root.join(format!("r/a{iteration}")),
        "binding":binding,"uid":unsafe { libc::geteuid() },"coglet":rig.coglet
    });
}

pub(super) async fn negotiated(rig: &Rig, daemon: &mut Daemon) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let socket = rig.config["adapter"]["socket"].as_str().unwrap();
        let mut stream = loop {
            daemon.alive();
            match tokio::net::UnixStream::connect(socket).await {
                Ok(stream) => break stream,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => panic!("shared adapter connect: {e}"),
            }
        };
        let surface = format!("surface:{}", SecretKey::from_bytes(&[0xc1; 32]).public());
        let id = "ed".repeat(16);
        let raw = coglet_runtime::cbor(&json!({"type":"hello","body":{
            "surface":surface,"offer":{"versions":["0.2"]},"clock":1000,"correlation_id":id
        }}))
        .unwrap();
        stream.write_u32(raw.len() as u32).await.unwrap();
        stream.write_all(&raw).await.unwrap();
        let n = stream.read_u32().await.unwrap();
        assert!(n <= 1_048_576);
        let mut raw = vec![0; n as usize];
        stream.read_exact(&mut raw).await.unwrap();
        let reply: Value = coglet_types::decode(
            coglet_runtime::ContractProfile::Surface02.rule("surface-message"),
            &raw,
        )
        .unwrap()
        .deserialized()
        .unwrap();
        assert_eq!(reply["type"], "hello_reply", "{reply}");
        assert_eq!(reply["body"]["selection"]["version"], "0.2", "{reply}");
        assert_eq!(reply["body"]["correlation_id"], id);
        daemon.alive();
    })
    .await
    .expect("installed shared adapter must negotiate the pinned 0.2 profile");
}
