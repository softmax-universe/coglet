//! The base step as Wasm in the Coglet runtime, on a Worker.
mod host;
use host::{Code, Host, worker_wasm};
use serde_json::{Value, json};

fn worker(reply: &str, crash_on: &str) -> Code {
    let contract = json!({"contract": "worker", "version": 1});
    let behaviour = json!({"reply": reply, "crash_on": crash_on});
    Code {
        wasm: worker_wasm(),
        files: json!({"contract.json": contract, "worker.json": behaviour}),
    }
}
fn ask(host: &mut Host, id: &str, spec: &str) {
    let job = json!({"id": id, "spec": spec});
    host.send("/caller", "/w", "worker.job", job);
}
fn answers(host: &Host) -> Vec<Value> {
    host.outside
        .iter()
        .map(|(_, _, body)| body.clone())
        .collect()
}

#[test]
fn state_survives_restarts_faults_and_new_code() {
    for restarts in [false, true] {
        let mut host = Host::new([
            ("w1", worker("one", "boom")),
            ("w2", worker("two", "never")),
        ]);
        host.restarts = restarts;
        let id = host.create("/w", "w1", None);
        host.start(&id);
        // The answer to the first message waits until the coglet knows its id.
        ask(&mut host, "1", "job");
        ask(&mut host, "2", "job");
        host.until(|h| answers(h).len() == 2);
        assert_eq!(host.state("/w")["done"], 2);

        // A step that traps leaves neither its count nor an answer behind.
        ask(&mut host, "3", "boom");
        host.until(|h| !h.faults.is_empty());
        assert_eq!(
            (host.state("/w")["done"].clone(), answers(&host).len()),
            (json!(2), 2)
        );

        host.set_code(&id, "w2");
        host.start(&id);
        ask(&mut host, "4", "job");
        host.until(|h| answers(h).len() == 3);
        let result = json!({"ok": {"by": "two", "done": 3, "spec": "job"}});
        assert_eq!(answers(&host)[2], json!({"id": "4", "result": result}));
    }
}

#[test]
fn an_aggregator_condenses_streams() {
    let mut host = Host::new([("w1", worker("one", "never"))]);
    host.restarts = true;
    let id = host.create("/w", "w1", None);
    host.start(&id);
    for (n, stream) in ["x", "y", "x", "x", "x"].iter().enumerate() {
        let item = json!({"id": n.to_string(), "stream": stream, "item": n});
        host.send("/caller", "/w", "aggregate.item", item);
    }
    let question = json!({"id": "q", "stream": "x"});
    host.send("/caller", "/w", "aggregate.ask", question);
    host.until(|h| h.outside.len() == 2);
    // Items 0, 2 and 3 filled a window of stream x; item 4 is in the next one.
    let summary = json!({"id": "3", "stream": "x", "summary": {"items": 3, "content": 5}});
    let result = json!({"ok": {"items": 1, "content": 4}});
    assert_eq!(
        answers(&host),
        [summary, json!({"id": "q", "result": result})]
    );
}

#[test]
fn split_state_migrates_and_save_failure_leaves_no_files_or_effects() {
    fn code(split: bool, fail_save: bool, crash_save: bool) -> Code {
        Code {
            wasm: worker_wasm(),
            files: json!({
                "contract.json": {"contract": "worker", "version": 1},
                "worker.json": {"reply": "one", "crash_on": "never", "split": split,
                    "fail_save": fail_save, "crash_save": crash_save}
            }),
        }
    }
    for crash in [false, true] {
        let mut host = Host::new([
            ("whole", code(false, false, false)),
            ("split", code(true, false, false)),
            ("broken", code(true, !crash, crash)),
        ]);
        host.restarts = true;
        host.check_wal = true;
        let id = host.create("/w", "whole", None);
        host.start(&id);
        ask(&mut host, "1", "job");
        host.until(|h| answers(h).len() == 1);
        host.set_code(&id, "split");
        ask(&mut host, "2", "job");
        host.until(|h| answers(h).len() == 2);
        host.replay_wal(&id);
        let files = host.files(&id);
        let envelope: Value =
            serde_json::from_slice(&hex::decode(&files["/data/state.json"]).unwrap()).unwrap();
        assert!(envelope.get("state").is_none());
        assert_eq!(files["/data/state/done"], hex::encode(b"2"));
        host.set_code(&id, "broken");
        ask(&mut host, "3", "job");
        host.until(|h| !h.faults.is_empty());
        assert_eq!(answers(&host).len(), 2, "no answer from failed save");
        host.replay_wal(&id);
        let failed = host.files(&id);
        for (path, bytes) in &files {
            if path.starts_with("/data/state") {
                assert_eq!(failed[path], *bytes);
            }
        }
        host.set_code(&id, "split");
        host.start(&id);
        host.redeliver(&id);
        host.until(|h| answers(h).len() == 3);
        assert_eq!(answers(&host)[2]["result"]["ok"]["done"], 3);
        // The bridge can read split and save whole before older code returns.
        host.set_code(&id, "whole");
        ask(&mut host, "4", "job");
        host.until(|h| answers(h).len() == 4);
        assert_eq!(host.state("/w")["done"], 4);
        host.replay_wal(&id);
    }
}
