use coglet_runtime::{RuntimeService, SurfaceSession, SurfaceBinding, TrustedExtensionCatalog, ContractProfile, cbor,digest};
use serde_json::{Value,json};
use std::sync::{Arc,Mutex};
fn main() {
 let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
 let args:Vec<String>=std::env::args().collect();
 let controls:Vec<String>=serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap();
 let mut frames:Vec<Value>=controls.iter().take(2).map(|s|coglet_types::decode_profile(&hex::decode(s).unwrap()).unwrap().deserialized().unwrap()).collect();
 // Offline-only complementary authority; no network/provider/effect transport.
 frames[0]["body"]["entries"].as_array_mut().unwrap().push(json!({"name":"intent.work","reads":[],"actions":["intent.cancel","intent.complete","intent.request"],"events":["intent.assign","intent.report"],"exclusive":[],"schemas":{"intent.cancel":"https://softmax.com/schemas/intent/v1#intent-cancel","intent.complete":"https://softmax.com/schemas/intent/v1#intent-report","intent.request":"https://softmax.com/schemas/intent/v1#intent-request","intent.assign":"https://softmax.com/schemas/intent/v1#intent-request","intent.report":"https://softmax.com/schemas/intent/v1#intent-report"}}));
 for op in ["intent.assign","intent.cancel","intent.complete","intent.report","intent.request"] {frames[1]["body"]["entries"][0]["operations"].as_array_mut().unwrap().push(json!(op));}
 let owner=frames[1]["body"]["entries"][0]["coglet"].as_str().unwrap();
 let cfg:Value=serde_json::from_slice(&std::fs::read(std::path::Path::new(&args[2]).join("runtime.json")).unwrap()).unwrap();
 let binding:Value=serde_json::from_slice(&std::fs::read(std::path::Path::new(&args[2]).join("binding.json")).unwrap()).unwrap();
 let source=binding["surface"].as_str().unwrap().to_owned();
 let mut cats=Vec::new();
 for file in ["spec/catalogs/intent.catalog.v1.json","apps/softmax-mac/Resources/Catalogs/screen.catalog.v1.json","apps/softmax-mac/Resources/Catalogs/overlay.catalog.v1.json"] {let raw=std::fs::read(root.join(file)).unwrap();cats.push(TrustedExtensionCatalog::from_pinned_bytes_with_profile(&raw,&digest(&raw),ContractProfile::Surface02).unwrap());}
 let path=std::path::Path::new(&args[3]); assert!(!path.exists());
 let mut owned=RuntimeService::open_with_catalog(path,&cfg["setup"],128,TrustedExtensionCatalog::compose(cats).unwrap()).unwrap();
 owned.enable_native(serde_json::from_value(cfg["native_schedule"].clone()).unwrap()).unwrap();
 let service=Arc::new(Mutex::new(owned));
 let mut s=SurfaceSession::with_service(SurfaceBinding::new(source.clone(),vec![owner.into()]).unwrap(),service.clone()).unwrap();
 let clock=frames[0]["body"]["clock"].as_u64().unwrap();
 let now=service.lock().unwrap().supervised_now().unwrap();
 let hello=json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.2"]},"clock":clock,"correlation_id":"1".repeat(32)}});
 for frame in std::iter::once(hello).chain(frames) {println!("SEND {} {}",frame["type"],s.send(&cbor(&frame).unwrap(),now)); while s.pop().is_some() {} }
 let event=json!({"type":"event","body":{"source":source,"seq":1,"logical_time":clock+1000,"kind":"speech.start","payload":{"utterance":"a".repeat(32),"position_ms":0},"correlation_id":"2".repeat(32)}});
 let now=service.lock().unwrap().supervised_now().unwrap();
 println!("SPEECH_START {}",s.send(&cbor(&event).unwrap(),now));
 for _ in 0..5 {
  let now=service.lock().unwrap().supervised_now().unwrap();
  println!("PUMP {:?}",s.pump_dispatch(now));
  while let Some(raw)=s.pop() { let frame:Value=coglet_types::decode_profile(&raw).unwrap().deserialized().unwrap(); println!("OUTPUT type={} operation={}",frame["type"],frame["body"]["capability"]); }
 }
 for record in service.lock().unwrap().records(){println!("RECORD status={} failure={} usage={}",record["status"],record["failure"],record["usage"]);}
}
