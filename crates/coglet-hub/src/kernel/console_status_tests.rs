//! Hermetic coverage for the per-target `connected` / `status` projection and
//! the `presence` / `usage` / `process` fallbacks of `console_metadata`.
//! Test-only: pins current behavior with a deterministic injected clock (no
//! sleeps, no Playwright, no `CONSOLE_PYTHON`).
use super::{super::*, Settings};
use coglet_runtime::trace::latency::Measurements;
use std::sync::atomic::{AtomicU64, Ordering};

const ACTOR: &str = "surface:1111111111111111111111111111111111111111111111111111111111111111";

fn coglet() -> (iroh::SecretKey, String) {
    let key = iroh::SecretKey::generate();
    let id = format!("coglet:{}", key.public());
    (key, id)
}
fn settings(targets: Vec<String>) -> Settings {
    Settings {
        actor: ACTOR.into(),
        targets,
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    hub: iroh::EndpointId,
    peer: iroh::EndpointId,
    now_ms: Arc<AtomicU64>,
    kernel: Kernel,
}
impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = iroh::SecretKey::generate().public();
        let peer = iroh::SecretKey::generate().public();
        let now_ms = Arc::new(AtomicU64::new(0));
        let clock = now_ms.clone();
        let kernel = Kernel::open_with_elapsed(
            dir.path(),
            hub,
            Arc::new(|| Some(1)),
            Arc::new(move || Duration::from_millis(clock.load(Ordering::SeqCst))),
        )
        .unwrap();
        Self {
            _dir: dir,
            hub,
            peer,
            now_ms,
            kernel,
        }
    }
    fn at(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }
    /// Enroll the peer with a `hub.health` grant (via the real invite path) and
    /// register each coglet on it. Call once per rig.
    async fn enroll(&self, coglets: &[(&iroh::SecretKey, &str)]) {
        self.kernel
            .open_window(Duration::from_secs(60))
            .await
            .unwrap();
        let mut grants = vec![Grant {
            method: "hub.health".into(),
            target: None,
            expires: 1000,
            generation: 7,
        }];
        grants.extend(coglets.iter().map(|(_, target)| Grant {
            method: "hub.events".into(),
            target: Some((*target).to_owned()),
            expires: 1000,
            generation: 0,
        }));
        let invite = self
            .kernel
            .invite(self.peer, Duration::from_secs(60), grants)
            .await
            .unwrap();
        self.kernel
            .state
            .lock()
            .unwrap()
            .authority
            .enroll(self.peer, Some(&invite))
            .unwrap();
        for (key, target) in coglets {
            let statement = json!({"purpose":"delegation","hub":self.hub.to_string(),"device":self.peer.to_string(),"coglet":target,"generation":1,"expires":1000,"methods":["hub.events"]});
            let sig =
                key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
            self.kernel
                .register(Registration {
                    coglet: (*target).to_owned(),
                    device: self.peer.to_string(),
                    grant_generation: 0,
                    delegation: json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),
                    events: vec![],
                    actions: vec![],
                })
                .await
                .unwrap();
        }
    }
    /// Send `hub.health` from the peer listing `items` (`{coglet,status}`).
    async fn health(&self, items: Vec<Value>) -> Value {
        let request = json!({"method":"hub.health","target":null,"timeout_ms":1000,"correlation_id":"22".repeat(16),
            "params":{"device":self.peer.to_string(),"uptime_ms":999999,"queue_depth":0,"available_bytes":1234,"coglets":items}});
        let context = RequestContext {
            invocation: Default::default(),
            peer: self.peer,
            local: self.hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        self.kernel.handle(context, request).await
    }
    async fn target0(&self, target: &str) -> Value {
        let export = self
            .kernel
            .console_metadata(settings(vec![target.to_owned()]))
            .await
            .unwrap();
        export["targets"][0].clone()
    }
}
/// Schema-valid hub-status (`hub.health` is validated as `hub-request`):
/// `live_tree` is a 64-hex tree hash (or null) and `error` is required.
const TREE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
fn running(target: &str, step: u64, generation: u64, pending: u64) -> Value {
    json!({"coglet":target,"status":{"state":"running","step":step,"live_tree":TREE,"generation":generation,"pending":pending,"error":null}})
}

#[tokio::test]
async fn connected_follows_live_sessions_and_status_needs_health() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    // Registered but no transport yet: not connected, no status.
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], false, "{t}");
    assert!(t["status"].is_null());
    // A live transport alone flips `connected`; status waits for hub.health.
    let token = r.kernel.transport_connected(r.peer).await.unwrap();
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], true, "{t}");
    assert!(t["status"].is_null());
    r.kernel
        .transport_disconnected(r.peer, token)
        .await
        .unwrap();
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], false, "{t}");
    assert!(t["status"].is_null());
}

#[tokio::test]
async fn health_projects_status_with_decimal_string_step_and_generation() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    r.kernel.transport_connected(r.peer).await.unwrap();
    assert_eq!(
        r.health(vec![running(&target, 7, 9, 2)]).await["type"],
        "reply"
    );
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], true);
    assert_eq!(
        t["status"],
        json!({"state":"running","step":"7","live_tree":TREE,"generation":"9","pending":2}),
        "{t}"
    );
    assert!(t["status"]["step"].is_string() && t["status"]["generation"].is_string());
    // `pending` and `live_tree` pass through unchanged; `error` is not exported.
    assert!(t["status"]["pending"].is_u64() && t["status"]["live_tree"] == TREE);
    assert!(t["status"].get("error").is_none());
}

#[tokio::test]
async fn status_is_null_when_target_missing_from_the_health_batch() {
    let r = Rig::new();
    let (ka, a) = coglet();
    let (kb, b) = coglet();
    r.enroll(&[(&ka, &a), (&kb, &b)]).await;
    r.kernel.transport_connected(r.peer).await.unwrap();
    // The batch lists only `b`; `a` is registered on the same device.
    assert_eq!(r.health(vec![running(&b, 1, 2, 0)]).await["type"], "reply");
    let ta = r.target0(&a).await;
    assert_eq!(ta["connected"], true);
    assert!(ta["status"].is_null(), "{ta}");
    let tb = r.target0(&b).await;
    assert_eq!(tb["status"]["step"], "1");
    assert_eq!(tb["status"]["generation"], "2");
    // An empty batch carries no status for any target.
    assert_eq!(r.health(vec![]).await["type"], "reply");
    assert!(r.target0(&b).await["status"].is_null());
}

#[tokio::test]
async fn freshness_window_is_30s_inclusive_and_independent_of_connected() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    r.kernel.transport_connected(r.peer).await.unwrap();
    r.at(5_000);
    assert_eq!(
        r.health(vec![running(&target, 3, 4, 0)]).await["type"],
        "reply"
    );
    // accepted + 30_000ms is still fresh (inclusive boundary).
    r.at(35_000);
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], true);
    assert_eq!(t["status"]["state"], "running", "{t}");
    // accepted + 30_001ms is stale: status drops, connected does not.
    r.at(35_001);
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], true, "{t}");
    assert!(t["status"].is_null(), "{t}");
    // A fresh health report revives the projection.
    assert_eq!(
        r.health(vec![running(&target, 3, 4, 0)]).await["type"],
        "reply"
    );
    assert_eq!(r.target0(&target).await["status"]["state"], "running");
}

#[tokio::test]
async fn disconnect_hides_a_fresh_status_and_reconnect_needs_new_health() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    let token = r.kernel.transport_connected(r.peer).await.unwrap();
    assert_eq!(
        r.health(vec![running(&target, 1, 1, 0)]).await["type"],
        "reply"
    );
    assert!(!r.target0(&target).await["status"].is_null());
    r.kernel
        .transport_disconnected(r.peer, token)
        .await
        .unwrap();
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], false);
    assert!(t["status"].is_null(), "{t}");
    // The first session resets `accepted`, so the old report is not revived.
    r.kernel.transport_connected(r.peer).await.unwrap();
    let t = r.target0(&target).await;
    assert_eq!(t["connected"], true);
    assert!(t["status"].is_null(), "{t}");
}

#[tokio::test]
async fn latest_health_report_replaces_the_previous_status() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    r.kernel.transport_connected(r.peer).await.unwrap();
    assert_eq!(
        r.health(vec![running(&target, 7, 9, 2)]).await["type"],
        "reply"
    );
    let second = json!({"coglet":target,"status":{"state":"paused","step":8,"live_tree":TREE,"generation":10,"pending":0,"error":null}});
    assert_eq!(r.health(vec![second]).await["type"], "reply");
    assert_eq!(
        r.target0(&target).await["status"],
        json!({"state":"paused","step":"8","live_tree":TREE,"generation":"10","pending":0})
    );
}

#[tokio::test]
async fn presence_is_null_without_grant_and_process_has_measurement_keys() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    let export = r
        .kernel
        .console_metadata(settings(vec![target]))
        .await
        .unwrap();
    // No presence.get grant for the actor: unknown (null), never `{}`.
    assert!(export["presence"].is_null(), "{export}");
    assert_eq!(export["hub"], json!(r.hub.to_string()));
    let process = export["process"].as_object().unwrap();
    assert!(process.contains_key("cpu_pct") && process.contains_key("rss_bytes"));
}

#[tokio::test]
async fn usage_tokens_per_min_is_null_until_a_provider_reports_prompt_tokens() {
    let r = Rig::new();
    let (key, target) = coglet();
    r.enroll(&[(&key, &target)]).await;
    let id = "ab".repeat(16);
    // Admitted turn without provider tokens: still never observed.
    r.kernel
        .admit_turn(
            &target,
            &id,
            std::time::Instant::now() - Duration::from_millis(5),
        )
        .unwrap();
    assert!(r.target0(&target).await["usage"]["tokens_per_min"].is_null());
    let reported = r
        .kernel
        .turn_stages(
            &target,
            &id,
            Measurements {
                prompt_tokens: Some(1234),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(reported);
    let t = r.target0(&target).await;
    assert_eq!(t["usage"]["tokens_per_min"], 1234, "{t}");
    // A turn that was never admitted records nothing (no token charge).
    let other = coglet().1;
    let unadmitted = r
        .kernel
        .turn_stages(
            &other,
            &id,
            Measurements {
                prompt_tokens: Some(99),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!unadmitted);
    // Re-reporting the same turn keeps the first sample (charged at most once).
    r.kernel
        .turn_stages(
            &target,
            &id,
            Measurements {
                prompt_tokens: Some(5000),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r.target0(&target).await["usage"]["tokens_per_min"], 1234);
}
