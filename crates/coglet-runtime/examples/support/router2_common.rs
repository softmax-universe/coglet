//! Shared wire and fixture-signing helpers for the router2 peer scenarios.
use super::Error;
use coglet_proto::{
    manage_patch::{Patch, code_tree_hash},
    wire,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

pub fn signed_patch(
    hub: &str,
    target: &str,
    expected: &Value,
    generation: u64,
) -> Result<(Vec<u8>, String), Error> {
    let mut files = BTreeMap::new();
    for (path, bytes) in expected["code_files"].as_object().ok_or("code_files")? {
        files.insert(path.clone(), bytes.as_str().ok_or("hex")?.to_owned());
    }
    if code_tree_hash(&files)? != expected["code_revision"] {
        return Err("Rust and Python code tree hashes differ".into());
    }
    sign_files(hub, target, &files, generation)
}

pub fn sign_files(
    hub: &str,
    target: &str,
    files: &BTreeMap<String, String>,
    generation: u64,
) -> Result<(Vec<u8>, String), Error> {
    let revision = code_tree_hash(files)?;
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    let parsed = Patch::from_value(value.clone())?;
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    value["signature"] = json!(hex::encode(
        hub_key.sign(&parsed.preimage(hub, target)?).to_bytes()
    ));
    Ok((wire::encode(&value)?, revision))
}

pub async fn transfer(
    connection: &iroh::endpoint::Connection,
    request: Value,
    data: &[u8],
) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    let mut sent = 0usize;
    let id = request["correlation_id"].clone();
    loop {
        let frame =
            tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
        if frame["type"] == "credit" {
            let allow = frame["bytes"].as_u64().ok_or("credit")? as usize;
            while sent < allow.min(data.len()) {
                let end = (sent + 32768).min(allow).min(data.len());
                wire::write_frame(
                    &mut send,
                    &json!({"type":"chunk","correlation_id":id,"offset":sent,"hex":hex::encode(&data[sent..end])}),
                )
                .await?;
                sent = end;
            }
            if sent == data.len() {
                wire::write_frame(&mut send, &json!({"type":"end","correlation_id":id})).await?;
                send.finish()?;
            }
            continue;
        }
        let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
        if eof.is_some() {
            return Err("trailing patch bytes".into());
        }
        return Ok(frame);
    }
}

pub async fn unary(
    connection: &iroh::endpoint::Connection,
    request: Value,
) -> Result<Value, Error> {
    let (mut send, mut recv) = connection.open_bi().await?;
    wire::write_frame(&mut send, &request).await?;
    send.finish()?;
    let reply =
        tokio::time::timeout(Duration::from_secs(10), wire::read_frame(&mut recv)).await??;
    let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
    if eof.is_some() {
        return Err("trailing unary bytes".into());
    }
    Ok(reply)
}
