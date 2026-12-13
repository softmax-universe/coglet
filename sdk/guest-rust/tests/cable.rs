use coglet_guest_rust::{
    Action, Context, Event, Host, HostError, Operation, cable,
    cable::{
        CABLE_ROUTES_PATH, HUB_REGISTRATION_PATH, MailTarget, load_hub_registration,
        load_routing_table,
    },
};
use coglet_types::Value;
use std::collections::BTreeMap;

cable! {
    pub mod DemoCable {
        hub {
            address: "cog://hub/demo-agent",
            subscribes: ["system.*", "metrics.*", "*"],
            needs: ["metrics.rollup", "hub.forward"],
            owns: ["audio.speaker"],
        }

        routes {
            supervisor :: "system.patch" { rev: u64, summary: String } => on_patch,
            supervisor :: "system.mode" { mode: "safe", reason: String } => on_safe_mode,
            worker("metrics") :: "metrics.{metric: String}" { sample: i64, tag: _ } => on_metric,
            worker("main") :: "*" => on_work,
        }

        out {
            fn metric_rollup("metrics.rollup", { metric: String, total: i64, window_ms: u64, kind: "rollup" });
            fn forward_hub("hub.{verb: String}", { body: String, urgent: bool });
        }
    }
}

#[derive(Default)]
struct MemoryHost {
    files: BTreeMap<String, Vec<u8>>,
    emitted: Vec<Action>,
}

impl Host for MemoryHost {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        if operation == Operation::Emit {
            match Action::from_cbor(bytes) {
                Ok(act) => {
                    self.emitted.push(act);
                    0
                }
                Err(_) => 1,
            }
        } else {
            0
        }
    }

    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }

    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.to_owned(), bytes.to_vec());
        Ok(())
    }
}

#[derive(Default)]
struct SupApp {
    patches: Vec<(u64, String)>,
    safe_reasons: Vec<String>,
}

impl DemoCable::SupervisorHandler for SupApp {
    fn on_patch<H: Host>(
        &mut self,
        _ctx: &mut Context<'_, H>,
        _event: &Event,
        rev: u64,
        summary: String,
    ) -> Result<(), HostError> {
        self.patches.push((rev, summary));
        Ok(())
    }

    fn on_safe_mode<H: Host>(
        &mut self,
        _ctx: &mut Context<'_, H>,
        _event: &Event,
        reason: String,
    ) -> Result<(), HostError> {
        self.safe_reasons.push(reason);
        Ok(())
    }
}

#[derive(Default)]
struct MetricsApp {
    samples: Vec<(String, i64)>,
}

impl DemoCable::MetricsWorkerHandler for MetricsApp {
    fn on_metric<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        event: &Event,
        metric: String,
        sample: i64,
    ) -> Result<(), HostError> {
        self.samples.push((metric.clone(), sample));
        let coglet_id = format!("coglet:{}", "b".repeat(64));
        DemoCable::emit_metric_rollup(
            ctx,
            &coglet_id,
            event.logical_time + 100,
            &event.correlation_id,
            metric,
            sample,
            1_000,
        )?;
        Ok(())
    }
}

#[derive(Default)]
struct MainWorkerApp {
    kinds: Vec<String>,
}

impl DemoCable::MainWorkerHandler for MainWorkerApp {
    fn on_work<H: Host>(
        &mut self,
        _ctx: &mut Context<'_, H>,
        event: &Event,
    ) -> Result<(), HostError> {
        self.kinds.push(event.kind.clone());
        Ok(())
    }
}

fn sample_event(kind: &str, entries: &[(&str, Value)]) -> Event {
    let mut payload = BTreeMap::new();
    for (k, v) in entries {
        payload.insert((*k).to_owned(), v.clone());
    }
    Event {
        source: format!("surface:{}", "1".repeat(64)),
        kind: kind.to_owned(),
        seq: 1,
        logical_time: 50,
        payload,
        correlation_id: "a".repeat(32),
    }
}

#[test]
fn cable_macro_generates_matching_route_table_destructurers_and_structuring_emitters() {
    let coglet_id = format!("coglet:{}", "b".repeat(64));
    let mut host = MemoryHost::default();
    let mut ctx = Context::new(&mut host, 1, 50, 7);

    // 1. Supervisor stages hub registration and cable routing table into transactional `/data`.
    DemoCable::stage_hub_registration(&mut ctx, &coglet_id).unwrap();
    DemoCable::stage_routing_table(&mut ctx).unwrap();

    let loaded_reg = load_hub_registration(&mut ctx).unwrap().unwrap();
    assert_eq!(loaded_reg.hub_address, "cog://hub/demo-agent");
    assert_eq!(loaded_reg.owns, vec!["audio.speaker"]);

    let table = load_routing_table(&mut ctx).unwrap();
    assert_eq!(table, DemoCable::routing_table());
    assert!(ctx.read_file(HUB_REGISTRATION_PATH).unwrap().is_some());
    assert!(ctx.read_file(CABLE_ROUTES_PATH).unwrap().is_some());

    // 2. Inbound events route and destructure identically across runtime table & guest dispatchers.
    let ev_patch = sample_event(
        "system.patch",
        &[
            ("rev", Value::Integer(42.into())),
            ("summary", Value::Text("tighten loop".into())),
        ],
    );
    let ev_safe = sample_event(
        "system.mode",
        &[
            ("mode", Value::Text("safe".into())),
            ("reason", Value::Text("battery_low".into())),
        ],
    );
    // `mode: "turbo"` fails the `"safe"` literal guard -> falls through to `worker("main") :: "*"`!
    let ev_turbo = sample_event("system.mode", &[("mode", Value::Text("turbo".into()))]);
    let ev_metric = sample_event(
        "metrics.latency",
        &[
            ("sample", Value::Integer(19.into())),
            ("tag", Value::Text("edge".into())),
        ],
    );

    assert_eq!(table.route(&ev_patch).unwrap().0, &MailTarget::Supervisor);
    assert_eq!(table.route(&ev_safe).unwrap().0, &MailTarget::Supervisor);
    assert_eq!(
        table.route(&ev_turbo).unwrap().0,
        &MailTarget::Worker("main".into())
    );
    assert_eq!(
        table.route(&ev_metric).unwrap().0,
        &MailTarget::Worker("metrics".into())
    );

    let mut sup = SupApp::default();
    assert_eq!(
        DemoCable::dispatch_supervisor(&mut sup, &mut ctx, &[ev_patch, ev_safe]).unwrap(),
        2
    );
    assert_eq!(sup.patches, vec![(42, "tighten loop".into())]);
    assert_eq!(sup.safe_reasons, vec!["battery_low".to_owned()]);

    let mut metrics_worker = MetricsApp::default();
    assert_eq!(
        DemoCable::dispatch_metrics_worker(&mut metrics_worker, &mut ctx, &[ev_metric]).unwrap(),
        1
    );
    assert_eq!(metrics_worker.samples, vec![("latency".into(), 19)]);

    let mut main_worker = MainWorkerApp::default();
    assert_eq!(
        DemoCable::dispatch_main_worker(&mut main_worker, &mut ctx, &[ev_turbo]).unwrap(),
        1
    );
    assert_eq!(main_worker.kinds, vec!["system.mode".to_owned()]);

    // 3. Outbound structuring emitter (`emit_metric_rollup` & `event_forward_hub`) frames typed values + literals.
    let fwd_ev = DemoCable::event_forward_hub(
        &coglet_id,
        9,
        99,
        &"c".repeat(32),
        "forward".into(),
        "hello hub".into(),
        true,
    )
    .unwrap();
    assert_eq!(fwd_ev.kind, "hub.forward");
    assert_eq!(
        fwd_ev.payload.get("body"),
        Some(&Value::Text("hello hub".into()))
    );
    assert_eq!(fwd_ev.payload.get("urgent"), Some(&Value::Bool(true)));

    // Segment injection in outbound structured capability path is rejected fail-closed.
    assert!(DemoCable::frame_forward_hub("bad/verb".into(), "x".into(), false).is_err());

    assert_eq!(host.emitted.len(), 1);
    let act = &host.emitted[0];
    assert_eq!(act.capability, "metrics.rollup");
    assert_eq!(act.args.get("metric"), Some(&Value::Text("latency".into())));
    assert_eq!(act.args.get("total"), Some(&Value::Integer(19.into())));
    assert_eq!(
        act.args.get("window_ms"),
        Some(&Value::Integer(1_000.into()))
    );
    assert_eq!(act.args.get("kind"), Some(&Value::Text("rollup".into())));
}
