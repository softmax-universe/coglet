//! The local message router's durable record (`spec/cogent-namespace.md`, C.3).
use crate::{Result, Store, audit};
use coglet_runtime::MessageStore;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::json;
use std::{path::Path, sync::Arc, sync::Mutex};

pub(crate) fn initialize(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS cogent_router(one INTEGER PRIMARY KEY CHECK(one=1), actor TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS cogent_messages(sender TEXT, action TEXT, receiver TEXT NOT NULL, PRIMARY KEY(sender,action));",
    )?;
    let actor = format!("hub:{}", iroh::SecretKey::generate().public());
    tx.execute(
        "INSERT OR IGNORE INTO cogent_router VALUES(1,?1)",
        [actor],
    )?;
    Ok(())
}

/// A Store used as the router's record. The router's `hub:` ID is created with
/// the Store and is never the remote hub's.
pub struct CogentRouter {
    store: Mutex<Store>,
    actor: String,
}

impl CogentRouter {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let store = Store::open(path)?;
        let actor = store
            .db
            .query_row("SELECT actor FROM cogent_router", [], |row| row.get(0))?;
        Ok(Self {
            store: Mutex::new(store),
            actor,
        })
    }

    fn with<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> std::result::Result<T, String> {
        let mut store = self.store.lock().map_err(|_| "unavailable")?;
        work(&mut store).map_err(|e| e.to_string())
    }
}

impl MessageStore for CogentRouter {
    fn actor(&self) -> &str {
        &self.actor
    }
    fn receiver(&self, sender: &str, action: &str) -> std::result::Result<Option<String>, String> {
        self.with(|store| {
            Ok(store
                .db
                .query_row(
                    "SELECT receiver FROM cogent_messages WHERE sender=?1 AND action=?2",
                    [sender, action],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }
    fn record(
        &self,
        sender: &str,
        action: &str,
        to: &str,
        receiver: &str,
    ) -> std::result::Result<(), String> {
        self.with(|store| {
            let tx = store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO cogent_messages VALUES(?1,?2,?3)",
                params![sender, action, receiver],
            )?;
            audit(
                &tx,
                json!({"method":"cogent.message","actor":sender,"action":action,
                    "to":to,"target":receiver}),
            )?;
            Ok(tx.commit()?)
        })
    }
}

/// The hook `router_service::run_with_message_router` takes.
pub fn open(path: &Path) -> std::result::Result<Arc<dyn MessageStore>, String> {
    CogentRouter::open(path)
        .map(|router| Arc::new(router) as Arc<dyn MessageStore>)
        .map_err(|e| e.to_string())
}
