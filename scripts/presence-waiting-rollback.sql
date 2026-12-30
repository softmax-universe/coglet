-- Offline only: stop all database users, back up the database, then run with
-- sqlite3 DATABASE < scripts/presence-waiting-rollback.sql before an older binary.
-- The older initializer creates an index on domain_unread_updates and SQLite
-- rejects that on a view, even if an index of that name already exists.
.bail on
BEGIN IMMEDIATE;
CREATE TEMP TABLE rollback_holds AS SELECT * FROM presence_holds;
CREATE TEMP TABLE rollback_unread AS SELECT * FROM domain_unread_updates;
DROP VIEW presence_holds;
DROP VIEW domain_unread_updates;
DROP TABLE presence_waiting;
CREATE TABLE presence_holds(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    cogent TEXT NOT NULL, coglet TEXT NOT NULL,
    cbor_bytes BLOB NOT NULL, delivery_json TEXT NOT NULL
);
INSERT INTO presence_holds SELECT * FROM rollback_holds;
CREATE TABLE domain_unread_updates(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    cogent TEXT NOT NULL, domain TEXT NOT NULL,
    delivery_id TEXT NOT NULL, text TEXT NOT NULL,
    UNIQUE(cogent,delivery_id)
);
INSERT INTO domain_unread_updates SELECT * FROM rollback_unread;
CREATE INDEX idx_domain_unread_cogent_domain ON domain_unread_updates(cogent,domain,id);
DROP TABLE rollback_holds;
DROP TABLE rollback_unread;
COMMIT;
