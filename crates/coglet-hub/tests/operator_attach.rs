//! ADR-0047 `local-2` request envelope (router side of attach).
use coglet_hub::operator::Request;
use serde_json::{Value, json};

fn attach(version: &str, op: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"version":version,"operation_id":"ad".repeat(16),"op":op,
        "timeout_ms":100,"params":params}),
    )
    .unwrap()
}

#[test]
fn operator_attach_closed_envelope_and_bounds() {
    let (device, target) = ("11".repeat(32), format!("coglet:{}", "22".repeat(32)));
    let ok_read = json!({"device":device,"target":target,
        "read":{"path":"/logs/a.jsonl","offset":0,"limit":65536}});
    let ok_tail = json!({"device":device,"target":target,"tail":{"from_offset":u64::MAX}});
    let r = Request::parse(&attach("local-2", "manage.read", ok_read.clone())).unwrap();
    assert!(r.is_attach());
    assert!(
        Request::parse(&attach("local-2", "manage.tail_log", ok_tail.clone()))
            .unwrap()
            .is_attach()
    );

    let with = |base: &Value, f: &dyn Fn(&mut Value)| {
        let mut v = base.clone();
        f(&mut v);
        v
    };
    let mut bad = vec![
        // op/params pairing and closed catalog
        attach("local-2", "manage.tail_log", ok_read.clone()),
        attach("local-2", "manage.read", ok_tail.clone()),
        attach(
            "local-2",
            "status",
            json!({"device":device,"target":target}),
        ),
        attach("local-2", "manage.patch", ok_read.clone()),
        // local-1 never acquires the new operations
        attach("local-1", "manage.read", ok_read.clone()),
        attach("local-1", "manage.tail_log", ok_tail.clone()),
    ];
    for (op, p) in [
        (
            "manage.read",
            with(&ok_read, &|v| v["actor"] = json!("coglet:spoof")),
        ),
        (
            "manage.read",
            with(&ok_read, &|v| v["ticket"] = json!("ab")),
        ),
        (
            "manage.read",
            with(&ok_read, &|v| v["read"]["limit"] = json!(65537)),
        ),
        (
            "manage.read",
            with(&ok_read, &|v| v["read"]["offset"] = json!(-1)),
        ),
        (
            "manage.read",
            with(&ok_read, &|v| v["read"]["path"] = json!("/code/../x")),
        ),
        (
            "manage.read",
            with(&ok_read, &|v| v["read"]["extra"] = json!(1)),
        ),
        (
            "manage.tail_log",
            with(&ok_tail, &|v| v["tail"]["from_offset"] = json!(-1)),
        ),
        (
            "manage.tail_log",
            with(&ok_tail, &|v| v["tail"]["from_offset"] = json!(1.5)),
        ),
        (
            "manage.tail_log",
            with(&ok_tail, &|v| v["tail"]["extra"] = json!(1)),
        ),
        (
            "manage.tail_log",
            with(&ok_tail, &|v| v["device"] = json!("00")),
        ),
        (
            "manage.tail_log",
            with(&ok_tail, &|v| v["target"] = json!("echo")),
        ),
    ] {
        bad.push(attach("local-2", op, p));
    }
    let dup = String::from_utf8(attach("local-2", "manage.tail_log", ok_tail)).unwrap();
    bad.push(
        dup.replacen("\"from_offset\":", "\"from_offset\":1,\"from_offset\":", 1)
            .into_bytes(),
    );
    for b in bad {
        assert!(
            Request::parse(&b).is_err(),
            "accepted {}",
            String::from_utf8_lossy(&b)
        );
    }
}
