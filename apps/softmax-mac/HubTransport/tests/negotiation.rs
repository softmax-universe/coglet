//! Helper negotiation: the app offers 2.0 + 2.2, uses the SAME session that
//! enrolled, gets a token only when the router selected Router 2.2, and never
//! even sends `hub.realtime_token` to a router that selected 2.0.
use coglet_hub::{
    Kernel,
    realtime::{MintError, RealtimeMinter},
};
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
    wire::{read_frame, write_frame},
};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use serde_json::{Value, json};
use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

use softmax_hub_link::conversation::{self, Message};

// The token response is held by a semaphore, not a timing-dependent sleep.
#[tokio::test]
async fn held_token_does_not_stall_conversation_or_escape_repairing() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let hub = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec(), conversation::ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap()).unwrap()
            .bind().await.unwrap();
        let (mut helper, device) = Helper::start("5d").await;
        let held = Arc::new(tokio::sync::Semaphore::new(0));
        let (started, mut requests) = tokio::sync::mpsc::channel(4);
        let (turns, mut received) = tokio::sync::mpsc::channel(4);
        let server = hub.clone();
        let gate = held.clone();
        let serving = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            while let Some(incoming) = server.accept().await {
                let router_id = server.id();
                let (gate, started, turns) = (gate.clone(), started.clone(), turns.clone());
                tasks.spawn(async move {
                    let Ok(c) = incoming.await else { return; };
                    if c.alpn() == ALPN {
                        while let Ok((mut send, mut recv)) = c.accept_bi().await {
                            let request = read_frame(&mut recv).await.unwrap();
                            let result = if request["method"] == "hub.enroll" {
                                json!({"selection":{"version":"2.2"},"device":device.to_string(),"hub":c.local_id().to_string()})
                            } else {
                                assert_eq!(request["method"], "hub.realtime_token");
                                started.send(()).await.unwrap();
                                gate.acquire().await.unwrap().forget();
                                json!({"route":"openai_realtime","token":"ek_held_fixture","expires_at":1060,
                                    "model":"gpt-realtime","url":"wss://api.openai.com/v1/realtime?model=gpt-realtime"})
                            };
                            let reply = json!({"type":"reply","correlation_id":request["correlation_id"],"result":result});
                            // A disconnected client can have reset the held stream.
                            let _ = write_frame(&mut send, &reply).await;
                            let _ = send.finish();
                        }
                    } else {
                        let (mut send, mut recv, _) = conversation::accept_versioned_with(&c, device, &conversation::OFFER_V3).await.unwrap();
                        while let Ok(message) = conversation::read(&mut recv).await {
                            if let Message::ConversationTurn { turn_id, .. } = &message {
                                turns.send(turn_id.clone()).await.unwrap();
                                conversation::write(&mut send, &Message::SpeechReply {
                                    turn_id: turn_id.clone(), text: "live reply".into(), chunk: 0, final_chunk: true,
                                }).await.unwrap();
                            }
                        }
                    }
                });
            }
        });
        let pairing = json!({"hub":hub.id().to_string(),"addresses":addresses(&hub.addr())});
        helper.send(pairing.clone()).await;
        assert_eq!(helper.event().await["state"], "connected");
        helper.send(json!({"realtime_token":{"id":"first","route":"openai_realtime"}})).await;
        requests.recv().await.unwrap();
        helper.send(json!({"type":"conversation_turn","turn_id":"before-token","text":"hello","source":"text"})).await;
        assert_eq!(received.recv().await.unwrap(), "before-token");
        let frame = helper.event().await;
        assert_eq!(frame["type"], "speech_reply");
        assert_eq!(frame["turn_id"], "before-token");
        // Only release after both the command and router frame have passed.
        held.add_permits(1);
        assert_eq!(helper.event().await["realtime_token"]["id"], "first");

        helper.send(json!({"realtime_token":{"id":"stale","route":"openai_realtime"}})).await;
        requests.recv().await.unwrap();
        helper.send(json!({})).await;
        assert_eq!(helper.event().await["state"], "offline");
        helper.send(pairing).await;
        assert_eq!(helper.event().await["state"], "connected");
        held.add_permits(1);
        helper.send(json!({"type":"conversation_turn","turn_id":"new-link","text":"hello","source":"text"})).await;
        assert_eq!(received.recv().await.unwrap(), "new-link");
        assert_eq!(helper.event().await["turn_id"], "new-link");
        // A new token receipt is a barrier: no old receipt may precede it.
        helper.send(json!({"realtime_token":{"id":"fresh","route":"openai_realtime"}})).await;
        requests.recv().await.unwrap();
        held.add_permits(1);
        assert_eq!(helper.event().await["realtime_token"]["id"], "fresh");
        drop(helper.input);
        assert!(helper.child.wait().await.unwrap().success());
        serving.abort();
        hub.close().await;
    }).await.unwrap();
}

struct Stub;
impl RealtimeMinter for Stub {
    fn has_route(&self, route: &str) -> bool {
        route == "openai_realtime"
    }
    fn mint(&self, route: &str, now: u64) -> Result<Value, MintError> {
        Ok(
            json!({"route":route,"token":"ek_stub_negotiated","expires_at":now + 60,
            "model":"gpt-realtime","url":"wss://api.openai.com/v1/realtime?model=gpt-realtime"}),
        )
    }
}

async fn endpoint() -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap()
}
fn addresses(addr: &EndpointAddr) -> Vec<String> {
    addr.ip_addrs().map(|a| a.to_string()).collect()
}

struct Helper {
    child: tokio::process::Child,
    input: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
}
impl Helper {
    async fn start(seed: &str) -> (Self, iroh::EndpointId) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input
            .write_all(format!("{}\n", json!({"key":seed.repeat(32)})).as_bytes())
            .await
            .unwrap();
        let mut h = Self {
            child,
            input,
            lines,
        };
        let ready = h.event().await;
        assert_eq!(ready["state"], "ready");
        let id = ready["device"].as_str().unwrap().parse().unwrap();
        (h, id)
    }
    async fn event(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(20), self.lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    async fn send(&mut self, value: Value) {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn helper_gets_token_over_negotiated_router_2_2() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let hub = endpoint().await;
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::open(dir.path(), hub.id(), Arc::new(|| Some(1_000)))
            .unwrap()
            .with_realtime(Arc::new(Stub));
        let (mut helper, device) = Helper::start("5b").await;
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.realtime_token".into(),
                    target: None,
                    expires: 100_000,
                    generation: 1,
                }],
            )
            .await
            .unwrap();
        let (server, k) = (hub.clone(), Arc::new(kernel));
        let accepting = tokio::spawn(async move {
            loop {
                let Some(incoming) = server.accept().await else {
                    return;
                };
                let (id, k) = (server.id(), k.clone());
                tokio::spawn(async move {
                    let Ok(c) = incoming.await else { return; };
                    let _ = Session::new(c, id, Role::Hub).unwrap().serve(k).await;
                });
            }
        });
        helper
            .send(json!({"hub":hub.id().to_string(),"addresses":addresses(&hub.addr()),"invite":invite}))
            .await;
        assert_eq!(helper.event().await["state"], "connected");
        for (id, route) in [("a", "openai_realtime"), ("b", "gemini_live")] {
            helper
                .send(json!({"realtime_token":{"id":id,"route":route}}))
                .await;
            let reply = helper.event().await;
            if route == "openai_realtime" {
                assert_eq!(
                    reply["realtime_token"],
                    json!({"id":id,"route":route,"token":"ek_stub_negotiated","expires_at":1060,
                        "model":"gpt-realtime","url":"wss://api.openai.com/v1/realtime?model=gpt-realtime"}),
                    "{reply}"
                );
            } else {
                // Authorized but no policy for this route: generic unavailable.
                assert_eq!(reply, json!({"realtime_token":{"id":id,"error":"unavailable"}}));
            }
        }
        drop(helper.input);
        let _ = tokio::time::timeout(Duration::from_secs(5), helper.child.wait()).await;
        accepting.abort();
        hub.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn helper_never_sends_realtime_token_to_a_router_that_selected_2_0() {
    tokio::time::timeout(Duration::from_secs(60), async {
        // An old router: accepts the offer by selecting 2.0, serves
        // enrollment only, and counts every stream it is ever handed.
        let hub = endpoint().await;
        let streams = Arc::new(AtomicUsize::new(0));
        let (server, count) = (hub.clone(), streams.clone());
        let old = tokio::spawn(async move {
            while let Some(incoming) = server.accept().await {
                let (id, count) = (server.id(), count.clone());
                tokio::spawn(async move {
                    let Ok(c) = incoming.await else { return; };
                    let device = c.remote_id();
                    while let Ok((mut send, mut recv)) = c.accept_bi().await {
                        count.fetch_add(1, Ordering::SeqCst);
                        let request = read_frame(&mut recv).await.unwrap();
                        assert_eq!(request["method"], "hub.enroll");
                        assert_eq!(request["params"]["offer"]["versions"], json!(["2.0", "2.2"]));
                        let reply = json!({"type":"reply","correlation_id":request["correlation_id"],
                            "result":{"selection":{"version":"2.0"},"device":device.to_string(),"hub":id.to_string()}});
                        write_frame(&mut send, &reply).await.unwrap();
                        send.finish().unwrap();
                        let _ = recv.read(&mut [0]).await;
                    }
                });
            }
        });
        let (mut helper, _device) = Helper::start("5c").await;
        helper
            .send(json!({"hub":hub.id().to_string(),"addresses":addresses(&hub.addr())}))
            .await;
        // Enrollment itself still succeeds: an old router is not an error.
        assert_eq!(helper.event().await["state"], "connected");
        helper
            .send(json!({"realtime_token":{"id":"x","route":"openai_realtime"}}))
            .await;
        assert_eq!(
            helper.event().await,
            json!({"realtime_token":{"id":"x","error":"unavailable"}})
        );
        assert_eq!(
            streams.load(Ordering::SeqCst),
            1,
            "only the enrollment stream; the method was never transmitted"
        );
        drop(helper.input);
        let _ = tokio::time::timeout(Duration::from_secs(5), helper.child.wait()).await;
        old.abort();
        hub.close().await;
    })
    .await
    .unwrap();
}
