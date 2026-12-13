use coglet_types::{
    Event, ProfileMap, Value,
    cable::{
        CableRouteTable, CableValue, HubRegistration, LiteralGuard, MAX_CONFIG_BYTES, MailPattern,
        MailTarget, RouteRule, WireType, format_structured_path,
    },
};

fn make_event(kind: &str, entries: &[(&str, Value)]) -> Event {
    let mut payload = ProfileMap::new();
    for (k, v) in entries {
        payload.insert((*k).to_owned(), v.clone());
    }
    Event {
        source: format!("surface:{}", "1".repeat(64)),
        kind: kind.to_owned(),
        seq: 1,
        logical_time: 100,
        payload,
        correlation_id: "a".repeat(32),
    }
}

#[test]
fn default_supervisor_and_full_worker_handoff_route_all_events() {
    let ev = make_event("metrics.cpu", &[("load", Value::Integer(75.into()))]);

    let default_table = CableRouteTable::default_supervisor();
    let (target, bindings) = default_table.route(&ev).expect("default * matches");
    assert_eq!(*target, MailTarget::Supervisor);
    assert!(bindings.0.is_empty());

    let handed_off = CableRouteTable::handoff_all("worker_main").unwrap();
    let (target, _) = handed_off.route(&ev).expect("handoff * matches");
    assert_eq!(*target, MailTarget::Worker("worker_main".into()));
}

#[test]
fn split_routing_with_typed_segments_and_literal_guards_follows_first_match() {
    let sys_safe = MailPattern::parse_path("system.mode")
        .unwrap()
        .with_field_literal("mode", LiteralGuard::Text("safe".into()))
        .unwrap()
        .with_field_bind("reason", "reason", WireType::Text)
        .unwrap();
    let sys_any = MailPattern::parse_path("/system/*").unwrap();
    let metrics_pat = MailPattern::parse_path("/metrics/{metric: String}")
        .unwrap()
        .with_field_bind("sample", "sample", WireType::Int)
        .unwrap();
    let shard_pat =
        MailPattern::parse_path("/shard/{shard_id: u64}/item/{item_key: String}").unwrap();
    let fallback = MailPattern::catch_all();

    let table = CableRouteTable::new(vec![
        RouteRule::new(sys_safe, MailTarget::Supervisor).unwrap(),
        RouteRule::new(sys_any, MailTarget::Supervisor).unwrap(),
        RouteRule::new(metrics_pat, MailTarget::worker("metrics").unwrap()).unwrap(),
        RouteRule::new(shard_pat, MailTarget::worker("shards").unwrap()).unwrap(),
        RouteRule::new(fallback, MailTarget::worker("main").unwrap()).unwrap(),
    ])
    .unwrap();

    // 1. Exact literal guard match on `system.mode` extracts `reason`
    let e_safe = make_event(
        "system.mode",
        &[
            ("mode", Value::Text("safe".into())),
            ("reason", Value::Text("thermal".into())),
        ],
    );
    let (t1, b1) = table.route(&e_safe).unwrap();
    assert_eq!(*t1, MailTarget::Supervisor);
    assert_eq!(b1.extract::<String>("reason").unwrap(), "thermal");

    // 2. Non-safe `system.mode` misses clause 0's literal guard and falls into `/system/*`
    let e_fast = make_event("system.mode", &[("mode", Value::Text("fast".into()))]);
    let (t2, b2) = table.route(&e_fast).unwrap();
    assert_eq!(*t2, MailTarget::Supervisor);
    assert!(b2.0.is_empty());

    // 3. `metrics.latency` matches `/metrics/{metric: String}` and binds both path + payload
    let e_metric = make_event(
        "metrics.latency",
        &[("sample", Value::Integer((-12).into()))],
    );
    let (t3, b3) = table.route(&e_metric).unwrap();
    assert_eq!(*t3, MailTarget::Worker("metrics".into()));
    assert_eq!(b3.extract::<String>("metric").unwrap(), "latency");
    assert_eq!(b3.extract::<i64>("sample").unwrap(), -12);

    // 4. `metrics.latency` with wrong payload type (`sample` is text, not int) falls through to `*`
    let e_bad_metric = make_event(
        "metrics.latency",
        &[("sample", Value::Text("not_an_int".into()))],
    );
    let (t4, _) = table.route(&e_bad_metric).unwrap();
    assert_eq!(*t4, MailTarget::Worker("main".into()));

    // 5. Typed integer path segment `/shard/42/item/alpha` vs non-numeric `/shard/nan/item/alpha`
    let e_shard = make_event("/shard/42/item/alpha", &[]);
    let (t5, b5) = table.route(&e_shard).unwrap();
    assert_eq!(*t5, MailTarget::Worker("shards".into()));
    assert_eq!(b5.extract::<u64>("shard_id").unwrap(), 42);
    assert_eq!(b5.extract::<String>("item_key").unwrap(), "alpha");

    let e_bad_shard = make_event("/shard/not_uint/item/alpha", &[]);
    let (t6, _) = table.route(&e_bad_shard).unwrap();
    assert_eq!(*t6, MailTarget::Worker("main".into()));
}

#[test]
fn format_structured_path_prevents_segment_injection_and_roundtrips_json() {
    assert_eq!(
        format_structured_path("metrics.{name}", &[("name", "cpu_load".into())]).unwrap(),
        "metrics.cpu_load"
    );
    assert!(format_structured_path("metrics.{name}", &[("name", "a/b".into())]).is_err());
    assert!(format_structured_path("metrics.{name}", &[("name", "a.b".into())]).is_err());
    assert!(format_structured_path("metrics.{name}", &[("name", "".into())]).is_err());

    let table = CableRouteTable::handoff_all("worker_0").unwrap();
    let encoded = table.to_json_bytes().unwrap();
    assert_eq!(CableRouteTable::from_json_bytes(&encoded).unwrap(), table);
    assert!(CableRouteTable::from_json_bytes(&vec![b' '; MAX_CONFIG_BYTES + 1]).is_err());

    let reg = HubRegistration {
        coglet_id: format!("coglet:{}", "b".repeat(64)),
        hub_address: "cog://hub/router".into(),
        subscribes: vec!["system.*".into(), "metrics.*".into()],
        needs: vec!["metrics.rollup".into()],
        owns: vec![],
    };
    let reg_bytes = reg.to_json_bytes().unwrap();
    assert_eq!(HubRegistration::from_json_bytes(&reg_bytes).unwrap(), reg);

    // Full u64::MAX survives CableValue roundtrip
    let max_val = u64::MAX.to_profile_value().unwrap();
    assert_eq!(u64::from_profile_value(&max_val).unwrap(), u64::MAX);
}
