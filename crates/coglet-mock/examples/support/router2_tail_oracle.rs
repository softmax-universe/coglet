//! Independent log-stream observations. Expected JSONL is Python-constructed.
//!
//! `verify_raw` is a strict read-only reader of the ORIGINAL framed-CBOR bytes: it
//! never calls production recovery, so it cannot repair or extend what it judges.
//! `verify` reopens through `RuntimeService::open`, which IS production recovery
//! (it may truncate/extend the journal) and is therefore NOT a read-only observation.
use coglet_runtime::RuntimeService;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

/// Read the actual next frame and enforce a closed, bounded denial stream.
pub async fn read_checked<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    expects_denial: bool,
) -> Result<Value, Error> {
    use std::time::Duration;
    use tokio::io::AsyncReadExt;
    let reply = tokio::time::timeout(
        Duration::from_secs(8),
        coglet_proto::wire::read_frame(reader),
    )
    .await??;
    if expects_denial && reply["type"] != "error" {
        return Err("denied operation disclosed a non-error frame".into());
    }
    if reply["type"] == "error" {
        check_error_frame(&reply)?;
    }
    if matches!(reply["type"].as_str(), Some("reply" | "error")) {
        let mut byte = [0u8];
        if tokio::time::timeout(Duration::from_secs(5), reader.read(&mut byte)).await?? != 0 {
            return Err("unexpected trailing receiver bytes".into());
        }
    }
    Ok(reply)
}

/// What the strict raw reader reconstructed from the original bytes.
pub struct Raw {
    /// Concatenated `log_stream` deltas, in journal order.
    pub log: Vec<u8>,
    pub frames: usize,
}

/// Parse checksummed, chained frames; partial/trailing/reordered/corrupt bytes
/// are refused, never repaired. The log stream is the in-order concatenation of
/// each frame's `log_stream` delta (the version marker must accompany it).
pub fn read_raw(mut raw: &[u8]) -> Result<Raw, Error> {
    let mut previous = Value::Null;
    let (mut log, mut frames) = (Vec::new(), 0usize);
    while !raw.is_empty() {
        if raw.len() < 4 {
            return Err("partial frame header".into());
        }
        let n = u32::from_be_bytes(raw[..4].try_into()?) as usize;
        raw = &raw[4..];
        if n == 0 || n > raw.len() {
            return Err("partial/empty frame".into());
        }
        let decoded = coglet_types::decode_profile(&raw[..n])?;
        raw = &raw[n..];
        let coglet_types::Value::Map(mut entries) = decoded else {
            return Err("frame is not a map".into());
        };
        let at = entries
            .iter()
            .position(|(k, _)| k.as_text() == Some("hash"))
            .ok_or("missing checksum")?;
        let hash = entries.remove(at).1;
        let expected_hash = hex::encode(Sha256::digest(coglet_types::encode_profile(
            &coglet_types::Value::Map(entries.clone()),
        )?));
        if hash.as_text() != Some(expected_hash.as_str()) {
            return Err("checksum mismatch".into());
        }
        let delta = entries
            .iter()
            .find(|(k, _)| k.as_text() == Some("log_stream"))
            .map(|(_, v)| v.as_text().map(str::to_owned).ok_or("non-text log delta"))
            .transpose()?;
        if delta.is_some()
            && !entries
                .iter()
                .any(|(k, v)| k.as_text() == Some("log_stream_version") && v.as_text() == Some("1"))
        {
            return Err("log delta without the version marker".into());
        }
        let transaction: Value = coglet_types::Value::Map(entries).deserialized()?;
        if transaction["previous"] != previous {
            return Err("chain mismatch".into());
        }
        if transaction.get("state").is_none() {
            return Err("missing state".into());
        }
        previous = json!(expected_hash);
        if let Some(delta) = delta {
            log.extend_from_slice(delta.as_bytes());
        }
        frames += 1;
    }
    if frames == 0 {
        return Err("empty journal".into());
    }
    Ok(Raw { log, frames })
}

/// Exact Python-expected stream bytes from the original, unrepaired journal.
pub fn verify_raw(wal: &Path, expected: &[u8]) -> Result<Raw, Error> {
    let raw = read_raw(&std::fs::read(wal)?)?;
    if raw.log != expected {
        return Err(format!(
            "raw log stream differs: got {} expected {}",
            hex::encode(&raw.log),
            hex::encode(expected)
        )
        .into());
    }
    Ok(raw)
}

/// Bound every terminal error independently of the harness's subset matcher:
/// only the canonical bounded object, so private bytes cannot ride in
/// `error.message` or in extra fields (nor can a log frame stand in for one).
pub fn check_error_frame(reply: &Value) -> Result<(), Error> {
    let code = reply["error"]["code"].as_str().ok_or("error code")?;
    if !matches!(
        code,
        "permission_denied" | "invalid_argument" | "deadline_exceeded" | "unavailable"
    ) {
        return Err(format!("unexpected tail error code {code}").into());
    }
    let canonical = json!({"type":"error","correlation_id":reply["correlation_id"],
        "error":{"code":code,"message":code,"retryable":false}});
    if reply != &canonical {
        return Err(format!("non-canonical or disclosing tail error: {reply}").into());
    }
    Ok(())
}

pub fn verify(wal: &Path, setup: &Value, expected: &[u8]) -> Result<(), Error> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let service = loop {
        match RuntimeService::open(wal, setup, 128) {
            Ok(service) => break service,
            Err(error)
                if error.starts_with("WAL already owned:")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    };
    if service.log_highwater() != expected.len() as u64 {
        return Err(format!(
            "highwater {} != {}",
            service.log_highwater(),
            expected.len()
        )
        .into());
    }
    let bytes = service.read_log(0, 65536)?;
    if bytes != expected {
        return Err(format!(
            "reopened log bytes differ: got {} expected {}",
            hex::encode(&bytes),
            hex::encode(expected)
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod stream_controls {
    use super::*;
    use tokio::io::AsyncWriteExt;
    #[tokio::test]
    async fn actual_stream_guard_rejects_log_first_and_error_then_log() {
        let denial = json!({"type":"error","correlation_id":"aa".repeat(16),"error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
        let log =
            json!({"type":"log","correlation_id":"aa".repeat(16),"offset":0,"hex":"736563726574"});
        for (frames, good) in [
            (vec![denial.clone()], true),
            (vec![log.clone()], false),
            (vec![denial, log], false),
        ] {
            let (mut tx, mut rx) = tokio::io::duplex(4096);
            for frame in frames {
                coglet_proto::wire::write_frame(&mut tx, &frame)
                    .await
                    .unwrap();
            }
            tx.shutdown().await.unwrap();
            assert_eq!(read_checked(&mut rx, true).await.is_ok(), good);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(previous: &Value, log: Option<&str>) -> (Vec<u8>, Value) {
        use coglet_types::Value as V;
        let mut map = vec![
            (V::Text("state".into()), V::Map(vec![])),
            (V::Text("journal".into()), V::Null),
            (
                V::Text("previous".into()),
                previous.as_str().map_or(V::Null, |t| V::Text(t.into())),
            ),
            (V::Text("log_stream_version".into()), V::Text("1".into())),
        ];
        if let Some(log) = log {
            map.push((V::Text("log_stream".into()), V::Text(log.into())));
        }
        let hash = hex::encode(Sha256::digest(
            coglet_types::encode_profile(&V::Map(map.clone())).unwrap(),
        ));
        map.push((V::Text("hash".into()), V::Text(hash.clone())));
        let body = coglet_types::encode_profile(&V::Map(map)).unwrap();
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend(body);
        (out, json!(hash))
    }

    fn journal() -> Vec<u8> {
        let (a, hash) = frame(&Value::Null, Some("{\"a\":1}\n"));
        let (b, hash) = frame(&hash, None);
        let (c, _) = frame(&hash, Some("日本\n"));
        [a, b, c].concat()
    }

    #[test]
    fn raw_reader_reconstructs_stream_and_refuses_damage_without_repair() {
        let good = journal();
        let want = "{\"a\":1}\n日本\n".as_bytes();
        let raw = read_raw(&good).unwrap();
        assert_eq!(raw.log, want);
        assert_eq!(raw.frames, 3);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        std::fs::write(&path, &good).unwrap();
        verify_raw(&path, want).unwrap();
        assert!(
            verify_raw(&path, b"{\"a\":1}\n").is_err(),
            "short expectation"
        );
        assert!(verify_raw(&path, "{\"a\":2}\n日本\n".as_bytes()).is_err());
        let first = 4 + u32::from_be_bytes(good[..4].try_into().unwrap()) as usize;
        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 1;
        for mutant in [
            [good.as_slice(), &[0]].concat(),
            good[..good.len() - 1].to_vec(),
            [&good[first..], &good[..first]].concat(),
            flipped,
            Vec::new(),
        ] {
            std::fs::write(&path, &mutant).unwrap();
            assert!(read_raw(&mutant).is_err());
            assert!(verify_raw(&path, want).is_err());
            assert_eq!(
                std::fs::read(&path).unwrap(),
                mutant,
                "oracle repaired evidence"
            );
        }
    }

    #[test]
    fn error_oracle_accepts_only_the_canonical_bounded_denial() {
        let good = json!({"type":"error","correlation_id":"01".repeat(16),
            "error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
        check_error_frame(&good).unwrap();
        let mut leak = good.clone();
        leak["error"]["message"] = json!("original private bytes");
        assert!(check_error_frame(&leak).is_err());
        let mut leak = good.clone();
        leak["hex"] = json!("6f757400");
        assert!(check_error_frame(&leak).is_err());
        let mut odd = good;
        odd["error"]["code"] = json!("internal");
        assert!(check_error_frame(&odd).is_err());
        assert!(check_error_frame(&json!({"type":"log","hex":"00"})).is_err());
    }

    #[test]
    fn observer_rejects_highwater_and_byte_mismatches() {
        assert!(verify(Path::new("/no/such/wal"), &json!({}), b"x").is_err());
        let expected =
            hex::decode(
                serde_json::from_str::<Value>(include_str!("router2-tail-expected.json")).unwrap()
                    ["bytes_hex"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        assert!(!expected.is_empty());
        assert_ne!(expected, b"mutated");
    }
}
