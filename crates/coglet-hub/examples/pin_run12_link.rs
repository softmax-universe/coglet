use coglet_hub::{Store, work_router::WorkLink};
fn main() -> Result<(),Box<dyn std::error::Error>> {
 let db=std::env::args().nth(1).ok_or("database required")?;
 let input=std::env::args().nth(2).ok_or("new isolated link required")?;
 let link:WorkLink=serde_json::from_slice(&std::fs::read(input)?)?;
 if link.origin!="coglet:aba3e1faee834efe227eaab163235fd44b770ed74ae0b00d45b0f8a49cec81b8" || link.remote_router!="hub:9fdc36bee8ca6259f40602418fff63d23891c27d2c6ce6c25286074ebbdaa2d8" {return Err("not fresh isolated fixture".into())}
 let mut store=Store::open(db)?;
 if std::env::args().nth(3).as_deref()==Some("--revoke") {store.work_router_revoke_link(&link)?;} else {store.work_router_pin_link(&link)?;}
 println!("{{\"fresh_isolated_link_pinned\":true}}"); Ok(())
}
