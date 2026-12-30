//! One backing row per waiting delivery; legacy views retain independent orders.
use super::*;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let legacy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='domain_unread_updates' AND type='table')",
        [], |r| r.get(0),
    )?;
    if legacy {
        // Store::open owns the transaction. Keep unread arrival order independent
        // of the backing row identity and of hold arrival order.
        db.execute_batch("ALTER TABLE domain_unread_updates RENAME TO presence_waiting;")?;
        let columns: BTreeSet<String> = db
            .prepare("PRAGMA table_info(presence_waiting)")?
            .query_map([], |r| r.get(1))?
            .collect::<std::result::Result<_, _>>()?;
        for (name, ty) in [
            ("unread_order", "INTEGER"),
            ("hold_order", "INTEGER"),
            ("coglet", "TEXT"),
            ("cbor_bytes", "BLOB"),
            ("delivery_json", "TEXT"),
        ] {
            if !columns.contains(name) {
                db.execute_batch(&format!(
                    "ALTER TABLE presence_waiting ADD COLUMN {name} {ty}"
                ))?;
            }
        }
        db.execute_batch("UPDATE presence_waiting SET unread_order=id WHERE domain!='';")?;
    }
    let holds: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='presence_holds' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    if holds {
        db.execute_batch(
            "INSERT OR IGNORE INTO presence_waiting(cogent,domain,delivery_id,text)
             SELECT cogent,'',json_extract(delivery_json,'$.id'),'' FROM presence_holds ORDER BY id;
             UPDATE presence_waiting AS u SET
               hold_order=h.id,coglet=h.coglet,cbor_bytes=h.cbor_bytes,delivery_json=h.delivery_json
             FROM presence_holds AS h
             WHERE u.cogent=h.cogent AND u.delivery_id=json_extract(h.delivery_json,'$.id');
             DROP TABLE presence_holds;",
        )?;
    }
    db.execute_batch(
        "DROP TRIGGER IF EXISTS unread_attach;
         DROP TRIGGER IF EXISTS unread_detach;
         DROP VIEW IF EXISTS presence_holds;
         DROP INDEX IF EXISTS idx_domain_unread_cogent_domain;
         CREATE INDEX idx_domain_unread_cogent_domain
           ON presence_waiting(cogent,domain,unread_order);
         CREATE VIEW IF NOT EXISTS domain_unread_updates AS
           SELECT unread_order AS id,cogent,domain,delivery_id,text
           FROM presence_waiting WHERE unread_order IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS domain_unread_insert INSTEAD OF INSERT ON domain_unread_updates BEGIN
           INSERT INTO presence_waiting(cogent,domain,delivery_id,text,unread_order)
           VALUES(NEW.cogent,NEW.domain,NEW.delivery_id,NEW.text,
             COALESCE(NEW.id,(SELECT COALESCE(MAX(unread_order),0)+1 FROM presence_waiting)))
           ON CONFLICT(cogent,delivery_id) DO UPDATE SET
             domain=excluded.domain,text=excluded.text,unread_order=excluded.unread_order
             WHERE presence_waiting.unread_order IS NULL;
         END;
         CREATE TRIGGER IF NOT EXISTS domain_unread_delete INSTEAD OF DELETE ON domain_unread_updates BEGIN
           DELETE FROM presence_waiting WHERE cogent=OLD.cogent AND delivery_id=OLD.delivery_id AND hold_order IS NULL;
           UPDATE presence_waiting SET unread_order=NULL,domain='',text=''
             WHERE cogent=OLD.cogent AND delivery_id=OLD.delivery_id;
         END;
         CREATE VIEW IF NOT EXISTS presence_holds AS
           SELECT hold_order AS id,cogent,coglet,cbor_bytes,delivery_json
           FROM presence_waiting WHERE hold_order IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS presence_holds_insert INSTEAD OF INSERT ON presence_holds BEGIN
           INSERT INTO presence_waiting(cogent,domain,delivery_id,text,hold_order,coglet,cbor_bytes,delivery_json)
           VALUES(NEW.cogent,'',json_extract(NEW.delivery_json,'$.id'),'',
             COALESCE(NEW.id,(SELECT COALESCE(MAX(hold_order),0)+1 FROM presence_waiting)),
             NEW.coglet,NEW.cbor_bytes,NEW.delivery_json)
           ON CONFLICT(cogent,delivery_id) DO UPDATE SET
             hold_order=COALESCE(presence_waiting.hold_order,excluded.hold_order),coglet=excluded.coglet,
             cbor_bytes=excluded.cbor_bytes,delivery_json=excluded.delivery_json;
         END;
         CREATE TRIGGER IF NOT EXISTS presence_holds_delete INSTEAD OF DELETE ON presence_holds BEGIN
           DELETE FROM presence_waiting WHERE cogent=OLD.cogent AND hold_order=OLD.id AND unread_order IS NULL;
           UPDATE presence_waiting SET hold_order=NULL,coglet=NULL,cbor_bytes=NULL,delivery_json=NULL
             WHERE cogent=OLD.cogent AND hold_order=OLD.id;
         END;",
    )?;
    Ok(())
}
