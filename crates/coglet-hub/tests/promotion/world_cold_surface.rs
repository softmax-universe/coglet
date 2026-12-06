//! A real UID-bound surface feeding the stock cold native daemon. No service
//! handle, host enqueue, guest run, journal injection or producer counter writes.
//! The observed act proves publication, not physical execution or result delivery.
use super::*;

pub(super) fn configure(root: &Path, config: &mut Value, target: &str) {
    let surface = format!("surface:{}", SecretKey::generate().public());
    let binding = root.join("healthy-surface-binding.json");
    write(
        &binding,
        &json!({"surface":surface,"permitted_coglets":[target]}),
    );
    config["adapter"] = json!({"socket":root.join("healthy-adapter"),
        "binding":binding,"uid":unsafe { libc::geteuid() },"coglet":target});
}

pub(super) struct Pilot {
    socket: tokio::net::UnixStream,
    surface: String,
    anchor: std::time::Instant,
    target: String,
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
    async fn receive(&mut self) -> Value {
        let length = self.socket.read_u32().await.unwrap();
        assert!(length <= 65536);
        let mut bytes = vec![0; usize::try_from(length).unwrap()];
        self.socket.read_exact(&mut bytes).await.unwrap();
        let value = coglet_proto::wire::decode(&bytes).unwrap();
        assert_ne!(value["type"], "error", "real surface refusal: {value}");
        value
    }
    fn now(&self) -> u64 {
        1000 + u64::try_from(self.anchor.elapsed().as_micros()).unwrap()
    }
    pub(super) async fn connect(config: &Value, target: &str) -> Self {
        let binding = read(Path::new(config["adapter"]["binding"].as_str().unwrap()));
        let socket = tokio::net::UnixStream::connect(config["adapter"]["socket"].as_str().unwrap())
            .await
            .unwrap();
        let mut pilot = Self {
            socket,
            surface: binding["surface"].as_str().unwrap().into(),
            anchor: std::time::Instant::now(),
            target: target.into(),
        };
        pilot
            .put(
                "hello",
                json!({"surface":pilot.surface,"offer":{"versions":["0.1"]},
            "clock":1000,"correlation_id":"a1".repeat(16)}),
            )
            .await;
        let hello = tokio::time::timeout(Duration::from_secs(2), pilot.receive())
            .await
            .unwrap();
        assert_eq!(hello["type"], "hello_reply", "{hello}");
        pilot.put("capabilities", json!({"revision":1,"clock":pilot.now(),
            "entries":[{"name":"sim.gridbot","events":["sim.gridbot_state"],"reads":[],
                "actions":["sim.gridbot_move"],"exclusive":[],"schemas":{
                    "sim.gridbot_state":"https://coglet.dev/spec/messages/sandbox.schema.json#/$defs/gridbot-state",
                    "sim.gridbot_move":"https://coglet.dev/spec/messages/sandbox.schema.json#/$defs/gridbot-move"}}],
            "correlation_id":"a2".repeat(16)})).await;
        let mut grants = config["grants"].clone();
        assert_eq!(grants["coglet"], target);
        assert!(
            grants["operations"]
                .as_array()
                .unwrap()
                .contains(&json!("sim.gridbot_move"))
        );
        grants["expires"] = json!(100_000_000);
        pilot
            .put(
                "grants",
                json!({"epoch":1,"entries":[grants],"correlation_id":"a3".repeat(16)}),
            )
            .await;
        // Roundtrip an actual surface barrier before the single probation begin.
        // It does not run the guest, enable outputs or refresh any authority.
        pilot
            .put(
                "health",
                json!({"state":"ready","clock":pilot.now(),"pending":0,
            "correlation_id":"a4".repeat(16)}),
            )
            .await;
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let frame = pilot.receive().await;
                if frame["type"] == "health" && frame["body"]["correlation_id"] == "a4".repeat(16) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        pilot
    }
    pub(super) async fn emit_once(&mut self) -> Value {
        let event = json!({"source":self.surface,"seq":1,"logical_time":self.now(),
            "kind":"sim.gridbot_state","payload":{"x":0,"y":0,"goal_x":1,"goal_y":0,
                "width":2,"height":2,"steps":0,"done":false,"state_hash":"00".repeat(32)},
            "correlation_id":"a5".repeat(16)});
        self.put("event", event.clone()).await;
        let action = tokio::time::timeout(Duration::from_millis(60), async {
            loop {
                let frame = self.receive().await;
                if frame["type"] == "act" {
                    break frame;
                }
            }
        })
        .await
        .expect("native publication within unchanged supervisor timeout");
        assert_eq!(action["body"]["action"]["coglet"], self.target);
        assert_eq!(action["body"]["action"]["capability"], "sim.gridbot_move");
        assert_eq!(
            action["body"]["action"]["args"],
            json!({"direction":"east"})
        );
        assert_eq!(
            action["body"]["action"]["correlation_id"],
            event["correlation_id"]
        );
        assert_eq!(action["body"]["grant_epoch"], 1);
        json!({"event":event,"act":action,
            "limitation":"one actual emitted action, no physical world/result delivery; private-state review remains fixture assertion"})
    }
}
