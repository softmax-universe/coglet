//! Wire, manifest/patch signing, operator.sock, and Factory outbox SQLite helpers
//! for `SpawnProvisioner`.
use super::{MAX_BATCH, MAX_OUTBOX_HEX, OPERATOR_TIMEOUT, OUTBOX_KIND, SpawnProposal, sha256_hex};
use crate::{Error, Result};
use coglet_proto::{
    manage_patch::{Patch, code_tree_hash},
    wire,
};
use iroh::SecretKey;
use rusqlite::{TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) fn build_manifest(
    coglet_id: &str,
    proposal: &SpawnProposal,
    compute_mode: &str,
) -> Value {
    json!({
        "version": "1.0",
        "id": coglet_id,
        "subscriptions": [],
        "required_capabilities": proposal.operations,
        "exclusive_outputs": proposal.resources,
        "budgets": {
            "compute": proposal.budgets.compute,
            "compute_mode": compute_mode,
            "memory_pages": proposal.budgets.memory_pages,
            "wall_time_us": proposal.budgets.wall_time_us,
            "max_events": proposal.budgets.max_events,
            "host_bytes": proposal.budgets.host_bytes,
        }
    })
}

pub(super) fn build_code_files(wasm: &[u8], manifest: &Value) -> Result<BTreeMap<String, String>> {
    let wasm_hash = sha256_hex(wasm);
    let provenance = json!({
        "version": "2.0",
        "source_tree": wasm_hash,
        "recipe_sha256": sha256_hex(b"spawn-provisioner/wat-v1"),
        "policy_sha256": sha256_hex(b"spawn-provisioner/abi-0.1"),
        "transform_sha256": sha256_hex(b"identity"),
        "original_sha256": wasm_hash,
        "rewritten_sha256": wasm_hash,
    });
    let prov_bytes = wire::encode(&provenance).map_err(|_| Error::Invalid)?;
    let manifest_bytes = serde_json::to_vec(manifest)?;
    Ok(BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(wasm)),
        ("build/provenance.cbor".into(), hex::encode(prov_bytes)),
        ("manifest.json".into(), hex::encode(manifest_bytes)),
    ]))
}

pub(super) fn sign_root_patch(
    hub_key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
) -> Result<(String, Vec<u8>)> {
    let revision = code_tree_hash(files).map_err(|_| Error::Invalid)?;
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
        .collect();
    let mut value = json!({
        "revision": revision,
        "generation": 1,
        "files": changes,
        "signature": "00".repeat(64),
    });
    let patch = Patch::from_value(value.clone()).map_err(|_| Error::Invalid)?;
    let preimage = patch
        .preimage(&hub_key.public().to_string(), coglet)
        .map_err(|_| Error::Invalid)?;
    let sig = hub_key.sign(&preimage);
    value["signature"] = json!(hex::encode(sig.to_bytes()));
    let encoded = wire::encode(&value).map_err(|_| Error::Invalid)?;
    Ok((revision, encoded))
}

pub(super) async fn call_operator_sock(hub_state_dir: &Path, request: &Value) -> Result<Value> {
    tokio::time::timeout(OPERATOR_TIMEOUT, async {
        let mut stream = tokio::net::UnixStream::connect(hub_state_dir.join("operator.sock"))
            .await
            .map_err(|_| Error::Unavailable)?;
        let bytes = serde_json::to_vec(request)?;
        let len = u32::try_from(bytes.len()).map_err(|_| Error::Invalid)?;
        stream
            .write_u32(len)
            .await
            .map_err(|_| Error::Unavailable)?;
        stream
            .write_all(&bytes)
            .await
            .map_err(|_| Error::Unavailable)?;
        let reply_len = stream.read_u32().await.map_err(|_| Error::Unavailable)?;
        if reply_len == 0 || reply_len > 1_048_576 {
            return Err(Error::Invalid);
        }
        let mut buf = vec![0u8; reply_len as usize];
        stream
            .read_exact(&mut buf)
            .await
            .map_err(|_| Error::Unavailable)?;
        Ok(serde_json::from_slice(&buf)?)
    })
    .await
    .map_err(|_| Error::Unavailable)?
}

pub(super) fn claim_pending_proposals(
    db: &mut rusqlite::Connection,
) -> Result<Vec<(String, i64, String)>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(String, i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT intent_id, version, payload_cbor_hex
             FROM outbox
             WHERE kind=?1 AND state='pending'
             ORDER BY intent_id ASC
             LIMIT ?2",
        )?;
        let mapped = stmt.query_map(params![OUTBOX_KIND, MAX_BATCH as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row?);
        }
        out
    };
    let mut claimed = Vec::with_capacity(rows.len());
    for (intent_id, version, payload_hex) in rows {
        let next = version.checked_add(1).ok_or(Error::Full)?;
        let updated = tx.execute(
            "UPDATE outbox SET state='dispatching', attempt=attempt+1, version=?1
             WHERE intent_id=?2 AND state='pending' AND version=?3",
            params![next, intent_id, version],
        )?;
        if updated == 1 {
            claimed.push((intent_id, next, payload_hex));
        }
    }
    tx.commit()?;
    Ok(claimed)
}

pub(super) fn mark_outbox_state(
    db: &mut rusqlite::Connection,
    intent_id: &str,
    expected_version: i64,
    next_state: &str,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let next = expected_version.checked_add(1).ok_or(Error::Full)?;
    let updated = tx.execute(
        "UPDATE outbox SET state=?1, version=?2
         WHERE intent_id=?3 AND state='dispatching' AND version=?4",
        params![next_state, next, intent_id, expected_version],
    )?;
    if updated != 1 {
        return Err(Error::Conflict(expected_version.max(0) as u64));
    }
    tx.commit()?;
    Ok(())
}

pub fn decode_proposal_from_cbor_hex(payload_hex: &str) -> Result<SpawnProposal> {
    if payload_hex.is_empty() || payload_hex.len() > MAX_OUTBOX_HEX {
        return Err(Error::Invalid);
    }
    let bytes = hex::decode(payload_hex).map_err(|_| Error::Invalid)?;
    let decoded = coglet_types::decode_profile(&bytes).map_err(|_| Error::Invalid)?;
    let map = decoded.as_map().ok_or(Error::Invalid)?;
    let field = |name: &str| {
        map.iter()
            .find_map(|(k, v)| (k.as_text() == Some(name)).then(|| v.as_text()).flatten())
    };
    let proposal_json = field("proposal_json").ok_or(Error::Invalid)?;
    let envelope_owner = field("owner").ok_or(Error::Invalid)?;
    let envelope_ticket = field("ticket").ok_or(Error::Invalid)?;
    let proposal: SpawnProposal = serde_json::from_str(proposal_json)?;
    if proposal.owner != envelope_owner || proposal.ticket != envelope_ticket {
        return Err(Error::Invalid);
    }
    Ok(proposal)
}
