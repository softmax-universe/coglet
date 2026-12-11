// One-shot administrative use of the existing immutable WorkLink lifecycle.
use coglet_hub::{Store, work_router::WorkLink};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = std::env::args().nth(1).ok_or("database required")?;
    let body = std::env::args().nth(2).ok_or("retained link body file required")?;
    let link: WorkLink = serde_json::from_slice(&std::fs::read(body)?)?;
    if link.origin != "coglet:05006446c94a342e45eb47d175bb8121e2fe28133a147035a71e6d446fc041d7" {
        return Err("not the isolated Mini origin".into());
    }
    let mut store = Store::open(db)?;
    if std::env::args().nth(3).as_deref() == Some("--revoke") {
        store.work_router_revoke_link(&link)?;
        println!("{{\"isolated_link_revoked\":true}}");
    } else {
        store.work_router_pin_link(&link)?;
        println!("{{\"isolated_link_reactivated\":true}}");
    }
    Ok(())
}
