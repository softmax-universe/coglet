//! Real receiver capacity refuses new effect custody, not only decoded state.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_action_reserved_evidence_pressure_is_pre_effect_both_listeners() {
    for (seed, reference) in [(233, false), (234, true)] {
        let mut env = action_env(seed, reference).await;
        let mut calls = Vec::new();
        for n in 0..7 {
            let request = remote_action(&mut env, 1100 + n * 2);
            let id = request["correlation_id"].as_str().unwrap().to_owned();
            let session = env.session.clone();
            let call = tokio::spawn(async move { session.request(request).await.unwrap() });
            super::controls::queued(&mut env, &id).await;
            calls.push((id, call));
        }
        let overflow = remote_action(&mut env, 1200);
        let refused = env.call(overflow.clone()).await;
        assert_eq!(refused["error"]["code"], "resource_exhausted", "{refused}");
        let receipt = env.request(
            "hub.receipt",
            json!({"operation_id":overflow["correlation_id"]}),
        );
        assert_eq!(env.call(receipt).await["error"]["code"], "not_found");
        for (id, call) in calls {
            let cancel = env.request("hub.cancel", json!({"operation_id":id}));
            assert_eq!(env.call(cancel).await["result"]["state"], "cancelled");
            assert_eq!(call.await.unwrap()["result"]["accepted"], false);
        }
        let mut adapter = Adapter::start(&env);
        // Heartbeats demonstrate an actually running socket pump; cancelled
        // rows and the refused overflow cannot become adapter act frames.
        for _ in 0..2 {
            let frame = tokio::task::block_in_place(|| adapter.read());
            assert_eq!(frame["type"], "health", "{frame}");
        }
        tokio::task::block_in_place(|| adapter.close());
        env.restart_handler().await;
        let receipt = env.request(
            "hub.receipt",
            json!({"operation_id":overflow["correlation_id"]}),
        );
        assert_eq!(env.call(receipt).await["error"]["code"], "not_found");
    }
}
