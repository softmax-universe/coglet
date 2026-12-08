//! Production broker configuration joined to actual Kernel authorization.
use super::*;

#[tokio::test]
async fn broker_host_backend_preserves_kernel_grants_and_secret_redaction() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let marker = tmp.path().join("broker-called");
    let script = tmp.path().join("broker");
    // Deliberately non-production canary; no broker or vendor credential access.
    std::fs::write(&script, format!(
        "#!/usr/bin/python3\nimport sys\nassert sys.argv[1:4]==['exec','--scope','openai.inference']\nwith open({:?},'a') as f: f.write('called\\n')\nsys.stdout.write('broker-fixture-key')\n",
        marker.to_str().unwrap()
    )).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let s: RealtimeSettings = serde_json::from_value(json!({
        "broker":{"executable":script,"python_executable":"/usr/bin/python3","timeout_secs":1,
            "secrets":{"openai-key":"openai_realtime"}},
        "routes":[{"route":"openai_realtime","endpoint":p.endpoint,"model":"gpt-realtime",
            "secret_name":"openai-key","ttl_secs":60}]
    }))
    .unwrap();
    let m = Arc::new(s.build().unwrap());
    assert!(!marker.exists(), "startup must not vend");
    let denied = fixture(Some(m.clone()), vec![health_grant()]).await;
    assert_eq!(
        code(&denied.handle(request("openai_realtime", 1)).await),
        "permission_denied"
    );
    assert!(!marker.exists(), "ungranted request must not launch broker");
    assert!(p.seen.lock().unwrap().is_empty());
    let allowed = fixture(Some(m), vec![grant(1, 1000)]).await;
    let reply = allowed.handle(request("openai_realtime", 2)).await;
    assert_eq!(reply["type"], "reply", "{reply}");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "called\n");
    assert_eq!(p.seen.lock().unwrap().len(), 1);
    assert!(!reply.to_string().contains("broker-fixture-key"));
    assert!(!allowed.durable().contains("broker-fixture-key"));
    assert!(!allowed.durable().contains("ek_ephemeral_canary_91"));
}
