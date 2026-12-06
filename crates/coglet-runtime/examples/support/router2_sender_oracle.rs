//! Independently reopened read-only SQL observer for actual client sender custody.
//! Expectations are neutral input requests, never observed sender replies.
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};
type Error = Box<dyn std::error::Error + Send + Sync>;
pub fn verify(path: &Path, requests: &[Value]) -> Result<(), Error> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut expected = BTreeMap::new();
    for request in requests {
        if !matches!(
            request["method"].as_str(),
            Some("manage.write" | "manage.pause" | "manage.step" | "hub.inbox" | "hub.cancel")
        ) {
            continue;
        }
        let key = (
            request["target"].as_str().ok_or("target")?.to_owned(),
            request["correlation_id"].as_str().ok_or("id")?.to_owned(),
        );
        if let Some(original) = expected.insert(key, request.clone()) {
            if original != *request {
                return Err("conflicting neutral sender expectation".into());
            }
        }
    }
    let mut actual = BTreeMap::new();
    let mut query = db.prepare(
        "SELECT target,id,uid,request,intent,attempted FROM client_deliveries ORDER BY target,id",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let target: String = row.get(0)?;
        let id: String = row.get(1)?;
        let uid: u32 = row.get(2)?;
        let request: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        let intent: Value = serde_json::from_str(&row.get::<_, String>(4)?)?;
        let attempted: u32 = row.get(5)?;
        let mut expected_intent = request.clone();
        expected_intent
            .as_object_mut()
            .ok_or("request object")?
            .remove("timeout_ms");
        if uid != 1000 || attempted != 1 || intent != expected_intent {
            return Err("sender permanent custody metadata differs".into());
        }
        actual.insert((target, id), request);
    }
    if actual != expected {
        return Err(format!(
            "sender retained original requests differ: {actual:?} != {expected:?}"
        )
        .into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_original_sender_custody_rejects_missing_extra_or_substituted_rows() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE client_deliveries(target TEXT,id TEXT,uid INTEGER,request TEXT,intent TEXT,attempted INTEGER)").unwrap();
        let request = json!({"method":"manage.write","target":"original-target","correlation_id":"original-id",
            "params":{"actor":"original-actor","ticket":"original-ticket"},"timeout_ms":2000});
        let mut intent = request.clone();
        intent.as_object_mut().unwrap().remove("timeout_ms");
        let expected = vec![request.clone()];
        assert!(
            verify(&path, &expected).is_err(),
            "missing original must fail"
        );
        db.execute(
            "INSERT INTO client_deliveries VALUES(?1,?2,1000,?3,?4,1)",
            rusqlite::params![
                "original-target",
                "original-id",
                request.to_string(),
                intent.to_string()
            ],
        )
        .unwrap();
        verify(&path, &expected).unwrap();
        for statement in [
            "UPDATE client_deliveries SET uid=1001",
            "UPDATE client_deliveries SET attempted=0",
            "UPDATE client_deliveries SET id='replacement-id'",
            "UPDATE client_deliveries SET target='replacement-target'",
            "UPDATE client_deliveries SET intent='{}'",
            "UPDATE client_deliveries SET request='{}'",
        ] {
            db.execute_batch(statement).unwrap();
            assert!(
                verify(&path, &expected).is_err(),
                "accepted corruption {statement}"
            );
            db.execute("UPDATE client_deliveries SET target=?1,id=?2,uid=1000,request=?3,intent=?4,attempted=1",
                rusqlite::params!["original-target","original-id",request.to_string(),intent.to_string()]).unwrap();
            verify(&path, &expected).unwrap();
        }
        let mut changed = request.clone();
        changed["params"]["actor"] = json!("borrowed-actor");
        assert!(verify(&path, &[changed]).is_err());
        let mut changed = request.clone();
        changed["params"].as_object_mut().unwrap().remove("ticket");
        assert!(verify(&path, &[changed]).is_err());
        db.execute_batch("INSERT INTO client_deliveries SELECT target,'extra-id',uid,request,intent,attempted FROM client_deliveries").unwrap();
        assert!(
            verify(&path, &expected).is_err(),
            "extra delivery must fail"
        );
        db.execute("DELETE FROM client_deliveries WHERE id='extra-id'", [])
            .unwrap();
        verify(&path, &expected).unwrap();
    }
}
