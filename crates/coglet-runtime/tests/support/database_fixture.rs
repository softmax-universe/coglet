//! Test-only objects statements and read/write pins; no production admission bypass.
use coglet_db::{
    Catalog, CellType, Column, Database, Grants, Mode, Pins, Statement, TypedStatement,
};

pub fn put() -> TypedStatement {
    TypedStatement {
        statement: Statement::new(
            "put",
            "INSERT INTO objects(id,value) VALUES (?1,?2)",
            Mode::Write,
            2,
        ),
        parameters: vec![CellType::Text, CellType::Text],
        columns: vec![],
        tables: vec!["objects".into()],
        order: vec![],
    }
}

pub fn scan() -> TypedStatement {
    TypedStatement {
        statement: Statement::new(
            "scan",
            "SELECT id,value FROM objects ORDER BY id",
            Mode::Read,
            0,
        ),
        parameters: vec![],
        columns: ["id", "value"]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                kind: CellType::Text,
            })
            .collect(),
        tables: vec!["objects".into()],
        order: vec!["id".into()],
    }
}

pub fn pins(db: &Database, cat: &Catalog, code_hash: String) -> Pins {
    let (schema_version, schema_hash) = db.schema_pin().unwrap();
    Pins {
        code_hash,
        schema_version,
        schema_hash,
        catalog_hash: cat.digest().unwrap(),
        grants: Grants {
            read: true,
            write: true,
        },
        intent_kinds: Default::default(),
    }
}
