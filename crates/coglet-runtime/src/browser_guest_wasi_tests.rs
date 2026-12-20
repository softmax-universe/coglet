//! Focused SDK/WASI execution only. Synthetic inbox data is not authenticated
//! browser custody, registration, native enrollment, or an installed return path.
use super::*;
use coglet_types::browser_work::{BROWSER_PIN, BrowserBinding, INTENT_PIN};
use std::collections::BTreeMap;
fn event(source: &str, kind: &str, seq: u64, payload: Value, corr: &str) -> Value {
    json!({"source":source,"kind":kind,"seq":seq,"logical_time":seq*100,"payload":payload,"correlation_id":corr})
}
fn execute(
    code: &[u8],
    files: BTreeMap<String, String>,
    events: Value,
    step: u64,
    owner: &str,
) -> StepHost {
    let budgets = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000_000,
        "memory_pages":1024,"host_bytes":64_000_000,"wall_time_us":20_000_000,"max_events":16});
    let inputs = json!({"budgets":budgets,"events":events,"step":step,"logical_time":step*100,"seed":7,
        "coglet":owner,"grants":["browser.open","browser.keep","intent.complete"]});
    let mut host = StepHost::new(
        crate::Snapshot::new(files).unwrap(),
        Default::default(),
        &inputs,
        crate::ContractProfile::Surface01,
    );
    let mut engine =
        NativeEngine::new(code.into(), &budgets, 128 * 1024 * 1024, 256 * 1024).unwrap();
    engine.admit(&inputs, &host).unwrap();
    let result = engine.execute(&inputs, &mut host).unwrap();
    assert!(
        result.failure.is_none(),
        "actual compiled guest failed: {:?}",
        result.failure
    );
    assert!(host.logs.is_empty());
    host
}
#[test]
#[ignore = "requires COGLET_BROWSER_WORK_WASM built from this checkout; SDK execution only"]
fn compiled_browser_guest_reads_large_inbox_and_seeks_later_receipt() {
    let code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM")
            .expect("explicit compiled guest path required"),
    )
    .unwrap();
    let owner = format!("coglet:{}", "a".repeat(64));
    let router = format!("surface:{}", "b".repeat(64));
    let adapter = format!("surface:{}", "c".repeat(64));
    let corr = "d".repeat(32);
    let binding = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: owner.clone(),
        wasm_sha256: digest(&code),
        browser_adapter: adapter.clone(),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    let config = json!({"binding":binding,"router_source":router,"owner":format!("coglet:{}","e".repeat(64)),"origins":["https://example.com"]});
    let assignment = event(
        &router,
        "intent.assign",
        1,
        json!({"request":"1".repeat(32),"owner":config["owner"],"executor":owner,
        "turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":1_000_000,"kind":"do","app":"browser","text":"open https://example.com/"}),
        &corr,
    );
    let files = BTreeMap::from([
        ("/code/bin/step.wasm".into(), hex::encode(&code)),
        (
            "/code/browser-work/config.json".into(),
            hex::encode(serde_json::to_vec(&config).unwrap()),
        ),
    ]);
    let first = execute(&code, files, json!([assignment]), 1, &owner);
    assert_eq!(first.actions.len(), 1);
    assert_eq!(first.actions[0]["capability"], "browser.open");
    let open_id = first.actions[0]["id"].clone();
    let nodes: Vec<_> = (0..512)
        .map(|i| {
            json!({"ref":i.to_string(),"role":"paragraph","name":"x".repeat(256),
        "value":"CANARY".repeat(170),"interactive":false,"disabled":false})
        })
        .collect();
    let result = json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/","nodes":nodes,"title":"fixture","truncated":false});
    crate::TrustedExtensionCatalog::from_pinned_bytes(
        include_bytes!("../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json"),
        BROWSER_PIN,
    )
    .unwrap()
    .check("browser.open", "action", true, &result)
    .unwrap();
    let receipt = event(
        &adapter,
        "action.outcome",
        2,
        json!({"id":open_id,"correlation_id":corr,"status":"succeeded","result":result}),
        &corr,
    );
    let line = json!({"id":"4".repeat(32),"index":0,"sender":adapter,"event":receipt});
    let mut inbox = serde_json::to_vec(&line).unwrap();
    inbox.push(b'\n');
    assert!(inbox.len() > 512 * 1024);
    let mut files = first.files.files().clone();
    files.insert("/data/inbox.jsonl".into(), hex::encode(&inbox));
    let wake = event(
        &owner,
        "runtime.inbox",
        3,
        json!({"index":0,"id":"4".repeat(32)}),
        &corr,
    );
    let second = execute(&code, files, json!([wake]), 2, &owner);
    assert_eq!(second.actions.len(), 1);
    assert_eq!(second.actions[0]["capability"], "browser.keep");
    let keep_id = second.actions[0]["id"].clone();
    let receipt = event(
        &adapter,
        "action.outcome",
        4,
        json!({"id":keep_id,"correlation_id":corr,"status":"succeeded","result":{}}),
        &corr,
    );
    let line = json!({"id":"5".repeat(32),"index":1,"sender":adapter,"event":receipt});
    inbox.extend(serde_json::to_vec(&line).unwrap());
    inbox.push(b'\n');
    let mut files = second.files.files().clone();
    files.insert("/data/inbox.jsonl".into(), hex::encode(inbox));
    let wake = event(
        &owner,
        "runtime.inbox",
        5,
        json!({"index":1,"id":"5".repeat(32)}),
        &corr,
    );
    let third = execute(&code, files, json!([wake]), 3, &owner);
    assert_eq!(third.actions.len(), 1);
    assert_eq!(third.actions[0]["capability"], "intent.complete");
    assert_eq!(
        third.actions[0]["args"]["summary"],
        "Opened the requested page."
    );
    assert!(!third.actions[0].to_string().contains("CANARY"));
    let state = hex::decode(&third.files.files()["/data/browser-work.json"]).unwrap();
    assert!(!String::from_utf8(state).unwrap().contains("CANARY"));
}
