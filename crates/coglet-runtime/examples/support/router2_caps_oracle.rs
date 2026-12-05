//! Read-only original-state capability-refusal oracle. The known install-only
//! state is independently generated from guest bytes, never from a wire reply.
//! Full SQL storage-class-preserving snapshots and exact WAL bytes must remain
//! unchanged across each refused request. No recovery, copied WAL, writable SQL,
//! shadow receipt, alternate target, or repaired file is accepted as evidence.
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Value, json};
use std::path::Path;
#[allow(dead_code)]
#[path = "router2_native_oracle.rs"]
mod native;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct Baseline {
    wal: Vec<u8>,
    sql: Value,
}

impl Baseline {
    pub fn capture(authority: &Path, wal: &Path, expected: &Value) -> Result<Self, Error> {
        let raw = std::fs::read(wal)?;
        check_install(&native::read_frames(&raw)?, expected)?;
        let sql = sql_snapshot(authority)?;
        // The durable original signed staging operation is present; the snapshot
        // must not be an empty/shadow database that happens to remain unchanged.
        let tables = sql.as_object().ok_or("SQL object")?;
        for name in [
            "proto_patch_operations",
            "proto_patch_audit",
            "proto_scopes",
        ] {
            if tables
                .get(name)
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
            {
                return Err(format!("missing actual prerequisite SQL rows: {name}").into());
            }
        }
        let baseline = Self { wal: raw, sql };
        baseline.mutants(expected)?;
        Ok(baseline)
    }

    pub fn verify(&self, authority: &Path, wal: &Path, expected: &Value) -> Result<(), Error> {
        let raw = std::fs::read(wal)?;
        let sql = sql_snapshot(authority)?;
        self.compare(&raw, &sql)?;
        check_install(&native::read_frames(&raw)?, expected)?;
        Ok(())
    }

    fn compare(&self, wal: &[u8], sql: &Value) -> Result<(), Error> {
        if wal != self.wal {
            return Err("refused start changed original WAL bytes".into());
        }
        if sql != &self.sql {
            return Err("refused start changed original SQL custody".into());
        }
        Ok(())
    }

    fn mutants(&self, expected: &Value) -> Result<(), Error> {
        let frames = native::read_frames(&self.wal)?;
        for (field, value) in [
            ("running", json!(true)),
            ("recovery", json!({"operation_id":"40".repeat(16)})),
            (
                "operations",
                json!({"denied-start":{"receipt":{"state":"applied"}}}),
            ),
        ] {
            let mut m = frames.clone();
            m.last_mut().ok_or("empty WAL")?.state["managed"][field] = value;
            if check_install(&m, expected).is_ok() {
                return Err(format!("accepted lifecycle mutant {field}").into());
            }
        }
        for field in ["step", "files", "unresolved_attempt"] {
            let mut m = frames.clone();
            let runtime = &mut m.last_mut().ok_or("empty WAL")?.state["runtime"];
            runtime[field] = match field {
                "step" => json!(1),
                "files" => json!({"/data/count":"31"}),
                _ => json!({"entered":true}),
            };
            if check_install(&m, expected).is_ok() {
                return Err(format!("accepted guest-effect mutant {field}").into());
            }
        }
        let mut m = frames.clone();
        m.last_mut().ok_or("empty WAL")?.state["managed"]["identity"]["config"]["catalog"] =
            json!([]);
        if check_install(&m, expected).is_ok() {
            return Err("accepted weakened install admission mutant".into());
        }
        let mut raw = self.wal.clone();
        raw.push(0);
        if self.compare(&raw, &self.sql).is_ok() || native::read_frames(&raw).is_ok() {
            return Err("accepted appended/partial WAL mutant".into());
        }
        // Mutate actual original SQL projections: a removed signed operation,
        // extra false terminal audit, scope alteration, and a new side table.
        for table in [
            "proto_patch_operations",
            "proto_patch_audit",
            "proto_scopes",
        ] {
            let mut sql = self.sql.clone();
            sql[table].as_array_mut().ok_or("table rows")?.clear();
            if self.compare(&self.wal, &sql).is_ok() {
                return Err(format!("accepted SQL deletion mutant {table}").into());
            }
            let mut sql = self.sql.clone();
            sql[table]
                .as_array_mut()
                .ok_or("table rows")?
                .push(json!(["false terminal effect"]));
            if self.compare(&self.wal, &sql).is_ok() {
                return Err(format!("accepted SQL insertion mutant {table}").into());
            }
        }
        let mut sql = self.sql.clone();
        sql["illicit_lifecycle_receipts"] = json!([["40".repeat(16), "applied"]]);
        if self.compare(&self.wal, &sql).is_ok() {
            return Err("accepted hidden SQL receipt mutant".into());
        }
        Ok(())
    }
}

fn check_install(frames: &[native::Frame], expected: &Value) -> Result<(), Error> {
    native::check(frames, expected)?;
    let state = &frames.last().ok_or("empty WAL")?.state;
    let manifest: Value = serde_json::from_slice(&hex::decode(
        expected["code_files"]["manifest.json"]
            .as_str()
            .ok_or("expected manifest bytes")?,
    )?)?;
    if state["runtime"]["initial_setup"]["manifest"] != manifest
        || state["runtime"]["initial_setup"]["initial_files"] != expected["install_files"]
    {
        return Err("retained original setup differs from required signed manifest/files".into());
    }
    let identity = &state["managed"]["identity"];
    for (key, want) in [
        ("initial", &expected["code_revision"]),
        ("live_commit", &expected["code_revision"]),
        ("target", &expected["target"]),
        ("router", &expected["hub"]),
        ("delegation", &expected["delegation"]),
        ("patch", &expected["signed_patch"]),
    ] {
        if &identity[key] != want {
            return Err(format!("original install identity differs: {key}").into());
        }
    }
    let config = &identity["config"];
    let grants = json!({"coglet":expected["target"],"operations":[expected["required_capability"]],"resources":[]});
    if config["catalog"] != expected["catalog"]
        || config["grants"] != grants
        || config["wasm_sha256"] != expected["wasm_sha256"]
    {
        return Err("original capable install policy was weakened".into());
    }
    Ok(())
}

pub fn verify_capable(wal: &Path, expected: &Value) -> Result<(), Error> {
    native::verify(wal, expected)
}

pub fn check_error(reply: &Value) -> Result<(), Error> {
    if reply["type"] != "error" {
        return Ok(());
    }
    let code = reply["error"]["code"]
        .as_str()
        .ok_or("missing error code")?;
    if !matches!(code, "unavailable" | "permission_denied" | "not_found") {
        return Err("unexpected capability case error".into());
    }
    if *reply
        != json!({"type":"error","correlation_id":reply["correlation_id"],
        "error":{"code":code,"message":code,"retryable":code == "unavailable"}})
    {
        return Err("noncanonical/disclosing capability denial".into());
    }
    Ok(())
}

/// Read EVERY original user table in one read transaction, retaining SQLite
/// storage types and byte values. Ordered encoded rows avoid relying on rowid or
/// PRIMARY KEY conventions; schemas are part of the snapshot as well.
fn sql_snapshot(path: &Path) -> Result<Value, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("BEGIN")?;
    let mut schema =
        db.prepare("SELECT name,sql FROM sqlite_master WHERE type='table' ORDER BY name")?;
    let names: Vec<(String, String)> = schema
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut out = serde_json::Map::new();
    let mut schemas = serde_json::Map::new();
    for (name, ddl) in names {
        let escaped = name.replace('"', "\"\"");
        let mut st = db.prepare(&format!("SELECT * FROM \"{escaped}\""))?;
        let columns = st.column_count();
        let mut rows = st.query([])?;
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
        out.insert(name.clone(), json!(data));
        schemas.insert(name, json!(ddl));
    }
    // Include views, indexes and triggers too: no schema-level hidden effect.
    let schema_objects: Vec<Value> = db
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
    out.insert("$schema".into(), json!(schema_objects));
    out.insert("$tables".into(), json!(schemas));
    Ok(json!(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_sql_snapshot_includes_storage_types_and_schema_mutants() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("actual.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE custody(a,b); INSERT INTO custody VALUES (1,x'31');")
            .unwrap();
        let before = sql_snapshot(&path).unwrap();
        assert_eq!(before["custody"][0][0], json!(["integer", "1"]));
        assert_eq!(before["custody"][0][1], json!(["blob", "31"]));
        db.execute_batch("UPDATE custody SET a='1';").unwrap();
        assert_ne!(sql_snapshot(&path).unwrap(), before);
        db.execute_batch("UPDATE custody SET a=1; CREATE TRIGGER hidden AFTER INSERT ON custody BEGIN SELECT 1; END;").unwrap();
        assert_ne!(sql_snapshot(&path).unwrap(), before);
    }
    #[test]
    fn capability_refusal_is_closed_and_non_disclosing() {
        let reply = json!({"type":"error","correlation_id":"40".repeat(16),"error":{"code":"unavailable","message":"unavailable","retryable":true}});
        check_error(&reply).unwrap();
        let mut leaked = reply.clone();
        leaked["error"]["message"] = json!("unknown operation test.echo");
        assert!(check_error(&leaked).is_err());
        let mut false_code = reply;
        false_code["error"]["code"] = json!("permission_denied");
        assert!(check_error(&false_code).is_err());
        let denied = json!({"type":"error","correlation_id":"40".repeat(16),
            "error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
        check_error(&denied).unwrap();
        for (field, value) in [
            ("retryable", json!(true)),
            ("message", json!("missing test.echo")),
            ("details", json!({"capability":"test.echo"})),
        ] {
            let mut bad = denied.clone();
            bad["error"][field] = value;
            assert!(check_error(&bad).is_err());
        }
    }
}
