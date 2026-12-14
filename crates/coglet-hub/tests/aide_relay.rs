use coglet_hub::aide_relay::{
    contract::{Contract, SCHEMA},
    transport::Relay,
    *,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

fn grants() -> Grants {
    Grants {
        target: "worker".into(),
        source: format!("surface:{}", "a".repeat(64)),
        frontend_id: "11111111-1111-4111-8111-111111111111".into(),
        session_id: "chat-1".into(),
        scope: json!({"scope":"workspace","coworld":null,"league":null}),
        inbound: ["chat.send", "state.get", "frontend.closed"]
            .map(String::from)
            .into(),
        outbound: [
            "chat.send",
            "state.get",
            "chat.message",
            "state.changed",
            "clarification.request",
            "surface.act",
        ]
        .map(String::from)
        .into(),
    }
}
fn trace() -> Vec<ReplayStep> {
    serde_json::from_str(include_str!("fixtures/aide-relay.json")).unwrap()
}

#[test]
fn schema_pin_rejects_mutated_schema() {
    Contract::pinned().unwrap();
    let mut changed = SCHEMA.as_bytes().to_vec();
    changed.push(b' '); // Still valid JSON; checksum, not parse failure, rejects drift.
    assert!(Contract::from_pinned(&changed).is_err());
}

#[test]
fn frozen_trace_replay_network_disabled() {
    // Synchronous pure boundary: no runtime, transport, resolver or network needed.
    let a = replay(&mut Boundary::new(grants(), 0).unwrap(), &trace()).unwrap();
    let b = replay(&mut Boundary::new(grants(), 0).unwrap(), &trace()).unwrap();
    assert_eq!(
        serde_json::to_vec(&a).unwrap(),
        serde_json::to_vec(&b).unwrap()
    );
    assert_eq!(
        a.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(matches!(a.events[0].payload, Inbound::Chat(_)));
    assert!(matches!(a.events[1].payload, Inbound::ReadWork(_)));
    assert!(matches!(a.events[2].payload, Inbound::FrontendClosed(_)));
    assert_eq!(
        a.frames
            .iter()
            .map(|f| f["message"]["method"].as_str().unwrap_or("result"))
            .collect::<Vec<_>>(),
        vec![
            "result",
            "chat.message",
            "result",
            "state.changed",
            "clarification.request",
            "surface.act"
        ]
    );
}

#[test]
fn malformed_or_ungranted_frames_do_not_advance_sequence() {
    let steps = trace();
    let mut b = Boundary::new(grants(), 41).unwrap();
    let ReplayStep::Binding(binding) = &steps[0] else {
        panic!()
    };
    let ReplayStep::Inbound { frame: chat, .. } = &steps[1] else {
        panic!()
    };
    assert!(b.receive(chat, 100).is_err());
    b.bind(binding).unwrap();
    assert!(b.bind(binding).is_err());
    for field in ["frontend_id", "session_id", "method", "schema"] {
        let mut bad = chat.clone();
        match field {
            "frontend_id" => bad["frontend_id"] = json!("22222222-2222-4222-8222-222222222222"),
            "session_id" => bad["message"]["params"]["session_id"] = json!("other"),
            "method" => bad["message"]["method"] = json!("ungranted"),
            _ => bad["message"]["params"]["messages"] = json!([]),
        }
        assert!(b.receive(&bad, 100).is_err());
    }
    assert_eq!(b.receive(chat, 100).unwrap().seq, 42);
    let mut g = grants();
    g.outbound.clear();
    let mut denied = Boundary::new(g, 0).unwrap();
    denied.bind(binding).unwrap();
    let ReplayStep::Outbound(action) = &steps[3] else {
        panic!()
    };
    assert!(denied.send(action).is_err());
    let Action::SendMessage { record } = action else {
        panic!()
    };
    let mut bad = record.clone();
    bad["sequence"] = json!(0);
    assert!(b.send(&Action::SendMessage { record: bad }).is_err());
}

#[test]
fn router_envelopes_and_correlated_replies_are_validated() {
    let steps = trace();
    let result = replay(&mut Boundary::new(grants(), 0).unwrap(), &steps).unwrap();
    for event in result.events {
        event.validate().unwrap();
    }
    let mut b = Boundary::new(grants(), 0).unwrap();
    let ReplayStep::Binding(binding) = &steps[0] else {
        panic!()
    };
    let ReplayStep::Inbound {
        frame,
        logical_time,
    } = &steps[1]
    else {
        panic!()
    };
    b.bind(binding).unwrap();
    b.receive(frame, *logical_time).unwrap();
    let id = frame["message"]["id"].as_str().unwrap().to_owned();
    assert!(
        b.send(&Action::Respond {
            id: id.clone(),
            result: json!({"accepted":true,"session_id":"wrong","request_id":id})
        })
        .is_err()
    );
    b.send(&Action::Reject {
        id: id.clone(),
        error: json!({"code":-32603,"message":"test failure"}),
    })
    .unwrap();
    assert!(
        b.send(&Action::Reject {
            id,
            error: json!({"code":-32603,"message":"duplicate"})
        })
        .is_err()
    );
}

#[tokio::test]
#[allow(clippy::result_large_err)] // tungstenite handshake callback Result<Response, Response>
async fn mock_relay_chat_and_work_record_round_trip() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let expected = replay(&mut Boundary::new(grants(), 0).unwrap(), &trace()).unwrap();
    let frames = expected.frames.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(stream, |req: &Request, mut resp: Response| {
            assert_eq!(req.uri().path(), "/v2/workspaces/mock/aide/1.0.0/backend");
            assert_eq!(req.headers()["Authorization"], "Bearer mock-secret");
            assert_eq!(req.headers()["Sec-WebSocket-Protocol"], "aide.1.0.0");
            resp.headers_mut()
                .insert("Sec-WebSocket-Protocol", "aide.1.0.0".parse().unwrap());
            Ok(resp)
        })
        .await
        .unwrap();
        let mut index = 0;
        for step in trace() {
            match step {
                ReplayStep::Binding(v) | ReplayStep::Inbound { frame: v, .. } => {
                    ws.send(Message::Text(v.to_string().into())).await.unwrap()
                }
                ReplayStep::Outbound(_) => {
                    let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                        panic!()
                    };
                    let got: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(got, frames[index]);
                    index += 1;
                }
            }
        }
        assert_eq!(index, 6);
    });
    let mut relay = Relay::connect(&format!("ws://{addr}"), "mock", "mock-secret", grants(), 0)
        .await
        .unwrap();
    let mut events = vec![];
    for step in trace().into_iter().skip(1) {
        match step {
            ReplayStep::Inbound { logical_time, .. } => {
                events.push(relay.receive(logical_time).await.unwrap())
            }
            ReplayStep::Outbound(a) => relay.send(&a).await.unwrap(),
            _ => panic!(),
        }
    }
    assert_eq!(events, expected.events);
    server.await.unwrap();
}
