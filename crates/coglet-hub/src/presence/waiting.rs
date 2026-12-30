//! One backing row per waiting delivery; both legacy SQL names remain writable.
use super::*;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let legacy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='presence_holds' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS presence_waiting(
           cogent TEXT NOT NULL, delivery_id TEXT NOT NULL,
           unread_order INTEGER, domain TEXT, text TEXT,
           hold_order INTEGER, coglet TEXT, cbor_bytes BLOB, delivery_json TEXT,
           PRIMARY KEY(cogent,delivery_id)
         );",
    )?;
    if legacy {
        // Store::open owns the migration transaction. Match within a cogent by
        // delivery identity, never by text. Preserve each queue's original order.
        db.execute_batch(
            "INSERT INTO presence_waiting(cogent,delivery_id,unread_order,domain,text)
             SELECT cogent,delivery_id,id,domain,text FROM domain_unread_updates;
             INSERT INTO presence_waiting(cogent,delivery_id,hold_order,coglet,cbor_bytes,delivery_json)
             SELECT cogent,json_extract(delivery_json,'$.id'),id,coglet,cbor_bytes,delivery_json
             FROM presence_holds WHERE true
             ON CONFLICT(cogent,delivery_id) DO UPDATE SET
               hold_order=excluded.hold_order,coglet=excluded.coglet,
               cbor_bytes=excluded.cbor_bytes,delivery_json=excluded.delivery_json;
             DROP TABLE presence_holds;
             DROP TABLE domain_unread_updates;",
        )?;
    }
    // CREATE TABLE IF NOT EXISTS in the preceding version is a no-op for these
    // names too. Its inserts/deletes still work, with no mirrored payload table.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_domain_unread_cogent_domain ON presence_waiting(cogent,domain,unread_order);
         CREATE VIEW IF NOT EXISTS presence_holds AS
         SELECT hold_order AS id,cogent,coglet,cbor_bytes,delivery_json
         FROM presence_waiting WHERE hold_order IS NOT NULL;
         CREATE VIEW IF NOT EXISTS domain_unread_updates AS
         SELECT unread_order AS id,cogent,domain,delivery_id,text
         FROM presence_waiting WHERE unread_order IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS presence_holds_insert INSTEAD OF INSERT ON presence_holds BEGIN
           INSERT INTO presence_waiting(cogent,delivery_id,hold_order,coglet,cbor_bytes,delivery_json)
           VALUES(NEW.cogent,json_extract(NEW.delivery_json,'$.id'),
             COALESCE(NEW.id,(SELECT COALESCE(MAX(hold_order),0)+1 FROM presence_waiting)),
             NEW.coglet,NEW.cbor_bytes,NEW.delivery_json)
           ON CONFLICT(cogent,delivery_id) DO UPDATE SET
             hold_order=COALESCE(presence_waiting.hold_order,excluded.hold_order),coglet=excluded.coglet,
             cbor_bytes=excluded.cbor_bytes,delivery_json=excluded.delivery_json;
         END;
         CREATE TRIGGER IF NOT EXISTS presence_holds_delete INSTEAD OF DELETE ON presence_holds BEGIN
           UPDATE presence_waiting SET hold_order=NULL,coglet=NULL,cbor_bytes=NULL,delivery_json=NULL
             WHERE cogent=OLD.cogent AND delivery_id=json_extract(OLD.delivery_json,'$.id');
           DELETE FROM presence_waiting WHERE cogent=OLD.cogent
             AND delivery_id=json_extract(OLD.delivery_json,'$.id') AND unread_order IS NULL;
         END;
         CREATE TRIGGER IF NOT EXISTS domain_unread_insert INSTEAD OF INSERT ON domain_unread_updates BEGIN
           INSERT INTO presence_waiting(cogent,delivery_id,unread_order,domain,text)
           VALUES(NEW.cogent,NEW.delivery_id,
             COALESCE(NEW.id,(SELECT COALESCE(MAX(unread_order),0)+1 FROM presence_waiting)),NEW.domain,NEW.text)
           ON CONFLICT(cogent,delivery_id) DO UPDATE SET
             unread_order=COALESCE(presence_waiting.unread_order,excluded.unread_order),
             domain=COALESCE(presence_waiting.domain,excluded.domain),text=COALESCE(presence_waiting.text,excluded.text);
         END;
         CREATE TRIGGER IF NOT EXISTS domain_unread_delete INSTEAD OF DELETE ON domain_unread_updates BEGIN
           UPDATE presence_waiting SET unread_order=NULL,domain=NULL,text=NULL
             WHERE cogent=OLD.cogent AND delivery_id=OLD.delivery_id;
           DELETE FROM presence_waiting WHERE cogent=OLD.cogent AND delivery_id=OLD.delivery_id AND hold_order IS NULL;
         END;",
    )?;
    Ok(())
}
