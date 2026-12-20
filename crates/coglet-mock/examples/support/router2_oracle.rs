//! Independent read-only observers; never initialize or repair the observed DB.
use coglet_mock::hub::Result;
use coglet_proto::authority::Grant;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

fn open(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

pub fn enrollment(
    path: &Path,
    peer: &str,
    invited_peer: &str,
    enrolled: bool,
    grants: &[Grant],
) -> Result<()> {
    let db = open(path)?;
    let peers = db
        .prepare("SELECT peer FROM proto_peers ORDER BY peer")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected_peers = if enrolled {
        vec![peer.to_owned()]
    } else {
        vec![]
    };
    if peers != expected_peers {
        return Err("durable enrollment peer oracle failed".into());
    }
    let invites = db
        .prepare("SELECT hash,peer,used FROM proto_invites ORDER BY hash")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let token_hash = hex::encode(Sha256::digest("11".repeat(32).as_bytes()));
    if invites != vec![(token_hash, invited_peer.to_owned(), i64::from(enrolled))] {
        return Err("durable one-use invite oracle failed".into());
    }
    let actual = db.prepare("SELECT peer,method,target,expires,generation FROM proto_grants ORDER BY peer,method,target")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut expected = if enrolled {
        grants
            .iter()
            .map(|g| {
                (
                    peer.to_owned(),
                    g.method.clone(),
                    g.target.clone().unwrap_or_default(),
                    g.expires.to_string(),
                    g.generation.to_string(),
                )
            })
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    expected.sort();
    if actual != expected {
        return Err("durable exact enrollment grant oracle failed".into());
    }
    Ok(())
}

pub fn health(path: &Path, peer: &str, metadata: Option<&Value>) -> Result<()> {
    let db = open(path)?;
    let rows = db
        .prepare("SELECT peer,metadata FROM health ORDER BY peer")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let actual = rows
        .into_iter()
        .map(|(p, m)| Ok((p, serde_json::from_str::<Value>(&m)?)))
        .collect::<Result<Vec<_>>>()?;
    let expected = metadata
        .map(|m| vec![(peer.to_owned(), m.clone())])
        .unwrap_or_default();
    if actual != expected {
        return Err("durable health metadata oracle failed".into());
    }
    Ok(())
}

pub fn events(path: &Path, target: &str, payloads: &[Value], audits: &[Value]) -> Result<()> {
    let db = open(path)?;
    let rows = db
        .prepare("SELECT target,event FROM events ORDER BY id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let actual = rows
        .into_iter()
        .map(|(t, e)| Ok((t, serde_json::from_str::<Value>(&e)?)))
        .collect::<Result<Vec<_>>>()?;
    let expected = payloads
        .iter()
        .cloned()
        .map(|e| (target.to_owned(), e))
        .collect::<Vec<_>>();
    if actual != expected {
        return Err("durable event payload/target oracle failed".into());
    }
    let rows = db
        .prepare("SELECT record FROM audit ORDER BY id")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let actual = rows
        .into_iter()
        .map(|r| serde_json::from_str::<Value>(&r))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|r| r["method"] == "hub.events")
        .collect::<Vec<_>>();
    if actual != audits {
        return Err("durable event audit oracle failed".into());
    }
    Ok(())
}

/// Exact durable retry/cursor/source fences from independently selected admitted
/// batches, not reconstructed from observed replies or current database state.
pub fn admission(path: &Path, peer: &str, target: &str, batches: &[Value]) -> Result<()> {
    let db = open(path)?;
    let actual = db
        .prepare("SELECT peer,target,next FROM cursors ORDER BY peer,target")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = batches
        .iter()
        .map(|b| b["offset"].as_u64().unwrap() + b["events"].as_array().unwrap().len() as u64)
        .max();
    let expected = next
        .map(|n| vec![(peer.to_owned(), target.to_owned(), n.to_string())])
        .unwrap_or_default();
    if actual != expected {
        return Err("durable cursor oracle failed".into());
    }
    let actual = db
        .prepare("SELECT peer,target,offset,input,next FROM batches ORDER BY peer,target,offset")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut expected = batches
        .iter()
        .map(|b| {
            let offset = b["offset"].as_u64().unwrap();
            let encoded = coglet_proto::wire::encode(&b["events"])?;
            Ok((
                peer.to_owned(),
                target.to_owned(),
                offset.to_string(),
                encoded,
                (offset + b["events"].as_array().unwrap().len() as u64).to_string(),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    expected.sort();
    if actual != expected {
        return Err("durable batch receipt oracle failed".into());
    }
    let actual = db
        .prepare("SELECT target,source,seq FROM watermarks ORDER BY target,source")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut marks = std::collections::BTreeMap::<String, u64>::new();
    for batch in batches {
        for event in batch["events"].as_array().unwrap() {
            let seq = event["seq"].as_u64().unwrap();
            let mark = marks
                .entry(event["source"].as_str().unwrap().to_owned())
                .or_default();
            *mark = (*mark).max(seq);
        }
    }
    let expected = marks
        .into_iter()
        .map(|(source, seq)| (target.to_owned(), source, seq.to_string()))
        .collect::<Vec<_>>();
    if actual != expected {
        return Err("durable source watermark oracle failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_reject_payload_target_duplicate_and_audit_mutants() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY,target TEXT,event TEXT); CREATE TABLE audit(id INTEGER PRIMARY KEY,record TEXT);").unwrap();
        let event =
            json!({"source":"surface:x","kind":"test.event","seq":0,"payload":{"value":17}});
        let audit = json!({"method":"hub.events","peer":"peer","target":"target","offset":0,"next_offset":1,"outcome":"admitted"});
        db.execute(
            "INSERT INTO events VALUES(1,'target',?1)",
            [event.to_string()],
        )
        .unwrap();
        db.execute("INSERT INTO audit VALUES(1,?1)", [audit.to_string()])
            .unwrap();
        assert!(
            events(
                &path,
                "target",
                std::slice::from_ref(&event),
                std::slice::from_ref(&audit)
            )
            .is_ok()
        );
        for sql in [
            "UPDATE events SET target='foreign'",
            "UPDATE events SET event='{}'",
            "INSERT INTO events SELECT 2,target,event FROM events",
            "DELETE FROM events",
            "UPDATE audit SET record='{}'",
            "DELETE FROM audit",
            "INSERT INTO audit SELECT 2,record FROM audit",
        ] {
            db.execute_batch(sql).unwrap();
            assert!(
                events(
                    &path,
                    "target",
                    std::slice::from_ref(&event),
                    std::slice::from_ref(&audit)
                )
                .is_err(),
                "accepted {sql}"
            );
            db.execute_batch("DELETE FROM events; DELETE FROM audit")
                .unwrap();
            db.execute(
                "INSERT INTO events VALUES(1,'target',?1)",
                [event.to_string()],
            )
            .unwrap();
            db.execute("INSERT INTO audit VALUES(1,?1)", [audit.to_string()])
                .unwrap();
        }
    }

    #[test]
    fn health_rejects_missing_changed_foreign_and_extra_disclosure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("health.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE health(peer TEXT,metadata TEXT)")
            .unwrap();
        let metadata = json!({"device":"peer","queue_depth":0});
        assert!(health(&path, "peer", None).is_ok());
        let reset = || {
            db.execute_batch("DELETE FROM health").unwrap();
            db.execute(
                "INSERT INTO health VALUES('peer',?1)",
                [metadata.to_string()],
            )
            .unwrap();
        };
        reset();
        assert!(health(&path, "peer", Some(&metadata)).is_ok());
        assert!(health(&path, "peer", None).is_err());
        for sql in [
            "DELETE FROM health",
            "UPDATE health SET metadata='{}'",
            "UPDATE health SET peer='foreign'",
            "INSERT INTO health SELECT * FROM health",
        ] {
            db.execute_batch(sql).unwrap();
            assert!(
                health(&path, "peer", Some(&metadata)).is_err(),
                "accepted {sql}"
            );
            reset();
        }
    }

    #[test]
    fn admission_rejects_cursor_batch_and_watermark_mutants() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("admission.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE cursors(peer TEXT,target TEXT,next TEXT); CREATE TABLE batches(peer TEXT,target TEXT,offset TEXT,input BLOB,next TEXT); CREATE TABLE watermarks(target TEXT,source TEXT,seq TEXT);").unwrap();
        assert!(admission(&path, "peer", "target", &[]).is_ok());
        let batch = json!({"offset":0,"events":[{"source":"source","seq":3}]});
        let encoded = coglet_proto::wire::encode(&batch["events"]).unwrap();
        let reset = || {
            db.execute_batch("DELETE FROM cursors; DELETE FROM batches; DELETE FROM watermarks; INSERT INTO cursors VALUES('peer','target','1'); INSERT INTO watermarks VALUES('target','source','3')").unwrap();
            db.execute(
                "INSERT INTO batches VALUES('peer','target','0',?1,'1')",
                [&encoded],
            )
            .unwrap();
        };
        reset();
        assert!(admission(&path, "peer", "target", std::slice::from_ref(&batch)).is_ok());
        for sql in [
            "DELETE FROM cursors",
            "UPDATE cursors SET next='2'",
            "UPDATE cursors SET target='foreign'",
            "DELETE FROM batches",
            "UPDATE batches SET input=X'00'",
            "UPDATE batches SET next='2'",
            "UPDATE batches SET offset='1'",
            "INSERT INTO batches SELECT * FROM batches",
            "DELETE FROM watermarks",
            "UPDATE watermarks SET seq='4'",
            "UPDATE watermarks SET source='foreign'",
        ] {
            db.execute_batch(sql).unwrap();
            assert!(
                admission(&path, "peer", "target", std::slice::from_ref(&batch)).is_err(),
                "accepted {sql}"
            );
            reset();
        }
    }

    #[test]
    fn authority_rejects_partial_atomic_admission_and_expanded_grants() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("authority.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE proto_peers(peer TEXT PRIMARY KEY); CREATE TABLE proto_invites(hash TEXT,peer TEXT,used INTEGER); CREATE TABLE proto_grants(peer TEXT,method TEXT,target TEXT,expires TEXT,generation TEXT);").unwrap();
        let hash = hex::encode(Sha256::digest("11".repeat(32).as_bytes()));
        db.execute("INSERT INTO proto_invites VALUES(?1,'peer',0)", [&hash])
            .unwrap();
        let grant = Grant {
            method: "hub.health".into(),
            target: None,
            expires: 99,
            generation: 0,
        };
        assert!(enrollment(&path, "peer", "peer", false, std::slice::from_ref(&grant)).is_ok());
        db.execute_batch("INSERT INTO proto_peers VALUES('peer'); UPDATE proto_invites SET used=1; INSERT INTO proto_grants VALUES('peer','hub.health','','99','0')").unwrap();
        assert!(enrollment(&path, "peer", "peer", true, std::slice::from_ref(&grant)).is_ok());
        for sql in [
            "DELETE FROM proto_peers",
            "UPDATE proto_invites SET used=0",
            "DELETE FROM proto_grants",
            "UPDATE proto_grants SET method='manage.read'",
            "UPDATE proto_grants SET target='foreign'",
            "UPDATE proto_grants SET expires='100'",
            "UPDATE proto_grants SET generation='1'",
            "INSERT INTO proto_grants VALUES('peer','hub.status','foreign','99','0')",
        ] {
            db.execute_batch(sql).unwrap();
            assert!(
                enrollment(&path, "peer", "peer", true, std::slice::from_ref(&grant)).is_err(),
                "accepted {sql}"
            );
            db.execute_batch("DELETE FROM proto_peers; DELETE FROM proto_grants; UPDATE proto_invites SET used=1; INSERT INTO proto_peers VALUES('peer'); INSERT INTO proto_grants VALUES('peer','hub.health','','99','0')").unwrap();
        }
    }
}
