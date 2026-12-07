use coglet_runtime::{cbor, digest};
use serde_json::{Value, json};

pub fn action(index: u32) -> Value {
    json!({"coglet":format!("coglet:{}", "1".repeat(64)),
        "id":format!("{index:032x}"), "capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},
        "deadline":50_000_000, "correlation_id":format!("{index:032x}")})
}

// No SDK build or external guest binary: this small deterministic module uses
// the production WASI /data interface and ordinary coglet_v0 effect import.
pub fn fixture() -> anyhow::Result<(Value, Vec<u8>)> {
    let mut data = String::new();
    let mut len = None;
    for i in 1..=120 {
        let raw = cbor(&action(i)).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(raw.len() <= 512 && len.is_none_or(|n| n == raw.len()));
        len = Some(raw.len());
        let escaped: String = raw.iter().map(|b| format!("\\{b:02x}")).collect();
        data.push_str(&format!(
            "(data (i32.const {}) \"{escaped}\")\n",
            4096 + (i - 1) * 512
        ));
    }
    let code = wat::parse_str(format!(
        r#"(module
(import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
(import "wasi_snapshot_preview1" "fd_close" (func $close (param i32) (result i32)))
(import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
(memory (export "memory") 2 2)
(data (i32.const 0) "count")
{data}
(func $ok (param $errno i32) local.get $errno if unreachable end)
(func $open_count
 i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 0
 i64.const 66 i64.const 0 i32.const 0 i32.const 80 call $open call $ok)
(func (export "abi_alloc") (param i32) (result i32) i32.const 100000)
(func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
 (local $count i32)
 i32.const 64 i32.const 128 i32.store
 i32.const 68 i32.const 4 i32.store
 call $open_count
 i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $read call $ok
 i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
 i32.const 80 i32.load call $close call $ok
 i32.const 128 i32.load i32.const 1 i32.add local.set $count
 local.get $count i32.const 120 i32.gt_u if unreachable end
 i32.const 128 local.get $count i32.store
 call $open_count
 i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $write call $ok
 i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
 i32.const 80 i32.load call $close call $ok
 i32.const 4096 local.get $count i32.const 1 i32.sub i32.const 512 i32.mul i32.add
 i32.const {} call $emit call $ok
 i32.const 0))"#,
        len.unwrap()
    ))?;
    let mut setup: Value = serde_json::from_str(include_str!("setup.json"))?;
    setup.as_object_mut().unwrap().remove("guest_script");
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
    setup["initial_files"]["/data/count"] = json!(hex::encode(0_u32.to_le_bytes()));
    let bytes = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )?;
    let mut provenance: Value = coglet_types::decode_profile(&bytes)
        .map_err(anyhow::Error::msg)?
        .deserialized()
        .map_err(anyhow::Error::msg)?;
    provenance["rewritten_sha256"] = json!(digest(&code));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).map_err(anyhow::Error::msg)?));
    setup["manifest"]["required_capabilities"] = json!(["expression.set_expression"]);
    setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
    setup["manifest"]["budgets"] = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,
        "compute":1_000_000,"memory_pages":2,"wall_time_us":500_000,
        "max_events":1,"host_bytes":1_000_000});
    setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
    setup["inputs"]["grants"] = json!(["expression.set_expression"]);
    Ok((setup, code))
}
