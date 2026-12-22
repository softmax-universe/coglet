//! Relative-path guard and atomic file writes shared by the host store and blob writer.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use coglet_skills::StoreError;

/// Validates a store-relative path and returns its `/`-split segments.
///
/// Rejects empty paths, a leading `/`, a trailing `/`, empty / `.` / `..` segments, any `.git`
/// segment (any case), backslashes, NUL and every other control character.
pub(crate) fn check_rel(rel: &str) -> Result<Vec<&str>, StoreError> {
    let bad = |why: &str| {
        Err(StoreError::Backend(format!(
            "illegal store path ({why}): {rel:?}"
        )))
    };
    if rel.is_empty() {
        return bad("empty");
    }
    if rel.starts_with('/') {
        return bad("absolute");
    }
    if rel.chars().any(|c| c.is_control() || c == '\\') {
        return bad("control character or backslash");
    }
    let segs: Vec<&str> = rel.split('/').collect();
    for s in &segs {
        if s.is_empty() || *s == "." || *s == ".." {
            return bad("empty, `.` or `..` segment");
        }
        if s.eq_ignore_ascii_case(".git") {
            return bad(".git segment");
        }
    }
    Ok(segs)
}

/// Absolute location of `rel` under `root` after [`check_rel`], rejecting a symlink at any existing
/// component below `root` (`root` itself may be one). Checked at call time only: the host is the
/// tree's single owner, so this does not defend against a concurrent swap.
pub(crate) fn resolve(root: &Path, rel: &str) -> Result<PathBuf, StoreError> {
    let mut p = root.to_path_buf();
    for s in check_rel(rel)? {
        p.push(s);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_symlink() => {
                return Err(StoreError::Backend(format!(
                    "illegal store path (symlink): {rel:?}"
                )));
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => return Err(io("stat", &p, &e)),
        }
    }
    Ok(p)
}

pub(crate) fn io(what: &str, path: &Path, e: &std::io::Error) -> StoreError {
    StoreError::Backend(format!("{what} {}: {e}", path.display()))
}

/// Reads `path`, mapping "missing file" (or a missing / non-directory ancestor) to `None`.
pub(crate) fn read_opt(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        // A directory sitting where a file is expected reads as absent, not as a backend failure.
        Err(_) if path.is_dir() => Ok(None),
        Err(e) => Err(io("read", path, &e)),
    }
}

/// Writes `bytes` to `path` atomically: parent directories are created, the bytes go to a unique
/// sibling temp file that is synced, then renamed over the destination.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| StoreError::Backend(format!("no parent for {}", path.display())))?;
    fs::create_dir_all(parent).map_err(|e| io("mkdir", parent, &e))?;
    let mut tmp = tempfile_in(parent)?;
    tmp.1
        .write_all(bytes)
        .map_err(|e| io("write", &tmp.0, &e))?;
    tmp.1.sync_all().map_err(|e| io("sync", &tmp.0, &e))?;
    drop(tmp.1);
    fs::rename(&tmp.0, path).map_err(|e| {
        let _ = fs::remove_file(&tmp.0);
        io("rename to", path, &e)
    })
}

/// Creates a uniquely named `.tmp-*` file in `dir` (never visible to tree walks, see `walk`).
fn tempfile_in(dir: &Path) -> Result<(PathBuf, fs::File), StoreError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    for _ in 0..64 {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let p = dir.join(format!(".tmp-{}-{n}", std::process::id()));
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io("create temp in", dir, &e)),
        }
    }
    Err(StoreError::Backend(format!(
        "could not allocate a temp file in {}",
        dir.display()
    )))
}

/// Deterministic (UTF-8 byte order) recursive listing of regular files under `dir` as `/`-joined
/// paths relative to `base`. Dot-files (including temp files) and non-UTF-8 names are skipped.
pub(crate) fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), StoreError> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io("list", dir, &e)),
    };
    let mut names: Vec<(String, PathBuf, bool)> = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| io("list", dir, &e))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let ft = entry
            .file_type()
            .map_err(|e| io("stat", &entry.path(), &e))?;
        // Symlinks are never followed: a link could point outside the tree.
        if ft.is_symlink() {
            continue;
        }
        names.push((name, entry.path(), ft.is_dir()));
    }
    names.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (_, path, is_dir) in names {
        if is_dir {
            walk(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .map_err(|_| StoreError::Backend(format!("escaped root: {}", path.display())))?;
            let parts: Vec<&str> = rel.iter().filter_map(|s| s.to_str()).collect();
            out.push(parts.join("/"));
        }
    }
    Ok(())
}
