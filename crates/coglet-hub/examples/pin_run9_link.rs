use coglet_hub::{Store, work_router::WorkLink};
fn main() -> Result<(),Box<dyn std::error::Error>> {
 let db=std::env::args().nth(1).ok_or("database required")?;
 let input=std::env::args().nth(2).ok_or("new isolated link required")?;
 let link:WorkLink=serde_json::from_slice(&std::fs::read(input)?)?;
 if link.origin!="coglet:a27226fb9f6d62a398c77eb3e0d7d659a9ee054b7a9c46ebec22a7e737e231d4" || link.remote_router!="hub:34e6f02fdf6746d9708eadb8b01367708dc50f0a1e23a9e77bf2171f0b9cb9ad" {return Err("not fresh isolated fixture".into())}
 let mut store=Store::open(db)?;
 if std::env::args().nth(3).as_deref()==Some("--revoke") {store.work_router_revoke_link(&link)?;} else {store.work_router_pin_link(&link)?;}
 println!("{{\"fresh_isolated_link_pinned\":true}}"); Ok(())
}
