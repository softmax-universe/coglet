//! The router timeline through the compiled guest on the runtime's interpreter.
//! Each wake gets a fresh instance over the rig's files; no provider or model.
use super::*;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::{Module, Wamr};
use std::time::{Duration, Instant};
use support::Overlay;

#[path = "../support/guest.rs"]
mod guest;

/// The loaded module is reused across wakes; loading it is not timed.
pub struct Guest {
    engine: Wamr,
    module: Module,
}
fn limits() -> Limits {
    Limits {
        compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    }
}
impl Guest {
    fn load() -> Self {
        let engine = Wamr::interpreter();
        let module = engine
            .load(guest::wasm(), &limits())
            .expect("qualified guest");
        Self { engine, module }
    }
    pub fn wake(&self, rig: &mut Rig, step: u64, now: u64, event: Value) {
        let batch = coglet_fast_loop::json_to_cbor(&json!([event])).unwrap();
        let input = StepInput {
            events: coglet_types::encode("hub::hub-event-batch", &batch).unwrap(),
            step,
            logical_time: now,
            seed: 42,
        };
        let mut host = Overlay::new(rig.files.clone(), false);
        let outcome = self
            .engine
            .instantiate(&self.module, limits())
            .unwrap()
            .handle(input, &mut host);
        assert_eq!(outcome.result, Ok(()), "step {step}");
        let llm = host.calls.iter().filter(|c| c["op"] == "llm").count();
        assert_eq!(host.llm_attempts, llm);
        rig.files = host.files;
        for call in host.calls {
            let op = match call["op"].as_str().unwrap() {
                "emit" => Operation::Emit,
                "llm" => Operation::Llm,
                "timer" => Operation::Timer,
                other => panic!("unexpected import {other}"),
            };
            let bytes = hex::decode(call["argument_hex"].as_str().unwrap()).unwrap();
            assert_eq!(rig.call(op, &bytes), 0);
        }
    }
}

#[test]
fn router_voice_timeline_through_compiled_guest_stages_the_native_requests() {
    let mut native = Rig::routed();
    let native_samples = router_voice_timeline(&mut native);
    let mut compiled = Rig::routed();
    compiled.guest = Some(Rc::new(Guest::load()));
    let compiled_samples = router_voice_timeline(&mut compiled);

    assert_eq!(native.requests.len(), 1000);
    assert_eq!(compiled.requests.len(), native.requests.len());
    for (n, (got, want)) in compiled.requests.iter().zip(&native.requests).enumerate() {
        assert_eq!(format!("{got:?}"), format!("{want:?}"), "request {n}");
    }
    assert_eq!(compiled.files, native.files);

    for (path, samples) in [
        ("native test host", &native_samples),
        ("compiled guest, WAMR interpreter", &compiled_samples),
    ] {
        println!(
            "{path} router step: n={} p50={}us p99={}us max={}us; no provider, model or real voice",
            samples.len(),
            samples[499],
            samples[989],
            samples[999]
        );
    }
    assert!(
        compiled_samples[989] < 200_000,
        "compiled router step exceeded 200ms"
    );
}
