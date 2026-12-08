//! Real installed NativeEngine execution and authenticated stopped observations.
use super::*;

pub struct NativeProbe {
    pub journals: Vec<Value>,
    input: Value,
    engine: coglet_runtime::NativeEngine,
}
impl NativeProbe {
    pub async fn new(cold: &DeviceHandler, target: &str, reader: &Scope) -> Self {
        let basis = cold.installed_patch_basis(target, reader).await.unwrap();
        let manifest: Value =
            serde_json::from_slice(&hex::decode(&basis.files()["manifest.json"]).unwrap()).unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut input = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]["inputs"]
            .clone();
        input["budgets"] = manifest["budgets"].clone();
        input["grants"] = json!([]);
        input["trace_id"] = basis.applied()["boundary"]["trace_id"].clone();
        let engine = coglet_runtime::NativeEngine::new(
            hex::decode(&basis.files()["bin/step.wasm"]).unwrap(),
            &input["budgets"],
            8_388_608,
            65_536,
        )
        .unwrap();
        Self {
            input,
            engine,
            journals: Vec::new(),
        }
    }
    pub fn step(&mut self, cold: &DeviceHandler, target: &str, seed: u64, aborted: bool) {
        let shared = cold.share_service(target).unwrap();
        let mut service = shared.lock().unwrap();
        let now = service.supervised_now().unwrap();
        self.input["logical_time"] = json!(now);
        self.input["seed"] = json!(seed);
        self.input["events"][0]["logical_time"] = json!(now);
        self.input["events"][0]["seq"] = json!(0);
        assert_eq!(service.queued(), 0);
        service.enqueue(self.input["events"][0].clone()).unwrap();
        let result = service
            .run_next(&self.input, &mut self.engine)
            .unwrap()
            .unwrap();
        assert_eq!(
            result["journal"]["status"],
            if aborted { "aborted" } else { "committed" },
            "{result}"
        );
        self.journals.push(result["journal"].clone());
        if aborted {
            assert_ne!(result["journal"]["failure"]["kind"], "compute");
        }
    }
}

pub fn snapshot(router_root: &Path, operation: &str) -> Value {
    let db = rusqlite::Connection::open(router_root.join("kernel.db")).unwrap();
    let raw: Vec<u8> = db.query_row("SELECT snapshot FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence DESC LIMIT 1", [operation], |r| r.get(0)).unwrap();
    serde_json::from_slice(&raw).unwrap()
}
pub fn number(v: &Value, name: &str) -> u64 {
    v[name].as_str().unwrap().parse().unwrap()
}

pub async fn stop(session: &coglet_proto::transport::Session, actor: &str, target: &str) {
    let reply = session.request(json!({"method":"hub.stop","target":target,"correlation_id":"e3".repeat(16),"timeout_ms":10000,"context":{"actor":actor},"params":{}})).await.unwrap();
    assert_eq!(reply["result"]["state"], "applied", "{reply}");
}

#[allow(clippy::too_many_arguments)]
pub async fn failures(
    kernel: &Kernel,
    stable: &ProbationSupervisor,
    cold: &DeviceHandler,
    session: &coglet_proto::transport::Session,
    actor: &str,
    target: &str,
    router_root: &Path,
    operation: &str,
    mode: u8,
    probe: &mut Option<NativeProbe>,
) {
    let count = if mode == 22 { 3 } else { 2 };
    if mode == 23 {
        stop(session, actor, target).await;
    }
    for n in 1..=count {
        if mode == 22 {
            probe.as_mut().unwrap().step(cold, target, 13, true);
        }
        let decision = kernel.check_promotion_probation(stable).await.unwrap();
        assert!(
            if n == count {
                matches!(decision, SupervisionDecision::RollbackRequired(_))
            } else {
                matches!(decision, SupervisionDecision::Observing)
            },
            "{decision:?}"
        );
        let snap = snapshot(router_root, operation);
        let r = &snap["reducer"];
        assert!(number(r, "last_now") < number(r, "expires_at"));
        assert_eq!(r["budget_violations"], "0");
        assert_eq!(number(r, "step_failures"), if mode == 22 { n } else { 0 });
        assert_eq!(
            number(r, "consecutive_failures"),
            if mode == 23 { n } else { 0 }
        );
        for (key, expected) in [
            ("attempted", if mode == 22 { n + 1 } else { 0 }),
            ("committed", if mode == 22 { 1 } else { 0 }),
            ("failed", if mode == 22 { n } else { 0 }),
            ("budget_exceeded", 0),
        ] {
            assert_eq!(number(&snap["water"], key), expected);
        }
    }
}
