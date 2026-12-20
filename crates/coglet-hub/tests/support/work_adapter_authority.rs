//! Default non-native regression for adapter-bound executor disclosure.
use super::*;

#[tokio::test]
async fn assignment_checks_exact_independently_valid_consumer_before_release() {
    let env = Env::new().await;
    let req = to_claimed(&env, "71").await;
    let id = req["request"].as_str().unwrap();
    // A second independently CURRENT executor in the SAME authority database.
    // Its own valid grant/delegation must not release the first consumer's item.
    let key = SecretKey::generate();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let target = format!("coglet:{}", key.public());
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
    let auth = &env.b.authority;
    auth.open_window(Duration::from_secs(60)).unwrap();
    let invite = auth
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    auth.enroll(hub, Some(&invite)).unwrap();
    auth.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    auth.accept_delegation(hub, device, &target, &json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}), || Some(100)).unwrap();
    let other = Witness {
        hub,
        device,
        target,
        scope,
        grant,
        delegation_generation: 4,
    };
    // Positive current-authority control independent of the WorkRouter tuple.
    auth.authorize(hub, "hub.inbox", Some(&other.target), Some(100), 5)
        .unwrap();
    assert!(matches!(
        env.b().work_router_assign_for(&other, id, true, &NOW),
        Err(Error::Denied)
    ));
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(
        env.b()
            .work_router_assign_for(&env.b.witness, id, true, &NOW)
            .unwrap(),
        req
    );
    let second = to_claimed(&env, "72").await;
    let second_id = second["request"].as_str().unwrap();
    env.b.authority.revoke_peer(env.b.witness.hub).unwrap();
    assert!(
        env.b()
            .work_router_assign_for(&env.b.witness, second_id, true, &NOW)
            .is_err()
    );
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, second_id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    env.close().await;
}
