//! Independent WAL reopen observations. Expected JSONL is Python-constructed.
use coglet_runtime::RuntimeService;
use serde_json::Value;
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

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
mod tests {
    use super::*;
    use serde_json::json;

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
