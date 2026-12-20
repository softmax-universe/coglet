
// ------------------------------------------------- real native-engine guests

/// WAMR serializes its whole lifetime globally; serialize every guest test here.
#[cfg(feature = "native-engine")]
static NATIVE: Mutex<()> = Mutex::new(());

/// Real WAMR guest whose `handle` emits exactly `action` (host emit import).
#[cfg(feature = "native-engine")]
fn emitting_guest(action: &Value) -> Vec<u8> {
    let raw = cbor(action).unwrap();
    let esc: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
    wat::parse_str(format!(
        "(module (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
        (memory (export \"memory\") 1 2) (data (i32.const 0) \"{esc}\")
        (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
        (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32)
          i32.const 0 i32.const {} call $emit drop i32.const 0))",
        raw.len()
    ))
    .unwrap()
}

/// Native setup: 0.2 ceiling, real guest, event-driven (no timer), `required`
/// capabilities/resources in the manifest.
#[cfg(feature = "native-engine")]
fn native_setup(guest: &[u8], subs: &[&str], required: &[&str], outputs: &[&str]) -> Value {
    let mut s = setup(ContractProfile::Surface02, subs, &[]);
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(guest));
    let raw = hex::decode(
        s["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut prov: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    prov["rewritten_sha256"] = json!(digest(guest));
    s["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(cbor(&prov).unwrap()));
    let b = &mut s["manifest"]["budgets"];
    b["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    b["compute"] = json!(100_000);
    b["memory_pages"] = json!(2);
    b["wall_time_us"] = json!(500_000);
    b["host_bytes"] = json!(1_000_000);
    s["manifest"]["required_capabilities"] = json!(required);
    s["manifest"]["exclusive_outputs"] = json!(outputs);
    s["initial_timers"] = json!([]);
    s["initial_effect_ids"]["timers"] = json!([]);
    s["native_schedule"] = json!({"trace_id":s["inputs"]["trace_id"],"seed":7,"runtime_bytes":8_388_608,"stack_bytes":65_536});
    s
}
#[cfg(feature = "native-engine")]
fn open_native(wal: &std::path::Path, setup: &Value, raw: &[u8]) -> RuntimeService {
    let mut service = RuntimeService::open_with_catalog(
        wal,
        setup,
        128,
        catalog(raw, ContractProfile::Surface02),
    )
    .unwrap();
    service.supervised_now().unwrap();
    service
        .enable_native(serde_json::from_value(setup["native_schedule"].clone()).unwrap())
        .unwrap();
    service
}
#[cfg(feature = "native-engine")]
fn native_env(setup: &Value, raw: &[u8]) -> (Env, Arc<Mutex<RuntimeService>>) {
    let env = Env::new();
    let service = Arc::new(Mutex::new(open_native(&env.wal(), setup, raw)));
    (env, service)
}
#[cfg(feature = "native-engine")]
fn app_only_entry() -> Value {
    app_entry()
}

#[cfg(feature = "native-engine")]
#[test]
fn native_guest_selected_02_app_event_emits_action_persisted_and_replayed() {
    let _g = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let raw = app_catalog();
    let guest = emitting_guest(&app_action());
    let s = native_setup(
        &guest,
        &["softmax.app.view_changed"],
        &["softmax.app.navigate"],
        &["softmax.app_control"],
    );
    let (env, service) = native_env(&s, &raw);
    let mut p = session(&service, 0);
    p.ready(
        "0.2",
        json!([app_only_entry()]),
        grants(
            1,
            &["softmax.app.view_changed", "softmax.app.navigate"],
            &["softmax.app_control"],
        ),
    );
    assert!(p.pump().is_empty(), "no guest run without an event");
    assert_eq!(p.send("event", view_event(1, None)), 0);
    let sent = p.pump();
    let acts: Vec<_> = sent
        .iter()
        .map(|r| dec(r))
        .filter(|m| m["type"] == "act")
        .collect();
    assert_eq!(acts.len(), 1, "guest emitted exactly one action");
    assert_eq!(
        acts[0]["body"]["action"]["capability"],
        "softmax.app.navigate"
    );
    assert_eq!(acts[0]["body"]["action"]["id"], APP);
    assert!(
        !frozen_valid(&sent[sent.len() - 1]),
        "app act is 0.2-only bytes"
    );
    assert_eq!(
        p.send(
            "accept",
            json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true})
        ),
        0
    );
    drop(p);
    drop(service);
    // Persisted WAL: real WAMR step committed with measured compute and the app action.
    let wal = env.wal();
    let reopened = open_native(&wal, &s, &raw);
    assert_eq!(reopened.contract_profile(), ContractProfile::Surface02);
    assert_eq!(reopened.records().len(), 1);
    let rec = &reopened.records()[0];
    assert_eq!(rec["status"], "committed");
    assert_eq!(rec["engine"]["build"], coglet_engine_wamr::BUILD);
    assert!(rec["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(rec["events"][0]["kind"], "softmax.app.view_changed");
    assert_eq!(rec["actions"].as_array().unwrap().len(), 1);
    assert_eq!(rec["actions"][0]["capability"], "softmax.app.navigate");
    let st = env.state();
    assert!(st["dispatches"][APP]["envelope_hex"].is_string());
    assert_eq!(st["dispatches"][APP]["accept"]["accepted"], true);
    // Re-execute the actual guest without any live surface/provider path.
    let mut replay = coglet_runtime::Runtime::from_fixture(&s).unwrap();
    let mut engine = coglet_runtime::NativeEngine::new(
        guest.clone(),
        &s["manifest"]["budgets"],
        8_388_608,
        65_536,
    )
    .unwrap();
    assert_eq!(
        replay
            .replay(std::slice::from_ref(rec), &mut engine)
            .unwrap(),
        vec![rec["output_hash"].as_str().unwrap()]
    );
    let rec_bytes = cbor(rec).unwrap();
    assert!(
        coglet_types::decode(ContractProfile::Surface02.rule("step-record"), &rec_bytes).is_ok()
    );
    assert!(coglet_types::decode("step-record", &rec_bytes).is_err());
}

#[cfg(feature = "native-engine")]
#[test]
fn native_downgraded_02_app_required_manifest_stays_unadmitted_but_builtin_guest_runs() {
    let _g = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let raw = app_catalog();
    // App-required manifest, local 0.2 ceiling; old app event queued at 0.2 while the
    // navigate grant is withheld (guest cannot yet be admitted).
    let guest = emitting_guest(&app_action());
    let s = native_setup(
        &guest,
        &["softmax.app.view_changed", "speech.start"],
        &["softmax.app.navigate"],
        &["softmax.app_control"],
    );
    let (env, service) = native_env(&s, &raw);
    let mut p = session(&service, 0);
    p.ready(
        "0.2",
        json!([app_only_entry()]),
        grants(1, &["softmax.app.view_changed"], &[]),
    );
    assert_eq!(p.send("event", view_event(1, None)), 0);
    assert!(p.pump().is_empty());
    assert_eq!(env.state()["private_events"].as_object().unwrap().len(), 1);
    assert!(service.lock().unwrap().records().is_empty());
    drop(p);
    // Downgraded 0.1 links: the manifest needs app names, so it never runs, before
    // or after fresh Face/speech grants; the queued 0.2 event is purged, not run.
    for (i, now) in [(2u64, 1_000_000u64), (3, 2_000_000)] {
        let mut q = session(&service, now);
        q.ready(
            "0.1",
            json!([face_entry(), speech_entry()]),
            grants(i, FACE_SPEECH, FACE_SPEECH_RES),
        );
        assert!(q.pump().iter().all(|r| frozen_valid(r)));
        assert_eq!(q.send("event", speech_event(i)), 0);
        assert!(q.pump().is_empty(), "no guest/action at 0.1 (epoch {i})");
        // Fresh app grants are refused outright at 0.1.
        assert_eq!(q.send("grants", all_app_grants(epoch())), -2);
    }
    assert!(
        service.lock().unwrap().records().is_empty(),
        "guest never admitted"
    );
    assert!(env.state()["dispatches"].get(APP).is_none());
    assert!(
        env.state()["private_events"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    drop(service);

    // Unchanged built-in control: Face guest on speech.start still runs when the
    // same 0.2-ceiling service is downgraded to 0.1.
    let guest = emitting_guest(&face_action());
    let s = native_setup(
        &guest,
        &["speech.start"],
        &["expression.set_expression"],
        &["display.face"],
    );
    let (env, service) = native_env(&s, &raw);
    let mut q = session(&service, 0);
    q.ready(
        "0.1",
        json!([face_entry(), speech_entry()]),
        grants(1, FACE_SPEECH, FACE_SPEECH_RES),
    );
    assert_eq!(q.send("event", speech_event(1)), 0);
    let sent = q.pump();
    assert_eq!(sent.len(), 1);
    assert!(frozen_valid(&sent[0]));
    assert_eq!(dec(&sent[0])["body"]["action"]["id"], FACE);
    drop(q);
    drop(service);
    let st = env.state();
    assert_eq!(st["contract_profile"], "surface-0.2");
    assert!(st["dispatches"][FACE]["envelope_hex"].is_string());
}
