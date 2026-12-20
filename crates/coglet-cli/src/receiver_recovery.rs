//! Narrow trusted-local repair of an omitted receipt method, never re-enrollment.
use crate::{checked, read_private};
use anyhow::{Result, ensure};
use coglet_proto::authority::{Authority, Grant, Scope};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    hub: String,
    device: String,
    coglet: String,
    expected: Value,
    replacement: Value,
    actor: String,
    grant_generation: u64,
    expires: u64,
}

/// Current UID owns both bounded plan and existing database. The IMMEDIATE
/// writer transaction serializes actual Authority writers; no DB copy/restore,
/// device key, replacement principal or grant to any other method is involved.
#[cfg(unix)]
pub fn recover(plan: &Path, database: &Path) -> Result<Value> {
    use std::os::unix::fs::MetadataExt;
    let r: Recovery = serde_json::from_slice(&read_private(plan, 1024 * 1024)?)?;
    let parent = database
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing Authority parent"))?;
    let parent_meta = std::fs::symlink_metadata(parent)?;
    ensure!(
        parent_meta.is_dir()
            && parent_meta.uid() == unsafe { libc::geteuid() }
            && parent_meta.mode() & 0o077 == 0,
        "Authority parent must be private and owner-controlled"
    );
    let meta = std::fs::symlink_metadata(database)?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0,
        "expected existing private owner Authority"
    );
    checked("hub-context", &json!({"actor":r.actor}))?;
    checked("coglet-id", &json!(r.coglet))?;
    let hub = r.hub.parse()?;
    let device = r.device.parse()?;
    let scope = Scope {
        actor: r.actor,
        ticket: None,
    };
    let grant = Grant {
        method: "hub.receipt".into(),
        target: Some(r.coglet.clone()),
        expires: r.expires,
        generation: r.grant_generation,
    };
    let clock = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|t| t.as_secs())
    };
    let authority = Authority::open(database)?;
    let mut db = rusqlite::Connection::open(database)?;
    crate::sqlite::busy_timeout(&db, std::time::Duration::from_secs(5))?;
    authority.configure_local(|_| -> Result<()> {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: Option<(String,bool)> = tx.query_row("SELECT signed,active FROM proto_delegations WHERE hub=?1 AND device=?2 AND coglet=?3 AND purpose='delegation'", params![r.hub,r.device,r.coglet], |row| Ok((row.get(0)?,row.get(1)?))).optional()?;
        let (current, active) = current.ok_or_else(|| anyhow::anyhow!("missing retained delegation"))?;
        ensure!(active,"revoked delegation");
        let current: Value = serde_json::from_str(&current)?;
        if current == r.replacement {
            Authority::authorize_runtime_in(&tx,hub,device,&r.coglet,&scope,&grant,r.replacement["statement"]["generation"].as_u64().unwrap_or(0),clock())?;
            return Ok(());
        }
        ensure!(current == r.expected,"stale predecessor");
        let status = Grant { method:"hub.status".into(), ..grant.clone() };
        Authority::authorize_runtime_in(&tx,hub,device,&r.coglet,&scope,&status,r.expected["statement"]["generation"].as_u64().unwrap_or(0),clock())?;
        // Receipt repair can never outlive the existing exact status scope.
        let expires: String = tx.query_row("SELECT expires FROM proto_scopes WHERE peer=?1 AND actor=?2 AND ticket='' AND method='hub.status' AND target=?3",params![r.hub,scope.actor,r.coglet],|row|row.get(0))?;
        ensure!(r.expires <= expires.parse::<u64>()? && Some(r.expires) == r.replacement["statement"]["expires"].as_u64(),"receipt exceeds retained scope or delegation expiry");
        // A new peer grant must not activate latent scopes for any actor or ticket.
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM proto_scopes WHERE peer=?1 AND method='hub.receipt' AND (target=?2 OR target=''))", params![r.hub,r.coglet],|row|row.get(0))?;
        ensure!(!exists,"receipt scope already exists; no overwrite/revival");
        let existing_grant: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_grants WHERE peer=?1 AND method='hub.receipt' AND target=?2)",
            params![r.hub, r.coglet],
            |row| row.get(0),
        )?;
        ensure!(!existing_grant, "receipt grant already exists; no overwrite/revival");
        Authority::configure_grant_in(&tx, hub, &grant, clock())?;
        tx.execute("INSERT INTO proto_scopes(peer,actor,ticket,method,target,expires,generation) VALUES(?1,?2,'','hub.receipt',?3,?4,?5)",params![r.hub,scope.actor,r.coglet,r.expires.to_string(),r.grant_generation.to_string()])?;
        Authority::rotate_delegation_in(&tx,hub,device,&r.coglet,&r.expected,&r.replacement,r.grant_generation,hub,clock)?;
        Authority::authorize_runtime_in(&tx,hub,device,&r.coglet,&scope,&grant,r.replacement["statement"]["generation"].as_u64().unwrap_or(0),clock())?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(
        json!({"coglet":r.coglet,"recovered":true,"method":"hub.receipt","delegation_generation":r.replacement["statement"]["generation"],"enrollment_changed":false}),
    )
}
