//! Synthetic parent -> authenticated host routing -> optimizer, in native Wasm runtimes.
#[allow(dead_code)] // Shared fixture also supports worker and code-management tests.
mod host;
use host::{Code, Host, build};
use serde_json::{Value, json};
use std::{path::Path, process::Command, sync::OnceLock};
const PARENT: &str = "/user/example/cogent/main";
const CHILD: &str = "/user/example/cogent/main/cogent-opt";
const FACE: &str = "/user/example/runtimes/one/babybear";
fn guest_wasm(feature: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(
        Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--manifest-path",
                "surfaces/browser-runtime/guests/Cargo.toml",
                "--features",
                feature,
                "--lib",
                "--",
                "-C",
                "link-arg=--max-memory=16777216"
            ])
            .status()
            .unwrap()
            .success()
    );
    let wasm = std::fs::read(root.join(
        "surfaces/browser-runtime/guests/target/wasm32-wasip1/release/coglet_page_guests.wasm",
    ))
    .unwrap();
    coglet_engine::nancanon::canonicalize(&wasm).unwrap().0
}
fn face_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| guest_wasm("babybear"))
}
fn parent_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| guest_wasm("cogent"))
}
fn child_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| build("coglet-cogent-opt"))
}
fn request(n: u64) -> Value {
    json!({"number":n,"audit_report":{"measured_turns":4,"covered_sources":1,"unavailable_metrics":["turn_age","prompt_bytes","model_rounds","reply_class","heard_shape","cogent_sync"],"patches_verified":0,"patches_unverified":1,"scheduled_receipts":0}})
}
#[test]
fn authenticated_parent_summary_reaches_persisted_journal_and_replays() {
    let parent_id = format!("coglet:{}", coglet_runtime::digest(PARENT.as_bytes()));
    let parent = Code {
        wasm: parent_wasm(),
        files: json!({"manifest.json":{"id":parent_id},
        "settings.json":{"helpers":{CHILD:"Optimizer"},"audit_summary":{"owner":PARENT,"target":CHILD,"observers":[FACE]}}}),
    };
    let child = Code {
        wasm: child_wasm(),
        files: json!({"settings.json":{"parent":PARENT,"athena_helper":"/user/example/helper"}}),
    };
    let mut h = Host::new([("parent", parent), ("child", child)]);
    let p = h.create(PARENT, "parent", None);
    let c = h.create(CHILD, "child", Some(&p));
    h.start(&p);
    h.start(&c);
    h.restarts = true;
    h.check_wal = true;
    for n in 1..=2 {
        h.send(FACE, PARENT, "cogent.ask", request(n));
        h.until(|h| {
            h.outside
                .iter()
                .any(|(_, _, b)| b["number"] == n && b["audit_summary"]["status"] == "sent")
        });
        h.until(|h| {
            h.files(&c).contains_key("/data/state.json")
                && h.state(CHILD)["native"]["summary_cursor"] == n
        });
        let journal = h.state(CHILD)["recent_journal"].clone();
        let entries: Vec<_> = journal
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "audit_summary")
            .collect();
        assert_eq!(entries.len(), n as usize);
        assert!(
            entries.last().unwrap()["summary"]
                .as_str()
                .unwrap()
                .contains("Measured turns=4 sources=1")
        );
        h.replay_wal(&p);
        h.replay_wal(&c);
    }
    // Wrong authenticated sender and owner cannot advance the consumer cursor.
    let bad = json!({"owner":PARENT,"seq":99,"measured_turns":4,"covered_sources":1,"unavailable_metrics":[],"patches_verified":0,"patches_unverified":0,"scheduled_receipts":0});
    h.send(FACE, CHILD, "cogent_opt.audit_summary", bad.clone());
    let mut wrong = bad;
    wrong["owner"] = json!("/user/other/cogent");
    h.send(PARENT, CHILD, "cogent_opt.audit_summary", wrong);
    h.send(FACE, PARENT, "cogent.ask", request(3));
    h.until(|h| h.state(CHILD)["native"]["summary_cursor"] == 3);
    h.denied_sends.insert(CHILD.into());
    h.send(FACE, PARENT, "cogent.ask", request(4));
    h.until(|h| {
        h.outside
            .iter()
            .any(|(_, _, b)| b["number"] == 4 && b["audit_summary"]["status"] == "failed")
    });
    assert_eq!(h.state(CHILD)["native"]["summary_cursor"], 3);
    h.replay_wal(&p);
    h.replay_wal(&c);
    assert!(h.faults.is_empty());
    genuine_face_control_routes_without_a_conversation_and_survives_restarts();
    stored_observer_routes_without_a_conversation_and_survives_restarts();
}

fn genuine_face_control_routes_without_a_conversation_and_survives_restarts() {
    let parent = Code {
        wasm: parent_wasm(),
        files: json!({"manifest.json":{"id":format!("coglet:{}", coglet_runtime::digest(PARENT.as_bytes()))}, "settings.json":{"helpers":{CHILD:"Optimizer"},"audit_summary":{"owner":PARENT,"target":CHILD,"observers":[FACE]}}}),
    };
    let face = Code {
        wasm: face_wasm(),
        files: json!({"manifest.json":{"id":format!("coglet:{}", coglet_runtime::digest(FACE.as_bytes()))}, "settings.json":{"cogent":PARENT}}),
    };
    let child = Code {
        wasm: child_wasm(),
        files: json!({"settings.json":{"parent":PARENT,"athena_helper":"/user/example/helper"}}),
    };
    let mut h = Host::new([("parent", parent), ("face", face), ("child", child)]);
    let p = h.create(PARENT, "parent", None);
    let f = h.create(FACE, "face", None);
    let c = h.create(CHILD, "child", Some(&p));
    h.start(&p);
    h.start(&f);
    h.start(&c);
    h.restarts = true;
    h.check_wal = true;
    let control = json!({"audit_report":request(1)["audit_report"]}).to_string();
    let summary = |h: &Host, n: u64, status: &str| {
        h.outside.iter().any(|(from, kind, b)| {
            from == FACE && kind == "page.render" && b["target"] == "babybear-audit" && {
                let text: Value = serde_json::from_str(b["text"].as_str().unwrap()).unwrap();
                text["number"] == n && text["audit_summary"]["status"] == status
            }
        })
    };
    for n in 1..=2 {
        h.page_submit(&f, "babybear-audit", control.clone());
        h.until(|h| summary(h, n, "sent"));
        h.until(|h| {
            h.files(&c).contains_key("/data/state.json")
                && h.state(CHILD)["native"]["summary_cursor"] == n
        });
        h.replay_wal(&f);
        h.replay_wal(&p);
        h.replay_wal(&c);
        assert!(!h.files(&f).contains_key("/data/turn-telemetry.json"));
    }
    h.denied_sends.insert(PARENT.into());
    h.page_submit(&f, "babybear-audit", control);
    h.until(|h| {
        h.outside.iter().any(|(from, kind, b)| {
            from == FACE
                && kind == "page.render"
                && b["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("failed"))
        })
    });
    assert_eq!(h.state(CHILD)["native"]["summary_cursor"], 2);
    assert!(h.faults.is_empty());
}

const STORED: &str = "/user/example/audit-observer";
fn stored_observer_routes_without_a_conversation_and_survives_restarts() {
    let parent = Code {
        wasm: parent_wasm(),
        files: json!({"manifest.json":{"id":format!("coglet:{}", coglet_runtime::digest(PARENT.as_bytes()))}, "settings.json":{"helpers":{CHILD:"Optimizer"},"audit_summary":{"owner":PARENT,"target":CHILD,"observers":[STORED]}}}),
    };
    let face = Code {
        wasm: {
            static WASM: OnceLock<Vec<u8>> = OnceLock::new();
            WASM.get_or_init(|| guest_wasm("audit_observer"))
        },
        files: json!({"audit_only":true,"manifest.json":{"id":format!("coglet:{}", coglet_runtime::digest(STORED.as_bytes()))}, "settings.json":{"cogent":PARENT}}),
    };
    let child = Code {
        wasm: child_wasm(),
        files: json!({"settings.json":{"parent":PARENT,"athena_helper":"/user/example/helper"}}),
    };
    let mut h = Host::new([("parent", parent), ("face", face), ("child", child)]);
    let p = h.create(PARENT, "parent", None);
    let f = h.create(STORED, "face", None);
    let c = h.create(CHILD, "child", Some(&p));
    h.start(&p);
    h.start(&f);
    h.start(&c);
    h.restarts = true;
    h.check_wal = true;
    let control =
        |n| json!({"audit_report":request(1)["audit_report"],"expected_number":n}).to_string();
    for n in 1..=2 {
        h.page_submit(&f, "babybear-audit", control(n));
        h.page_submit(&f, "babybear-audit", control(n)); // two concurrent clients
        h.until(|h| {
            let files = h.files(&f);
            files.get("/data/face-audit.json").is_some_and(|s| {
                let s: Value = serde_json::from_str(s).unwrap();
                s["number"] == n && s["summary"]["status"] == "sent"
            })
        });
        // Reconnected/stale clients cannot turn the old control into a new report.
        h.page_submit(&f, "babybear-audit", control(n));
        h.until(|h| {
            h.files(&c).contains_key("/data/state.json")
                && h.state(CHILD)["native"]["summary_cursor"] == n
        });
        h.replay_wal(&f);
        h.replay_wal(&p);
        h.replay_wal(&c);
        assert!(!h.files(&f).contains_key("/data/turn-telemetry.json"));
    }
    let entries = h.state(CHILD)["recent_journal"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "audit_summary")
        .count();
    assert_eq!(entries, 2);
    assert!(
        h.outside
            .iter()
            .all(|(from, kind, _)| from != STORED || kind != "page.render")
    );
    h.denied_sends.insert(PARENT.into());
    h.page_submit(&f, "babybear-audit", control(3));
    h.until(|h| {
        h.files(&f).get("/data/face-audit.json").is_some_and(|s| {
            let s: Value = serde_json::from_str(s).unwrap();
            s["number"] == 3 && s["routing"] == "failed"
        })
    });
    assert_eq!(h.state(CHILD)["native"]["summary_cursor"], 2);
    assert!(h.faults.is_empty());
}
