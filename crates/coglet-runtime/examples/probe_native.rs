use coglet_runtime::{RuntimeService, SurfaceSession, SurfaceBinding, TrustedExtensionCatalog, ContractProfile, cbor,digest};
use serde_json::{Value,json};
use std::sync::{Arc,Mutex};
fn main() {
 let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
 let cases:Value=serde_json::from_slice(&std::fs::read(root.join("conformance/abi/cases.json")).unwrap()).unwrap();
 let mut setup=cases.as_array().unwrap().iter().find(|c|c["name"]=="no-effects").unwrap()["steps"][0]["send"].clone();
 let controls:Vec<String>=serde_json::from_slice(&std::fs::read(std::env::args().nth(1).unwrap()).unwrap()).unwrap();
 let frames:Vec<Value>=controls.iter().map(|s|coglet_types::decode_profile(&hex::decode(s).unwrap()).unwrap().deserialized().unwrap()).collect();
 let owner=frames[1]["body"]["entries"][0]["coglet"].as_str().unwrap();
 let offline=std::env::args().nth(2).unwrap();
 let offline=std::path::Path::new(&offline);
 let cfg:Value=serde_json::from_slice(&std::fs::read(offline.join("runtime.json")).unwrap()).unwrap();
 setup=cfg["setup"].clone();
 let binding:Value=serde_json::from_slice(&std::fs::read(offline.join("binding.json")).unwrap()).unwrap();
 let source=binding["surface"].as_str().unwrap().to_owned();
 let mut cats=Vec::new();
 for file in ["spec/catalogs/intent.catalog.v1.json","apps/softmax-mac/Resources/Catalogs/screen.catalog.v1.json","apps/softmax-mac/Resources/Catalogs/overlay.catalog.v1.json"] {let raw=std::fs::read(root.join(file)).unwrap();cats.push(TrustedExtensionCatalog::from_pinned_bytes_with_profile(&raw,&digest(&raw),ContractProfile::Surface02).unwrap());}
 let d=tempfile::tempdir().unwrap();
 std::fs::copy(offline.join("runtime.wal"),d.path().join("test.wal")).unwrap();
 let snapshot=coglet_runtime::DurableStore::open(&d.path().join("test.wal")).unwrap();
 let state=snapshot.state().unwrap();
 println!("OFFLINE_RUNTIME_STATE keys={:?}",state["runtime"].as_object().unwrap().keys().collect::<Vec<_>>());
 if let Some(a)=state["runtime"]["unresolved_attempt"].as_object() {for (k,v) in a {println!("ATTEMPT_FIELD {k} {}", if ["failure","status","usage","kind"].contains(&k.as_str()) {v.to_string()} else {format!("type={}",if v.is_object(){"object"}else if v.is_array(){"array"}else{"scalar"})});}}
 let run_now=state["runtime"]["unresolved_attempt"]["logical_time"].as_u64().unwrap_or(1000).max(state["runtime"]["time"].as_u64().unwrap_or(1000));
 drop(snapshot);
 let mut owned=RuntimeService::open_with_catalog(&d.path().join("test.wal"),&setup,128,TrustedExtensionCatalog::compose(cats).unwrap()).unwrap();
 for row in owned.records().iter().rev().take(3) {println!("RECENT_RECORD status={} failure={} usage={}",row["status"],row["failure"],row["usage"]);}
 owned.enable_native(serde_json::from_value(cfg["native_schedule"].clone()).unwrap()).unwrap();
 let service=Arc::new(Mutex::new(owned));
 let service_clock=service.clone();
 let mut s=SurfaceSession::with_service(SurfaceBinding::new(source.clone(),vec![owner.into()]).unwrap(),service).unwrap();
 let clock=frames[0]["body"]["clock"].as_u64().unwrap();
 let hello=json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.2"]},"clock":clock,"correlation_id":"1".repeat(32)}});
 for frame in std::iter::once(hello).chain(frames) {println!("{} {}",frame["type"],s.send(&cbor(&frame).unwrap(),run_now)); println!("PUMP {:?}",s.pump_dispatch(run_now)); while s.pop().is_some() {} }
 println!("RECORD_COUNT {}",service_clock.lock().unwrap().records().len());
 let event=json!({"type":"event","body":{"source":source,"seq":18,"logical_time":clock+1000,"kind":"speech.start","payload":{"utterance":"a".repeat(32),"position_ms":0},"correlation_id":"2".repeat(32)}});
 println!("SPEECH_START {}",s.send(&cbor(&event).unwrap(),2000));
}
