use coglet_llm::decide::{calibration::*, *};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "calibration-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn db(&self) -> PathBuf {
        self.0.join("mock.sqlite")
    }
    fn record(&self, requests: &[DecideAsk], backend: &impl Backend) {
        let mut journal = Journal::open(self.db()).unwrap();
        for request in requests {
            journal.ask(request, backend).unwrap();
        }
    }
    fn export(&self, requests: &[DecideAsk]) -> Output {
        let manifest: Vec<_> = requests
            .iter()
            .map(|r| json!({"request": request_json(r), "questions": identities(r)}))
            .collect();
        let path = self.0.join("requests.json");
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_decision-calibration-export"))
            .arg("--mock-journal")
            .arg(self.db())
            .arg("--requests")
            .arg(path)
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn request(id: &str, names: &[&str]) -> DecideAsk {
    DecideAsk {
        id: id.into(),
        model: "mock".into(),
        state: vec![
            StatePart::Text("PRIVATE_STATE_SENTINEL".into()),
            StatePart::ImageRef("PRIVATE_IMAGE_SENTINEL".into()),
        ],
        questions: names
            .iter()
            .map(|name| {
                (
                    (*name).into(),
                    Question::Noul {
                        instructions: "PRIVATE_PROMPT_SENTINEL".into(),
                    },
                )
            })
            .collect(),
    }
}
fn identities(r: &DecideAsk) -> BTreeMap<String, String> {
    r.questions.keys().map(|k| (k.clone(), k.clone())).collect()
}
fn request_json(r: &DecideAsk) -> Value {
    let state: Vec<_> = r
        .state
        .iter()
        .map(|s| match s {
            StatePart::Text(s) => json!({"text":s}),
            StatePart::ImageRef(s) => json!({"image_ref":s}),
            StatePart::Json(v) => json!({"json":v}),
        })
        .collect();
    let questions: BTreeMap<_, _> = r
        .questions
        .iter()
        .map(|(k, q)| {
            (
                k.clone(),
                match q {
                    Question::Noul { instructions } => {
                        json!({"kind":"noul","instructions":instructions})
                    }
                    Question::Choice {
                        instructions,
                        options,
                    } => json!({"kind":"choice","instructions":instructions,"options":options}),
                    Question::Score {
                        instructions,
                        levels,
                    } => json!({"kind":"score","instructions":instructions,"levels":levels}),
                },
            )
        })
        .collect();
    json!({"id":r.id,"model":r.model,"state":state,"questions":questions})
}
fn rows(output: &Output) -> Vec<Value> {
    assert!(output.status.success(), "{:?}", output.stderr);
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn refuse(output: Output) {
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(!error.contains("SENTINEL"));
}
struct Noul(u32);
impl Backend for Noul {
    fn answer(&self, _: &str, _: &[StatePart], _: &Question) -> Result<(Answer, Usage)> {
        Ok((
            Answer::Noul {
                noul: Probability::new(self.0)?,
            },
            Usage {
                input_tokens: 12345,
                cost_microunits: 98765,
            },
        ))
    }
}

#[test]
fn actual_journal_export_feeds_calibration_cli_with_expected_bins_and_coverage() {
    let f = Fixture::new();
    let requests = vec![
        request("a", &["route.v1"]),
        request("b", &["route.v1"]),
        request("c", &["route.v1"]),
    ];
    f.record(&requests, &Noul(150_000));
    let exported = f.export(&requests);
    let rows = rows(&exported);
    let decisions = f.0.join("decisions.jsonl");
    std::fs::write(&decisions, exported.stdout).unwrap();
    let outcomes = f.0.join("outcomes.jsonl");
    let labels: String = rows
        .iter()
        .take(2)
        .enumerate()
        .map(|(i, r)| {
            format!(
                "{}\n",
                json!({"decision_id":r["decision_id"],"question":r["question"],"correct":i == 0})
            )
        })
        .collect();
    std::fs::write(&outcomes, labels).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let result = Command::new("python3")
        .current_dir(root)
        .args(["-B", "-m", "tools.offline", "decision", "calibration"])
        .arg("--decisions")
        .arg(decisions)
        .arg("--outcomes")
        .arg(outcomes)
        .output()
        .unwrap();
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let q = &report["questions"][0];
    assert_eq!(q["coverage_millionths"], 666667);
    assert_eq!(q["bins"][8]["mean_confidence_millionths"], 850000);
    assert_eq!(q["bins"][8]["observed_accuracy_millionths"], 500000);
    assert_eq!(q["bins"][8]["calibration_error_millionths"], 350000);
    assert_eq!(q["sample_count"], 3);
}

#[test]
fn multi_question_ids_are_distinct_and_exact_question_versions_remain_isolated() {
    let f = Fixture::new();
    let requests = vec![request("a/b", &["c.v1", "c.v2"]), request("a", &["b/c.v1"])];
    f.record(&requests, &MockBackend);
    let first = f.export(&requests);
    let data = rows(&first);
    assert_eq!(data.len(), 3);
    let ids: std::collections::BTreeSet<_> = data
        .iter()
        .map(|r| r["decision_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|s| s.len() == 64));
    assert_eq!(data[0]["question"], "c.v1");
    assert_eq!(data[1]["question"], "c.v2");
    assert_eq!(first.stdout, f.export(&requests).stdout);
    // Renaming a reporting version cannot alter the original request replay.
    let mut wrong = requests.clone();
    wrong[0].questions.remove("c.v1");
    refuse(f.export(&wrong));
}

#[test]
fn noul_confidence_uses_existing_max_p_true_p_false_convention() {
    for (p, certainty) in [
        (0, 1000000),
        (100000, 900000),
        (500000, 500000),
        (800000, 800000),
        (1000000, 1000000),
    ] {
        let f = Fixture::new();
        let r = request("n", &["noul.v1"]);
        f.record(std::slice::from_ref(&r), &Noul(p));
        assert_eq!(rows(&f.export(&[r]))[0]["confidence_millionths"], certainty);
    }
}

#[test]
fn pending_conflicting_or_corrupt_recording_refuses_without_partial_output() {
    for kind in ["pending", "conflict", "corrupt", "oversize", "missing"] {
        let f = Fixture::new();
        let requests = vec![request("good", &["n.v1"]), request("bad", &["n.v1"])];
        f.record(&requests, &MockBackend);
        let db = rusqlite::Connection::open(f.db()).unwrap();
        match kind {
            "pending" => {
                db.execute("UPDATE typed_decisions SET result=NULL WHERE id='bad'", [])
                    .unwrap();
            }
            "conflict" => {
                db.execute(
                    "UPDATE typed_decisions SET request=x'00' WHERE id='bad'",
                    [],
                )
                .unwrap();
            }
            "corrupt" => {
                db.execute("UPDATE typed_decisions SET result=x'00' WHERE id='bad'", [])
                    .unwrap();
            }
            "oversize" => {
                db.execute(
                    "UPDATE typed_decisions SET result=zeroblob(1048577) WHERE id='bad'",
                    [],
                )
                .unwrap();
            }
            _ => {
                db.execute("DELETE FROM typed_decisions WHERE id='bad'", [])
                    .unwrap();
            }
        }
        drop(db);
        refuse(f.export(&requests));
    }
}

#[test]
fn export_does_not_create_missing_database_or_modify_database_bytes() {
    let f = Fixture::new();
    let requests = vec![request("a", &["n.v1"])];
    refuse(f.export(&requests));
    assert!(!f.db().exists());
    f.record(&requests, &MockBackend);
    let before = std::fs::read(f.db()).unwrap();
    let metadata = std::fs::metadata(f.db()).unwrap();
    rows(&f.export(&requests));
    assert_eq!(std::fs::read(f.db()).unwrap(), before);
    assert_eq!(
        std::fs::metadata(f.db()).unwrap().modified().unwrap(),
        metadata.modified().unwrap()
    );
    for suffix in ["-wal", "-shm", "-journal"] {
        assert!(!PathBuf::from(format!("{}{suffix}", f.db().display())).exists());
    }
    // Refuse active/uncheckpointed snapshots, never create or delete sidecars.
    let sidecar = PathBuf::from(format!("{}-wal", f.db().display()));
    std::fs::write(&sidecar, b"sentinel").unwrap();
    refuse(f.export(&requests));
    assert_eq!(std::fs::read(sidecar).unwrap(), b"sentinel");
}

#[test]
fn private_state_and_answer_sentinels_absent_from_export_and_errors() {
    let f = Fixture::new();
    let mut r = request("PRIVATE_ID_SENTINEL", &["choice.v1"]);
    r.questions.insert(
        "choice.v1".into(),
        Question::Choice {
            instructions: "PRIVATE_PROMPT_SENTINEL".into(),
            options: vec!["PRIVATE_ANSWER_SENTINEL".into(), "other".into()],
        },
    );
    f.record(std::slice::from_ref(&r), &MockBackend);
    let output = f.export(std::slice::from_ref(&r));
    let data = rows(&output);
    assert_eq!(data[0].as_object().unwrap().len(), 3);
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(!output.contains("SENTINEL"));
    assert!(!output.contains("usage"));
    r.state
        .push(StatePart::Text("PRIVATE_ERROR_SENTINEL".into()));
    refuse(f.export(&[r]));
}

#[test]
fn export_limits_and_ambiguous_manifest_refuse_atomically() {
    let f = Fixture::new();
    let r = request("a", &["n.v1"]);
    f.record(std::slice::from_ref(&r), &MockBackend);
    let item = ExportRequest {
        request: r.clone(),
        questions: identities(&r),
    };
    assert!(export_fixture(&f.db(), &vec![item.clone(); MAX_EXPORT_REQUESTS + 1]).is_err());
    assert!(export_fixture(&f.db(), &[item.clone(), item]).is_err());
    let path = f.0.join("bad.json");
    for content in [
        b"[{\"request\":null,\"request\":null}]".as_slice(),
        b" [ ]",
        b"[null]",
    ] {
        std::fs::write(&path, content).unwrap();
        assert!(read_manifest(&path).is_err());
    }
    std::fs::write(&path, vec![b' '; MAX_EXPORT_BYTES + 1]).unwrap();
    assert!(read_manifest(&path).is_err());
    assert!(read_manifest(&f.0).is_err());
    #[cfg(unix)]
    {
        let fifo = f.0.join("fifo");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_manifest(&probe));
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(500))
                .unwrap()
                .is_err()
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_decision-calibration-export"));
        cmd.arg("--mock-journal")
            .arg(f.db())
            .arg("--requests")
            .arg(&fifo);
        let started = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(cmd.output());
        });
        let output = rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .unwrap()
            .unwrap();
        refuse(output);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
