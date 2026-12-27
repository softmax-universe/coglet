//! The files a local server must never reach, and the check that no sandbox
//! rule covers them.
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// The adapter's own files. Every server's pins and secrets are protected too.
#[derive(Clone, Default, Debug)]
pub struct ProtectedPaths {
    pub config_file: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub kill_file: Option<PathBuf>,
    pub socket_path: Option<PathBuf>,
}

/// A protected path, and whether its directory must stay unwritable as well.
#[derive(Default)]
pub(crate) struct Guard(pub Vec<(PathBuf, bool)>);

/// Resolve the deepest existing ancestor and append the rest, so that a path
/// that does not exist yet can still be compared.
pub(crate) fn normalize(path: &Path) -> Result<PathBuf, String> {
    let fail = |why: &str| format!("{}: {why}", path.display());
    let absolute = std::path::absolute(path).map_err(|e| fail(&e.to_string()))?;
    let (mut base, mut rest) = (absolute.as_path(), Vec::new());
    loop {
        match base.canonicalize() {
            Ok(mut found) => {
                found.extend(rest.iter().rev());
                return Ok(found);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if base.symlink_metadata().is_ok() {
                    return Err(fail("dangling symlink or unresolvable path"));
                }
                // `file_name` is `None` for a path ending in `..`.
                let name = base
                    .file_name()
                    .ok_or_else(|| fail("`..` after a missing part"))?;
                rest.push(name);
                base = base.parent().ok_or_else(|| fail("no existing ancestor"))?;
            }
            Err(e) => return Err(fail(&e.to_string())),
        }
    }
}

/// Every directory entry looked up to reach `path`, through each symlink.
pub(crate) fn lookups(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut rest = std::path::absolute(path).map_err(|e| e.to_string())?;
    let (mut at, mut found) = (PathBuf::new(), Vec::new());
    // As many links as the kernel follows.
    'link: for _ in 0..=40 {
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                at.pop();
                continue;
            }
            at.push(part);
            found.push(at.clone());
            if let Ok(target) = at.read_link() {
                at.pop();
                rest = target.join(parts.as_path());
                continue 'link;
            }
        }
        return Ok(found);
    }
    Err(format!("{}: too many symlinks", path.display()))
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Guard {
    /// Refuse `path` (already normalized) if it is, holds or lies in a
    /// protected path, or, to `write`, a protected file's directory.
    pub fn check(&self, path: &Path, write: bool) -> Result<(), String> {
        for (protected, with_parent) in &self.0 {
            let resolved = normalize(protected)?;
            // The directories that hold the file, and its link if it is one.
            let mut parents: Vec<_> = resolved
                .parent()
                .map(Path::to_path_buf)
                .into_iter()
                .collect();
            let mut forbidden = vec![resolved];
            if let (Some(parent), Some(name)) = (protected.parent(), protected.file_name()) {
                // A bare file name has an empty parent: the current directory.
                let parent = normalize(&Path::new(".").join(parent))?;
                // The entry itself, should it be a symlink.
                forbidden.push(parent.join(name));
                parents.push(parent);
            }
            if write && *with_parent {
                forbidden.extend(parents);
            }
            if forbidden.iter().any(|f| overlap(path, f)) {
                return Err(format!(
                    "{} overlaps the protected {}",
                    path.display(),
                    protected.display()
                ));
            }
        }
        Ok(())
    }
}
