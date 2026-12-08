use crate::{Result, Snapshot, validate};
use serde_json::Value;
use std::collections::BTreeSet;

/// Parse exact canonical JSONL, then validate the embedded event as well as its
/// container. Canonical reserialization also rejects duplicate JSON object keys.
pub fn inbox_with_profile(files: &Snapshot, profile: crate::ContractProfile) -> Result<Vec<Value>> {
    let raw = hex::decode(
        files
            .files()
            .get("/data/inbox.jsonl")
            .map(String::as_str)
            .unwrap_or(""),
    )
    .map_err(|e| e.to_string())?;
    if !raw.is_empty() && raw.last() != Some(&b'\n') {
        return Err("inbox missing LF".into());
    }
    let mut result = Vec::new();
    let mut ids = BTreeSet::new();
    for terminated in raw.split_inclusive(|b| *b == b'\n') {
        let line = &terminated[..terminated.len() - 1];
        let message: Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        profile.validate("inbox-message", &message)?;
        if serde_json::to_vec(&message).map_err(|e| e.to_string())? != line {
            return Err("noncanonical inbox JSONL".into());
        }
        if message["index"].as_u64() != Some(result.len() as u64)
            || message["sender"] != message["event"]["source"]
        {
            return Err("inbox index/sender mismatch".into());
        }
        if !ids.insert(message["id"].as_str().unwrap().to_owned()) {
            return Err("duplicate inbox ID".into());
        }
        match message["event"]["kind"].as_str().unwrap() {
            crate::guest_read::REPLY => {
                crate::guest_read::validate_reply(&message["event"]["payload"])?
            }
            "llm.reply" => validate("llm-reply", &message["event"]["payload"])?,
            "runtime.action_rejected" => {
                validate("action-rejection", &message["event"]["payload"])?
            }
            "action.outcome" => {
                validate("action-outcome", &message["event"]["payload"])?;
                if message["event"]["correlation_id"]
                    != message["event"]["payload"]["correlation_id"]
                {
                    return Err("outcome correlation mismatch".into());
                }
            }
            _ => (),
        }
        result.push(message);
    }
    Ok(result)
}

/// Validate replay bytes, not native clock evidence or execution authority.
fn work_clock_projection(encoded: &str) -> Result<()> {
    if encoded.len() > 4096 * 2 {
        return Err("work clock projection exceeds 4096 bytes".into());
    }
    let raw = crate::filesystem::decode_hex(encoded)?;
    let value: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if serde_json::to_vec(&value).map_err(|e| e.to_string())? != raw {
        return Err("noncanonical work clock JSON".into());
    }
    let mapping: coglet_types::work_clock::ClockMapping =
        serde_json::from_value(value).map_err(|e| e.to_string())?;
    if !mapping.valid() {
        return Err("invalid work clock projection".into());
    }
    Ok(())
}

/// Input is an already authenticated applied mutation, not an authorization API.
/// The hub link must authenticate the operation before passing it to this seam.
pub(crate) fn apply_with_profile(
    files: &Snapshot,
    change: &Value,
    coglet: &Value,
    profile: crate::ContractProfile,
) -> Result<Snapshot> {
    validate("boundary-change", change)?;
    if &change["target"] != coglet {
        return Err("boundary target mismatch".into());
    }
    let path = change["path"].as_str().unwrap();
    let before = files
        .files()
        .get(path)
        .map(|s| Value::String(s.clone()))
        .unwrap_or(Value::Null);
    if before != change["before"] {
        return Err("boundary before bytes mismatch".into());
    }
    let method = change["method"].as_str().unwrap();
    match method {
        "runtime.work_clock" if path == coglet_types::work_clock::CLOCK_PATH => {
            if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime work clock actor/ticket mismatch".into());
            }
            work_clock_projection(
                change["after"]
                    .as_str()
                    .ok_or("work clock cannot be removed")?,
            )?;
        }
        "runtime.heard" if path == crate::heard::PATH => {
            if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime heard actor/ticket mismatch".into());
            }
            crate::heard::transition(
                before.as_str(),
                change["after"]
                    .as_str()
                    .ok_or("heard history cannot be removed")?,
            )?;
        }
        "hub.inbox" | "runtime.receipt" | crate::guest_read::REPLY
            if path == "/data/inbox.jsonl" =>
        {
            if method == "hub.inbox" {
                if !change["actor"].as_str().unwrap().starts_with("hub:") {
                    return Err("inbox requires authenticated hub actor".into());
                }
            } else if &change["actor"] != coglet || !change["ticket"].is_null() {
                return Err("runtime receipt actor/ticket mismatch".into());
            }
            let old = before.as_str().unwrap_or("");
            let new = change["after"].as_str().ok_or("inbox cannot be removed")?;
            if !new.starts_with(old) || new.len() <= old.len() {
                return Err("inbox is append-only".into());
            }
        }
        "manage.write" | "debug.write"
            if (method == "manage.write"
                || crate::hash_upgrade::historical()
                || crate::hash_upgrade::recovering_manage())
                && path.starts_with("/data/")
                && !crate::filesystem::reserved_collision(path) =>
        {
            if !change["actor"].as_str().unwrap().starts_with("hub:") {
                return Err("manage.write requires authenticated hub actor".into());
            }
        }
        _ => return Err("unsupported or forbidden boundary mutation".into()),
    }
    let mut next = files.files().clone();
    if let Some(after) = change["after"].as_str() {
        next.insert(path.into(), after.into());
    } else {
        next.remove(path);
    }
    let next = Snapshot::new(next)?;
    if matches!(
        method,
        "hub.inbox" | "runtime.receipt" | crate::guest_read::REPLY
    ) {
        let old_count = inbox_with_profile(files, profile)?.len();
        let messages = inbox_with_profile(&next, profile)?;
        if messages.len() != old_count + 1 {
            return Err("one inbox append required per boundary".into());
        }
        let kind = messages.last().unwrap()["event"]["kind"].as_str();
        if (kind == Some(crate::guest_read::REPLY)) != (method == crate::guest_read::REPLY) {
            return Err("guest read reply requires its dedicated runtime boundary".into());
        }
        let terminal = matches!(
            messages.last().unwrap()["event"]["kind"].as_str(),
            Some("action.outcome" | "runtime.action_rejected")
        );
        if terminal != (method == "runtime.receipt") {
            return Err("terminal messages require runtime.receipt exclusively".into());
        }
    }
    Ok(next)
}

#[cfg(test)]
mod work_clock_tests {
    use super::*;
    use coglet_types::work_clock::{CLOCK_PATH, ClockMapping};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[cfg(feature = "native-engine")]
    #[test]
    fn work_clock_real_wamr_wasi_is_read_only_and_alias_safe() {
        use crate::{Engine, NativeEngine, StepHost};
        let path = "runtime/work-clock.json";
        let alias = "runtime/work-clock.json/child";
        let mut body = String::new();
        // Every attempted mutable open must return NOTCAPABLE, including when absent.
        for (ptr, len) in [(0, path.len()), (64, alias.len()), (128, "runtime".len())] {
            for (oflags, rights, fdflags) in [(0, 64, 0), (1, 64, 0), (8, 64, 0), (0, 64, 1)] {
                body.push_str(&format!("i32.const 4 i32.const 0 i32.const {ptr} i32.const {len} i32.const {oflags} i64.const {rights} i64.const 0 i32.const {fdflags} i32.const 256 call $open i32.const 76 i32.ne if unreachable end\n"));
            }
            body.push_str(&format!("i32.const 4 i32.const {ptr} i32.const {len} call $unlink i32.const 76 i32.ne if unreachable end\n"));
            body.push_str(&format!("i32.const 4 i32.const 192 i32.const 5 i32.const 4 i32.const {ptr} i32.const {len} call $rename i32.const 76 i32.ne if unreachable end\n"));
            body.push_str(&format!("i32.const 4 i32.const {ptr} i32.const {len} i32.const 4 i32.const 192 i32.const 5 call $rename i32.const 76 i32.ne if unreachable end\n"));
        }
        // Positive mutable data control: the reserved path must not disable the mount.
        body.push_str("i32.const 4 i32.const 0 i32.const 192 i32.const 5 i32.const 1 i64.const 64 i64.const 0 i32.const 0 i32.const 256 call $open if unreachable end\n");
        for present in [false, true] {
            let read = if present {
                // Read-only open succeeds; writes, positional writes and truncation on
                // that descriptor remain denied. Actual read sees the projection bytes.
                format!(
                    r#"
 i32.const 4 i32.const 0 i32.const 0 i32.const {} i32.const 0 i64.const 2 i64.const 0 i32.const 0 i32.const 256 call $open if unreachable end
 i32.const 272 i32.const 320 i32.store i32.const 276 i32.const 1 i32.store
 i32.const 256 i32.load i32.const 272 i32.const 1 i32.const 288 call $read if unreachable end
 i32.const 320 i32.load8_u i32.const 123 i32.ne if unreachable end
 i32.const 256 i32.load i32.const 272 i32.const 1 i32.const 288 call $write i32.const 76 i32.ne if unreachable end
 i32.const 256 i32.load i32.const 272 i32.const 1 i64.const 0 i32.const 288 call $pwrite i32.const 76 i32.ne if unreachable end
 i32.const 256 i32.load i64.const 0 call $size i32.const 76 i32.ne if unreachable end
"#,
                    path.len()
                )
            } else {
                String::new()
            };
            let code=wat::parse_str(format!(r#"(module
(import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "path_unlink_file" (func $unlink (param i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "path_rename" (func $rename (param i32 i32 i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_pwrite" (func $pwrite (param i32 i32 i32 i64 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_filestat_set_size" (func $size (param i32 i64) (result i32)))
(memory (export "memory") 1 2)
(data (i32.const 0) "{path}") (data (i32.const 64) "{alias}")
(data (i32.const 128) "runtime") (data (i32.const 192) "state")
(func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
(func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body} {read} i32.const 0))"#)).unwrap();
            let mut files = BTreeMap::from([("/code/bin/step.wasm".into(), hex::encode(&code))]);
            if present {
                files.insert(
                    CLOCK_PATH.into(),
                    change()["after"].as_str().unwrap().into(),
                );
            }
            let before = files.get(CLOCK_PATH).cloned();
            let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":100_000_000,
                "memory_pages":2,"host_bytes":1_000_000,"wall_time_us":5_000_000,"max_events":16});
            let inputs = json!({"budgets":budgets,"events":[{"source":mapping()["executor"],"kind":"runtime.timer","seq":1,"logical_time":1,"payload":{},"correlation_id":null}],
                "step":0,"logical_time":1,"seed":7,"coglet":mapping()["executor"],"grants":[]});
            let mut host = StepHost::new(
                Snapshot::new(files).unwrap(),
                Default::default(),
                &inputs,
                Default::default(),
            );
            let mut engine = NativeEngine::new(code, &budgets, 8_388_608, 65_536).unwrap();
            engine.admit(&inputs, &host).unwrap();
            let report = engine.execute(&inputs, &mut host).unwrap();
            assert!(
                report.failure.is_none(),
                "present={present}: {:?}",
                report.failure
            );
            assert_eq!(host.files.files().get(CLOCK_PATH), before.as_ref());
            assert!(host.files.files().contains_key("/data/state"));
        }
    }

    fn fixture() -> Value {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone()
    }
    #[test]
    fn work_clock_trace_round_trip_preserves_runtime_method_without_live_evidence() {
        use crate::{MockEngine, Runtime};
        let send = fixture();
        let mut c = change();
        c["actor"] = send["manifest"]["id"].clone();
        c["target"] = send["manifest"]["id"].clone();
        for trailing in [false, true] {
            let mut runtime = Runtime::from_fixture(&send).unwrap();
            let original = runtime.export_trace(&send["inputs"]["trace_id"]).unwrap();
            let mut inputs = send["inputs"].clone();
            inputs["boundary"] = json!([c]);
            let record = if trailing {
                runtime
                    .seal_boundary(&inputs["trace_id"], 20, &[c.clone()])
                    .unwrap()
            } else {
                runtime
                    .step(&inputs, &mut MockEngine::new(send["guest_script"].clone()))
                    .unwrap()["journal"]
                    .clone()
            };
            assert_eq!(record["boundary"][0]["method"], "runtime.work_clock");
            let trace = runtime.export_trace(&inputs["trace_id"]).unwrap();
            for pin in ["code_hash", "manifest_hash", "manifest"] {
                assert_eq!(trace[pin], original[pin]);
            }
            let imported = Runtime::import_trace(&trace).unwrap();
            assert_eq!(imported.export_trace(&inputs["trace_id"]).unwrap(), trace);
            let mut replay = Runtime::from_fixture(&send).unwrap();
            let hashes = replay
                .replay(
                    runtime.records(),
                    &mut MockEngine::new(send["guest_script"].clone()),
                )
                .unwrap();
            assert_eq!(hashes, vec![record["output_hash"].as_str().unwrap()]);
            let mut bad = trace.clone();
            let record = if trailing {
                &mut bad["trailing_boundary"]
            } else {
                &mut bad["records"][0]
            };
            record["boundary"][0]["method"] = json!("manage.write");
            record["boundary"][0]["actor"] = json!(format!("hub:{}", "a".repeat(64)));
            assert!(Runtime::import_trace(&bad).is_err());
        }
    }

    fn mapping() -> Value {
        json!({"origin_router":format!("hub:{}", "a".repeat(64)),
            "executor_router":format!("hub:{}", "b".repeat(64)),
            "origin":format!("coglet:{}", "1".repeat(64)),
            "owner":format!("coglet:{}", "1".repeat(64)),
            "executor":format!("coglet:{}", "2".repeat(64)),
            "origin_anchor":"c".repeat(64),"executor_anchor":"d".repeat(64),
            "peer_epoch":"e".repeat(32),"work_epoch":1,
            "origin_sample":100,"executor_before":200,"executor_after":210,
            "valid_until":30_000_200})
    }
    fn change() -> Value {
        let m = mapping();
        json!({"actor":m["executor"],"target":m["executor"],"ticket":null,
            "audit_id":"f".repeat(32),"method":"runtime.work_clock","path":CLOCK_PATH,
            "before":null,"after":hex::encode(serde_json::to_vec(&m).unwrap())})
    }
    fn apply(files: &Snapshot, c: &Value) -> Result<Snapshot> {
        apply_with_profile(files, c, &mapping()["executor"], Default::default())
    }
    #[test]
    fn work_clock_boundary_exact_projection_and_before_chain() {
        assert_eq!(CLOCK_PATH, coglet_fs::WORK_CLOCK);
        let empty = Snapshot::new(BTreeMap::new()).unwrap();
        let c = change();
        let projected = apply(&empty, &c).unwrap();
        assert_eq!(projected.files()[CLOCK_PATH], c["after"]);
        assert_ne!(projected.tree_hash().unwrap(), empty.tree_hash().unwrap());
        assert!(apply(&projected, &c).is_err());
        let mut replacement = c.clone();
        replacement["before"] = c["after"].clone();
        let mut m = mapping();
        m["work_epoch"] = json!(2);
        replacement["after"] = json!(hex::encode(serde_json::to_vec(&m).unwrap()));
        assert!(apply(&projected, &replacement).is_ok());
        let typed: ClockMapping = serde_json::from_value(mapping()).unwrap();
        assert!(typed.valid());
        assert_eq!(typed.deadline(150, 210).unwrap().local_deadline, 250);
    }
    #[test]
    fn work_clock_boundary_rejects_forgery_aliases_and_manage_deletion() {
        let empty = Snapshot::new(BTreeMap::new()).unwrap();
        let c = change();
        for (field, value) in [
            ("actor", json!(format!("hub:{}", "a".repeat(64)))),
            ("target", mapping()["origin"].clone()),
            ("ticket", json!("a".repeat(32))),
            ("path", json!("/code/fast-loop/work-clock.json")),
            ("path", json!("/data/runtime/work-clock.json/child")),
            ("path", json!("/data/runtime")),
            ("after", Value::Null),
        ] {
            let mut bad = c.clone();
            bad[field] = value;
            assert!(apply(&empty, &bad).is_err(), "{field}: {bad}");
        }
        let projected = apply(&empty, &c).unwrap();
        for path in [
            CLOCK_PATH,
            "/data/runtime",
            "/data/runtime/work-clock.json/child",
        ] {
            for after in [Value::Null, json!("00")] {
                let mut bad = c.clone();
                bad["method"] = json!("manage.write");
                bad["actor"] = json!(format!("hub:{}", "a".repeat(64)));
                bad["path"] = json!(path);
                bad["after"] = after;
                bad["before"] = projected
                    .files()
                    .get(path)
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                assert!(apply(&projected, &bad).is_err());
            }
        }
        assert_eq!(empty.files().len(), 0);
    }
    #[test]
    fn work_clock_boundary_closed_bounded_canonical_json() {
        let empty = Snapshot::new(BTreeMap::new()).unwrap();
        let mut values = Vec::new();
        let mut unknown = mapping();
        unknown["extra"] = json!(true);
        values.push(unknown);
        for (field, v) in [
            ("valid_until", json!(30_000_201)),
            ("executor_after", json!(199)),
            ("work_epoch", json!(0)),
            ("origin_anchor", json!("A".repeat(64))),
            ("origin_sample", json!(0)),
            ("executor_router", mapping()["origin_router"].clone()),
        ] {
            let mut m = mapping();
            m[field] = v;
            values.push(m);
        }
        for value in values {
            let mut c = change();
            c["after"] = json!(hex::encode(serde_json::to_vec(&value).unwrap()));
            assert!(apply(&empty, &c).is_err());
        }
        let canonical = serde_json::to_string(&mapping()).unwrap();
        let duplicate = canonical.replacen("{", "{\"work_epoch\":1,", 1);
        for raw in [
            format!("{canonical}\n"),
            duplicate,
            " ".repeat(4097),
            "null".into(),
            "[]".into(),
        ] {
            let mut c = change();
            c["after"] = json!(hex::encode(raw));
            assert!(apply(&empty, &c).is_err());
        }
    }
}
