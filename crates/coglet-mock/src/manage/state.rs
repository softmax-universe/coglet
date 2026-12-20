//! Independent mock step-boundary store. Never invokes a runtime or guest.
//! Authority's writer is acquired BEFORE this SQLite store for every remote
//! effect. A state/receipt commit precedes the Authority terminal mirror, which
//! can be replayed from the original receipt without reapplying code.
use super::*;
use coglet_proto::{authority::patches::InstallPatch, manage_patch::Patch};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::sync::Mutex;

type Result<T> = std::result::Result<T, String>;
const CAPACITY: i64 = 4096;
const LOG_CAPACITY: u64 = 256 * 1024 * 1024;
const LOG_ENTRY_BYTES: usize = 32768;

#[derive(serde::Serialize)]
struct LogEntry<'a> {
    file_offset: u64,
    hex: String,
    path: &'a str,
}

struct JsonSize(u64);
impl std::io::Write for JsonSize {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| std::io::Error::other("JSON length overflow"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn require_installed(db: &Connection, target: &str) -> Result<()> {
    let installed: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM installed WHERE target=?1)",
            [target],
            |r| r.get(0),
        )
        .map_err(|_| "unavailable")?;
    if installed {
        Ok(())
    } else {
        Err("unavailable".into())
    }
}

pub(super) struct State(Mutex<Connection>);
impl State {
    pub fn open(config: &MockPatchConfig) -> Result<Self> {
        let db = Connection::open(config.quarantine.join("mock-installed.sqlite"))
            .map_err(|_| "unavailable")?;
        crate::sqlite::busy_timeout(&db, std::time::Duration::from_secs(5))
            .map_err(|_| "unavailable")?;
        crate::sqlite::wal_full(&db).map_err(|_| "unavailable")?;
        db.execute_batch("
            CREATE TABLE IF NOT EXISTS binding(id INTEGER PRIMARY KEY CHECK(id=1),hub TEXT NOT NULL,device TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS installed(target TEXT PRIMARY KEY,tree TEXT NOT NULL,generation TEXT NOT NULL,files TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS receipts(target TEXT NOT NULL,id TEXT NOT NULL,intent TEXT NOT NULL,request TEXT NOT NULL,receipt TEXT NOT NULL,PRIMARY KEY(target,id));
            CREATE TABLE IF NOT EXISTS log_files(target TEXT NOT NULL,path TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes>=0),PRIMARY KEY(target,path));
            CREATE TABLE IF NOT EXISTS log_file_data(target TEXT NOT NULL,path TEXT NOT NULL,file_offset INTEGER NOT NULL,data BLOB NOT NULL,PRIMARY KEY(target,path,file_offset));
            CREATE TABLE IF NOT EXISTS log_stream(target TEXT PRIMARY KEY,highwater INTEGER NOT NULL CHECK(highwater>=0),file_bytes INTEGER NOT NULL CHECK(file_bytes>=0));
            CREATE TABLE IF NOT EXISTS log_stream_data(target TEXT NOT NULL,stream_offset INTEGER NOT NULL,data BLOB NOT NULL,PRIMARY KEY(target,stream_offset));")
            .map_err(|_| "unavailable")?;
        db.execute(
            "INSERT OR IGNORE INTO binding VALUES(1,?1,?2)",
            params![config.hub.to_string(), config.device.to_string()],
        )
        .map_err(|_| "unavailable")?;
        let binding: (String, String) = db
            .query_row("SELECT hub,device FROM binding WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|_| "unavailable")?;
        if binding != (config.hub.to_string(), config.device.to_string()) {
            return Err("permission_denied".into());
        }
        Ok(Self(Mutex::new(db)))
    }
    /// Trusted local, stopped-mock boundary only: no guest or Authority calls.
    /// Raw files and immutable JSONL chunks commit together. Nothing rotates or
    /// rewrites the provisioning-lifetime stream. Allocation is entry-bounded;
    /// even SQL never concatenates or reads the complete retained history.
    pub(super) fn append_logs(&self, target: &str, appends: &[(String, Vec<u8>)]) -> Result<()> {
        self.append_logs_bounded(target, appends, LOG_CAPACITY)
    }

    fn append_logs_bounded(
        &self,
        target: &str,
        appends: &[(String, Vec<u8>)],
        capacity: u64,
    ) -> Result<()> {
        let mut db = self.0.lock().map_err(|_| "unavailable")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "unavailable")?;
        require_installed(&tx, target)?;
        tx.execute("INSERT OR IGNORE INTO log_stream VALUES(?1,0,0)", [target])
            .map_err(|_| "unavailable")?;
        let (mut highwater, mut file_bytes): (u64, u64) = tx
            .query_row(
                "SELECT highwater,file_bytes FROM log_stream WHERE target=?1",
                [target],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )
            .map_err(|_| "unavailable")?;
        for (path, bytes) in appends {
            if !path.starts_with("/logs/") || coglet_fs::validate_path(path).is_err() {
                return Err("invalid_argument".into());
            }
            let collision: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM log_files WHERE target=?1 AND path!=?2 AND (substr(path,1,length(?2)+1)=?2||'/' OR substr(?2,1,length(path)+1)=path||'/'))",
                params![target, path], |r| r.get(0)).map_err(|_| "unavailable")?;
            if collision {
                return Err("conflict".into());
            }
            let mut file_offset: u64 = tx
                .query_row(
                    "SELECT bytes FROM log_files WHERE target=?1 AND path=?2",
                    params![target, path],
                    |r| Ok(r.get::<_, i64>(0)? as u64),
                )
                .optional()
                .map_err(|_| "unavailable")?
                .unwrap_or(0);
            tx.execute(
                "INSERT OR IGNORE INTO log_files VALUES(?1,?2,0)",
                params![target, path],
            )
            .map_err(|_| "unavailable")?;
            // Measure escaping without allocating a copy of an arbitrarily long
            // ABI path. Encode only after BOTH durable quotas have admitted it.
            let mut path_size = JsonSize(0);
            serde_json::to_writer(&mut path_size, path).map_err(|_| "unavailable")?;
            for chunk in bytes.chunks(LOG_ENTRY_BYTES) {
                let line_size = (b"{\"file_offset\":,\"hex\":\"\",\"path\":}\n".len() as u64)
                    .checked_add(file_offset.to_string().len() as u64)
                    .and_then(|n| n.checked_add(2 * chunk.len() as u64))
                    .and_then(|n| n.checked_add(path_size.0))
                    .ok_or("resource_exhausted")?;
                let next = highwater
                    .checked_add(line_size)
                    .filter(|n| *n <= capacity)
                    .ok_or("resource_exhausted")?;
                let next_files = file_bytes
                    .checked_add(chunk.len() as u64)
                    .filter(|n| *n <= capacity)
                    .ok_or("resource_exhausted")?;
                // Struct declaration order is the canonical sorted key order.
                let entry = LogEntry {
                    file_offset,
                    hex: hex::encode(chunk),
                    path,
                };
                let mut line = serde_json::to_vec(&entry).map_err(|_| "unavailable")?;
                line.push(b'\n');
                debug_assert_eq!(line.len() as u64, line_size);
                tx.execute(
                    "INSERT INTO log_file_data VALUES(?1,?2,?3,?4)",
                    params![target, path, file_offset as i64, chunk],
                )
                .map_err(|_| "unavailable")?;
                tx.execute(
                    "INSERT INTO log_stream_data VALUES(?1,?2,?3)",
                    params![target, highwater as i64, line],
                )
                .map_err(|_| "unavailable")?;
                file_offset += chunk.len() as u64;
                highwater = next;
                file_bytes = next_files;
            }
            tx.execute(
                "UPDATE log_files SET bytes=?3 WHERE target=?1 AND path=?2",
                params![target, path, file_offset as i64],
            )
            .map_err(|_| "unavailable")?;
        }
        tx.execute(
            "UPDATE log_stream SET highwater=?2,file_bytes=?3 WHERE target=?1",
            params![target, highwater as i64, file_bytes as i64],
        )
        .map_err(|_| "unavailable")?;
        tx.commit().map_err(|_| "unavailable".into())
    }

    /// Caller holds Authority's runtime-boundary writer gate. One SQLite read
    /// snapshot covers the historical-path check, highwater and bounded bytes.
    pub(super) fn sample_logs(
        &self,
        target: &str,
        offset: u64,
        limit: usize,
        read_paths: &[String],
    ) -> Result<(u64, Vec<u8>)> {
        if read_paths.is_empty() {
            return Err("permission_denied".into());
        }
        if limit > LOG_ENTRY_BYTES {
            return Err("invalid_argument".into());
        }
        let mut db = self.0.lock().map_err(|_| "unavailable")?;
        let tx = db.transaction().map_err(|_| "unavailable")?;
        require_installed(&tx, target)?;
        let mut paths = tx
            .prepare("SELECT path FROM log_files WHERE target=?1 AND bytes>0")
            .map_err(|_| "unavailable")?;
        let rows = paths
            .query_map([target], |r| r.get::<_, String>(0))
            .map_err(|_| "unavailable")?;
        for row in rows {
            let path = row.map_err(|_| "unavailable")?;
            if !read_paths
                .iter()
                .any(|grant| grant == &path || (grant.ends_with('/') && path.starts_with(grant)))
            {
                return Err("permission_denied".into());
            }
        }
        let highwater: u64 = tx
            .query_row(
                "SELECT highwater FROM log_stream WHERE target=?1",
                [target],
                |r| Ok(r.get::<_, i64>(0)? as u64),
            )
            .optional()
            .map_err(|_| "unavailable")?
            .unwrap_or(0);
        if offset > highwater {
            return Err("invalid_argument".into());
        }
        let end = offset + (highwater - offset).min(limit as u64);
        let mut out = Vec::with_capacity((end - offset) as usize);
        let mut chunks = tx.prepare(
            "SELECT substr(data,max(?2-stream_offset,0)+1,min(stream_offset+length(data),?3)-max(stream_offset,?2)) FROM log_stream_data WHERE target=?1 AND stream_offset<?3 AND stream_offset+length(data)>?2 ORDER BY stream_offset"
        ).map_err(|_| "unavailable")?;
        let rows = chunks
            .query_map(params![target, offset as i64, end as i64], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .map_err(|_| "unavailable")?;
        for row in rows {
            out.extend_from_slice(&row.map_err(|_| "unavailable")?);
        }
        if out.len() as u64 != end - offset {
            return Err("unavailable".into());
        }
        Ok((highwater, out))
    }

    pub fn installed(&self, target: &str) -> Result<bool> {
        let db = self.0.lock().map_err(|_| "unavailable")?;
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM installed WHERE target=?1)",
            [target],
            |r| r.get(0),
        )
        .map_err(|_| "unavailable".into())
    }
    pub fn vacant(&self, request: &Value) -> Result<()> {
        let db = self.0.lock().map_err(|_| "unavailable")?;
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM receipts WHERE target=?1 AND id=?2)",
                params![text(request, "target")?, text(request, "correlation_id")?],
                |r| r.get(0),
            )
            .map_err(|_| "unavailable")?;
        if exists {
            Err("conflict".into())
        } else {
            Ok(())
        }
    }
    pub fn status(&self, target: &str) -> Result<Value> {
        let db = self.0.lock().map_err(|_| "unavailable")?;
        let row: Option<(String, String)> = db
            .query_row(
                "SELECT tree,generation FROM installed WHERE target=?1",
                [target],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| "unavailable")?;
        let (tree, generation) = match row {
            Some((tree, generation)) => (
                json!(tree),
                json!(generation.parse::<u64>().map_err(|_| "unavailable")?),
            ),
            None => (Value::Null, Value::Null),
        };
        // This finite mock has no scheduler: installation is stopped, and code
        // patches occur at its serialized idle boundary (last step zero).
        Ok(
            json!({"state":"stopped","live_tree":tree,"generation":generation,"step":0,"pending":0,"error":null}),
        )
    }
    pub fn install(
        &self,
        request: &Value,
        proof: &Value,
        patch: &InstallPatch,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Value> {
        let mut db = self.0.lock().map_err(|_| "unavailable")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "unavailable")?;
        gate()?;
        if request["params"]["delegation"] != *proof {
            return Err("permission_denied".into());
        }
        if let Some(receipt) = original(&tx, request)? {
            return Ok(receipt);
        }
        let target = text(request, "target")?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM installed WHERE target=?1)",
                [target],
                |r| r.get(0),
            )
            .map_err(|_| "unavailable")?;
        if exists {
            let (saved,receipt): (String,String) = tx.query_row("SELECT request,receipt FROM receipts WHERE target=?1 AND json_extract(request,'$.method')='hub.install'",[target],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_| "unavailable")?;
            let saved: Value = serde_json::from_str(&saved).map_err(|_| "unavailable")?;
            if intent(&saved)? == intent(request)? {
                return serde_json::from_str(&receipt).map_err(|_| "unavailable".into());
            }
            return Err("conflict".into());
        }
        validate_code(target, &patch.files).map_err(|e| e.code().to_owned())?;
        capacity(&tx)?;
        gate()?;
        tx.execute(
            "INSERT INTO installed VALUES(?1,?2,?3,?4)",
            params![
                target,
                patch.tree,
                patch.generation.to_string(),
                serialize(&patch.files)?
            ],
        )
        .map_err(|_| "unavailable")?;
        let receipt = json!({"operation_id":request["correlation_id"],"state":"applied","step":0,"error":null});
        save(&tx, request, &receipt)?;
        tx.commit().map_err(|_| "unavailable")?;
        Ok(receipt)
    }
    pub fn patch(
        &self,
        hub: EndpointId,
        request: &Value,
        patch: &Patch,
        watermark: u64,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Value> {
        let mut db = self.0.lock().map_err(|_| "unavailable")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "unavailable")?;
        // Original terminal receipt precedes fresh authority/CAS checks. SQL
        // reconciliation may follow an interrupted mirror after revocation.
        if let Some(receipt) = original(&tx, request)? {
            return Ok(receipt);
        }
        capacity(&tx)?;
        let target = text(request, "target")?;
        let (tree, generation, files): (String, String, String) = tx
            .query_row(
                "SELECT tree,generation,files FROM installed WHERE target=?1",
                [target],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| "unavailable")?;
        let files: BTreeMap<String, String> =
            serde_json::from_str(&files).map_err(|_| "unavailable")?;
        let generation = generation.parse::<u64>().map_err(|_| "unavailable")?;
        let candidate = match gate() {
            Ok(_) => patch
                .prepare(
                    &hub.to_string(),
                    target,
                    &files,
                    Some(&tree),
                    watermark.max(generation),
                    |f| validate_code(target, f),
                )
                .map_err(|e| e.code().to_owned()),
            Err(e)
                if matches!(
                    e.as_str(),
                    "permission_denied" | "conflict" | "invalid_argument"
                ) =>
            {
                Err(e)
            }
            Err(e) => return Err(e),
        };
        let receipt = match candidate {
            Ok(candidate) => {
                gate()?;
                tx.execute(
                    "UPDATE installed SET tree=?2,generation=?3,files=?4 WHERE target=?1",
                    params![
                        target,
                        candidate.revision(),
                        candidate.generation().to_string(),
                        serialize(candidate.files())?
                    ],
                )
                .map_err(|_| "unavailable")?;
                json!({"operation_id":request["correlation_id"],"state":"applied","step":0,"error":null})
            }
            Err(code) => {
                json!({"operation_id":request["correlation_id"],"state":"failed","step":null,"error":{"code":code,"message":code,"retryable":false}})
            }
        };
        save(&tx, request, &receipt)?;
        tx.commit().map_err(|_| "unavailable")?;
        Ok(receipt)
    }
    /// Called only after Authority's hub.receipt AND original-method gates.
    pub fn receipt(&self, target: &str, id: &str, scope: &Scope) -> Result<Option<(Value, Value)>> {
        let db = self.0.lock().map_err(|_| "unavailable")?;
        let row: Option<(String, String)> = db
            .query_row(
                "SELECT request,receipt FROM receipts WHERE target=?1 AND id=?2",
                params![target, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| "unavailable")?;
        let Some((request, receipt)) = row else {
            return Ok(None);
        };
        let request: Value = serde_json::from_str(&request).map_err(|_| "unavailable")?;
        if request["context"]["actor"].as_str() != Some(&scope.actor)
            || request["context"]["ticket"].as_str() != scope.ticket.as_deref()
        {
            return Ok(None);
        }
        Ok(Some((
            request,
            serde_json::from_str(&receipt).map_err(|_| "unavailable")?,
        )))
    }
}
fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .ok_or_else(|| "invalid_argument".into())
}
fn serialize<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| "unavailable".into())
}
fn intent(request: &Value) -> Result<String> {
    serialize(
        &json!({"method":request["method"],"target":request["target"],"params":request["params"],"context":request["context"]}),
    )
}
fn original(db: &Connection, request: &Value) -> Result<Option<Value>> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT intent,receipt FROM receipts WHERE target=?1 AND id=?2",
            params![text(request, "target")?, text(request, "correlation_id")?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "unavailable")?;
    row.map(|(saved, receipt)| {
        if saved != intent(request)? {
            return Err("conflict".into());
        }
        serde_json::from_str(&receipt).map_err(|_| "unavailable".into())
    })
    .transpose()
}
fn capacity(db: &Connection) -> Result<()> {
    let count: i64 = db
        .query_row("SELECT count(*) FROM receipts", [], |r| r.get(0))
        .map_err(|_| "unavailable")?;
    if count >= CAPACITY {
        Err("resource_exhausted: mock receipt capacity".into())
    } else {
        Ok(())
    }
}
fn save(db: &Connection, request: &Value, receipt: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO receipts VALUES(?1,?2,?3,?4,?5)",
        params![
            text(request, "target")?,
            text(request, "correlation_id")?,
            intent(request)?,
            serialize(request)?,
            serialize(receipt)?
        ],
    )
    .map_err(|_| "unavailable")?;
    Ok(())
}

#[cfg(test)]
mod log_tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, MockPatchConfig, State) {
        let dir = tempfile::tempdir().unwrap();
        let config = MockPatchConfig {
            hub: iroh::SecretKey::from_bytes(&[3; 32]).public(),
            device: iroh::SecretKey::from_bytes(&[4; 32]).public(),
            quarantine: dir.path().to_owned(),
            targets: BTreeMap::new(),
        };
        let state = State::open(&config).unwrap();
        // Store-unit fixture only, not a claim of installation admission.
        state
            .0
            .lock()
            .unwrap()
            .execute("INSERT INTO installed VALUES('c','tree','0','{}')", [])
            .unwrap();
        (dir, config, state)
    }
    fn grants() -> Vec<String> {
        vec!["/logs/".into()]
    }
    fn all(state: &State) -> (u64, Vec<u8>) {
        let mut out = Vec::new();
        loop {
            let (highwater, bytes) = state
                .sample_logs("c", out.len() as u64, LOG_ENTRY_BYTES, &grants())
                .unwrap();
            out.extend(bytes);
            if out.len() as u64 == highwater {
                return (highwater, out);
            }
        }
    }
    fn raw(state: &State, path: &str) -> Vec<u8> {
        let db = state.0.lock().unwrap();
        let mut stmt = db
            .prepare(
                "SELECT data FROM log_file_data WHERE target='c' AND path=?1 ORDER BY file_offset",
            )
            .unwrap();
        stmt.query_map([path], |r| r.get::<_, Vec<u8>>(0))
            .unwrap()
            .flat_map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn mock_logs_original_sqlite_reopen_unicode_order_split_offsets() {
        let (_dir, config, state) = fixture();
        let path = "/logs/日本 語/é \"log";
        let big = vec![0xff; LOG_ENTRY_BYTES + 7];
        state
            .append_logs("c", &[(path.into(), b"old".to_vec())])
            .unwrap();
        state
            .append_logs(
                "c",
                &[
                    ("/logs/z".into(), b"z".to_vec()),
                    (path.into(), big.clone()),
                    ("/logs/z".into(), b"last".to_vec()),
                ],
            )
            .unwrap();
        let (highwater, bytes) = all(&state);
        let entries: Vec<Value> = bytes
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| serde_json::from_slice(b).unwrap())
            .collect();
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries
                .iter()
                .map(|e| e["path"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [path, "/logs/z", path, path, "/logs/z"]
        );
        assert_eq!(entries[2]["file_offset"], 3);
        assert_eq!(entries[3]["file_offset"], 3 + LOG_ENTRY_BYTES);
        assert_eq!(entries[4]["file_offset"], 1);
        assert_eq!(
            hex::decode(entries[2]["hex"].as_str().unwrap())
                .unwrap()
                .len(),
            LOG_ENTRY_BYTES
        );
        assert!(bytes.starts_with(b"{\"file_offset\":0,\"hex\":\"6f6c64\",\"path\":"));
        assert!(std::str::from_utf8(&bytes).unwrap().contains("日本 語/é"));
        let expected = [b"old".as_slice(), big.as_slice()].concat();
        assert_eq!(raw(&state, path), expected);
        for offset in [0, 1, 32, highwater - 1, highwater] {
            let (_, sampled) = state.sample_logs("c", offset, 17, &grants()).unwrap();
            assert_eq!(
                sampled,
                bytes[offset as usize..bytes.len().min(offset as usize + 17)]
            );
        }
        assert_eq!(
            state
                .sample_logs("c", highwater + 1, 1, &grants())
                .unwrap_err(),
            "invalid_argument"
        );
        assert_eq!(
            state.sample_logs("c", u64::MAX, 1, &grants()).unwrap_err(),
            "invalid_argument"
        );
        assert!(
            state
                .sample_logs("c", 0, LOG_ENTRY_BYTES + 1, &grants())
                .is_err()
        );
        drop(state);
        let reopened = State::open(&config).unwrap();
        assert_eq!(all(&reopened), (highwater, bytes.clone()));
        assert_eq!(raw(&reopened, path), expected);
        reopened
            .append_logs("c", &[(path.into(), vec![0])])
            .unwrap();
        let (next, appended) = all(&reopened);
        assert!(next > highwater);
        assert_eq!(&appended[..bytes.len()], bytes);
        let last: Value = serde_json::from_slice(&appended[bytes.len()..]).unwrap();
        assert_eq!(last["file_offset"], expected.len());
    }

    #[test]
    fn mock_logs_all_historical_path_grants_and_empty_denial() {
        let (_dir, _config, state) = fixture();
        assert_eq!(
            state.sample_logs("c", 0, 1, &[]).unwrap_err(),
            "permission_denied"
        );
        assert_eq!(
            state.sample_logs("c", 0, 1, &grants()).unwrap(),
            (0, vec![])
        );
        state
            .append_logs(
                "c",
                &[("/logs/a".into(), vec![1]), ("/logs/dir/b".into(), vec![2])],
            )
            .unwrap();
        let highwater = all(&state).0;
        for paths in [
            vec!["/logs/a".into()],
            vec!["/logs/dir/".into()],
            vec!["/logs".into()],
            vec!["/logs/dir".into()],
        ] {
            assert_eq!(
                state.sample_logs("c", highwater, 0, &paths).unwrap_err(),
                "permission_denied"
            );
        }
        assert!(
            state
                .sample_logs("c", 0, 10, &["/logs/a".into(), "/logs/dir/".into()])
                .is_ok()
        );
        assert!(
            state
                .sample_logs("c", 0, 10, &["/logs/a".into(), "/logs/dir/b".into()])
                .is_ok()
        );
    }

    #[test]
    fn mock_logs_invalid_paths_collisions_and_uninstalled_atomic() {
        let (_dir, _config, state) = fixture();
        assert!(
            state
                .append_logs("missing", &[("/logs/x".into(), vec![1])])
                .is_err()
        );
        assert!(state.sample_logs("missing", 0, 1, &grants()).is_err());
        for path in [
            "/logs",
            "/logs/",
            "/data/x",
            "/logs/a/../b",
            "/logs//x",
            "/logs/a/",
            "/logs/.git/x",
            "/logs/a\\b",
            "/logs/\u{7f}",
            "/logs/\n",
        ] {
            assert_eq!(
                state
                    .append_logs(
                        "c",
                        &[("/logs/good".into(), vec![1]), (path.into(), vec![2])]
                    )
                    .unwrap_err(),
                "invalid_argument"
            );
            assert_eq!(all(&state), (0, vec![]));
            assert!(raw(&state, "/logs/good").is_empty());
        }
        for (first, second) in [("/logs/a", "/logs/a/b"), ("/logs/日本/a", "/logs/日本")] {
            assert_eq!(
                state
                    .append_logs("c", &[(first.into(), vec![1]), (second.into(), vec![2])])
                    .unwrap_err(),
                "conflict"
            );
            assert_eq!(all(&state), (0, vec![]));
        }
        state
            .append_logs("c", &[("/logs/a".into(), vec![1])])
            .unwrap();
        let before = all(&state);
        assert!(
            state
                .append_logs(
                    "c",
                    &[("/logs/new".into(), vec![2]), ("/logs/a/b".into(), vec![3])]
                )
                .is_err()
        );
        assert_eq!(all(&state), before);
        assert!(raw(&state, "/logs/new").is_empty());
    }

    #[test]
    fn mock_logs_bounded_pressure_and_sql_fault_rollback() {
        let (_dir, config, state) = fixture();
        state
            .append_logs("c", &[("/logs/a".into(), vec![1])])
            .unwrap();
        let before = all(&state);
        // A tiny injected capacity exercises the same production check without
        // allocating a 256 MiB fixture. First staged entry fits; second does not.
        let one_entry = before.0;
        assert_eq!(
            state
                .append_logs_bounded(
                    "c",
                    &[("/logs/a".into(), vec![2]), ("/logs/a".into(), vec![3])],
                    before.0 + one_entry
                )
                .unwrap_err(),
            "resource_exhausted"
        );
        assert_eq!(all(&state), before);
        assert_eq!(raw(&state, "/logs/a"), vec![1]);
        state.0.lock().unwrap().execute_batch("CREATE TEMP TRIGGER fail_log BEFORE INSERT ON log_stream_data WHEN NEW.stream_offset>0 BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        assert_eq!(
            state
                .append_logs("c", &[("/logs/a".into(), vec![4])])
                .unwrap_err(),
            "unavailable"
        );
        assert_eq!(all(&state), before);
        assert_eq!(raw(&state, "/logs/a"), vec![1]);
        drop(state);
        let reopened = State::open(&config).unwrap();
        assert_eq!(all(&reopened), before);
        assert_eq!(raw(&reopened, "/logs/a"), vec![1]);
        reopened
            .append_logs("c", &[("/logs/a".into(), vec![5])])
            .unwrap();
        assert_eq!(raw(&reopened, "/logs/a"), vec![1, 5]);
    }
}
