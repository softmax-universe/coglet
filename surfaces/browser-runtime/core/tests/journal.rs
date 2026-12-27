//! A hosted coglet goes on in new journals, and keeps what it had.
use coglet_browser_core::{Hosted, JOURNAL_BYTES, JOURNAL_STEPS, unhex};
use coglet_runtime::{Engine, EngineReport, Result, StepHost, cbor, digest};
use serde_json::{Value, json};
use std::path::Path;

const ID: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const CLICKS: &str = "/data/clicks";
const TIMER_AT: u64 = 1_000_000_000;

fn to_hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A guest that counts clicks, asks the page to render once in each step with a click,
/// and sets one timer in its first step. It derives ids as the guest SDK does.
#[derive(Default)]
struct Guest {
    /// The size of a file that each step rewrites.
    ballast: usize,
    clicks: usize,
    timers: usize,
    /// The inbox's length in bytes, at the last step.
    inbox: usize,
    ran: u64,
}

impl Engine for &mut Guest {
    fn metadata(&self) -> Option<Value> {
        Some(json!({"build": "test", "policy": "wamr-2.4.3-fast-cumulative-v1"}))
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        let id = |n: u8| {
            let of = format!("{}/{}/{n}", inputs["seed"], inputs["step"]);
            digest(of.as_bytes())[..32].to_owned()
        };
        let read = |host: &StepHost, path: &str| {
            host.files.files().get(path).map(|hex| unhex(hex).unwrap())
        };
        let events = inputs["events"].as_array().ok_or("events")?;
        let kind = |kind| events.iter().filter(|e| e["kind"] == kind).count();
        self.timers += kind("runtime.timer");
        self.inbox = read(host, "/data/inbox.jsonl").map_or(0, |b| b.len());
        let before =
            read(host, CLICKS).map_or(0, |b| String::from_utf8(b).unwrap().parse().unwrap());
        self.clicks = before + kind("page.click");
        host.guest_write(CLICKS, self.clicks.to_string().as_bytes())?;
        if self.ballast > 0 {
            let fill = b'a' + (self.ran % 26) as u8;
            host.guest_write("/data/ballast", &vec![fill; self.ballast])?;
        }
        if self.ran == 0 {
            let timer = json!({"id": id(0), "at": TIMER_AT});
            assert_eq!(host.import("timer", &cbor(&timer)?)?, 0);
        }
        if kind("page.click") > 0 {
            let action = json!({"coglet": ID, "id": id(1), "capability": "page.render",
                "args": {"target": "count", "text": "x"}, "deadline": 2 * TIMER_AT,
                "correlation_id": id(2)});
            // 4 would say that the id was used before.
            assert_eq!(
                host.import("emit", &cbor(&action)?)?,
                0,
                "step {}",
                self.ran
            );
        }
        self.ran += 1;
        Ok(EngineReport {
            usage: json!({"compute": 1, "memory_pages": 1, "host_bytes": 1, "wall_time_us": 1}),
            failure: None,
        })
    }
}

fn launch(forget: bool) -> Value {
    let code = b"not run";
    let (unknown, hash) = ("0".repeat(64), digest(code));
    let provenance = json!({"version": "2.0", "source_tree": unknown, "recipe_sha256": unknown,
        "policy_sha256": unknown, "transform_sha256": unknown, "original_sha256": hash,
        "rewritten_sha256": hash});
    json!({
        "manifest": {"version": "1.0", "id": ID, "exclusive_outputs": [],
            "budgets": {"compute": 1000, "compute_mode": "wamr-2.4.3-fast-cumulative-v1",
                "memory_pages": 16, "wall_time_us": 1_000_000, "max_events": 4,
                "host_bytes": 16_000_000},
            "subscriptions": ["page.click", "runtime.timer", "runtime.inbox"],
            "required_capabilities": ["page.click", "page.render"],
            "forget_read_answers": forget},
        "files": {"/code/bin/step.wasm": to_hex(code),
            "/code/build/provenance.cbor": to_hex(cbor(&provenance).unwrap())},
        "catalogs": [], "trace_id": "2".repeat(32), "seed": 7,
    })
}

struct Run<'a> {
    hosted: Hosted<&'a mut Guest>,
    dir: &'a Path,
    now: u64,
    steps: u64,
    clicks: usize,
    largest: u64,
}

impl<'a> Run<'a> {
    fn open(dir: &'a Path, forget: bool, guest: &'a mut Guest) -> Self {
        let hosted = Hosted::open(&dir.join("a.wal"), &launch(forget), |_, _| Ok(guest)).unwrap();
        Self {
            hosted,
            dir,
            now: 1000,
            steps: 0,
            clicks: 0,
            largest: 0,
        }
    }
    fn click(&mut self) {
        self.now += 1;
        self.clicks += 1;
        let event = json!({"now": self.now, "kind": "page.click", "payload": {"target": "add"},
            "correlation_id": format!("{:032x}", self.now)});
        self.hosted.deliver(&event).unwrap();
    }
    fn answer(&mut self, action: &Value) -> Result<Value> {
        self.now += 1;
        let outcome = json!({"id": action["id"], "correlation_id": action["correlation_id"],
            "status": "succeeded", "result": {}});
        self.hosted.outcome(&outcome, self.now)
    }
    /// The one journal there is: its name and size.
    fn journal(&self) -> (String, u64) {
        let files: Vec<_> = std::fs::read_dir(self.dir)
            .unwrap()
            .map(|f| f.unwrap())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0].file_name().into_string().unwrap();
        (name, files[0].metadata().unwrap().len())
    }
    /// Steps until nothing is queued, and returns the actions handed out.
    fn drain(&mut self) -> Vec<Value> {
        let mut actions = vec![];
        loop {
            self.now += 1;
            let out = self.hosted.step(self.now).unwrap();
            actions.extend(out["actions"].as_array().unwrap().iter().cloned());
            self.largest = self.largest.max(self.journal().1);
            if out["step"].is_null() {
                return actions;
            }
            assert_eq!(out["step"]["status"], "committed", "{}", out["step"]);
            assert_eq!(out["step"]["step"], self.steps);
            self.steps += 1;
            assert_eq!(self.hosted.status()["steps"], self.steps);
        }
    }
}

#[test]
fn state_timers_events_and_open_actions_carry_over() {
    let mut inbox = vec![];
    for forget in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut guest = Guest::default();
        let mut run = Run::open(dir.path(), forget, &mut guest);
        run.click();
        // Stays open over every later journal.
        let open = run.drain();
        assert_eq!(open.len(), 1);
        let mut answered = vec![];
        while run.steps < 6 * JOURNAL_STEPS {
            // More than one step takes, so that events are queued at a checkpoint.
            for _ in 0..10 {
                run.click();
            }
            for action in run.drain() {
                assert_eq!(run.answer(&action).unwrap()["changed"], true);
                answered.push(action);
            }
            assert!(run.drain().is_empty());
        }
        // One for each JOURNAL_STEPS at least.
        let number: u64 = run.journal().0.rsplit('.').next().unwrap().parse().unwrap();
        assert!(number >= 5, "{number}");
        // Its journal is gone, and the answer with it.
        assert!(run.answer(&answered[0]).is_err());
        assert_eq!(run.answer(&open[0]).unwrap()["changed"], true);
        run.drain();
        run.now = TIMER_AT;
        run.drain();
        assert_eq!(run.hosted.next_timer(), Value::Null);
        assert_eq!(run.hosted.status()["queued"], 0);
        assert_eq!(run.hosted.status()["failed"], 0);
        let (clicks, largest) = (run.clicks, run.largest);
        assert_eq!(run.hosted.read(CLICKS)["hex"], to_hex(clicks.to_string()));
        run.hosted.discard();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!((guest.clicks, guest.timers), (clicks, 1));
        eprintln!("forget={forget} largest={largest} inbox={}", guest.inbox);
        // The bound, what a journal starts with and one step over it.
        assert!(largest < 2 * JOURNAL_BYTES, "{largest}");
        inbox.push(guest.inbox);
    }
    // Read rows are dropped only when the manifest asks for it.
    assert!(inbox[1] < inbox[0] / 3, "{inbox:?}");
}

#[test]
fn a_journal_that_grows_fast_is_replaced_by_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let mut guest = Guest {
        ballast: 1 << 20,
        ..Guest::default()
    };
    let mut run = Run::open(dir.path(), false, &mut guest);
    for _ in 0..4 * JOURNAL_STEPS {
        run.click();
        for action in run.drain() {
            run.answer(&action).unwrap();
        }
    }
    eprintln!("largest={}", run.largest);
    assert_ne!(run.journal().0, "a.wal");
    // At most a few steps over the bound, far from JOURNAL_STEPS of them.
    assert!(run.largest < 3 * JOURNAL_BYTES, "{}", run.largest);
}
