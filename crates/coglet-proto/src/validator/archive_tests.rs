use super::super::{Limits, pack};
use super::*;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "coglet-archive-{}",
            iroh::SecretKey::generate().public()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn git(root: &Path, date: &str, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("git")
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
fn fixture(
    date: &str,
    populated: bool,
    empty_subtree: bool,
    payload: usize,
) -> (Objects, Job, Vec<u8>) {
    fixture_identity(date, populated, empty_subtree, payload, None)
}
fn fixture_identity(
    date: &str,
    populated: bool,
    empty_subtree: bool,
    payload: usize,
    whitespace: Option<&str>,
) -> (Objects, Job, Vec<u8>) {
    let root = Root::new();
    let p = &root.0;
    git(p, date, &["init", "--quiet", "--initial-branch=main"], b"");
    if populated {
        for name in [
            format!("{}/{}/f", "j".repeat(90), "k".repeat(80)),
            format!("{}/{}", "l".repeat(154), "m".repeat(100)),
            format!(
                "{}/{}/{}/{}/f",
                "n".repeat(200),
                "o".repeat(200),
                "p".repeat(200),
                "q".repeat(200)
            ),
            "a-file".to_owned(),
            "a/x".into(),
            "a0".into(),
            "é.txt".into(),
            "日本語".repeat(20),
            "x".repeat(99),
            "y".repeat(100),
            "z".repeat(101),
            format!("{}/f", "d".repeat(120)),
            format!("{}/z", "e".repeat(155)),
            format!("{}/q", "f".repeat(156)),
            format!(
                "{}/{}/{}",
                "g".repeat(120),
                "h".repeat(120),
                "i".repeat(120)
            ),
        ] {
            let file = p.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, vec![b'v'; payload]).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p.join("a-file"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(p, date, &["add", "."], b"");
    }
    git(
        p,
        date,
        &["commit", "--allow-empty", "--quiet", "-m", "oracle"],
        b"",
    );
    if empty_subtree {
        let empty = String::from_utf8(git(
            p,
            date,
            &["hash-object", "-t", "tree", "-w", "--stdin"],
            b"",
        ))
        .unwrap();
        let mut listing = git(p, date, &["ls-tree", "HEAD"], b"");
        listing.extend(format!("040000 tree {}\temptydir\n", empty.trim()).as_bytes());
        let tree = String::from_utf8(git(p, date, &["mktree"], &listing)).unwrap();
        let tip = String::from_utf8(git(
            p,
            date,
            &["commit-tree", tree.trim()],
            b"empty subtree\n",
        ))
        .unwrap();
        git(p, date, &["update-ref", "refs/heads/main", tip.trim()], b"");
    }
    if let Some(whitespace) = whitespace {
        let original =
            String::from_utf8(git(p, date, &["cat-file", "commit", "HEAD"], b"")).unwrap();
        let old = "committer Test <test@example.invalid> ";
        assert!(original.contains(old));
        let raw = original.replacen(
            old,
            &format!("committer Test <test@example.invalid> {whitespace}"),
            1,
        );
        let tip = String::from_utf8(git(
            p,
            date,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            raw.as_bytes(),
        ))
        .unwrap();
        git(p, date, &["update-ref", "refs/heads/main", tip.trim()], b"");
        // Qualify raw, non-normalized identities with production's exact
        // strict-fsck invocation before using the tar oracle.
        git(
            p,
            date,
            &[
                "fsck",
                "--full",
                "--strict",
                "--no-reflogs",
                "--no-dangling",
                tip.trim(),
            ],
            b"",
        );
    }
    let tip = String::from_utf8(git(p, date, &["rev-parse", "HEAD"], b""))
        .unwrap()
        .trim()
        .to_owned();
    let expected = git(p, date, &["archive", "--format=tar", "HEAD"], b"");
    let raw = git(p, date, &["pack-objects", "--all", "--stdout"], b"");
    let objects = pack::decode(&raw, Limits::default()).unwrap();
    let job = Job {
        tip,
        reference: "refs/heads/hub".into(),
        archive: hex::encode(Sha256::digest(&expected)),
        limits: Limits::default(),
    };
    (objects, job, expected)
}
fn compare(objects: &Objects, job: &Job, expected: &[u8]) {
    let mut actual = Vec::new();
    emit(objects, job, |bytes| {
        actual.extend_from_slice(bytes);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        actual.len(),
        expected.len(),
        "archive length for {}",
        job.tip
    );
    if let Some(i) = actual.iter().zip(expected).position(|(a, b)| a != b) {
        panic!(
            "archive mismatch at {i}: actual {:?}, expected {:?}",
            &actual[i..(i + 20).min(actual.len())],
            &expected[i..(i + 20).min(expected.len())]
        );
    }
    verify(objects, job).unwrap();
}
#[test]
fn historical_tar_matches_real_git_paths_modes_pax_and_timestamps() {
    for date in ["@1 +0000", "@8589934591 -0130", "@9000000000 +0545"] {
        let (objects, job, expected) = fixture(date, true, false, 513);
        compare(&objects, &job, &expected);
    }
}
#[test]
fn historical_tar_matches_real_git_empty_trees_and_block_padding() {
    for (populated, empty_subtree, payload) in [
        (false, false, 0),
        (false, true, 0),
        (true, true, 0),
        (true, false, 511),
        (true, false, 512),
        (true, false, 1024),
    ] {
        let (objects, job, expected) =
            fixture("@123456789 +0000", populated, empty_subtree, payload);
        compare(&objects, &job, &expected);
    }
}
#[test]
fn historical_tar_exact_limit_and_signed_digest_are_enforced() {
    let (objects, mut job, expected) = fixture("@1 +0000", true, true, 512);
    job.limits.expanded_bytes = expected.len() as u64;
    verify(&objects, &job).unwrap();
    job.limits.expanded_bytes -= 1;
    assert!(
        verify(&objects, &job)
            .unwrap_err()
            .to_string()
            .ends_with("archive bytes")
    );
    job.limits.expanded_bytes += 1;
    job.archive = "00".repeat(32);
    assert!(
        verify(&objects, &job)
            .unwrap_err()
            .to_string()
            .ends_with("archive digest")
    );
}
#[test]
fn historical_tar_matches_strict_valid_raw_committer_whitespace() {
    for whitespace in ["\t", "  ", "\t \t"] {
        let (objects, job, expected) =
            fixture_identity("@1 +0000", true, false, 3, Some(whitespace));
        compare(&objects, &job, &expected);
    }
}
#[test]
fn historical_tar_charges_before_disclosing_any_overlimit_chunk() {
    let mut calls = 0;
    {
        let mut stream = Stream {
            write: |_: &[u8]| {
                calls += 1;
                Ok(())
            },
            size: 0,
            limit: 511,
        };
        assert!(stream.header(b"x", b"", 0o664, 0, 1, b'0').is_err());
        assert_eq!(stream.size, 0);
    }
    assert_eq!(calls, 0);
}
