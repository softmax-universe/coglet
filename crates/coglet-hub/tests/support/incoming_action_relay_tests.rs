//! End-to-end router delivery admission and common terminal relay.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_kernel_dispatch_and_durable_relay_both_listeners() {
    for (seed, reference) in [(227, false), (228, true)] {
        let mut env = action_env(seed, reference).await;
        let kernel = match &env._reference_listener {
            Some(listener) => listener.kernel().clone(),
            None => env.hub.kernel().clone(),
        };

        kernel
            .register(coglet_hub::Registration {
                coglet: env.coglet.clone(),
                device: env.endpoint.id().to_string(),
                grant_generation: GRANT_GEN,
                delegation: env.delegation(),
                events: vec![],
                actions: vec![coglet_hub::ActionGrant {
                    actor: env.actor.clone(),
                    ticket: Some(env.ticket.clone()),
                    capability: "expression.set_expression".into(),
                }],
            })
            .await
            .unwrap();
        let mut adapter = Adapter::start(&env);
        let request = remote_action(&mut env, 1010);
        let action = request["params"]["action"].clone();
        let id = action["id"].as_str().unwrap().to_owned();
        kernel
            .prepare_action(
                &env.coglet,
                action.clone(),
                request["context"].clone(),
                Some(0),
            )
            .await
            .unwrap();
        let sender = kernel.clone();
        let target = env.coglet.clone();
        let original = id.clone();
        let session = env.session.clone();
        let call = tokio::spawn(async move {
            sender
                .dispatch_action_with_clock(&target, &original, session, Arc::new(|| Some(1)))
                .await
        });
        let act = tokio::task::block_in_place(|| adapter.act());
        assert_eq!(act["body"]["action"]["id"], id);
        adapter.send(
            "accept",
            json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true}),
        );
        let reply = call.await.unwrap().unwrap();
        assert_eq!(reply["result"]["accepted"], true, "{reply}");
        let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"status":"succeeded","result":{}});
        adapter.send(
            "event",
            json!({"source":adapter.surface,"kind":"action.outcome","seq":1,
            "logical_time":1000,"payload":payload,"correlation_id":action["correlation_id"]}),
        );
        assert_eq!(terminal(&mut env, &id).await["state"], "applied");
        // The original WAL survives listener retirement. This is not a new act.
        tokio::task::block_in_place(|| adapter.close());
        let wal = env.retire_handler().await;
        let store = coglet_runtime::DurableStore::open(&wal).unwrap();
        let retained = store.state().unwrap()["receiver"]["action_events"].clone();
        assert_eq!(
            store.state().unwrap()["receiver"]["action_events_ack"]
                .as_u64()
                .unwrap_or(0),
            0
        );
        drop(store);
        // Real router commit with the acknowledgement deliberately NOT applied
        // to the runtime WAL models the delivery/ACK crash cut. The restarted
        // production relay must retry the identical original offset and bytes.
        let correlation = coglet_runtime::digest(
            &coglet_runtime::cbor(&json!(["incoming-action-outcome", env.coglet, 0])).unwrap(),
        )[..32]
            .to_owned();
        let lost_ack = env.device_session.request(json!({"method":"hub.events","target":env.coglet,
            "timeout_ms":5000,"correlation_id":correlation,"params":{"offset":0,"events":retained}})).await.unwrap();
        assert_eq!(lost_ack["result"]["next_offset"], 1, "{lost_ack}");
        let admitted = kernel.audit().await.unwrap();
        env.reopen_handler(true).await;
        let handler = env.handler.as_ref().unwrap();
        assert_eq!(
            handler
                .relay_action_outcomes_once(&env.device_session)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            handler
                .relay_action_outcomes_once(&env.device_session)
                .await
                .unwrap(),
            0
        );
        let events = kernel.events(&env.coglet).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["source"], env.coglet);
        assert_eq!(events[0]["payload"], payload);
        assert_eq!(events[0]["correlation_id"], action["correlation_id"]);
        assert_eq!(
            kernel.audit().await.unwrap(),
            admitted,
            "lost-ACK retry must not readmit the terminal"
        );
        env.restart_handler().await;
        assert_eq!(
            env.handler
                .as_ref()
                .unwrap()
                .relay_action_outcomes_once(&env.device_session)
                .await
                .unwrap(),
            0
        );
        assert_eq!(kernel.events(&env.coglet).await.unwrap(), events);
    }
}
