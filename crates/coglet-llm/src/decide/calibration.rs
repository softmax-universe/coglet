//! Explicit offline export of closed, caller-authorized local mock fixtures.
//! This is not journal discovery, provider consent, or a production data reader.
use super::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io::Read};

pub const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_EXPORT_REQUESTS: usize = 256;
pub const MAX_EXPORT_RECORDS: usize = MAX_EXPORT_REQUESTS * MAX_QUESTIONS;
const MAX_DATABASE_BYTES: u64 = 16 * 1024 * 1024;

/// Original request plus an exact, explicitly versioned identity per question.
/// Identity semantics/versioning are the caller's responsibility, not inferred.
#[derive(Clone, Debug)]
pub struct ExportRequest {
    pub request: DecideAsk,
    pub questions: BTreeMap<String, String>,
}

/// Open only an existing, closed fixture snapshot. Immutable mode prevents SQLite
/// creating WAL/SHM/journal sidecars. Refuse existing sidecars rather than silently
/// ignoring uncheckpointed results. Never pass a live/production journal here.
pub fn export_fixture(path: &Path, requests: &[ExportRequest]) -> Result<Vec<u8>> {
    if requests.len() > MAX_EXPORT_REQUESTS {
        return Err(Error::InvalidRequest);
    }
    let path = fs::canonicalize(path).map_err(|_| Error::Journal)?;
    let info = fs::metadata(&path).map_err(|_| Error::Journal)?;
    if !info.is_file() || info.len() > MAX_DATABASE_BYTES {
        return Err(Error::Journal);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        if fs::symlink_metadata(sidecar).is_ok() {
            return Err(Error::Journal);
        }
    }
    // Percent-encode the entire absolute path: caller path bytes cannot inject
    // URI parameters. No mode that creates or writes a database is available.
    let path = path.to_str().ok_or(Error::Journal)?;
    let encoded: String = path.bytes().map(|b| format!("%{b:02X}")).collect();
    let conn = Connection::open_with_flags(
        format!("file:{encoded}?mode=ro&immutable=1"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|_| Error::Journal)?;
    let journal = Journal { conn };
    let mut ids = BTreeSet::new();
    let mut output = Vec::new();
    let mut input_bytes = 0usize;
    let mut records = 0usize;
    for item in requests {
        item.request.validate()?;
        input_bytes = input_bytes
            .checked_add(request_json(&item.request).to_string().len())
            .ok_or(Error::InvalidRequest)?;
        if input_bytes > MAX_EXPORT_BYTES
            || !ids.insert(&item.request.id)
            || item.questions.len() != item.request.questions.len()
            || item.request.questions.keys().ne(item.questions.keys())
            || item
                .questions
                .values()
                .any(|s| s.is_empty() || s.len() > 1024 || s.chars().count() > 256)
        {
            return Err(Error::InvalidRequest);
        }
        // Bound database BLOB allocation before reusing the authoritative replay
        // path (exact original request, complete result, canonical result bytes).
        let (request_size, result_size): (i64, Option<i64>) = journal
            .conn
            .query_row(
                "SELECT length(request),length(result) FROM typed_decisions WHERE id=?",
                [&item.request.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| Error::Journal)?;
        if request_size > MAX_RECORD_BYTES as i64
            || result_size.is_none_or(|n| n > MAX_RECORD_BYTES as i64)
        {
            return Err(Error::InvalidAnswer);
        }
        let result = journal.replay(&item.request)?;
        for (name, answer) in result.answers {
            records += 1;
            if records > MAX_EXPORT_RECORDS {
                return Err(Error::InvalidRequest);
            }
            // Length-delimited tuple, domain separated, no delimiter collisions
            // and no raw request IDs in exported data. Retain all 256 hash bits.
            let mut hash = Sha256::new();
            hash.update(b"coglet-decision-calibration-v1\0");
            for part in [item.request.id.as_bytes(), name.as_bytes()] {
                hash.update((part.len() as u64).to_be_bytes());
                hash.update(part);
            }
            let id: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            let row = json!({"decision_id": id, "question": item.questions[&name],
                "confidence_millionths": answer.confidence().millionths()});
            let bytes = serde_json::to_vec(&row).map_err(|_| Error::InvalidAnswer)?;
            if output.len() + bytes.len() + 1 > MAX_EXPORT_BYTES {
                return Err(Error::InvalidRequest);
            }
            output.extend(bytes);
            output.push(b'\n');
        }
    }
    // Nothing escapes until every requested recording has passed validation.
    Ok(output)
}

fn open_regular_manifest(path: &Path) -> Result<fs::File> {
    // Nonblocking open (Unix) matches report.py: a FIFO cannot hang before the
    // regular-file check. O_NONBLOCK has no effect on regular-file reads.
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| Error::InvalidRequest)?
    };
    #[cfg(not(unix))]
    let file = fs::File::open(path).map_err(|_| Error::InvalidRequest)?;
    let info = file.metadata().map_err(|_| Error::InvalidRequest)?;
    if !info.is_file() || info.len() > MAX_EXPORT_BYTES as u64 {
        return Err(Error::InvalidRequest);
    }
    Ok(file)
}

/// Read a bounded canonical JSON manifest. Canonical compact sorted-key JSON
/// (optionally one trailing newline) rules out duplicate/ambiguous fields without
/// introducing a second serialization dependency. No error includes input bytes.
pub fn read_manifest(path: &Path) -> Result<Vec<ExportRequest>> {
    let file = open_regular_manifest(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_EXPORT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::InvalidRequest)?;
    if bytes.len() > MAX_EXPORT_BYTES {
        return Err(Error::InvalidRequest);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidRequest)?;
    if value.to_string().as_bytes() != bytes {
        return Err(Error::InvalidRequest);
    }
    let items = value.as_array().ok_or(Error::InvalidRequest)?;
    if items.len() > MAX_EXPORT_REQUESTS {
        return Err(Error::InvalidRequest);
    }
    items
        .iter()
        .map(|item| {
            let r = &item["request"];
            let text = |v: &Value| v.as_str().map(str::to_owned).ok_or(Error::InvalidRequest);
            let state = r["state"]
                .as_array()
                .ok_or(Error::InvalidRequest)?
                .iter()
                .map(|s| {
                    if s.as_object().is_none_or(|o| o.len() != 1) {
                        return Err(Error::InvalidRequest);
                    }
                    if let Some(v) = s.get("text") {
                        Ok(StatePart::Text(text(v)?))
                    } else if let Some(v) = s.get("image_ref") {
                        Ok(StatePart::ImageRef(text(v)?))
                    } else if let Some(v) = s.get("json") {
                        Ok(StatePart::Json(v.clone()))
                    } else {
                        Err(Error::InvalidRequest)
                    }
                })
                .collect::<Result<_>>()?;
            let questions = r["questions"]
                .as_object()
                .ok_or(Error::InvalidRequest)?
                .iter()
                .map(|(k, q)| {
                    let instructions = text(&q["instructions"])?;
                    let labels = |field| {
                        q[field]
                            .as_array()
                            .ok_or(Error::InvalidRequest)?
                            .iter()
                            .map(&text)
                            .collect::<Result<Vec<_>>>()
                    };
                    let question = match q["kind"].as_str() {
                        Some("choice") => Question::Choice {
                            instructions,
                            options: labels("options")?,
                        },
                        Some("score") => Question::Score {
                            instructions,
                            levels: labels("levels")?,
                        },
                        Some("noul") => Question::Noul { instructions },
                        _ => return Err(Error::InvalidRequest),
                    };
                    Ok((k.clone(), question))
                })
                .collect::<Result<_>>()?;
            let request = DecideAsk {
                id: text(&r["id"])?,
                model: text(&r["model"])?,
                state,
                questions,
            };
            request.validate()?;
            if request_json(&request) != *r || item.as_object().is_none_or(|o| o.len() != 2) {
                return Err(Error::InvalidRequest);
            }
            let questions = item["questions"]
                .as_object()
                .ok_or(Error::InvalidRequest)?
                .iter()
                .map(|(k, v)| Ok((k.clone(), text(v)?)))
                .collect::<Result<_>>()?;
            Ok(ExportRequest { request, questions })
        })
        .collect()
}
