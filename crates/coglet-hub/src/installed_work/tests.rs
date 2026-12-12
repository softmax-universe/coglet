use super::*;
use crate::work_router::{WitnessPin, WorkLink};
use coglet_proto::authority::{Authority, Grant, Scope};

fn settings() -> Value {
    json!({"root":"/unused","identity_path":"/unused/key","listen":"127.0.0.1:56873",
        "target":format!("coglet:{}", "aa".repeat(32)),
        "source":format!("surface:{}", "bb".repeat(32)),"peering":{"links":[]}})
}
#[test]
fn legacy_settings_and_additive_targets_are_bounded_and_exact() {
    let mut value = settings();
    let old: Settings = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(old.targets().unwrap().len(), 1);
    let additional = json!({"target":format!("coglet:{}", "cc".repeat(32)),
        "source":format!("surface:{}", "dd".repeat(32))});
    value["additional_targets"] = json!([additional.clone()]);
    let parsed: Settings = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed.targets().unwrap().len(), 2);
    value["additional_targets"][0]["target"] = value["target"].clone();
    assert!(
        serde_json::from_value::<Settings>(value.clone())
            .unwrap()
            .targets()
            .is_err()
    );
    value["additional_targets"] = json!(vec![additional; 64]);
    assert!(
        serde_json::from_value::<Settings>(value.clone())
            .unwrap()
            .targets()
            .is_err()
    );
    value["additional_targets"] = json!([{"target":"bad", "source":"bad"}]);
    assert!(
        serde_json::from_value::<Settings>(value.clone())
            .unwrap()
            .targets()
            .is_err()
    );
    value["additional_targets"][0]["owner_override"] = json!(true);
    assert!(serde_json::from_value::<Settings>(value).is_err());
}
fn provision(
    root: &std::path::Path,
    n: u8,
    hub: iroh::EndpointId,
    peer: iroh::EndpointId,
) -> WorkLink {
    let key = iroh::SecretKey::from_bytes(&[n; 32]);
    let target = format!("coglet:{}", key.public());
    let device = iroh::SecretKey::from_bytes(&[n + 1; 32]).public();
    let path = root.join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(target.clone()),
        generation: 5,
        expires: u64::MAX,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    if n == 10 {
        authority.enroll(hub, Some(&invite)).unwrap();
    } else {
        let tx = store.db.transaction().unwrap();
        Authority::configure_grant_in(&tx, hub, &grant, Some(10)).unwrap();
        tx.commit().unwrap();
    }
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),
        "device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub, device, &target,
        &json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}), || Some(10)).unwrap();
    let witness = Witness {
        hub,
        device,
        target: target.clone(),
        scope,
        grant,
        delegation_generation: 4,
    };
    let link = WorkLink {
        role: WorkRole::Executor,
        household: "77".repeat(16),
        local_router: format!("hub:{hub}"),
        remote_router: format!("hub:{peer}"),
        origin: format!(
            "coglet:{}",
            iroh::SecretKey::from_bytes(&[n + 2; 32]).public()
        ),
        owner: format!(
            "coglet:{}",
            iroh::SecretKey::from_bytes(&[n + 3; 32]).public()
        ),
        executor: target,
        send_actor: "b2".repeat(32),
        recv_actor: "a1".repeat(32),
        send_ticket: None,
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&witness),
    };
    store.work_router_pin_link(&link).unwrap();
    link
}
#[test]
fn prepares_two_exact_target_authorities_from_same_store_and_rejects_ambiguous_peer() {
    use coglet_runtime::router_service::Composition;
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[70; 32]).public();
    let p1 = iroh::SecretKey::from_bytes(&[71; 32]).public();
    let p2 = iroh::SecretKey::from_bytes(&[72; 32]).public();
    let one = provision(dir.path(), 10, hub, p1);
    let two = provision(dir.path(), 20, hub, p2);
    let mut value = settings();
    value["root"] = json!(dir.path());
    value["target"] = json!(one.executor);
    value["additional_targets"] =
        json!([{"target":two.executor,"source":format!("surface:{}", "cc".repeat(32))}]);
    value["peering"]["links"] = json!([one.clone(), two.clone()].iter().map(|l| json!({
        "household":l.household,"local_router":l.local_router,"remote_router":l.remote_router,"attending":l.remote_router})).collect::<Vec<_>>());
    let host = Host::default();
    let providers = host.entry_authorities(&value).unwrap();
    assert_eq!(
        providers.keys().cloned().collect::<BTreeSet<_>>(),
        BTreeSet::from([one.executor.clone(), two.executor.clone()])
    );
    let prepared = host.prepared.lock().unwrap();
    let targets = &prepared.as_ref().unwrap().targets;
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].witnesses[0].0, p1);
    assert_eq!(targets[1].witnesses[0].0, p2);
    assert_eq!(targets[0].witnesses[0].1.target, one.executor);
    assert_eq!(targets[1].witnesses[0].1.target, two.executor);
    drop(prepared);
    // A second owner-bound runtime cannot silently win first-match peer routing.
    let mut colliding = two.clone();
    colliding.remote_router = one.remote_router.clone();
    Store::open(dir.path().join("kernel.db"))
        .unwrap()
        .work_router_pin_link(&colliding)
        .unwrap();
    assert!(Host::default().entry_authorities(&value).is_err());
}
