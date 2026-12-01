//! Composed production driver -> durable Receiver -> runtime retention proof.
//! The Engine is scripted, not compiled Wasm. Receiver authorization is synthetic
//! host policy; the real authenticated device transport is not exercised here.
//! Runtime has plain /code, not a code Git repo (ADR-0031). Compose its real
//! coglet-fs logs Git projection instead; scan all objects, loose and packed.
use super::*;
use coglet_llm::{
    Gateway, Route,
    aws_secrets::AwsSecretStore,
    driver::{Receiver, StepTarget},
    http::{Api, HttpConfig, HttpProvider},
};
use std::{
    collections::BTreeMap, os::unix::fs::PermissionsExt, path::Path, process::Command,
    time::Duration,
};
#[path = "retention_fixture.rs"]
mod fixture;
use fixture::{Mode, Pool};

const CONTROL: &str = "synthetic-host-key-public-coverage-control";

struct Link {
    service: RuntimeService,
    coglet: String,
    router: String,
    granted: bool,
    deliveries: usize,
}
impl Receiver for Link {
    fn authorize(&mut self, coglet: &str) -> coglet_llm::Result<()> {
        if self.granted && coglet == self.coglet {
            Ok(())
        } else {
            Err("permission_denied".into())
        }
    }
    fn deliver(&mut self, message: &Value) -> coglet_llm::Result<()> {
        self.authorize(&self.coglet.clone())?;
        self.deliveries += 1;
        let request = json!({"method":"hub.inbox","target":self.coglet,
            "correlation_id":message["id"],"timeout_ms":5000,
            "params":{"actor":self.router,"message":message}});
        self.service.receiver_admit(&request)?;
        self.service
            .receiver_apply(message["id"].as_str().unwrap(), &|| Ok(()))?;
        Ok(())
    }
    fn inbox_line(&mut self, id: &str) -> coglet_llm::Result<Option<Vec<u8>>> {
        let runtime = self.service.receiver_snapshot();
        let Some(raw) = runtime.files.files().get("/data/inbox.jsonl") else {
            return Ok(None);
        };
        let bytes = hex::decode(raw).unwrap();
        Ok(bytes
            .split_inclusive(|b| *b == b'\n')
            .find(|line| {
                let message: Value = serde_json::from_slice(line).unwrap();
                message["id"] == id
            })
            .map(<[u8]>::to_vec))
    }
}

fn occurrences(bytes: &[u8], needle: &[u8]) -> usize {
    bytes.windows(needle.len()).filter(|w| *w == needle).count()
}

/// Every actual scan has a same-shaped positive probe through the identical
/// detector. Probes are in-memory copies, never planted in live SQLite SHM.
/// Also search hex: runtime/WAL/archive encode filesystem and blob bytes as hex.
fn inspect(label: &str, bytes: &[u8], canary: &str) {
    for needle in [canary.as_bytes().to_vec(), hex::encode(canary).into_bytes()] {
        let mut probe = bytes.to_vec();
        let before = occurrences(&probe, &needle);
        probe.extend_from_slice(&needle);
        assert_eq!(
            occurrences(&probe, &needle),
            before + 1,
            "coverage probe: {label}"
        );
        assert_eq!(before, 0, "secret retained: {label}");
    }
}

fn inventory(root: &Path, canary: &str, paths: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        assert!(
            !path.is_symlink(),
            "inventory must not omit symlink targets"
        );
        if path.is_dir() {
            inventory(&path, canary, paths);
        } else {
            let label = path.to_string_lossy().into_owned();
            inspect(&label, &std::fs::read(&path).unwrap(), canary);
            paths.push(label);
        }
    }
}

fn git(repo: &Path, args: &[&str]) -> Vec<u8> {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd.arg("-C").arg(repo).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn scan_objects(repo: &Path, canary: &str) -> usize {
    let bytes = git(repo, &["cat-file", "--batch-all-objects", "--batch"]);
    inspect(
        "Git decompressed all objects (including unreachable)",
        &bytes,
        canary,
    );
    assert!(
        occurrences(&bytes, CONTROL.as_bytes()) > 0,
        "Git logs content control absent"
    );
    let listing = git(repo, &["cat-file", "--batch-all-objects", "--batch-check"]);
    let count = listing
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .count();
    assert!(count >= 3, "must scan blobs, trees and commits");
    count
}

fn scan_runtime(link: &mut Link, dir: &Path, canary: &str, phase: &str) {
    let runtime = link.service.receiver_snapshot();
    let mut classes = BTreeMap::<&str, usize>::new();
    for (path, encoded) in runtime.files.files() {
        let bytes = hex::decode(encoded).unwrap();
        inspect(path, &bytes, canary);
        let class = if path.starts_with("/data/") {
            "data"
        } else if path.starts_with("/logs/") {
            "logs"
        } else {
            "code"
        };
        *classes.entry(class).or_default() += 1;
    }
    for class in ["data", "logs", "code"] {
        assert!(classes[class] > 0);
    }
    for prefix in ["/data/", "/logs/"] {
        assert!(
            runtime
                .files
                .files()
                .iter()
                .filter(|(p, _)| p.starts_with(prefix))
                .any(|(_, b)| occurrences(&hex::decode(b).unwrap(), CONTROL.as_bytes()) > 0),
            "{prefix} positive content control absent"
        );
    }
    assert!(runtime.ledger["actions"].is_empty());
    assert!(runtime.pending_actions.is_empty());
    assert!(
        link.service.state.dispatches.is_empty(),
        "zero outbound effects"
    );
    assert!(link.service.state.dispatch_order.is_empty());
    for record in link.service.records() {
        if record.get("step").is_some() {
            assert_eq!(record["actions"], json!([]));
        }
    }
    let trace_id = json!("5".repeat(32));
    let trace = link.service.export_trace(&trace_id, 20).unwrap();
    let bytes = serde_json::to_vec_pretty(&trace).unwrap();
    inspect("trace archive", &bytes, canary);
    assert!(
        occurrences(&bytes, CONTROL.as_bytes()) > 0,
        "archive prompt/log control absent"
    );
    let imported = Runtime::import_trace(&trace).unwrap();
    assert_eq!(
        imported.archive_state().unwrap()["pending_actions"],
        json!([])
    );
    for (path, raw) in imported.files.files() {
        inspect(
            &format!("imported {path}"),
            &hex::decode(raw).unwrap(),
            canary,
        );
    }
    std::fs::create_dir_all(dir.join("traces")).unwrap();
    std::fs::write(
        dir.join("traces").join(format!("{phase}.trace.json")),
        bytes,
    )
    .unwrap();
    let repo = dir.join("logs.git");
    if !repo.exists() {
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--bare", "."]);
        let files = link
            .service
            .receiver_snapshot()
            .files
            .files()
            .iter()
            .map(|(p, b)| (p.clone(), hex::decode(b).unwrap()))
            .collect();
        let snapshot = coglet_fs::Snapshot::from_files(files).unwrap();
        coglet_fs::GitStore::new(&repo)
            .flush_logs(&snapshot, None)
            .unwrap();
        let loose = scan_objects(&repo, canary);
        git(&repo, &["repack", "-ad"]);
        assert_eq!(scan_objects(&repo, canary), loose);
        assert!(
            std::fs::read_dir(repo.join("objects/pack"))
                .unwrap()
                .any(|e| e.unwrap().path().extension().is_some_and(|e| e == "pack"))
        );
    }
    scan_objects(&repo, canary);
    let mut paths = Vec::new();
    inventory(dir, canary, &mut paths);
    for suffix in [
        "gateway.sqlite",
        "gateway.sqlite-wal",
        "gateway.sqlite-shm",
        "runtime.wal",
    ] {
        assert!(
            paths.iter().any(|p| p.ends_with(suffix)),
            "missing {suffix}"
        );
    }
    let manifest = json!({"phase":phase,"classes":classes,"scanned_paths":paths,"canary_occurrences":0,
        "device_chat_acts":0,"positive_probes":"raw and hex same-shaped probes for every scanned stream; natural public controls in data/logs/SQLite/trace/Git",
        "scope":"scripted Engine; production driver/receiver/WAL/archive/GitStore; no daemon, compiled guest or code Git repository"});
    std::fs::write(
        dir.join(format!("{phase}-inventory.json")),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let mut final_paths = Vec::new();
    inventory(dir, canary, &mut final_paths);
    eprintln!(
        "{phase}: {} retained paths, runtime data/log/code + SQLite/WAL/SHM + decoded trace + all Git objects; zero canary and acts",
        final_paths.len()
    );
}

#[test]
fn secret_store_values_absent_from_retained_artifacts() {
    let root = tempfile::Builder::new()
        .prefix("coglet-composed-retention-")
        .tempdir()
        .unwrap();
    let canary = format!(
        "synthetic-host-key-private-canary-{}",
        root.path().file_name().unwrap().to_string_lossy()
    );
    let exe = root.path().join("fixture-aws");
    std::fs::write(&exe, fixture::AWS).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let coglet = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let router = format!("hub:{}", "1".repeat(64));
    let request = json!({"id":"4".repeat(32),"correlation_id":"4".repeat(32),"capability":"llm.complete","model":"subscription","input":{"prompt":CONTROL}});
    let routes = || {
        BTreeMap::from([(
            "subscription".into(),
            Route {
                provider: "subscription-pool-only".into(),
                ceiling: 1144,
            },
        )])
    };
    for mode in [
        Mode::Success,
        Mode::Rejected,
        Mode::Ambiguous,
        Mode::Timeout,
        Mode::Reflected,
        Mode::AwsError,
        Mode::AwsTimeout,
        Mode::Revoked,
    ] {
        let dir = root.path().join(format!("{mode:?}"));
        std::fs::create_dir(&dir).unwrap();
        let runtime_path = dir.join("runtime.wal");
        let mut service = RuntimeService::open(&runtime_path, &setup, 16).unwrap();
        service
            .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
            .unwrap();
        service.managed_start().unwrap();
        service
            .enqueue(setup["inputs"]["events"][0].clone())
            .unwrap();
        let mut script = setup["guest_script"].clone();
        script["calls"] = json!([{"op":"llm","argument":request,"result":0},{"op":"log","argument":{"level":"info","message":CONTROL,"fields":{}},"result":0}]);
        script["writes"] = json!({"/data/coverage.txt":hex::encode(CONTROL)});
        let output = service
            .run_next(&setup["inputs"], &mut MockEngine::new(script))
            .unwrap()
            .unwrap();
        let record = &output["journal"];
        assert_eq!(record["status"], "committed", "{output}");
        assert_eq!(record["llm_requests"], json!([request]));
        let mut link = Link {
            service,
            coglet: coglet.clone(),
            router: router.clone(),
            granted: true,
            deliveries: 0,
        };
        let db = dir.join("gateway.sqlite");
        let mut gateway = Gateway::open(&db, routes()).unwrap();
        gateway.set_budget(&coglet, 1144).unwrap();
        gateway
            .bind_step(
                &StepTarget {
                    coglet: &coglet,
                    router: &router,
                    target: "synthetic-runtime",
                    trace: "55555555555555555555555555555555",
                    step: 0,
                    seq_floor: 100,
                },
                record,
                &mut link,
            )
            .unwrap();
        link.granted = !matches!(mode, Mode::Revoked);
        let pool = Pool::new(mode, canary.clone());
        let count = dir.join("aws-lookups");
        let (left, right) = canary.split_at(canary.len() / 2);
        let store = AwsSecretStore::with_executable(
            BTreeMap::from([("host/pool".into(), "fixture/opaque-id".into())]),
            if matches!(mode, Mode::AwsTimeout) {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(2)
            },
            exe.clone().into_os_string(),
            vec![
                left.into(),
                right.into(),
                count.clone().into_os_string(),
                format!("{mode:?}").into(),
            ],
        )
        .unwrap();
        let mut provider = HttpProvider::new(
            HttpConfig {
                api: Api::Anthropic,
                endpoint: pool.endpoint.clone(),
                model: "subscription-model".into(),
                secret_name: "host/pool".into(),
                max_output_tokens: 10,
                max_prompt_bytes: 100,
                input_micro_per_token: 1,
                output_micro_per_token: 2,
                timeout: Duration::from_millis(150),
            },
            store,
        )
        .unwrap();
        let report = gateway.pump(1000, &mut link, &mut provider).unwrap();
        let uncertain = matches!(mode, Mode::Ambiguous | Mode::Timeout | Mode::Reflected);
        assert_eq!(
            report.uncertain.len(),
            usize::from(uncertain),
            "{mode:?}: {report:?}"
        );
        assert_eq!(
            report.confirmed.len(),
            usize::from(!uncertain && !matches!(mode, Mode::Revoked)),
            "{mode:?}: {report:?}"
        );
        if matches!(mode, Mode::Revoked) {
            assert_eq!(report.denied.len(), 1);
        }
        let expected_hits = usize::from(!matches!(
            mode,
            Mode::AwsError | Mode::AwsTimeout | Mode::Revoked
        ));
        assert_eq!(pool.hits(), expected_hits);
        if link.deliveries > 0 {
            let mut context = setup["inputs"].clone();
            context["logical_time"] = json!(20);
            let reply_step = link
                .service
                .run_next(
                    &context,
                    &mut MockEngine::new(setup["guest_script"].clone()),
                )
                .unwrap()
                .unwrap();
            assert_eq!(reply_step["journal"]["status"], "committed");
            assert_eq!(reply_step["journal"]["actions"], json!([]));
        }
        let reader = rusqlite::Connection::open(&db).unwrap();
        reader
            .execute_batch("BEGIN; SELECT * FROM requests;")
            .unwrap();
        assert!(
            std::fs::metadata(dir.join("gateway.sqlite-wal"))
                .unwrap()
                .len()
                > 0
        );
        // Natural SQLite content control, plus SHM gets same-shaped in-memory probes.
        let wal = std::fs::read(dir.join("gateway.sqlite-wal")).unwrap();
        assert!(occurrences(&wal, CONTROL.as_bytes()) > 0);
        scan_runtime(&mut link, &dir, &canary, "live");
        drop(gateway);
        drop(link);
        let mut gateway = Gateway::open(&db, routes()).unwrap();
        let service = RuntimeService::open(&runtime_path, &setup, 16).unwrap();
        let mut link = Link {
            service,
            coglet: coglet.clone(),
            router: router.clone(),
            granted: !matches!(mode, Mode::Revoked),
            deliveries: 0,
        };
        let report = gateway.pump(2000, &mut link, &mut provider).unwrap();
        assert!(report.dispatched.is_empty(), "no resend after restart");
        assert_eq!(pool.hits(), expected_hits);
        assert_eq!(link.deliveries, 0, "no repeated delivery after restart");
        scan_runtime(&mut link, &dir, &canary, "restart");
        assert_eq!(
            std::fs::read_to_string(&count).unwrap_or_default(),
            if matches!(mode, Mode::Revoked) {
                ""
            } else {
                "."
            }
        );
        drop(gateway);
        drop(reader);
        drop(link);
        let mut paths = Vec::new();
        inventory(&dir, &canary, &mut paths);
    }
    let mut paths = Vec::new();
    inventory(root.path(), &canary, &mut paths);
    if std::env::var_os("COGLET_RETAIN_SYNTHETIC_ARTIFACTS").is_some() {
        eprintln!("retained synthetic proof: {}", root.keep().display());
    }
}
