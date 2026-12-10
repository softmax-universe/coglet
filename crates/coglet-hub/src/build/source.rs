//! Bounded fd-relative plain source capture. Paths selected by callers never
//! enter this reader; the configured root's parents are trusted provisioning.
use super::{Error, MAX_INPUT, MAX_SOURCE_BYTES, MAX_SOURCE_DEPTH, MAX_SOURCE_FILES, Result, io};
use nix::{
    dir::Dir,
    fcntl::{OFlag, open, openat},
    sys::stat::Mode,
};
use std::{
    collections::BTreeMap,
    ffi::CStr,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};
const MAX_ENTRIES: usize = 1024;
const FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_NONBLOCK)
    .union(OFlag::O_CLOEXEC);

fn root_file(path: &Path) -> Result<File> {
    open(path, FLAGS | OFlag::O_DIRECTORY, Mode::empty())
        .map(File::from)
        .map_err(|_| Error::Denied)
}
fn child_file(parent: &File, name: &CStr) -> Result<File> {
    openat(parent, name, FLAGS, Mode::empty())
        .map(File::from)
        .map_err(|_| Error::Denied)
}
struct Reader {
    max_file_bytes: usize,
    max_total_bytes: usize,
    entries: usize,
    bytes: usize,
    deadline: Instant,
    files: BTreeMap<String, Vec<u8>>,
}
impl Reader {
    fn walk(&mut self, file: File, prefix: &str, depth: usize) -> Result<()> {
        if depth > MAX_SOURCE_DEPTH {
            return Err(Error::Denied);
        }
        // Directory iteration owns a dup of this opened directory, not a path
        // vulnerable to replacement. Its parent fd remains held through openat.
        let mut dir = Dir::from_fd(io(file.try_clone())?.into()).map_err(|_| Error::Invalid)?;
        for entry in dir.iter() {
            let entry = entry.map_err(|_| Error::Invalid)?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            self.entries += 1;
            if self.entries > MAX_ENTRIES || Instant::now() >= self.deadline {
                return Err(Error::Full);
            }
            let text = name.to_str().map_err(|_| Error::Denied)?;
            if !(1..=128).contains(&text.len())
                || text.eq_ignore_ascii_case(".git")
                || !text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return Err(Error::Denied);
            }
            let relative = if prefix.is_empty() {
                text.into()
            } else {
                format!("{prefix}/{text}")
            };
            // Open first, classify the actual fd second. NONBLOCK prevents a
            // regular-file-to-FIFO substitution from parking a blocking worker.
            let child = child_file(&file, name)?;
            let meta = io(child.metadata())?;
            if meta.is_dir() {
                self.walk(child, &relative, depth + 1)?;
            } else if meta.is_file() {
                if meta.len() > self.max_file_bytes as u64 || self.files.len() >= MAX_SOURCE_FILES {
                    return Err(Error::Full);
                }
                let mut bytes = Vec::new();
                io(child
                    .take(self.max_file_bytes as u64 + 1)
                    .read_to_end(&mut bytes))?;
                self.bytes += bytes.len();
                if bytes.len() > self.max_file_bytes
                    || self.bytes > self.max_total_bytes
                    || Instant::now() >= self.deadline
                {
                    return Err(Error::Full);
                }
                self.files.insert(relative, bytes);
            } else {
                return Err(Error::Denied);
            }
        }
        Ok(())
    }
}
pub(super) fn read(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    read_bounded(root, MAX_INPUT, MAX_SOURCE_BYTES)
}
pub(super) fn read_compiled(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    read_bounded(root, 8 * 1024 * 1024, 16 * 1024 * 1024)
}
pub(super) fn read_build_inputs(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    read_bounded(root, 64 * 1024 * 1024, 128 * 1024 * 1024)
}
fn read_bounded(
    root: &Path,
    max_file_bytes: usize,
    max_total_bytes: usize,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut reader = Reader {
        max_file_bytes,
        max_total_bytes,
        entries: 0,
        bytes: 0,
        deadline: Instant::now() + Duration::from_secs(10),
        files: BTreeMap::new(),
    };
    reader.walk(root_file(root)?, "", 0)?;
    Ok(reader.files)
}

/// Apply the same plain-tree grammar and bounds to retained in-memory inputs.
/// A patch may introduce a file/directory collision absent from either input.
pub(super) fn validate(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    if files.len() > MAX_SOURCE_FILES {
        return Err(Error::Full);
    }
    let mut total = 0usize;
    for (path, bytes) in files {
        let parts: Vec<_> = path.split('/').collect();
        if parts.len() > MAX_SOURCE_DEPTH + 1
            || parts.iter().any(|p| {
                p.is_empty()
                    || matches!(*p, "." | "..")
                    || p.len() > 128
                    || p.eq_ignore_ascii_case(".git")
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
        {
            return Err(Error::Denied);
        }
        let mut prefix = String::new();
        for part in parts.iter().take(parts.len() - 1) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if files.contains_key(&prefix) {
                return Err(Error::Denied);
            }
        }
        total = total.checked_add(bytes.len()).ok_or(Error::Full)?;
        if bytes.len() > MAX_INPUT || total > MAX_SOURCE_BYTES {
            return Err(Error::Full);
        }
    }
    Ok(())
}

pub(super) fn validate_wasm(wasm: &[u8], manifest: &serde_json::Value, r3: bool) -> Result<()> {
    let mut features = wasmparser::WasmFeatures::MUTABLE_GLOBAL
        | wasmparser::WasmFeatures::SIGN_EXTENSION
        | wasmparser::WasmFeatures::MULTI_VALUE
        | wasmparser::WasmFeatures::BULK_MEMORY
        | wasmparser::WasmFeatures::REFERENCE_TYPES;
    if r3 {
        features |=
            wasmparser::WasmFeatures::FLOATS | wasmparser::WasmFeatures::SATURATING_FLOAT_TO_INT;
    }
    wasmparser::Validator::new_with_features(features)
        .validate_all(wasm)
        .map_err(|_| Error::Denied)?;
    super::admit_wasm(
        wasm,
        manifest["budgets"]["memory_pages"]
            .as_u64()
            .ok_or(Error::Invalid)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_source_bounds_match_plain_tree_admission() {
        let valid = BTreeMap::from([("dir/file.txt".into(), b"retained".to_vec())]);
        validate(&valid).unwrap();
        for path in [
            "",
            "/file",
            "a//b",
            "a/../b",
            "a/.git/b",
            "a/with space",
            "a/é",
        ] {
            assert!(
                validate(&BTreeMap::from([(path.into(), vec![])])).is_err(),
                "{path}"
            );
        }
        let mut collision = valid.clone();
        collision.insert("dir".into(), vec![]);
        assert!(validate(&collision).is_err());
        let mut too_many = BTreeMap::new();
        for n in 0..=MAX_SOURCE_FILES {
            too_many.insert(format!("f{n}"), vec![]);
        }
        assert!(matches!(validate(&too_many), Err(Error::Full)));
        assert!(matches!(
            validate(&BTreeMap::from([("large".into(), vec![0; MAX_INPUT + 1])])),
            Err(Error::Full)
        ));
        let too_deep = std::iter::repeat_n("d", MAX_SOURCE_DEPTH + 2)
            .collect::<Vec<_>>()
            .join("/");
        assert!(validate(&BTreeMap::from([(too_deep, vec![])])).is_err());
        let total_over = BTreeMap::from([
            ("one".into(), vec![0; MAX_INPUT]),
            ("two".into(), vec![0; MAX_INPUT]),
            ("three".into(), vec![0; MAX_INPUT]),
        ]);
        assert!(matches!(validate(&total_over), Err(Error::Full)));
    }
    #[test]
    fn source_walk_bounds_empty_directory_breadth() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..1025 {
            std::fs::create_dir(root.path().join(format!("d{n}"))).unwrap();
        }
        assert!(matches!(read(root.path()), Err(Error::Full)));
    }
    #[test]
    fn source_walk_fd_custody_survives_directory_replacement() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("source");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("guest.wat"), b"original").unwrap();
        std::fs::write(outside.path().join("guest.wat"), b"escaped").unwrap();
        let original = root_file(&path).unwrap();
        std::fs::rename(&path, root.path().join("retired")).unwrap();
        std::os::unix::fs::symlink(outside.path(), &path).unwrap();
        let mut reader = Reader {
            max_file_bytes: MAX_INPUT,
            max_total_bytes: MAX_SOURCE_BYTES,
            entries: 0,
            bytes: 0,
            deadline: Instant::now() + Duration::from_secs(1),
            files: BTreeMap::new(),
        };
        reader.walk(original, "", 0).unwrap();
        assert_eq!(reader.files["guest.wat"], b"original");
        assert!(read(&path).is_err(), "root symlink never followed");
        let parent = root_file(root.path()).unwrap();
        assert!(
            child_file(&parent, c"source").is_err(),
            "entry symlink never followed"
        );
    }
    #[test]
    fn source_walk_classifies_opened_fifo_without_waiting_for_writer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("guest.wat");
        std::fs::write(&path, b"regular").unwrap();
        let parent = root_file(root.path()).unwrap();
        // The old metadata/open split could observe a regular file, then open
        // this replacement FIFO. Use exactly that replacement with no writer.
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        std::fs::remove_file(&path).unwrap();
        nix::unistd::mkfifo(&path, Mode::S_IRUSR | Mode::S_IWUSR).unwrap();
        let file = child_file(&parent, c"guest.wat").unwrap();
        assert!(!file.metadata().unwrap().is_file());
        assert!(matches!(read(root.path()), Err(Error::Denied)));
    }
    #[test]
    fn source_walk_captures_nested_bytes_and_refuses_symlinks() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("nested")).unwrap();
        std::fs::write(root.path().join("nested/skill.txt"), b"exact\0bytes").unwrap();
        assert_eq!(
            read(root.path()).unwrap()["nested/skill.txt"],
            b"exact\0bytes"
        );
        std::os::unix::fs::symlink("nested/skill.txt", root.path().join("link")).unwrap();
        assert!(read(root.path()).is_err());
    }
}
