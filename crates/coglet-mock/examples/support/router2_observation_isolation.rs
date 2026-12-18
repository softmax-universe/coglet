//! Native local-2 negative matrix. Every refusal is produced by the real Service;
//! no reply or receiver callback is synthesized by this fixture.
use super::{Error, NOW, backend::Backend, handler_trace};
use coglet_hub::operator::{
    PeerIdentity, Request,
    server::{Handler, Reply},
    service::{ObservationMapping, ObservationPolicy, Service},
};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

/// A logical, all-table snapshot, not SQLite file bytes (which omit live WAL).
/// Preserve storage types, duplicate rows and all schema objects in one read tx.
fn sql_snapshot(path: &Path) -> Result<Value, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("BEGIN")?;
    let names: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut tables = serde_json::Map::new();
    for name in names {
        let escaped = name.replace('"', "\"\"");
        let mut q = db.prepare(&format!("SELECT * FROM \"{escaped}\""))?;
        let columns = q.column_count();
        let mut rows = q.query([])?;
        let mut data = Vec::new();
        while let Some(row) = rows.next()? {
            let mut cells = Vec::new();
            for col in 0..columns {
                cells.push(match row.get_ref(col)? {
                    ValueRef::Null => json!(["null"]),
                    ValueRef::Integer(v) => json!(["integer", v.to_string()]),
                    ValueRef::Real(v) => json!(["real", v.to_bits().to_string()]),
                    ValueRef::Text(v) => json!(["text", hex::encode(v)]),
                    ValueRef::Blob(v) => json!(["blob", hex::encode(v)]),
                });
            }
            data.push(json!(cells));
        }
        data.sort_by_key(Value::to_string);
        tables.insert(name, json!(data));
    }
    let schema: Vec<Value> = db
        .prepare("SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY type,name")?
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?
            ]))
        })?
        .collect::<Result<_, _>>()?;
    Ok(json!({"schema":schema,"tables":tables}))
}

async fn denied(
    service: &Service,
    uid: u32,
    request: Value,
    db: &Path,
    wal: &Path,
    trace: &handler_trace::Trace,
    label: &str,
) -> Result<(), Error> {
    // Baseline AFTER trusted policy/grant configuration. Setup is allowed to
    // mutate authority; refusal itself must consume no ID, receipt, quota or row.
    let sql = sql_snapshot(db)?;
    let original = std::fs::read(wal)?;
    let callbacks = trace.snapshot();
    let request = Request::parse(&serde_json::to_vec(&request)?)?;
    let reply = service
        .admit(
            PeerIdentity {
                uid,
                gid: None,
                pid: None,
            },
            request,
        )
        .await?;
    if !matches!(&reply, Reply::Rejected(_)) {
        return Err(format!("{label}: not a typed sender-side refusal").into());
    }
    let response = reply
        .response(tokio::time::Instant::now() + Duration::from_secs(8))
        .await?;
    if response["error"]["code"] != "permission_denied"
        || !response["receipt"].is_null()
        || !response["result"].is_null()
    {
        return Err(format!("{label}: unexpected refusal {response}").into());
    }
    if trace.snapshot() != callbacks {
        return Err(format!("{label}: refusal entered actual DeviceHandler").into());
    }
    if std::fs::read(wal)? != original || sql_snapshot(db)? != sql {
        return Err(format!("{label}: refusal changed original WAL or SQL state").into());
    }
    eprintln!(
        "native observation isolation: {label}: permission_denied; callbacks/WAL/all SQL unchanged"
    );
    Ok(())
}

pub async fn verify(
    router: &Backend,
    steps: &[Value],
    wal: &Path,
    trace: &handler_trace::Trace,
    actor: &str,
) -> Result<(), Error> {
    // Derive the requests from neutral positive input, not observed replies.
    let find = |op: &str| -> Result<Value, Error> {
        steps
            .iter()
            .filter_map(|s| s.get("send"))
            .find(|r| r["version"] == "local-2" && r["op"] == op)
            .cloned()
            .ok_or_else(|| format!("missing neutral {op}").into())
    };
    let read = find("manage.read")?;
    let tail = find("manage.tail_log")?;
    let device = read["params"]["device"].as_str().ok_or("device")?;
    let target = read["params"]["target"].as_str().ok_or("target")?;
    let db = router.state_path().join("kernel.db");
    let mut original_sql = sql_snapshot(&db)?;
    let audit_high: i64 = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)?
        .query_row("SELECT coalesce(max(id),0) FROM audit", [], |r| r.get(0))?;
    let mut serial = 0xe0u8;
    let mut fresh = |base: &Value| {
        let mut request = base.clone();
        request["operation_id"] = json!(hex::encode([serial; 16]));
        serial += 1;
        request
    };
    let policy = |reads: bool, tails: bool| ObservationPolicy {
        uid: 1000,
        actor: actor.into(),
        quota_bytes: 16 * 1024 * 1024,
        max_workers: 2,
        mappings: vec![ObservationMapping {
            device: device.into(),
            target: target.into(),
            read_paths: if reads {
                vec!["/data/count".into()]
            } else {
                vec![]
            },
            tail: tails,
            max_expires_unix_s: NOW + 1000,
        }],
    };
    for (reads, tails, base, label) in [
        (true, false, &tail, "read mapping cannot tail"),
        (false, true, &read, "tail mapping cannot read"),
    ] {
        let service = Service::unprovisioned(router.kernel().clone())
            .with_observation(1000, policy(reads, tails))?;
        service.attach(
            router
                .session(device.parse()?)
                .await
                .ok_or("missing observation Session")?,
        )?;
        service.provision_observation().await?;
        denied(&service, 1000, fresh(base), &db, wal, trace, label).await?;
    }
    // Restore the full mapping before testing orthogonal dimensions. Provisioning
    // is real policy setup, deliberately outside each no-side-effect baseline.
    let service = Service::unprovisioned(router.kernel().clone())
        .with_observation(1000, policy(true, true))?;
    service.attach(
        router
            .session(device.parse()?)
            .await
            .ok_or("missing observation Session")?,
    )?;
    service.provision_observation().await?;
    for path in [
        "/data/private",
        "/data/count/child",
        "@step/0",
        "/logs/events.jsonl",
    ] {
        let mut request = fresh(&read);
        request["params"]["read"]["path"] = json!(path);
        denied(
            &service,
            1000,
            request,
            &db,
            wal,
            trace,
            &format!("exact path {path}"),
        )
        .await?;
    }
    for base in [&read, &tail] {
        denied(&service, 1001, fresh(base), &db, wal, trace, "foreign UID").await?;
        let mut request = fresh(base);
        request["params"]["target"] = json!(format!(
            "coglet:{}",
            iroh::SecretKey::from_bytes(&[9; 32]).public()
        ));
        denied(&service, 1000, request, &db, wal, trace, "foreign target").await?;
        let mut request = fresh(base);
        request["params"]["device"] =
            json!(iroh::SecretKey::from_bytes(&[9; 32]).public().to_string());
        denied(&service, 1000, request, &db, wal, trace, "foreign device").await?;
    }
    // Trusted fixture-only SQL mutation removes one exact authority intersection
    // at a time; the other method remains granted. Never change production code.
    let authority = Connection::open(&db)?;
    for (table, column) in [
        ("proto_grants", "generation"),
        ("proto_scopes", "generation"),
    ] {
        for (method, base) in [("manage.read", &read), ("manage.tail_log", &tail)] {
            let filter = if table == "proto_scopes" {
                " AND actor=?4 AND ticket=''"
            } else {
                " AND ?4=?4"
            };
            let select = format!(
                "SELECT {column} FROM {table} WHERE peer=?1 AND method=?2 AND target=?3{filter}"
            );
            let args = rusqlite::params![device, method, target, actor];
            let generation: String = authority.query_row(&select, args, |r| r.get(0))?;
            let update = format!(
                "UPDATE {table} SET {column}=?5 WHERE peer=?1 AND method=?2 AND target=?3{filter}"
            );
            if authority.execute(
                &update,
                rusqlite::params![device, method, target, actor, "999"],
            )? != 1
            {
                return Err("exact observation authority mutation did not select one row".into());
            }
            let result = denied(
                &service,
                1000,
                fresh(base),
                &db,
                wal,
                trace,
                &format!("exact {table} {method} generation"),
            )
            .await;
            authority.execute(
                &update,
                rusqlite::params![device, method, target, actor, generation],
            )?;
            result?;
        }
    }
    for table in ["proto_grants", "proto_scopes"] {
        for (method, base) in [("manage.read", &read), ("manage.tail_log", &tail)] {
            let filter = if table == "proto_scopes" {
                " AND actor=?4 AND ticket=''"
            } else {
                " AND ?4=?4"
            };
            let predicate = format!("peer=?1 AND method=?2 AND target=?3{filter}");
            let mut q = authority.prepare(&format!("SELECT * FROM {table} WHERE {predicate}"))?;
            let columns = q.column_count();
            let saved: Vec<rusqlite::types::Value> = q
                .query_row(rusqlite::params![device, method, target, actor], |r| {
                    (0..columns).map(|c| r.get(c)).collect()
                })?;
            drop(q);
            if authority.execute(
                &format!("DELETE FROM {table} WHERE {predicate}"),
                rusqlite::params![device, method, target, actor],
            )? != 1
            {
                return Err("exact method removal did not select one authority row".into());
            }
            let result = denied(
                &service,
                1000,
                fresh(base),
                &db,
                wal,
                trace,
                &format!("missing exact {table} {method}; other method still granted"),
            )
            .await;
            let placeholders = vec!["?"; columns].join(",");
            authority.execute(
                &format!("INSERT INTO {table} VALUES({placeholders})"),
                rusqlite::params_from_iter(saved),
            )?;
            result?;
        }
    }
    let mut restored = sql_snapshot(&db)?;
    // Replacing a protected policy legitimately audits a zero-row purge. Every
    // denial above still compares ALL SQL, including audit, after its setup.
    let before_audit = original_sql["tables"]
        .as_object_mut()
        .ok_or("tables")?
        .remove("audit")
        .ok_or("audit")?;
    let after_audit = restored["tables"]
        .as_object_mut()
        .ok_or("tables")?
        .remove("audit")
        .ok_or("audit")?;
    let before_rows = before_audit.as_array().ok_or("audit rows")?;
    let after_rows = after_audit.as_array().ok_or("audit rows")?;
    if after_rows.len() != before_rows.len() + 3
        || !before_rows.iter().all(|row| after_rows.contains(row))
    {
        return Err("policy setup changed historical audit or unexpected row count".into());
    }
    let added: Vec<String> = authority
        .prepare("SELECT record FROM audit WHERE id>?1 ORDER BY id")?
        .query_map([audit_high], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let expected = json!({"method":"operator.attach_purge","uid":1000,"device":device,"target":target,"rows":0});
    if added.len() != 3
        || added
            .iter()
            .any(|r| serde_json::from_str::<Value>(r).ok().as_ref() != Some(&expected))
    {
        return Err("policy setup audit differed from three exact zero-row purges".into());
    }
    if restored != original_sql {
        return Err("observation isolation did not restore original policy/authority state".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_table_snapshot_sees_live_sqlite_wal_and_restoration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("oracle.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE arbitrary(v); INSERT INTO arbitrary VALUES(X'00ff');").unwrap();
        let before = sql_snapshot(&path).unwrap();
        db.execute_batch("INSERT INTO arbitrary VALUES('extra')")
            .unwrap();
        assert_ne!(sql_snapshot(&path).unwrap(), before);
        db.execute_batch("DELETE FROM arbitrary WHERE typeof(v)='text'")
            .unwrap();
        assert_eq!(sql_snapshot(&path).unwrap(), before);
        db.execute_batch("CREATE TABLE unexpected(v)").unwrap();
        assert_ne!(sql_snapshot(&path).unwrap(), before);
    }
}
