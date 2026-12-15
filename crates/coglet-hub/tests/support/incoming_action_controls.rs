//! Wire controls for queued cancellation, stop/start and retained aliases.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_queued_authority_and_kill_revocation_before_adapter_both_listeners() {
    for (seed, reference, kill) in [
        (235, false, false),
        (236, true, false),
        (237, false, true),
        (238, true, true),
    ] {
        let mut env = action_env(seed, reference).await;
        let request = remote_action(&mut env, 1300);
        let id = request["correlation_id"].as_str().unwrap().to_owned();
        let session = env.session.clone();
        let call = tokio::spawn(async move { session.request(request).await.unwrap() });
        queued(&mut env, &id).await;
        if kill {
            std::fs::write(env.root.join("kill.json"), br#"{"latched":true}"#).unwrap();
        } else {
            Authority::open(env.root.join("authority.sqlite"))
                .unwrap()
                .end_ticket(&Scope {
                    actor: env.actor.clone(),
                    ticket: Some(env.ticket.clone()),
                })
                .unwrap();
        }
        let mut adapter = Adapter::start(&env);
        let reply = call.await.unwrap();
        assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
        for _ in 0..2 {
            assert_eq!(
                tokio::task::block_in_place(|| adapter.read())["type"],
                "health"
            );
        }
        tokio::task::block_in_place(|| adapter.close());
        let service = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        assert!(
            service
                .lock()
                .unwrap()
                .incoming_action_outcome(&id)
                .is_none()
        );
        assert!(service.lock().unwrap().records().is_empty());
    }
}

pub(super) async fn queued(env: &mut Env, id: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let receipt = env.request("hub.receipt", json!({"operation_id":id}));
            let result = env.call(receipt).await;
            if result["result"]["state"] == "queued" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_cancel_and_stop_do_not_release_old_work_both_listeners() {
    for (seed, reference) in [(229, false), (230, true)] {
        let mut env = action_env(seed, reference).await;
        for cancel in [true, false] {
            let request = remote_action(&mut env, if cancel { 1020 } else { 1030 });
            let id = request["correlation_id"].as_str().unwrap().to_owned();
            let retry = request.clone();
            let session = env.session.clone();
            let call = tokio::spawn(async move { session.request(request).await.unwrap() });
            queued(&mut env, &id).await;
            if cancel {
                let cancel = env.request("hub.cancel", json!({"operation_id":id}));
                let result = env.call(cancel).await;
                assert_eq!(result["result"]["state"], "cancelled", "{result}");
            } else {
                assert_eq!(env.simple("hub.stop").await["result"]["state"], "applied");
                assert_eq!(env.simple("hub.start").await["result"]["state"], "applied");
            }
            let result = call.await.unwrap();
            assert_eq!(result["result"]["accepted"], false, "{result}");
            assert_eq!(result["result"]["error"]["code"], "cancelled");
            env.restart_handler().await;
            assert_eq!(env.call(retry).await, result);
            assert_eq!(terminal(&mut env, &id).await["state"], "cancelled");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_expired_alias_binds_outer_intent_both_listeners() {
    for (seed, reference) in [(231, false), (232, true)] {
        let mut env = action_env(seed, reference).await;
        let mut request = remote_action(&mut env, 1040);
        request["params"]["action"]["deadline"] = json!(0);
        let result = env.call(request.clone()).await;
        assert_eq!(result["result"]["accepted"], false);
        request["correlation_id"] = json!(correlation(1050));
        let retry = env.call(request.clone()).await;
        assert_eq!(retry["result"], result["result"]);
        let mut changed = request.clone();
        changed["params"]["action"]["id"] = json!(correlation(1060));
        assert_eq!(env.call(changed.clone()).await["error"]["code"], "conflict");
        env.restart_handler().await;
        assert_eq!(env.call(request).await, retry);
        assert_eq!(env.call(changed).await["error"]["code"], "conflict");
    }
}
