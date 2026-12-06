//! Read-only original dispatch custody oracle after the real installed hub exits.
//! This proves installed NONPRIVATE wiring, not private/provider execution.
pub fn assert_retired(db: &std::path::Path, role: &str, request: &str, kind: &str) {
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    let db = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap();
    let (corr,attempt,route):(String,u32,String)=db.query_row(
        "SELECT m.corr,m.attempts,p.request_json FROM work_router_msgs m JOIN peering_outbound p ON p.correlation_id=m.corr WHERE m.role=?1 AND m.request=?2 AND m.kind=?3 AND m.state='accepted'",
        rusqlite::params![role,request,kind],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    let route: Value = serde_json::from_str(&route).unwrap();
    let purpose = json!({"purpose":"installed-work-dispatch-publication-v1", "role":if role=="origin"{"Origin"}else{"Executor"},
        "request":request,"correlation":corr,"kind":kind,"attempt":attempt,"route":route,"offset":0});
    let custody = hex::encode(Sha256::digest(
        coglet_proto::wire::encode(&purpose).unwrap(),
    ));
    let (count, active): (i64, i64) = db
        .query_row(
            "SELECT count(*),coalesce(sum(active),0) FROM proto_publications WHERE custody=?1",
            [custody],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        count, 1,
        "actual installed original dispatch never registered (or was duplicated)"
    );
    assert_eq!(active, 0, "installed transport has not retired");
}
