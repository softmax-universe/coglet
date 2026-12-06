//! Optional raw COMPONENT evidence, not six-gate/native deployment acceptance.
//! Each DB is read under its own snapshot; there is no cross-DB atomicity claim.
use rusqlite::types::ValueRef;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn retain(fixture: &Path, name: &str, value: &Value) {
    let Some(parent) = std::env::var_os("COGLET_INSTALLED_ADMISSION_EVIDENCE") else {
        return;
    };
    assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let destination = PathBuf::from(parent).join(fixture.file_name().unwrap());
    std::fs::create_dir_all(&destination).unwrap();
    std::fs::write(
        destination.join(format!("{name}.json")),
        serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
}

pub struct Capture {
    destination: PathBuf,
    hub: PathBuf,
    device: PathBuf,
}
impl Capture {
    pub fn new(hub: &Path, fixture: &Path) -> Option<Self> {
        let parent = PathBuf::from(std::env::var_os("COGLET_INSTALLED_ADMISSION_EVIDENCE")?);
        let destination = parent.join(fixture.file_name()?);
        std::fs::create_dir_all(&destination).expect("owned component evidence directory");
        Some(Self {
            destination,
            hub: hub.join("kernel.db"),
            device: fixture.join("device.db"),
        })
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        // Never replace the original test failure with a diagnostic failure.
        for (name, path, device) in [("hub", &self.hub, false), ("receiver", &self.device, true)] {
            match snapshot(path, device) {
                Ok(value) => {
                    let result = serde_json::to_vec(&value)
                        .map_err(std::io::Error::other)
                        .and_then(|bytes| {
                            std::fs::write(self.destination.join(format!("{name}.json")), bytes)
                        });
                    if let Err(error) = result {
                        eprintln!("component evidence write failed: {name}: {error}");
                    }
                }
                Err(error) => eprintln!("component evidence capture failed: {name}: {error}"),
            }
        }
        eprintln!(
            "installed-admission component evidence: {}",
            self.destination.display()
        );
    }
}
fn snapshot(path: &Path, device: bool) -> rusqlite::Result<Value> {
    let mut db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let names: Vec<String> = tx
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut tables = serde_json::Map::new();
    for name in names {
        let allowed = if device {
            name.starts_with("proto_patch_")
        } else {
            name.starts_with("promotion_")
                || name.starts_with("optimizer_native_")
                || name.starts_with("build_")
                || name == "audit"
        };
        if !allowed || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let mut q = tx.prepare(&format!("SELECT * FROM {name}"))?;
        let columns: Vec<String> = q.column_names().into_iter().map(str::to_owned).collect();
        let count = q.column_count();
        let rows: Vec<Vec<Value>> = q
            .query_map([], |row| {
                (0..count)
                    .map(|i| {
                        Ok(match row.get_ref(i)? {
                            ValueRef::Null => json!({"type":"null"}),
                            ValueRef::Integer(value) => json!({"type":"integer","value":value}),
                            ValueRef::Real(value) => json!({"type":"real","value":value}),
                            ValueRef::Text(bytes) => {
                                json!({"type":"text","hex":hex::encode(bytes)})
                            }
                            ValueRef::Blob(bytes) => {
                                json!({"type":"blob","hex":hex::encode(bytes)})
                            }
                        })
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
            })?
            .collect::<Result<_, _>>()?;
        tables.insert(name, json!({"columns":columns,"rows":rows}));
    }
    Ok(
        json!({"scope":"component-only; independent read snapshot per DB; selected tables only", "tables":tables}),
    )
}
