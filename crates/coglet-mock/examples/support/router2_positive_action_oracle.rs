//! Read-only original action custody oracle, independent of Kernel/runtime loaders.
use serde_json::{Value, json};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn wal(state: &Value, request: &Value) -> Result<(), Error> {
    let id = request["correlation_id"].as_str().ok_or("id")?;
    let action = &request["params"]["action"];
    let receiver = &state["receiver"];
    let row = &receiver["incoming_actions"][id];
    let accept =
        json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true});
    let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"status":"succeeded","result":{}});
    if receiver["incoming_actions"].as_object().map(|m| m.len()) != Some(1)
        || row["request"] != *request
        || row["authority_generations"] != json!([7, 9])
        || row["accept"] != accept
        || row["dispatch"]["intent"] != *action
        || row["dispatch"]["accept"] != accept
        || row["dispatch"]["outcome"] != payload
        || row["receipt"]["operation_id"] != id
        || row["receipt"]["state"] != "applied"
        || receiver["action_events_ack"] != 1
    {
        return Err(format!("original action WAL custody differs: {receiver}").into());
    }
    wal_event(state, request)?;
    Ok(())
}

pub fn wal_event<'a>(state: &'a Value, request: &Value) -> Result<&'a Value, Error> {
    let action = &request["params"]["action"];
    let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"status":"succeeded","result":{}});
    let events = state["receiver"]["action_events"]
        .as_array()
        .ok_or("events")?;
    if events.len() != 1
        || events[0]["source"] != request["target"]
        || events[0]["payload"] != payload
        || events[0]["correlation_id"] != action["correlation_id"]
        || events[0]["kind"] != "action.outcome"
    {
        return Err("original WAL event differs".into());
    }
    Ok(&events[0])
}

pub fn sql(
    path: &Path,
    request: &Value,
    reply: &Value,
    device: &str,
    wal_event: &Value,
) -> Result<(), Error> {
    sql_count(path, request, reply, device, wal_event, 1)
}

pub fn original_after_denial(
    path: &Path,
    request: &Value,
    reply: &Value,
    device: &str,
    wal_event: &Value,
) -> Result<(), Error> {
    sql_count(path, request, reply, device, wal_event, 2)
}

fn sql_count(
    path: &Path,
    request: &Value,
    reply: &Value,
    device: &str,
    wal_event: &Value,
    expected_count: u32,
) -> Result<(), Error> {
    let mut db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let count: u32 = tx.query_row("SELECT count(*) FROM deliveries", [], |r| r.get(0))?;
    if count != expected_count {
        return Err("total delivery count differs".into());
    }
    let mut q = tx.prepare(
        "SELECT target,id,intent,request,attempted,reply FROM deliveries WHERE target=?1 AND id=?2",
    )?;
    let rows = q
        .query_map(
            rusqlite::params![
                request["target"].as_str().ok_or("target")?,
                request["correlation_id"].as_str().ok_or("id")?
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, u32>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() != 1 {
        return Err("delivery count differs".into());
    }
    let row = &rows[0];
    let intent = json!({"action":request["params"]["action"],"context":request["context"]});
    if row.0 != request["target"]
        || row.1 != request["correlation_id"]
        || serde_json::from_str::<Value>(&row.2)? != intent
        || serde_json::from_str::<Value>(&row.3)? != *request
        || row.4 != 1
        || serde_json::from_str::<Value>(&row.5)? != *reply
    {
        return Err("original SQL delivery differs".into());
    }
    let events = tx
        .prepare("SELECT target,event FROM events")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if events.len() != 1 {
        return Err("SQL event count differs".into());
    }
    let event: Value = serde_json::from_str(&events[0].1)?;
    let target = request["target"].as_str().ok_or("target")?;
    if events[0].0 != target || event != *wal_event {
        return Err("original SQL event differs from WAL event".into());
    }

    let (batch_input, batch_next): (Vec<u8>, String) = tx.query_row(
        "SELECT input,next FROM batches WHERE peer=?1 AND target=?2 AND offset='0'",
        rusqlite::params![device, target],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let cursor: String = tx.query_row(
        "SELECT next FROM cursors WHERE peer=?1 AND target=?2",
        rusqlite::params![device, target],
        |r| r.get(0),
    )?;
    if coglet_proto::wire::decode(&batch_input)? != json!([wal_event])
        || batch_next != "1"
        || cursor != "1"
    {
        return Err("original SQL relay batch or cursor differs".into());
    }
    Ok(())
}

pub fn denied_sql(path: &Path, request: &Value, reply: &Value) -> Result<(), Error> {
    let mut db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let count: u32 = tx.query_row("SELECT count(*) FROM deliveries", [], |r| r.get(0))?;
    let row = tx.query_row(
        "SELECT intent,request,attempted,reply FROM deliveries WHERE target=?1 AND id=?2",
        rusqlite::params![
            request["target"].as_str().ok_or("target")?,
            request["correlation_id"].as_str().ok_or("id")?
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, String>(3)?,
            ))
        },
    )?;
    let intent = json!({"action":request["params"]["action"],"context":request["context"]});
    if count != 2
        || serde_json::from_str::<Value>(&row.0)? != intent
        || serde_json::from_str::<Value>(&row.1)? != *request
        || row.2 != 1
        || serde_json::from_str::<Value>(&row.3)? != *reply
    {
        return Err("receiver refusal sender custody differs".into());
    }
    let events: u32 = tx.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
    if events != 1 {
        return Err("refused action created an event".into());
    }
    Ok(())
}

pub fn corruption_controls(state: &Value, request: &Value) -> Result<(), Error> {
    wal(state, request)?;
    let id = request["correlation_id"].as_str().ok_or("id")?;
    for field in [
        "request",
        "authority_generations",
        "accept",
        "dispatch",
        "receipt",
    ] {
        let mut damaged = state.clone();
        damaged["receiver"]["incoming_actions"][id][field] = Value::Null;
        if wal(&damaged, request).is_ok() {
            return Err(format!("WAL oracle accepted damaged {field}").into());
        }
    }
    let mut damaged = state.clone();
    damaged["receiver"]["action_events"][0]["payload"]["id"] = json!("ee".repeat(16));
    if wal(&damaged, request).is_ok() {
        return Err("WAL oracle accepted foreign outcome".into());
    }
    Ok(())
}
