// With `private-ownership-foundation` only the refusal is left to test.
#![cfg_attr(feature = "private-ownership-foundation", allow(dead_code))]
use super::*;

const RAW: &str = include_str!("../../examples/trusted-extension-catalog.json");
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DUE: &str = "0000000000000000000000000000000d";
const LATER: &str = "0000000000000000000000000000000e";
// Emitted in this order, which is not their sorted order.
const OPEN: &str = "4444444444444444444444444444444c";
const ANSWERED: &str = "4444444444444444444444444444444a";
const CONSUMED: &str = "4444444444444444444444444444444b";

pub(in crate::execution) fn catalog() -> TrustedExtensionCatalog {
    TrustedExtensionCatalog::from_pinned_bytes(RAW.as_bytes(), &digest(RAW.as_bytes())).unwrap()
}

pub(in crate::execution) fn fixture() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(OWNER);
    s["manifest"]["subscriptions"] = json!(["game.observation"]);
    s["manifest"]["required_capabilities"] = json!(["game.move"]);
    s["manifest"]["exclusive_outputs"] = json!([]);
    s["inputs"]["coglet"] = json!(OWNER);
    s
}

pub(in crate::execution) fn open(path: &Path, setup: &Value) -> Result<RuntimeService> {
    RuntimeService::open_with_catalog(path, setup, 128, catalog())
}

pub(in crate::execution) fn observe(service: &mut RuntimeService, seq: u64) {
    let surface = format!(
        "surface:{}",
        digest(format!("coglet-hosted-surface-v1:{OWNER}").as_bytes())
    );
    service
        .deliver_event(
            &json!({"source":surface,"kind":"game.observation","seq":seq,"logical_time":1000 + 600 * seq,
            "payload":{"query_id":"6".repeat(32),"operation":"game.state","args":{},
                "value":{"paused":false},"revision":1,"world_generation":1,"grant_epoch":1},
            "correlation_id":format!("{seq:032x}")}),
        )
        .unwrap();
}

fn emit(id: &str) -> Value {
    json!({"op":"emit","argument":{"coglet":OWNER,"id":id,"capability":"game.move",
        "args":{"tile":7},"deadline":50_000_000,"correlation_id":id},"result":0})
}

fn timer(id: &str, at: u64) -> Value {
    json!({"op":"timer","argument":{"id":id,"at":at},"result":0})
}

/// One step that makes `calls` and appends to a log and a data file.
pub(in crate::execution) fn step(
    service: &mut RuntimeService,
    trace: &str,
    now: u64,
    calls: Value,
) -> Result<Value> {
    let fixture = fixture();
    let mut script = fixture["guest_script"].clone();
    script["calls"] = calls;
    script["writes"] = json!({"/data/last": hex::encode(now.to_string())});
    let mut context = fixture["inputs"].clone();
    context["grants"] = json!(["game.move"]);
    context["boundary"] = json!([]);
    context["logical_time"] = json!(now);
    context["trace_id"] = json!(trace.repeat(32));
    let out = service.step_hosted(&context, &mut MockEngine::new(script))?;
    let record = out.expect("queued work")["journal"].clone();
    assert_eq!(record["status"], "committed", "{}", record["failure"]);
    Ok(record)
}

fn outcome(id: &str) -> Value {
    json!({"id":id,"correlation_id":id,"status":"succeeded","result":{}})
}

/// A service with one of everything a checkpoint must carry: an open dispatch,
/// an answered one whose outcome is not consumed, a consumed one, a timer that
/// is queued, a timer that is not due, and a queued event.
pub(in crate::execution) fn busy(path: &Path) -> RuntimeService {
    let mut s = open(path, &fixture()).unwrap();
    observe(&mut s, 0);
    let calls = json!([
        emit(OPEN),
        emit(ANSWERED),
        emit(CONSUMED),
        timer(DUE, 3000),
        timer(LATER, 9000)
    ]);
    step(&mut s, "1", 2000, calls).unwrap();
    assert_eq!(s.take_dispatches(2000).unwrap().len(), 3);
    assert!(s.deliver_outcome(&outcome(CONSUMED), 2100).unwrap());
    step(&mut s, "1", 2200, json!([])).unwrap();
    assert!(s.deliver_outcome(&outcome(ANSWERED), 2300).unwrap());
    s.queue_due_timers(3000).unwrap();
    observe(&mut s, 3);
    assert_eq!(s.queued(), 3);
    s
}

/// What a guest can tell from a step record.
fn seen(record: &Value) -> Value {
    json!([
        record["events"],
        record["output_files"],
        record["actions"],
        record["logical_time"]
    ])
}

/// Answers, fires and consumes everything that is left.
pub(in crate::execution) fn finish(s: &mut RuntimeService, trace: &str) -> Vec<Value> {
    let mut out = vec![];
    while s.queued() > 0 {
        out.push(seen(&step(s, trace, 4000, json!([])).unwrap()));
    }
    assert!(s.deliver_outcome(&outcome(OPEN), 5000).unwrap());
    s.queue_due_timers(9000).unwrap();
    while s.queued() > 0 {
        out.push(seen(&step(s, trace, 9000, json!([])).unwrap()));
    }
    out
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_checkpoint_continues_as_if_the_journal_had_not_been_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = busy(&dir.path().join("old"));
    let setup = old.checkpoint(Default::default()).unwrap();
    let path = dir.path().join("new");
    let new = open(&path, &setup).unwrap();
    assert_eq!(new.records().len(), 0);
    assert_eq!(new.state.dispatches.len(), 1);

    // It survives reopening before and between steps.
    drop(new);
    let mut new = open(&path, &setup).unwrap();
    assert!(new.take_dispatches(3000).unwrap().is_empty(), "not resent");
    let first = |s: &mut RuntimeService, trace| seen(&step(s, trace, 3500, json!([])).unwrap());
    assert_eq!(first(&mut new, "2"), first(&mut old, "1"));
    drop(new);
    let mut new = open(&path, &setup).unwrap();
    let rest = finish(&mut new, "2");
    assert!(!rest.is_empty());
    assert_eq!(rest, finish(&mut old, "1"));
    drop(new);
    let new = open(&path, &setup).unwrap();

    // And can be checkpointed again.
    let again = new.checkpoint(Default::default()).unwrap();
    let mut new = open(&dir.path().join("newer"), &again).unwrap();
    observe(&mut new, 9);
    step(&mut new, "3", 9500, json!([])).unwrap();
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn undispatched_actions_keep_their_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = open(&dir.path().join("old"), &fixture()).unwrap();
    observe(&mut old, 0);
    step(&mut old, "1", 2000, json!([emit(OPEN), emit(ANSWERED)])).unwrap();
    let mut new = open(
        &dir.path().join("new"),
        &old.checkpoint(Default::default()).unwrap(),
    )
    .unwrap();
    let ids: Vec<_> = new.take_dispatches(2000).unwrap();
    assert_eq!(
        ids.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        [OPEN, ANSWERED]
    );
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn used_effect_ids_and_the_clock_do_not_restart() {
    let dir = tempfile::tempdir().unwrap();
    let old = busy(&dir.path().join("old"));
    let mut new = open(
        &dir.path().join("new"),
        &old.checkpoint(Default::default()).unwrap(),
    )
    .unwrap();
    let rollback = step(&mut new, "2", 2999, json!([])).unwrap_err();
    assert!(rollback.contains("clock rollback"), "{rollback}");
    let mut reused = emit(CONSUMED);
    reused["result"] = json!(4); // already used
    let record = step(&mut new, "2", 4000, json!([reused])).unwrap();
    assert_eq!(record["actions"], json!([]));
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_checkpoint_can_forget_what_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let forget = CheckpointChange {
        forget: true,
        ..Default::default()
    };
    let rows = |s: &RuntimeService| {
        let files = &s.state.runtime.files;
        crate::boundary::inbox_shared(files, s.state.contract_profile).unwrap()
    };
    let old = busy(&dir.path().join("old"));
    let whole = old.checkpoint(Default::default()).unwrap();
    let before = rows(&open(&dir.path().join("whole"), &whole).unwrap());
    assert_eq!(before.len(), 2);
    let setup = old.checkpoint(forget).unwrap();
    let path = dir.path().join("new");
    drop(open(&path, &setup).unwrap());
    let mut new = open(&path, &setup).unwrap();

    // The row that was read is gone; the other is first now, and so is its wake.
    let after = rows(&new);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["index"], 0);
    assert_eq!(after[0]["event"], before[1]["event"]);
    let wakes = new.state.router.events();
    let wakes: Vec<_> = wakes.filter(|e| e["kind"] == "runtime.inbox").collect();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0]["payload"]["index"], 0);
    let ids = &new.state.runtime.ledger;
    assert_eq!(ids["actions"].iter().collect::<Vec<_>>(), [OPEN]);
    assert_eq!(ids["timers"].len(), 2);

    // Nothing that was open is lost, and what is closed stays closed.
    assert!(new.deliver_outcome(&outcome(CONSUMED), 3000).is_err());
    let events: Vec<_> = finish(&mut new, "2")
        .iter()
        .flat_map(|r| r[0].as_array().unwrap().clone())
        .collect();
    assert_eq!(events.len(), 5, "{events:?}");
    assert_eq!(rows(&new).len(), 2);
    drop(new);
    let new = open(&path, &setup).unwrap();

    // With nothing open, nothing is left.
    let setup = new.checkpoint(forget).unwrap();
    assert_eq!(setup["initial_files"]["/data/inbox.jsonl"], "");
    let none = json!({"actions": [], "timers": [], "llm_requests": []});
    assert_eq!(setup["initial_effect_ids"], none);
    let mut new = open(&dir.path().join("newer"), &setup).unwrap();
    observe(&mut new, 9);
    step(&mut new, "3", 9500, json!([emit(CONSUMED)])).unwrap();
    assert_eq!(new.take_dispatches(9500).unwrap().len(), 1);
    assert!(new.deliver_outcome(&outcome(CONSUMED), 9600).unwrap());
    step(&mut new, "3", 9700, json!([])).unwrap();
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_journal_opens_only_with_its_own_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = busy(&dir.path().join("old"));
    let setup = old.checkpoint(Default::default()).unwrap();
    let path = dir.path().join("new");
    drop(open(&path, &setup).unwrap());

    let mut plain = setup.clone();
    plain.as_object_mut().unwrap().remove("checkpoint");
    let mut later = setup.clone();
    later["checkpoint"]["base"]["time"] = json!(3001);
    let mut emptied = setup.clone();
    emptied["checkpoint"]["dispatches"] = json!({});
    step(&mut old, "1", 3500, json!([])).unwrap();
    let next = old.checkpoint(Default::default()).unwrap();
    for wrong in [plain, later, emptied, next] {
        assert!(open(&path, &wrong).is_err());
    }
    drop(old);
    assert!(open(&dir.path().join("old"), &setup).is_err());
    open(&path, &setup).unwrap();
}

fn with(code: &Value) -> CheckpointChange<'_> {
    CheckpointChange {
        code: Some(code),
        ..Default::default()
    }
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_queued_event_can_be_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let old = busy(&dir.path().join("old"));
    let events: Vec<_> = old.state.router.events().cloned().collect();
    let key = |e: &Value| {
        let source = e["source"].as_str().unwrap().to_owned();
        (source, e["seq"].as_u64().unwrap())
    };
    for (i, event) in events.iter().enumerate() {
        let (source, seq) = key(event);
        let change = CheckpointChange {
            without: &[(&source, seq)],
            ..Default::default()
        };
        let setup = old.checkpoint(change).unwrap();
        let path = dir.path().join(format!("without-{i}"));
        drop(open(&path, &setup).unwrap());
        let mut new = open(&path, &setup).unwrap();
        let mut rest = events.clone();
        rest.remove(i);
        assert!(new.state.router.events().eq(&rest));
        let later = finish(&mut new, "2");
        let seen: Vec<_> = later
            .iter()
            .flat_map(|r| r[0].as_array().unwrap())
            .collect();
        assert!(rest.iter().all(|e| seen.contains(&e)));
        // Compared by payload: a timer that fires again has another number.
        assert!(
            seen.iter().all(|e| e["payload"] != event["payload"]),
            "{event}"
        );
    }
    let change = CheckpointChange {
        without: &[("surface:nobody", 0)],
        ..Default::default()
    };
    assert!(old.checkpoint(change).unwrap_err().contains("not queued"));
}

fn other_code(base: &Value) -> Value {
    let wasm = hex::decode("0061736d01000000").unwrap();
    let raw = base["initial_files"]["/code/build/provenance.cbor"]
        .as_str()
        .unwrap();
    let mut provenance: Value =
        crate::profile_codec::decode_build_record(&hex::decode(raw).unwrap()).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    json!({"manifest": base["manifest"], "initial_files": {
        "/code/bin/step.wasm": hex::encode(&wasm),
        "/code/extra": "00",
        "/code/build/provenance.cbor": hex::encode(cbor(&provenance).unwrap()),
    }})
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_checkpoint_can_change_the_code_and_change_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = busy(&dir.path().join("old"));
    let code = other_code(&fixture());
    let setup = old.checkpoint(with(&code)).unwrap();
    let mut new = open(&dir.path().join("new"), &setup).unwrap();
    let files = new.state_snapshot().files;
    assert_eq!(
        files["/code/bin/step.wasm"],
        code["initial_files"]["/code/bin/step.wasm"]
    );
    let data = |files: &BTreeMap<String, String>| {
        let mut files = files.clone();
        files.retain(|p, _| !p.starts_with("/code/"));
        files
    };
    let staged = &old.state.staged_boundary.as_ref().unwrap().runtime;
    assert_eq!(data(&files), data(staged.files.files()));

    // Back to the first code, on the state the second one left.
    step(&mut new, "2", 3500, json!([])).unwrap();
    let original = fixture();
    let first = json!({"manifest": original["manifest"],
        "initial_files": old.state.runtime.files.files().iter()
            .filter(|(p, _)| p.starts_with("/code/")).collect::<BTreeMap<_, _>>()});
    let back = new.checkpoint(with(&first)).unwrap();
    let mut back = open(&dir.path().join("back"), &back).unwrap();
    let files = back.state_snapshot().files;
    assert_eq!(files["/data/last"], hex::encode("3500"));
    let mut code = files.clone();
    code.retain(|p, _| p.starts_with("/code/"));
    assert_eq!(json!(code), first["initial_files"], "no file of the second");
    // The old service was only read.
    step(&mut old, "1", 3500, json!([])).unwrap();
    finish(&mut back, "3");
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn code_that_cannot_continue_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let old = busy(&dir.path().join("old"));
    let good = other_code(&fixture());
    let mut deaf = good.clone();
    deaf["manifest"]["subscriptions"] = json!([]);
    let mut stranger = good.clone();
    stranger["manifest"]["id"] = json!(OWNER.replace('a', "b"));
    let mut private = good.clone();
    private["initial_files"]["/data/last"] = json!("00");
    let mut unproven = good.clone();
    unproven["initial_files"]["/code/bin/step.wasm"] = json!("00");
    for (bad, why) in [
        (deaf, "does not subscribe"),
        (stranger, "identity differs"),
        (private, "private files"),
        (unproven, "provenance"),
    ] {
        let error = old.checkpoint(with(&bad)).unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    old.checkpoint(with(&good)).unwrap();
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn state_of_another_path_is_refused_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = busy(&dir.path().join("wal"));
    s.state
        .surface_epochs
        .insert(format!("surface:{}", "c".repeat(64)), 1);
    let error = s.checkpoint(Default::default()).unwrap_err();
    assert!(error.contains("surface_epochs"), "{error}");
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn a_catalog_that_cannot_finish_what_is_open_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let setup = busy(&dir.path().join("old"))
        .checkpoint(Default::default())
        .unwrap();
    for (operation, why) in [
        ("game.move", "open action"),
        ("game.observation", "queued event"),
    ] {
        let mut smaller: Value = serde_json::from_str(RAW).unwrap();
        let operations = smaller["operations"].as_object_mut().unwrap();
        operations.remove(operation).unwrap();
        let raw = serde_json::to_vec(&smaller).unwrap();
        let smaller = TrustedExtensionCatalog::from_pinned_bytes(&raw, &digest(&raw)).unwrap();
        let path = dir.path().join(operation);
        let opened = RuntimeService::open_with_catalog(&path, &setup, 128, smaller);
        let error = opened.err().unwrap();
        assert!(error.contains(why), "{error}");
    }
}

/// The step records are what tells private content apart, and this journal has
/// no classification of its own, as if it had been written without the feature.
#[cfg(feature = "private-ownership-foundation")]
#[test]
fn a_checkpoint_is_refused_while_private_ownership_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = busy(&dir.path().join("wal"));
    s.state.private_step_provenance.clear();
    let forget = CheckpointChange {
        forget: true,
        ..CheckpointChange::default()
    };
    for change in [CheckpointChange::default(), forget] {
        let error = s.checkpoint(change).unwrap_err();
        assert!(error.contains("private-ownership-foundation"), "{error}");
    }
}
