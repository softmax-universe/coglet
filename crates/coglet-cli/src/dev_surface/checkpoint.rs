//! Private supervisor-selected recordings, not an MCP filesystem capability.
use super::{MAX_BYTES, Session};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    version: u32,
    fixture: Value,
    records: Vec<Value>,
    sha256: String,
}
fn digest(version: u32, fixture: &Value, records: &[Value]) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
        version, fixture, records,
    ))?)))
}

impl Session {
    /// Resume only after binding the supervisor's fixture and independently
    /// replaying/reconstructing every committed record. Failure leaves the head
    /// and output selection untouched. This is deliberately not an MCP tool.
    pub fn resume_checkpoint(&mut self, path: &Path) -> Result<()> {
        ensure!(self.grant, "dev grant required");
        let raw = crate::read_private(path, MAX_BYTES as u64)?;
        // Do not surface parser fragments containing private fixture bytes.
        let recording: Recording =
            serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid dev checkpoint"))?;
        ensure!(recording.version == 1, "unsupported dev checkpoint");
        ensure!(
            recording.fixture == self.fixture,
            "dev checkpoint fixture mismatch"
        );
        ensure!(
            recording.sha256 == digest(recording.version, &recording.fixture, &recording.records)?,
            "dev checkpoint digest mismatch"
        );
        let candidate = self.verified_prefix(&recording.records)?;
        self.runtime = Some(candidate);
        Ok(())
    }

    /// Select publication before serving MCP. No file is changed until a
    /// successful load, scrub or force_think commits a verified candidate.
    pub fn checkpoint_out(&mut self, path: &Path) {
        self.checkpoint_out = Some(path.to_owned());
    }

    pub(super) fn publish_checkpoint(&self, candidate: &coglet_runtime::Runtime) -> Result<()> {
        let Some(path) = &self.checkpoint_out else {
            return Ok(());
        };
        let records = candidate.records();
        // Never serialize a failed/uncommitted step or trust an exported head.
        self.verified_prefix(records)?;
        let bytes = serde_json::to_vec(&Recording {
            version: 1,
            fixture: self.fixture.clone(),
            records: records.to_vec(),
            sha256: digest(1, &self.fixture, records)?,
        })?;
        ensure!(bytes.len() <= MAX_BYTES, "dev checkpoint too large");
        publish(path, &bytes)
    }
}

fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => ensure!(meta.is_file(), "checkpoint output must be a regular file"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = std::fs::File::open(parent)?;
    // tempfile uses owner-only permissions. Same-directory rename is the only
    // publication point; all serialization, verification and writes precede it.
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).context("publish dev checkpoint")?;
    // Rename has committed: a directory-sync error must not be reported as a
    // refused tool with an unchanged disk head. File contents were synced above.
    if directory.sync_all().is_err() {
        eprintln!("coglet: dev checkpoint published; directory durability sync failed");
    }
    Ok(())
}
