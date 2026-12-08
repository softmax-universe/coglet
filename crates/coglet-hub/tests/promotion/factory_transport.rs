//! Public-boundary crash and current-policy regressions for the local adapter.
use super::*;

#[test]
fn factory_local_transport_recovers_admitted_read_and_mutation_before_segment_cut() {
    for op in ["result", "building"] {
        let mut guest = driver::TicketFactory::new();
        let ticket = "f4".repeat(16);
        TicketRun::command(
            &mut guest,
            &ticket,
            json!({"op":"submit","request":{
                "target":C,"base":"a".repeat(64),"goal":"lost admission","expires_at":1000
            }}),
        );
        let (manifest, code) = guest.deployment();
        let source = guest.owner.clone();
        let command = json!({"op":op});
        // Stop at the exact public durable admission boundary, before the cut.
        // host() drops both handles; retry reopens through the product path.
        let admitted = guest.host(|runtime, db, _, _| {
            let (trace, now, before) = runtime
                .database_application_inbox(db, &manifest, &code)
                .unwrap();
            let payload = json!({"owner":source,"ticket":ticket,"command":command});
            let identity = if op == "result" {
                serde_json::to_vec(&(&payload, before.as_ref().map_or(0, String::len))).unwrap()
            } else {
                serde_json::to_vec(&payload).unwrap()
            };
            let id = super::super::super::hash(&identity)[..32].to_owned();
            let mut inbox =
                String::from_utf8(hex::decode(before.as_ref().unwrap()).unwrap()).unwrap();
            let messages: Vec<Value> = inbox
                .lines()
                .map(|s| serde_json::from_str(s).unwrap())
                .collect();
            let seq = messages
                .iter()
                .filter(|m| m["event"]["source"] == source)
                .map(|m| m["event"]["seq"].as_u64().unwrap())
                .max()
                .unwrap()
                + 1;
            let message = json!({"index":messages.len(),"id":id,"sender":source,"event":{
                "source":source,"seq":seq,"logical_time":now,"kind":"factory.ticket",
                "correlation_id":id,"payload":payload
            }});
            inbox.push_str(&serde_json::to_string(&message).unwrap());
            inbox.push('\n');
            runtime
                .seal_boundary(
                    &trace,
                    now,
                    &[json!({
                        "actor":format!("hub:{}","a".repeat(64)),"audit_id":id,"ticket":null,
                        "method":"hub.inbox","target":manifest["id"],"path":"/data/inbox.jsonl",
                        "before":before,"after":hex::encode(&inbox)
                    })],
                )
                .unwrap();
            assert!(db.factory_ticket_event(&source, seq).is_err());
            (inbox, seq)
        });
        let result = TicketRun::command(&mut guest, &ticket, command);
        assert_eq!(
            result["state"],
            if op == "result" { "queued" } else { "building" }
        );
        guest.committed(|runtime, db| {
            let (_, _, after) = runtime
                .database_application_inbox(db, &manifest, &code)
                .unwrap();
            assert_eq!(
                after.unwrap(),
                hex::encode(&admitted.0),
                "no duplicate admission: {op}"
            );
            let (_, receipt): (String, Value) =
                serde_json::from_str(&db.factory_ticket_event(&source, admitted.1).unwrap())
                    .unwrap();
            assert_eq!(receipt, result);
        });
    }
}

#[test]
fn factory_local_transport_refuses_cached_receipt_after_source_revocation() {
    let mut guest = driver::TicketFactory::new();
    let ticket = "f5".repeat(16);
    let submit = json!({"op":"submit","request":{
        "target":C,"base":"a".repeat(64),"goal":"revoked retry","expires_at":1000
    }});
    TicketRun::command(&mut guest, &ticket, submit.clone());
    guest.revoke_source_policy();
    assert!(TicketRun::try_command(&mut guest, &ticket, submit).is_err());
}
