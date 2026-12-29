use coglet_mock::hub::MockHub;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

async fn event(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}
#[tokio::test]
async fn unconnected_helper_survives_late_link_commands_but_not_a_broken_pairing() {
    let hub = MockHub::start().await.unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    input
        .write_all(format!("{}\n", json!({"key":"5b".repeat(32)})).as_bytes())
        .await
        .unwrap();
    let ready = event(&mut lines).await;
    assert_eq!(ready["state"], "ready");
    let id = ready["device"].as_str().unwrap().parse().unwrap();
    let invite = hub
        .invite(id, Duration::from_secs(60), vec![])
        .await
        .unwrap();
    input
        .write_all(
            b"{\"realtime_token\":{\"id\":\"late\",\"route\":\"openai_realtime\"}}\n{}\n",
        )
        .await
        .unwrap();
    assert_eq!(
        event(&mut lines).await,
        json!({"realtime_token":{"id":"late","error":"unavailable"}})
    );
    let config = json!({"hub":hub.id().to_string(),"addresses":hub.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>(),"invite":invite});
    input
        .write_all(format!("{config}\n").as_bytes())
        .await
        .unwrap();
    // Nothing was printed for {}, and the pairing still works.
    assert_eq!(event(&mut lines).await["state"], "connected");
    input.write_all(b"{}\n").await.unwrap();
    assert_eq!(event(&mut lines).await["state"], "offline");
    // A pairing with a stray field stays fatal and none of it is printed.
    let mut broken = config;
    broken["realtime_token"] = json!({"id":"private"});
    input
        .write_all(format!("{broken}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(event(&mut lines).await, json!({"state":"failed"}));
    assert!(lines.next_line().await.unwrap().is_none());
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stderr.is_empty());
    hub.shutdown().await;
}
#[tokio::test]
async fn private_pipe_helper_enroll_drop_reconnect_and_eof() {
    let hub = MockHub::start().await.unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    input
        .write_all(format!("{}\n", json!({"key":"5a".repeat(32)})).as_bytes())
        .await
        .unwrap();
    let ready = event(&mut lines).await;
    assert_eq!(ready["state"], "ready");
    let id = ready["device"].as_str().unwrap().parse().unwrap();
    let invite = hub
        .invite(id, Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let mut config = json!({"hub":hub.id().to_string(),"addresses":hub.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>(),"invite":invite});
    input
        .write_all(format!("{config}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(event(&mut lines).await["state"], "connected");
    for (id, route, error) in [
        ("mint-1", "openai_realtime", "unavailable"),
        ("mint-2", "gemini_live", "unavailable"),
        ("mint-3", "local_mac", "invalid_argument"),
    ] {
        input
            .write_all(
                format!("{}\n", json!({"realtime_token":{"id":id,"route":route}})).as_bytes(),
            )
            .await
            .unwrap();
        assert_eq!(
            event(&mut lines).await,
            json!({"realtime_token":{"id":id,"error":error}})
        );
    }
    // Failed/unauthorized mints leave the enrolled link connected.
    input.write_all(b"{}\n").await.unwrap();
    assert_eq!(event(&mut lines).await["state"], "offline");
    config["invite"] = Value::Null;
    input
        .write_all(format!("{config}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(event(&mut lines).await["state"], "connected");
    drop(input);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    hub.shutdown().await;
}
