//! One backing row per waiting delivery, retaining legacy SQL names for rollback.
use super::*;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let columns: BTreeSet<String> = db
        .prepare("PRAGMA table_info(domain_unread_updates)")?
        .query_map([], |r| r.get(1))?
        .collect::<std::result::Result<_, _>>()?;
    for (name, ty) in [
        ("hold_order", "INTEGER"),
        ("coglet", "TEXT"),
        ("cbor_bytes", "BLOB"),
        ("delivery_json", "TEXT"),
    ] {
        if !columns.contains(name) {
            db.execute_batch(&format!(
                "ALTER TABLE domain_unread_updates ADD COLUMN {name} {ty}"
            ))?;
        }
    }
    let legacy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='presence_holds' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    if legacy {
        // Store::open owns the transaction. Match within a cogent by delivery
        // identity, never text. Preserve unread order and hold order separately.
        db.execute_batch(
            "INSERT OR IGNORE INTO domain_unread_updates(cogent,domain,delivery_id,text)
             SELECT cogent,'',json_extract(delivery_json,'$.id'),'' FROM presence_holds ORDER BY id;
             UPDATE domain_unread_updates AS u SET
               hold_order=h.id,coglet=h.coglet,cbor_bytes=h.cbor_bytes,delivery_json=h.delivery_json
             FROM presence_holds AS h
             WHERE u.cogent=h.cogent AND u.delivery_id=json_extract(h.delivery_json,'$.id');
             DROP TABLE presence_holds;",
        )?;
    }
    // Old Store::open's CREATE TABLE IF NOT EXISTS is a no-op for this view.
    // Its hold inserts and deletes still work; there is no mirrored table.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_domain_unread_cogent_domain
           ON domain_unread_updates(cogent,domain,id);
         CREATE TRIGGER IF NOT EXISTS unread_attach BEFORE INSERT ON domain_unread_updates
         WHEN NEW.domain!='' AND EXISTS(SELECT 1 FROM domain_unread_updates
           WHERE cogent=NEW.cogent AND delivery_id=NEW.delivery_id AND domain='') BEGIN
           UPDATE domain_unread_updates SET domain=NEW.domain,text=NEW.text
             WHERE cogent=NEW.cogent AND delivery_id=NEW.delivery_id;
           SELECT RAISE(IGNORE);
         END;
         CREATE TRIGGER IF NOT EXISTS unread_detach BEFORE DELETE ON domain_unread_updates
         WHEN OLD.hold_order IS NOT NULL AND OLD.domain!='' BEGIN
           UPDATE domain_unread_updates SET domain='',text='' WHERE id=OLD.id;
           SELECT RAISE(IGNORE);
         END;
         CREATE VIEW IF NOT EXISTS presence_holds AS
         SELECT hold_order AS id,cogent,coglet,cbor_bytes,delivery_json
         FROM domain_unread_updates WHERE hold_order IS NOT NULL;
         CREATE TRIGGER IF NOT EXISTS presence_holds_insert INSTEAD OF INSERT ON presence_holds BEGIN
           INSERT INTO domain_unread_updates(cogent,domain,delivery_id,text,hold_order,coglet,cbor_bytes,delivery_json)
           VALUES(NEW.cogent,'',json_extract(NEW.delivery_json,'$.id'),'',
             COALESCE(NEW.id,(SELECT COALESCE(MAX(hold_order),0)+1 FROM domain_unread_updates)),
             NEW.coglet,NEW.cbor_bytes,NEW.delivery_json)
           ON CONFLICT(cogent,delivery_id) DO UPDATE SET
             hold_order=COALESCE(domain_unread_updates.hold_order,excluded.hold_order),coglet=excluded.coglet,
             cbor_bytes=excluded.cbor_bytes,delivery_json=excluded.delivery_json;
         END;
         CREATE TRIGGER IF NOT EXISTS presence_holds_delete INSTEAD OF DELETE ON presence_holds BEGIN
           DELETE FROM domain_unread_updates WHERE cogent=OLD.cogent AND hold_order=OLD.id AND domain='';
           UPDATE domain_unread_updates SET hold_order=NULL,coglet=NULL,cbor_bytes=NULL,delivery_json=NULL
             WHERE cogent=OLD.cogent AND hold_order=OLD.id;
         END;",
    )?;
    Ok(())
}
