//! Hermetic unit coverage for the opt-in console metadata export
//! (`kernel::console` + the ring in `turn::admit_turn_events`). Test-only: it
//! pins current behavior and needs neither Playwright nor `CONSOLE_PYTHON`.
use super::{super::*, Settings};

const ACTOR: &str = "surface:1111111111111111111111111111111111111111111111111111111111111111";
const PRIVATE: &str = "private-payload-marker-7f3a";

pub(super) fn coglet() -> (iroh::SecretKey, String) {
    let key = iroh::SecretKey::generate();
    let id = format!("coglet:{}", key.public());
    (key, id)
}
pub(super) fn settings(targets: Vec<String>) -> Settings {
    Settings {
        actor: ACTOR.into(),
        targets,
    }
}

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub(super) hub: iroh::EndpointId,
    pub(super) peer: iroh::EndpointId,
    pub(super) kernel: Kernel,
}
impl Fixture {
    pub(super) async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = iroh::SecretKey::generate().public();
        let peer = iroh::SecretKey::generate().public();
        let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        Self {
            _dir: dir,
            hub,
            peer,
            kernel,
        }
    }
    /// Enroll the fixture's peer and register `key`'s coglet, allowed to emit
    /// `speech.end` from `ACTOR`. Call at most once per fixture: a second call
    /// would re-enroll the same peer with a fresh invite.
    pub(super) async fn register(&self, key: &iroh::SecretKey, target: &str) {
        self.kernel
            .open_window(Duration::from_secs(60))
            .await
            .unwrap();
        let invite = self
            .kernel
            .invite(
                self.peer,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.events".into(),
                    target: Some(target.to_owned()),
                    expires: 1000,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        self.kernel
            .state
            .lock()
            .unwrap()
            .authority
            .enroll(self.peer, Some(&invite))
            .unwrap();
        let statement = json!({"purpose":"delegation","hub":self.hub.to_string(),"device":self.peer.to_string(),"coglet":target,"generation":1,"expires":1000,"methods":["hub.events"]});
        let sig = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
        self.kernel
            .register(Registration {
                coglet: target.to_owned(),
                device: self.peer.to_string(),
                grant_generation: 0,
                delegation: json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),
                events: vec![EventGrant {
                    source: ACTOR.into(),
                    kind: "speech.end".into(),
                }],
                actions: vec![],
            })
            .await
            .unwrap();
    }
    /// Submit `count` speech.end events (seq `first..first+count`) at `offset`.
    async fn send(&self, target: &str, offset: u64, first: u64, count: u64) -> Value {
        let events: Vec<Value> = (first..first + count)
            .map(|seq| json!({"source":ACTOR,"kind":"speech.end","seq":seq,"logical_time":seq,"correlation_id":format!("{seq:032x}"),
                "payload":{"utterance":"ef".repeat(16),"revision":1,"text":PRIVATE,"position_ms":0}}))
            .collect();
        let request = json!({"method":"hub.events","target":target,"correlation_id":"cd".repeat(16),"timeout_ms":5000,
            "params":{"offset":offset,"events":events}});
        let context = RequestContext {
            invocation: Default::default(),
            peer: self.peer,
            local: self.hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        self.kernel.handle(context, request).await
    }
    async fn export(&self, targets: Vec<String>) -> crate::Result<Value> {
        self.kernel.console_metadata(settings(targets)).await
    }
}

#[test]
fn settings_validation_bounds() {
    let ids: Vec<String> = (0..17).map(|_| coglet().1).collect();
    assert!(settings(ids[..1].to_vec()).validate().is_ok());
    assert!(settings(ids[..16].to_vec()).validate().is_ok());
    assert!(settings(vec![]).validate().is_err());
    assert!(settings(ids.clone()).validate().is_err());
    assert!(
        settings(vec![ids[0].clone(), ids[0].clone()])
            .validate()
            .is_err()
    );
    let bare = ids[0].trim_start_matches("coglet:").to_owned();
    assert!(settings(vec![bare]).validate().is_err());
    assert!(
        settings(vec![format!("surface:{}", "11".repeat(32))])
            .validate()
            .is_err()
    );
    assert!(
        settings(vec!["coglet:not-a-key".into()])
            .validate()
            .is_err()
    );
    for actor in ["", "nonsense", "surface:zz"] {
        let bad = Settings {
            actor: actor.into(),
            targets: ids[..1].to_vec(),
        };
        assert!(bad.validate().is_err(), "actor {actor:?}");
    }
}

#[test]
fn settings_serde_denies_unknown_fields() {
    let id = coglet().1;
    let ok = json!({"actor":ACTOR,"targets":[id]});
    assert!(serde_json::from_value::<Settings>(ok.clone()).is_ok());
    let mut extra = ok.clone();
    extra["extra"] = json!(true);
    assert!(serde_json::from_value::<Settings>(extra).is_err());
    assert!(serde_json::from_value::<Settings>(json!({"actor":ACTOR})).is_err());
}

#[tokio::test]
async fn invalid_settings_are_refused_by_enable_and_export() {
    let f = Fixture::new().await;
    assert!(f.kernel.enable_console(settings(vec![])).await.is_err());
    assert!(f.export(vec![]).await.is_err());
}

#[tokio::test]
async fn enable_console_resets_events_and_cursors() {
    let f = Fixture::new().await;
    let (key, target) = coglet();
    f.register(&key, &target).await;
    f.kernel
        .enable_console(settings(vec![target.clone()]))
        .await
        .unwrap();
    assert_eq!(f.send(&target, 0, 1, 2).await["type"], "reply");
    {
        let s = f.kernel.state.lock().unwrap();
        assert_eq!(s.console_events.len(), 2);
        assert_eq!(s.console_cursors.get(&target), Some(&2));
    }
    f.kernel
        .enable_console(settings(vec![target.clone()]))
        .await
        .unwrap();
    let s = f.kernel.state.lock().unwrap();
    assert!(s.console_events.is_empty());
    assert!(s.console_cursors.is_empty());
    assert!(s.console_targets.contains(&target));
}

#[tokio::test]
async fn export_is_payload_free_selected_only_and_retry_idempotent() {
    let f = Fixture::new().await;
    let (key, target) = coglet();
    f.register(&key, &target).await;
    // Not selected yet: admission succeeds but nothing is observed.
    assert_eq!(f.send(&target, 0, 1, 1).await["type"], "reply");
    assert!(f.kernel.state.lock().unwrap().console_events.is_empty());
    // Selecting a different target still records nothing for this one.
    let other = coglet().1;
    f.kernel
        .enable_console(settings(vec![other]))
        .await
        .unwrap();
    assert_eq!(f.send(&target, 1, 2, 1).await["type"], "reply");
    assert!(f.kernel.state.lock().unwrap().console_events.is_empty());
    // Select it: new admissions are observed with decimal-string seq.
    f.kernel
        .enable_console(settings(vec![target.clone()]))
        .await
        .unwrap();
    let batch = f.send(&target, 2, 3, 2).await;
    assert_eq!(batch["type"], "reply", "{batch}");
    // Replaying the identical batch at the same offset adds no observation.
    assert_eq!(f.send(&target, 2, 3, 2).await["type"], "reply");
    let export = f.export(vec![target.clone()]).await.unwrap();
    let events = export["targets"][0]["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    // Newest first.
    assert_eq!(events[0]["seq"], "4");
    assert_eq!(events[1]["seq"], "3");
    assert!(events.iter().all(|e| e["seq"].is_string()
        && e["target"] == json!(target)
        && e["kind"] == "speech.end"
        && e.get("payload").is_none()));
    assert_eq!(export["targets"][0]["coglet"], json!(target));
    assert!(!export.to_string().contains(PRIVATE));
}

#[tokio::test]
async fn ring_keeps_newest_128_and_snapshot_shows_newest_64() {
    let f = Fixture::new().await;
    let (key, target) = coglet();
    f.register(&key, &target).await;
    f.kernel
        .enable_console(settings(vec![target.clone()]))
        .await
        .unwrap();
    // 3 batches of 64 = 192 admitted events; the ring retains the newest 128.
    for batch in 0..3u64 {
        let reply = f.send(&target, batch * 64, batch * 64 + 1, 64).await;
        assert_eq!(reply["type"], "reply", "{reply}");
    }
    {
        let s = f.kernel.state.lock().unwrap();
        assert_eq!(s.console_events.len(), 128);
        assert_eq!(s.console_events.front().unwrap()["seq"], "65");
        assert_eq!(s.console_events.back().unwrap()["seq"], "192");
    }
    let export = f.export(vec![target.clone()]).await.unwrap();
    let events = export["targets"][0]["events"].as_array().unwrap();
    assert_eq!(events.len(), 64);
    assert_eq!(events[0]["seq"], "192");
    assert_eq!(events[63]["seq"], "129");
    assert!(!export.to_string().contains(PRIVATE));
}

#[tokio::test]
async fn export_for_unregistered_target_is_an_error_not_a_partial_export() {
    let f = Fixture::new().await;
    let (key, target) = coglet();
    f.register(&key, &target).await;
    let unregistered = coglet().1;
    assert!(f.export(vec![target.clone()]).await.is_ok());
    assert!(f.export(vec![unregistered.clone()]).await.is_err());
    // One unknown target poisons the whole export; nothing partial is returned.
    assert!(f.export(vec![target, unregistered]).await.is_err());
}
