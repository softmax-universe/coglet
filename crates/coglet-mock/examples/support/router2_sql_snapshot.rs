// Read-only exact logical SQLite snapshots; never migrate or heal.
use coglet_mock::hub::Result;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::{collections::BTreeMap, path::Path};
pub type Dump = BTreeMap<String, Vec<String>>;

/// Every table, every row, rendered exactly. Read-only: never migrates/repairs.
pub fn dump(path: &Path) -> Result<Dump> {
    let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // One read transaction: all tables belong to the same committed snapshot.
    let db = connection.transaction()?;
    let tables = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Dump::new();
    for table in tables {
        let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\""))?;
        let columns = statement.column_count();
        let mut rows = statement
            .query_map([], |r| {
                let mut cells = Vec::new();
                for i in 0..columns {
                    cells.push(match r.get_ref(i)? {
                        ValueRef::Null => "N".to_owned(),
                        ValueRef::Integer(v) => format!("I{v}"),
                        ValueRef::Real(v) => format!("R{:016x}", v.to_bits()),
                        ValueRef::Text(v) => format!("T{}", hex::encode(v)),
                        ValueRef::Blob(v) => format!("B{}", hex::encode(v)),
                    });
                }
                // Length-delimited JSON rather than a join delimiter: arbitrary
                // SQLite TEXT (including invalid UTF-8) cannot alias another row.
                Ok(serde_json::to_string(&cells).expect("strings serialize"))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.sort();
        out.insert(table, rows);
    }
    Ok(out)
}

pub fn identical(before: &Dump, after: &Dump) -> Result<()> {
    if before.is_empty() {
        return Err("empty durable baseline".into());
    }
    let changed: Vec<String> = before
        .keys()
        .chain(after.keys())
        .filter(|t| before.get(*t) != after.get(*t))
        .map(|t| format!("{t}: {:?} -> {:?}", before.get(t), after.get(t)))
        .collect();
    if !changed.is_empty() {
        return Err(format!(
            "refused request changed durable router state: {}",
            changed.join("; ")
        )
        .into());
    }
    Ok(())
}
