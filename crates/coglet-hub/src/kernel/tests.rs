use super::*;

#[tokio::test]
async fn enrollment_selects_current_router_and_refused_offer_keeps_original_invite() {
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::generate().public();
    let peer = iroh::SecretKey::generate().public();
    let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(peer, Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let context = || RequestContext {
        invocation: std::sync::Arc::new(()),
        peer,
        local: hub,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    };
    let request = |versions: Value, invite: Value, id: u64| {
        json!({
            "method":"hub.enroll","target":null,"correlation_id":format!("{id:032x}"),
            "timeout_ms":5000,"params":{"offer":{"versions":versions},"invite":invite}
        })
    };
    let refused = kernel
        .handle(context(), request(json!(["1.0"]), json!(invite), 1))
        .await;
    assert_eq!(refused["error"]["code"], "unsupported_version", "{refused}");
    let enrolled = kernel
        .handle(context(), request(json!(["2.1", "2.0"]), json!(invite), 2))
        .await;
    assert_eq!(
        enrolled["result"]["selection"]["version"], "2.1",
        "{enrolled}"
    );
    let recovered = kernel
        .handle(context(), request(json!(["2.0"]), Value::Null, 3))
        .await;
    assert_eq!(
        recovered["result"]["selection"]["version"], "2.0",
        "{recovered}"
    );
}

#[tokio::test]
async fn grant_expiring_during_delegation_check_is_denied() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::generate().public();
    let peer = iroh::SecretKey::generate().public();
    let key = iroh::SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let armed = Arc::new(AtomicBool::new(false));
    let samples = Arc::new(AtomicUsize::new(0));
    let clock = {
        let armed = armed.clone();
        let samples = samples.clone();
        Arc::new(move || {
            Some(
                if armed.load(Ordering::SeqCst) && samples.fetch_add(1, Ordering::SeqCst) > 0 {
                    100
                } else {
                    1
                },
            )
        })
    };
    let kernel = Kernel::open(dir.path(), hub, clock).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(
            peer,
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.events".into(),
                target: Some(target.clone()),
                expires: 100,
                generation: 0,
            }],
        )
        .await
        .unwrap();
    kernel
        .state
        .lock()
        .unwrap()
        .authority
        .enroll(peer, Some(&invite))
        .unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":peer.to_string(),"coglet":target,"generation":1,"expires":1000,"methods":["hub.events"]});
    let signature = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    kernel.register(Registration {coglet:target.clone(),device:peer.to_string(),grant_generation:0,delegation:json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),events:vec![],actions:vec![]}).await.unwrap();
    armed.store(true, Ordering::SeqCst);
    assert!(
        kernel
            .state
            .lock()
            .unwrap()
            .authorize(peer, &target, "hub.events")
            .is_err(),
        "grant was checked only against pre-delegation time"
    );
}
#[tokio::test]
async fn disconnect_is_not_lost_when_request_admission_is_saturated() {
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::generate().public();
    let peer = iroh::SecretKey::generate().public();
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let token = k.transport_connected(peer).await.unwrap();
    let permits = k.blocking.acquire_many(8).await.unwrap();
    k.transport_disconnected(peer, token).await.unwrap();
    drop(permits);
    assert_eq!(
        k.status().await.unwrap()["devices"][0]["state"],
        "disconnected"
    );
}

#[tokio::test]
async fn realtime_secret_guard_retains_state_and_boundary_through_callback() {
    use crate::realtime::SecretAccess;
    use std::sync::TryLockError;
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::generate().public();
    let peer = iroh::SecretKey::generate().public();
    let kernel = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(
            peer,
            Duration::from_secs(60),
            vec![Grant {
                method: coglet_proto::realtime::METHOD.into(),
                target: None,
                expires: 100,
                generation: 1,
            }],
        )
        .await
        .unwrap();
    kernel
        .state
        .lock()
        .unwrap()
        .authority
        .enroll(peer, Some(&invite))
        .unwrap();
    let guard = RealtimeSecretAccess {
        state: kernel.state.clone(),
        boundary: kernel.boundary.clone(),
        generation: 1,
        context: RequestContext {
            invocation: Default::default(),
            peer,
            local: hub,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        },
    };
    let mut calls = 0;
    assert_eq!(
        guard.with_secret(&mut |now| {
            assert_eq!(now, 1);
            assert!(
                matches!(kernel.state.try_lock(), Err(TryLockError::WouldBlock)),
                "State custody must cover the actual secret callback"
            );
            assert!(
                matches!(kernel.boundary.try_lock(), Err(TryLockError::WouldBlock)),
                "boundary custody must cover the actual secret callback"
            );
            calls += 1;
            Ok(())
        }),
        Ok(1)
    );
    assert_eq!(calls, 1);
    assert!(kernel.state.try_lock().is_ok());
    assert!(kernel.boundary.try_lock().is_ok());
}

pub(super) mod promotion_contention;
