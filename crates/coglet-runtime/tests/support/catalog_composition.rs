//! Production daemon proof: disjoint same-namespace artifacts, both read
//! bindings, exact composite WAL recovery and fail-closed changed provisioning.
use super::*;

fn unit(family: &str) -> Vec<u8> {
    let uri = format!("https://product.invalid/{family}#empty");
    let entry = format!("product.{family}");
    let operation = format!("product.{family}_read");
    serde_json::to_vec(&json!({"version":1,"namespace":"product",
        "rules":{"empty":{"op":"record","fields":[]}},
        "schemas":{uri.clone():"empty"}, "entries":{entry.clone():[]},
        "operations":{operation:{"entry":entry,"direction":"read",
            "input":uri.clone(),"output":uri,"resources":[],"single_owner":true}}}))
    .unwrap()
}

#[test]
fn same_namespace_daemon_reads_and_recovery_fence() {
    let first = unit("camera");
    let second = unit("airplay");
    let mut host = Host::new("shared-namespace", false, &first, &[C]);
    let second_path = host.dir.join("second.json");
    std::fs::write(&second_path, &second).unwrap();
    let first_args = host.pin_args(&digest(&first));
    let second_args = vec![
        "--trusted-extension-catalog".into(),
        second_path.to_str().unwrap().to_owned(),
        digest(&second),
    ];
    host.setup["supervisor_reads"] = json!([
        {"surface":S,"coglet":C,"operation":"product.camera_read","args":{},"correlation_id":"4".repeat(32),"timeout_us":60_000_000},
        {"surface":S,"coglet":C,"operation":"product.airplay_read","args":{},"correlation_id":"5".repeat(32),"timeout_us":60_000_000}
    ]);
    std::fs::write(
        host.dir.join("setup.json"),
        serde_json::to_vec(&host.setup).unwrap(),
    )
    .unwrap();
    let mut command = host.command();
    command.args(&first_args).args(&second_args);
    host.child = Some(command.stdout(Stdio::null()).spawn().unwrap());
    let mut link = host.connect();
    link.hello();
    let mut combined: Value = serde_json::from_slice(&first).unwrap();
    let other: Value = serde_json::from_slice(&second).unwrap();
    for field in ["entries", "operations"] {
        combined[field]
            .as_object_mut()
            .unwrap()
            .extend(other[field].as_object().unwrap().clone());
    }
    link.send("capabilities", capabilities(&combined));
    link.send(
        "grants",
        json!({"epoch":1,"entries":[{"coglet":C,
        "operations":["product.camera_read","product.airplay_read"],"resources":[],
        "expires":100_000_000}],"correlation_id":"3".repeat(32)}),
    );
    let mut requests = Vec::new();
    for _ in 0..2 {
        let request = link.recv("read")["body"].clone();
        link.send(
            "read_reply",
            json!({"correlation_id":request["correlation_id"],
            "ok":true,"value":{},"snapshot":1}),
        );
        requests.push(request);
    }
    assert_ne!(requests[0]["capability"], requests[1]["capability"]);
    link.barrier();
    host.stop();
    drop(link);
    let before = host.state();
    assert_eq!(
        before["supervisor_reads"]["4".repeat(32)]["response"]["ok"],
        true
    );
    assert_eq!(
        before["supervisor_reads"]["5".repeat(32)]["response"]["ok"],
        true
    );
    assert!(before["private_events"].as_object().unwrap().is_empty());
    // Order is irrelevant to the exact WAL identity. No reads are resampled.
    let mut command = host.command();
    command.args(&second_args).args(&first_args);
    host.child = Some(command.stdout(Stdio::null()).spawn().unwrap());
    let mut link = host.connect();
    link.hello();
    link.barrier();
    host.stop();
    drop(link);
    let after = host.state();
    assert_eq!(before["catalog_pin"], after["catalog_pin"]);
    assert_eq!(before["supervisor_reads"], after["supervisor_reads"]);
    host.startup_fails(&first_args); // Removing a unit cannot reinterpret this WAL.
    let repeated = [first_args.clone(), first_args.clone()].concat();
    host.startup_fails(&repeated);
    let changed = [second.as_slice(), b"\n"].concat();
    std::fs::write(&second_path, &changed).unwrap();
    let mut changed_args = second_args;
    changed_args[2] = digest(&changed);
    host.startup_fails(&[first_args, changed_args].concat());
}
