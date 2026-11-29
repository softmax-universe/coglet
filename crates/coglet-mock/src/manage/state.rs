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

pub(super) struct State(Mutex<Connection>);
impl State {
    pub fn open(config: &MockPatchConfig) -> Result<Self> {
        let db = Connection::open(config.quarantine.join("mock-installed.sqlite"))
            .map_err(|_| "unavailable")?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "unavailable")?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS binding(id INTEGER PRIMARY KEY CHECK(id=1),hub TEXT NOT NULL,device TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS installed(target TEXT PRIMARY KEY,tree TEXT NOT NULL,generation TEXT NOT NULL,files TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS receipts(target TEXT NOT NULL,id TEXT NOT NULL,intent TEXT NOT NULL,request TEXT NOT NULL,receipt TEXT NOT NULL,PRIMARY KEY(target,id));")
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
