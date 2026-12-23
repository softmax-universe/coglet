//! Reads operator files that only the service's own user may hold.
use serde::de::DeserializeOwned;
use std::{fs::OpenOptions, path::Path};

pub fn read_private_bytes(
    path: &Path,
    service_uid: u32,
    limit: u64,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // Inspect the opened inode, not a check-then-read pathname. NONBLOCK avoids
    // hanging on a FIFO; NOFOLLOW refuses a substituted final symlink.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != service_uid
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || meta.len() > limit
    {
        return Err("config must be a service-owned private regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("private file exceeds size limit".into());
    }
    Ok(bytes)
}
pub fn read_private_json<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
) -> Result<T, Box<dyn std::error::Error>> {
    read_private_json_limit(path, service_uid, 1_048_576)
}
pub fn read_work_recovery_json<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
) -> Result<T, Box<dyn std::error::Error>> {
    read_private_json_limit(
        path,
        service_uid,
        coglet_runtime::MAX_WORK_RECOVERY_BYTES as u64,
    )
}
fn read_private_json_limit<T: DeserializeOwned>(
    path: &Path,
    service_uid: u32,
    limit: u64,
) -> Result<T, Box<dyn std::error::Error>> {
    let bytes = read_private_bytes(path, service_uid, limit)?;
    if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return Err("config must be a bounded JSON object".into());
    }
    // Direct typed decoding preserves duplicate-field rejection.
    Ok(serde_json::from_slice(&bytes)?)
}
