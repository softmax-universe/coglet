//! Local supervisor tool, not a surface/hub operation or a production service.
use coglet_runtime::{NativeEngine, Runtime};
use serde_json::Value;
use std::io::{Read, Write};

pub fn run() -> Result<(), String> {
    const MAX: u64 = 32 * 1024 * 1024;
    let mut raw = Vec::new();
    std::io::stdin()
        .take(MAX + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > MAX {
        return Err("sandbox request exceeds 32 MiB".into());
    }
    let request: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let (runtime_bytes, stack_bytes) = native_resources(&request)?;
    let setup = &request["setup"];
    let mut runtime = Runtime::from_fixture(setup)?;
    let code = hex::decode(
        setup["initial_files"]["/code/bin/step.wasm"]
            .as_str()
            .ok_or("missing code")?,
    )
    .map_err(|e| e.to_string())?;
    let mut engine = NativeEngine::new(
        code,
        &setup["manifest"]["budgets"],
        runtime_bytes,
        stack_bytes,
    )?;
    let inputs = request["inputs"].as_array().ok_or("missing inputs")?;
    if inputs.is_empty() || inputs.len() > 1024 {
        return Err("sandbox requires 1..1024 steps".into());
    }
    for input in inputs {
        let mut input = input.clone();
        input["previous"] = runtime
            .records()
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        runtime.step(&input, &mut engine)?;
    }
    let trace = runtime.export_trace(&inputs[0]["trace_id"])?;
    let raw = serde_json::to_vec(&trace).map_err(|e| e.to_string())?;
    if raw.len() > 64 * 1024 * 1024 {
        return Err("sandbox trace exceeds 64 MiB".into());
    }
    std::io::stdout().write_all(&raw).map_err(|e| e.to_string())
}

fn native_resources(request: &Value) -> Result<(u32, u32), String> {
    // Trusted-local reproduction only, not a publication policy or activation
    // permission. Keep the historical default; large compiled smoke runs must
    // name and retain this exact finite resource selection with their evidence.
    match request.get("native_resources") {
        None => Ok((16 * 1024 * 1024, 64 * 1024)),
        Some(value) => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Resources {
                runtime_bytes: u32,
                stack_bytes: u32,
            }
            let resources: Resources =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            if resources.runtime_bytes != 32 * 1024 * 1024 || resources.stack_bytes != 256 * 1024 {
                return Err("unqualified sandbox resource selection".into());
            }
            Ok((resources.runtime_bytes, resources.stack_bytes))
        }
    }
}

#[test]
fn sandbox_resources_are_explicit_closed_and_do_not_change_default() {
    use serde_json::json;
    assert_eq!(
        native_resources(&json!({})).unwrap(),
        (16 * 1024 * 1024, 64 * 1024)
    );
    let valid = json!({"native_resources":{"runtime_bytes":33554432,"stack_bytes":262144}});
    assert_eq!(native_resources(&valid).unwrap(), (33554432, 262144));
    for value in [
        Value::Null,
        json!({}),
        json!({"runtime_bytes":33554432,"stack_bytes":262145}),
        json!({"runtime_bytes":33554433,"stack_bytes":262144}),
        json!({"runtime_bytes":true,"stack_bytes":262144}),
        json!({"runtime_bytes":33554432.0,"stack_bytes":262144}),
        json!({"runtime_bytes":33554432,"stack_bytes":262144,"extra":1}),
    ] {
        assert!(native_resources(&json!({"native_resources":value})).is_err());
    }
}
