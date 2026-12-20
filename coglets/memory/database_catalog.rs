//! Trusted provisioning for the ABI 1.1 coworld guest. The embedding pins
//! this catalog and the provisioned schema, never guest-supplied SQL.
use coglet_db::{Catalog, CellType, Column, Mode, Statement, TypedStatement};

pub fn schema() -> String {
    let fields = (0..15)
        .map(|i| format!("v{i} TEXT NOT NULL"))
        .collect::<Vec<_>>()
        .join(",");
    format!("CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,{fields}); PRAGMA user_version=1;")
}

pub fn catalog() -> Result<Catalog, String> {
    let fields = (0..15).map(|i| format!("v{i}")).collect::<Vec<_>>();
    let update = fields
        .iter()
        .map(|v| format!("{v}=excluded.{v}"))
        .collect::<Vec<_>>()
        .join(",");
    let params = (1..=16)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let columns = format!("id,{}", fields.join(","));
    Catalog::approve_typed(vec![
        TypedStatement {
            statement: Statement::new("memory_get", &format!("SELECT {columns} FROM objects WHERE id=?1 ORDER BY id"), Mode::Read, 1),
            parameters: vec![CellType::Text],
            columns: columns.split(',').map(|name| Column { name: name.into(), kind: CellType::Text }).collect(),
            tables: vec!["objects".into()], order: vec!["id".into()],
        },
        TypedStatement {
            statement: Statement::new("memory_put", &format!("INSERT INTO objects({columns}) VALUES ({params}) ON CONFLICT DO UPDATE SET {update}"), Mode::Write, 16).expect_affected(1),
            parameters: vec![CellType::Text; 16], columns: vec![], tables: vec!["objects".into()], order: vec![],
        },
        TypedStatement {
            statement: Statement::new("memory_delete", "DELETE FROM objects WHERE id>=?1 AND id<?2", Mode::Write, 2),
            parameters: vec![CellType::Text; 2], columns: vec![], tables: vec!["objects".into()], order: vec![],
        },
    ])
}
