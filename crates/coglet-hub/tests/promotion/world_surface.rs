//! Existing UID-authenticated surface path + native scheduling, using only the
//! already configured Gridbot operations. No host enqueue/run_next or counters.
use super::*;
use coglet_runtime::AdapterConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) fn adapter(root: &Path, target: &str) -> AdapterConfig {
    let binding = root.join("counter-binding.json");
    let surface = format!("surface:{}", SecretKey::generate().public());
    std::fs::write(
        &binding,
        serde_json::to_vec(&json!({"surface":surface,
        "permitted_coglets":[target]}))
        .unwrap(),
    )
    .unwrap();
    AdapterConfig {
        socket: root.join("counter-adapter"),
        binding,
        uid: unsafe { libc::geteuid() },
        coglet: target.into(),
        grants: None,
    }
}

pub(super) struct Pilot {
    socket: tokio::net::UnixStream,
    surface: String,
    anchor: std::time::Instant,
}
impl Pilot {
    async fn put(&mut self, kind: &str, body: Value) {
        let bytes = coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap();
        self.socket
            .write_u32(u32::try_from(bytes.len()).unwrap())
            .await
            .unwrap();
        self.socket.write_all(&bytes).await.unwrap();
    }
    pub(super) async fn connect(handler: &DeviceHandler, target: &str) -> Self {
        let config = handler.config();
        let adapter = config.adapter.as_ref().unwrap();
        let binding: Value =
            serde_json::from_slice(&std::fs::read(&adapter.binding).unwrap()).unwrap();
        let socket = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match tokio::net::UnixStream::connect(&adapter.socket).await {
                    Ok(socket) => break socket,
                    Err(_) => tokio::time::sleep(Duration::from_millis(2)).await,
                }
            }
        })
        .await
        .expect("actual UID-bound surface listener");
        let mut pilot = Self {
            socket,
            surface: binding["surface"].as_str().unwrap().into(),
            anchor: std::time::Instant::now(),
        };
        pilot
            .put(
                "hello",
                json!({"surface":pilot.surface,"offer":{"versions":["0.1"]},
            "clock":1000,"correlation_id":"a1".repeat(16)}),
            )
            .await;
        let hello = tokio::time::timeout(Duration::from_secs(2), async {
            let length = pilot.socket.read_u32().await.unwrap();
            assert!(length <= 65536);
            let mut bytes = vec![0; usize::try_from(length).unwrap()];
            pilot.socket.read_exact(&mut bytes).await.unwrap();
            coglet_proto::wire::decode(&bytes).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(hello["type"], "hello_reply", "{hello}");
        pilot
            .put(
                "capabilities",
                json!({"revision":1,"clock":1000 + u64::try_from(pilot.anchor.elapsed().as_micros()).unwrap(),
            "entries":[{"name":"sim.gridbot","events":["sim.gridbot_state"],"reads":[],
                "actions":["sim.gridbot_move"],"exclusive":[],"schemas":{
                    "sim.gridbot_state":"https://coglet.dev/spec/messages/sandbox.schema.json#/$defs/gridbot-state",
                    "sim.gridbot_move":"https://coglet.dev/spec/messages/sandbox.schema.json#/$defs/gridbot-move"}}],
                "correlation_id":"a2".repeat(16)}),
            )
            .await;
        // Preserve the exact already configured manifest-required operations.
        // Withholding a required action refuses scheduling, not guest execution.
        let mut grants = config.grants.clone();
        assert_eq!(grants["coglet"], target);
        assert!(
            grants["operations"]
                .as_array()
                .unwrap()
                .contains(&json!("sim.gridbot_state"))
        );
        grants["expires"] = json!(100_000_000);
        pilot
            .put(
                "grants",
                json!({"epoch":1,"entries":[grants],
            "correlation_id":"a3".repeat(16)}),
            )
            .await;
        pilot
    }
    pub(super) async fn attempt(
        &mut self,
        service: &Arc<Mutex<RuntimeService>>,
        sequence: usize,
        payload: Value,
    ) -> Value {
        // Both terminal no-ops and denied-emission attempts must pass the real
        // release-pinned event schema before they reach the guest. Missing fields
        // were only legal at the old direct-host seam, never on this surface.
        let payload = json!({"x":0,"y":0,"goal_x":1,"goal_y":0,"width":2,"height":2,
            "steps":0,"done":payload["done"].as_bool().unwrap_or(false),"state_hash":"00".repeat(32)});
        let records = service.lock().unwrap().records().len();
        let now = 1000 + u64::try_from(self.anchor.elapsed().as_micros()).unwrap();
        let correlation = format!("{sequence:032x}");
        self.put(
            "event",
            json!({"source":self.surface,"seq":sequence,
            "logical_time":now,"kind":"sim.gridbot_state","payload":payload,
            "correlation_id":correlation}),
        )
        .await;
        // The normal native scheduler must commit an actual journal. This read
        // neither runs a guest nor supplies a success/abort to the supervisor.
        tokio::time::timeout(Duration::from_millis(60), async {
            loop {
                let record = {
                    let service = service.lock().unwrap();
                    let rows = service.records();
                    assert!(
                        rows.len() <= records + 1,
                        "only the authenticated one-event attempt"
                    );
                    rows.get(records).cloned()
                };
                if let Some(record) = record {
                    assert_eq!(record["events"].as_array().unwrap().len(), 1);
                    assert_eq!(
                        record["events"][0]["correlation_id"], correlation,
                        "{record}"
                    );
                    return json!({"journal":record});
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("actual surface event must execute inside original health deadline")
    }
}
