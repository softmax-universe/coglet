use coglet_hub::{Store, work_router::WorkLink};
fn main() -> Result<(),Box<dyn std::error::Error>> {
 let db=std::env::args().nth(1).ok_or("database required")?;
 let input=std::env::args().nth(2).ok_or("new isolated link required")?;
 let link:WorkLink=serde_json::from_slice(&std::fs::read(input)?)?;
 if link.origin!="coglet:8b8a3b06c9c38194b51c41fca6e481577fe91a15776aa690647ff30732536d70" || link.remote_router!="hub:e9b893fc9af1a9d923015eeff49b8485093f833dcceddea824ab76a10135569b" {return Err("not fresh isolated fixture".into())}
 let mut store=Store::open(db)?;
 if std::env::args().nth(3).as_deref()==Some("--revoke") {store.work_router_revoke_link(&link)?;} else {store.work_router_pin_link(&link)?;}
 println!("{{\"fresh_isolated_link_pinned\":true}}"); Ok(())
}
