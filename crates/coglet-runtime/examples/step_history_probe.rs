//! Step time against history length. This is not the frozen phase-1 step-cost
//! probe: the output is a separate format that `tools.offline cost step` rejects.
//! cargo run --release --locked -p coglet-runtime --features native-engine \
//!   --example step_history_probe -- history.jsonl 1200
//! Steps are paced at 10 Hz, or run back to back once a step overruns its slot.
//! A trailing `receipts` argument returns each dispatch's accept and outcome;
//! the receipt wake then drives the next step instead of a new event.

#[cfg(feature = "native-engine")]
#[allow(dead_code)]
#[path = "step_cost_support/mod.rs"]
mod support;

#[cfg(feature = "native-engine")]
mod history {
    use super::support::{escaped, is_hex, native, setup};
    use anyhow::{Result, ensure};
    use coglet_runtime::{
        Engine, EngineReport, NativeEngine, Runtime, RuntimeService, StepHost, SurfaceBinding,
        SurfaceSession, cbor,
    };
    use serde_json::{Value, json};
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::Path,
        process::Command,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const PERIOD: Duration = Duration::from_millis(100);
    const OWNER: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
    const SURFACE: &str =
        "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    // An action deadline may be at most 60 s ahead. Logical time advances 1 ms per
    // step (not the wall-clock period), so one deadline covers every accepted length.
    const HORIZON: u64 = 60_000_000;
    const MAX_STEPS: usize = 30_000;

    fn action(id: String) -> Value {
        json!({"coglet":OWNER,"id":id,"capability":"expression.set_expression",
            "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":HORIZON,
            "correlation_id":"44444444444444444444444444444444"})
    }

    fn expected(index: usize) -> Value {
        action(format!("{:032x}", index + 1))
    }

    /// Same imports and /data traffic as the phase-1 guest. It holds one action
    /// and writes the step number into its ID, so module size does not depend on
    /// history length.
    fn guest() -> Result<Vec<u8>> {
        let blank = "0".repeat(32);
        let raw = cbor(&action(blank.clone())).map_err(anyhow::Error::msg)?;
        let at = raw
            .windows(32)
            .position(|w| w == blank.as_bytes())
            .ok_or_else(|| anyhow::anyhow!("action ID not found"))?;
        let mut slot = (raw.len() as u32).to_le_bytes().to_vec();
        slot.extend(raw);
        let data = escaped(&slot);
        // Low eight hex digits of the ID, after the length prefix.
        let digits = 2048 + 4 + at + 24;
        Ok(wat::parse_str(format!(
            r#"(module
      (import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_close" (func $close (param i32) (result i32)))
      (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
      (memory (export "memory") 2 2)
      (data (i32.const 0) "count") (data (i32.const 2048) "{data}")
      (func $check (param $errno i32) local.get $errno if unreachable end)
      (func (export "abi_alloc") (param i32) (result i32) i32.const 65536)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        (local $n i32) (local $i i32) (local $d i32)
        i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 0
        i64.const 2 i64.const 0 i32.const 0 i32.const 80 call $open call $check
        i32.const 64 i32.const 128 i32.store
        i32.const 68 i32.const 4 i32.store
        i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $read call $check
        i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
        i32.const 80 i32.load call $close call $check
        i32.const 128 i32.load i32.const 1 i32.add local.set $n
        i32.const 128 local.get $n i32.store
        i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 8
        i64.const 64 i64.const 0 i32.const 0 i32.const 80 call $open call $check
        i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $write call $check
        i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
        i32.const 80 i32.load call $close call $check
        i32.const 7 local.set $i
        (loop $hex
          local.get $n i32.const 15 i32.and local.set $d
          i32.const {digits} local.get $i i32.add
          local.get $d i32.const 48 i32.add
          local.get $d i32.const 87 i32.add
          local.get $d i32.const 10 i32.lt_u
          select
          i32.store8
          local.get $n i32.const 4 i32.shr_u local.set $n
          local.get $i i32.const 1 i32.sub local.tee $i
          i32.const 0 i32.ge_s br_if $hex)
        i32.const 2052 i32.const 2048 i32.load call $emit call $check
        i32.const 0))"#
        ))?)
    }

    fn adapter() -> Result<SurfaceSession> {
        let mut session = SurfaceSession::new(
            SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).map_err(anyhow::Error::msg)?,
        );
        for (kind, body) in [
            (
                "hello",
                json!({"surface":SURFACE,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"1".repeat(32)}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":0,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}),
            ),
            (
                "grants",
                json!({"epoch":1,"entries":[{"coglet":OWNER,"operations":["expression.set_expression"],"resources":["display.face"],"expires":HORIZON + 1}],"correlation_id":"3".repeat(32)}),
            ),
        ] {
            ensure!(
                session.send(
                    &cbor(&json!({"type":kind,"body":body})).map_err(anyhow::Error::msg)?,
                    0
                ) == 0,
                "fixture adapter handshake refused"
            );
        }
        Ok(session)
    }

    /// Splits `run_next` at the guest boundary through the public Engine trait.
    struct Timed {
        inner: NativeEngine,
        entered: Instant,
        left: Instant,
    }
    impl Engine for Timed {
        fn metadata(&self) -> Option<Value> {
            Engine::metadata(&self.inner)
        }
        fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<(), String> {
            Engine::admit(&mut self.inner, inputs, host)
        }
        fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
            self.entered = Instant::now();
            let report = Engine::execute(&mut self.inner, inputs, host);
            self.left = Instant::now();
            report
        }
    }

    fn ns(duration: Duration) -> Result<u64> {
        Ok(u64::try_from(duration.as_nanos())?)
    }

    fn command(name: &str, args: &[&str]) -> Result<String> {
        let output = Command::new(name)
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()?;
        ensure!(output.status.success(), "{name} provenance unavailable");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    pub fn run(out: &Path, steps: usize, receipts: bool) -> Result<()> {
        ensure!((1..=MAX_STEPS).contains(&steps), "steps must be 1..=30000");
        let commit = command("git", &["rev-parse", "HEAD"])?;
        ensure!(is_hex(&commit, 40), "invalid source commit");
        let host = command("hostname", &[])?;
        let run_id = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let wasm = guest()?;
        let setup = setup(&wasm)?;
        let scratch = tempfile::Builder::new().prefix("step-history-").tempdir()?;
        let wal = scratch.path().join("state.wal");
        let mut service = RuntimeService::open(&wal, &setup, 8).map_err(anyhow::Error::msg)?;
        let mut engine = Timed {
            inner: native(&wasm, &setup)?,
            entered: Instant::now(),
            left: Instant::now(),
        };
        let mut adapter = adapter()?;
        let mut out = OpenOptions::new().write(true).create_new(true).open(out)?;
        let origin = Instant::now();
        for index in 0..steps {
            std::thread::sleep(
                (origin + PERIOD * index as u32).saturating_duration_since(Instant::now()),
            );
            let logical_time = index as u64 * 1_000;
            ensure!(
                adapter.send(
                    &cbor(
                        &json!({"type":"health","body":{"state":"ready","clock":logical_time,
                        "pending":0,"correlation_id":"6".repeat(32)}})
                    )
                    .map_err(anyhow::Error::msg)?,
                    logical_time,
                ) == 0,
                "fixture adapter heartbeat refused"
            );
            // Drain health replies: the adapter's output queue holds 128 frames.
            while adapter.pop().is_some() {}
            let context = json!({"trace_id":"55555555555555555555555555555555","seed":7,
                "logical_time":logical_time,"budgets":setup["manifest"]["budgets"],
                "grants":["expression.set_expression"],"boundary":[]});
            let event = json!({"source":OWNER,"kind":"sensor.tick","seq":index,"logical_time":logical_time,
                "payload":{},"correlation_id":"44444444444444444444444444444444"});
            let want = expected(index);
            let id = format!("{:032x}", index + 1);

            let started = Instant::now();
            // With receipts, the previous outcome already queued this wake.
            if !receipts || index == 0 {
                service.enqueue(event).map_err(anyhow::Error::msg)?;
            }
            let enqueued = Instant::now();
            let result = service
                .run_next(&context, &mut engine)
                .map_err(anyhow::Error::msg)?
                .ok_or_else(|| anyhow::anyhow!("missing step"))?;
            let ran = Instant::now();
            let record = &result["journal"];
            ensure!(
                record["status"] == "committed" && record["actions"] == json!([want]),
                "step {index}: guest did not commit the expected effect"
            );
            let bytes = service
                .prepare_dispatch(&adapter, &id, logical_time)
                .map_err(anyhow::Error::msg)?;
            let envelope: Value = coglet_types::decode("surface-message", &bytes)
                .map_err(anyhow::Error::msg)?
                .deserialized()
                .map_err(anyhow::Error::msg)?;
            let mut observed = envelope["body"]["action"].clone();
            observed["deadline"] = want["deadline"].clone();
            ensure!(
                envelope["type"] == "act" && observed == want,
                "step {index}: adapter effect differs"
            );
            let dispatched = Instant::now();
            if receipts {
                let correlation = &want["correlation_id"];
                service
                    .record_surface_accept(
                        &adapter,
                        &json!({"id":id,"correlation_id":correlation,"accepted":true}),
                        logical_time,
                    )
                    .map_err(anyhow::Error::msg)?;
                let outcome = json!({"source":SURFACE,"kind":"action.outcome","seq":index + 1,
                    "logical_time":logical_time,"correlation_id":correlation,
                    "payload":{"id":id,"correlation_id":correlation,"status":"succeeded","result":{}}});
                ensure!(
                    service
                        .record_surface_outcome(&adapter, &outcome, logical_time)
                        .map_err(anyhow::Error::msg)?,
                    "step {index}: outcome ignored"
                );
            }
            let completed = Instant::now();

            let mut row = json!({"format":"step-history-v1","run_id":run_id,"source_commit":commit,
                "host":host,"sample_index":index,
                "step_ns":ns(completed - started)?,
                "enqueue_ns":ns(enqueued - started)?,
                "before_guest_ns":ns(engine.entered - enqueued)?,
                "guest_ns":ns(engine.left - engine.entered)?,
                "after_guest_ns":ns(ran - engine.left)?,
                "dispatch_ns":ns(dispatched - ran)?,
                "wal_bytes":fs::metadata(&wal)?.len(),
                "state_hash":record["output_hash"]});
            if receipts {
                row["receipts_ns"] = json!(ns(completed - dispatched)?);
            }
            serde_json::to_writer(&mut out, &row)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
        out.sync_all()?;
        eprintln!("step_history_probe: {steps} steps; effects checked");

        let records = service.records().to_vec();
        ensure!(records.len() == steps, "partial run");
        drop(service);
        let started = Instant::now();
        let reopened = RuntimeService::open(&wal, &setup, 8).map_err(anyhow::Error::msg)?;
        eprintln!(
            "step_history_probe: reopen {} ms",
            started.elapsed().as_millis()
        );
        ensure!(
            reopened.records() == records,
            "durable journal differs on reopen"
        );
        drop(reopened);
        let started = Instant::now();
        let actual = Runtime::from_fixture(&setup)
            .map_err(anyhow::Error::msg)?
            .replay(&records, &mut native(&wasm, &setup)?)
            .map_err(anyhow::Error::msg)?;
        ensure!(
            actual.len() == steps
                && actual
                    .iter()
                    .zip(&records)
                    .all(|(hash, r)| r["output_hash"] == hash.as_str()),
            "replay differs"
        );
        eprintln!(
            "step_history_probe: replay {} ms; reopen and replay passed",
            started.elapsed().as_millis()
        );
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn history_longer_than_the_frozen_probe_commits_and_replays() {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("history.jsonl");
            super::run(&out, 130, false).unwrap();
            let rows = std::fs::read_to_string(out).unwrap();
            assert_eq!(rows.lines().count(), 130);
        }

        #[test]
        fn returned_receipts_drive_the_next_step_and_replay() {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("history.jsonl");
            super::run(&out, 30, true).unwrap();
            let rows = std::fs::read_to_string(out).unwrap();
            assert_eq!(rows.lines().count(), 30);
        }
    }
}

#[cfg(feature = "native-engine")]
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let receipts = args.len() == 3 && args[2] == "receipts";
    anyhow::ensure!(
        args.len() == 2 || receipts,
        "usage: step_history_probe OUT.jsonl STEPS [receipts]"
    );
    history::run(args[0].as_ref(), args[1].parse()?, receipts)
}

#[cfg(not(feature = "native-engine"))]
fn main() {
    eprintln!("step_history_probe requires --features native-engine");
    std::process::exit(2);
}
