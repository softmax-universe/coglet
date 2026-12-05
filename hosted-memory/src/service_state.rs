//! Fail-closed service metadata gate; independent of native guest availability.
use std::{fs, path::Path};

pub fn present(path: &Path) -> bool {
    // Inaccessible paths and dangling symlinks must block too.
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

pub fn recovery_blocked(root: &Path) -> bool {
    present(&root.join("recovery.pending.json")) || present(&root.join("head.next"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Root(PathBuf);
    impl Root {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "memory-state-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn recovery_crash_windows_stay_closed_even_without_refusal() {
        let r = Root::new();
        assert!(!recovery_blocked(&r.0));
        fs::write(r.0.join("recovery.pending.json"), b"begun").unwrap();
        // Before Store recovery, Store-terminal/head-old, head-new/marker-old,
        // and marker-archived/journal-pending all retain the same gate.
        for head in [b"old".as_slice(), b"terminal".as_slice()] {
            fs::write(r.0.join("head.json"), head).unwrap();
            assert!(recovery_blocked(&r.0));
        }
        fs::write(r.0.join("refused-aborted-0001.json"), b"original marker").unwrap();
        assert!(recovery_blocked(&r.0));
        fs::rename(
            r.0.join("recovery.pending.json"),
            r.0.join("recovery-aborted-0001.json"),
        )
        .unwrap();
        assert!(!recovery_blocked(&r.0));
    }
    #[test]
    fn head_next_alone_blocks() {
        let r = Root::new();
        fs::write(r.0.join("head.next"), b"partial").unwrap();
        assert!(recovery_blocked(&r.0));
    }
    #[test]
    fn dangling_partial_state_never_looks_absent() {
        let r = Root::new();
        symlink(r.0.join("missing"), r.0.join("recovery.pending.json")).unwrap();
        assert!(recovery_blocked(&r.0));
    }
}
