use context_trim::{MAX_MESSAGES, MAX_OUTPUT_BYTES, expand, render};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "context-trim-test-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn cli(&self, command: &str, input: &str, output: &str, scope: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_context-trim"))
            .args([command, "--input"])
            .arg(self.0.join(input))
            .arg("--output")
            .arg(self.0.join(output))
            .args(["--scope", scope])
            .output()
            .unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn recording(warm: &[u8], messages: &[(&[u8], Option<&[u8]>)]) -> Vec<u8> {
    let mut bytes = format!(
        "context-recording-v1\nscope private-session\nwarm-bytes {}\nmessages {}\n",
        warm.len(),
        messages.len()
    )
    .into_bytes();
    bytes.extend_from_slice(warm);
    for (metadata, output) in messages {
        if let Some(output) = output {
            bytes.extend_from_slice(
                format!("tool {} {}\n", metadata.len(), output.len()).as_bytes(),
            );
            bytes.extend_from_slice(metadata);
            bytes.extend_from_slice(output);
        } else {
            bytes.extend_from_slice(format!("other {}\n", metadata.len()).as_bytes());
            bytes.extend_from_slice(metadata);
        }
    }
    bytes
}
fn contains(bytes: &[u8], text: &[u8]) -> bool {
    bytes.windows(text.len()).any(|w| w == text)
}

#[test]
fn cli_renders_repeated_outputs_and_expands_byte_identically() {
    let dir = Dir::new();
    let payload = vec![b'x'; 8192];
    let bytes = recording(
        b"warm\x00\xff\r\n",
        &[(b"call/1", Some(&payload)), (b"call/2", Some(&payload))],
    );
    fs::write(dir.0.join("input"), &bytes).unwrap();
    let result = dir.cli("render", "input", "artifact", "private-session");
    assert!(result.status.success(), "{:?}", result);
    let artifact = fs::read(dir.0.join("artifact")).unwrap();
    assert!(artifact.starts_with(b"context-trim-v1\n"));
    assert!(contains(&artifact, b"reference 6 0 8192\ncall/2"));
    assert!(artifact.len() < bytes.len());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains(&format!("output_bytes={}", artifact.len()))
    );
    assert_eq!(render(&bytes, "private-session").unwrap().0, artifact);
    let result = dir.cli("expand", "artifact", "expanded", "private-session");
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(fs::read(dir.0.join("expanded")).unwrap(), bytes);
    assert_eq!(fs::read(dir.0.join("input")).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(dir.0.join("artifact"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
#[test]
fn warm_prefix_is_copied_verbatim_and_never_used_as_anchor() {
    let payload = vec![b'W'; 8192];
    let mut warm = payload.clone();
    warm.extend_from_slice(b"\x00\xff\r\nreference 0 99 999\n");
    let bytes = recording(
        &warm,
        &[(b"first", Some(&payload)), (b"next", Some(&payload))],
    );
    let (artifact, _) = render(&bytes, "private-session").unwrap();
    let offset = artifact
        .windows(b"Expand with context-trim".len())
        .position(|w| w == b"Expand with context-trim")
        .unwrap();
    let warm_start = offset + artifact[offset..].iter().position(|b| *b == b'\n').unwrap() + 1;
    assert_eq!(&artifact[warm_start..warm_start + warm.len()], warm);
    assert!(artifact[warm_start + warm.len()..].starts_with(b"tool 5 8192\nfirst"));
    assert!(contains(
        &artifact[warm_start + warm.len()..],
        b"reference 4 0 8192\nnext"
    ));
    assert_eq!(expand(&artifact, "private-session").unwrap(), bytes);
}
#[test]
fn forward_reference_to_longer_snapshot_resolves_exactly() {
    let short = vec![b'a'; 4096];
    let mut long = short.clone();
    long.extend_from_slice(b"\x00\xff\nlast line");
    let bytes = recording(
        b"",
        &[
            (b"pending", Some(&short)),
            (b"done", Some(&long)),
            (b"again", Some(&short)),
        ],
    );
    let (artifact, _) = render(&bytes, "private-session").unwrap();
    assert!(contains(&artifact, b"reference 7 1 4096\npending"));
    assert!(contains(&artifact, b"reference 5 1 4096\nagain"));
    assert_eq!(expand(&artifact, "private-session").unwrap(), bytes);
}
#[test]
fn metadata_order_and_multiplicity_survive_rendering() {
    let payload = vec![b'Z'; 4096];
    let bytes = recording(
        b"system\n",
        &[
            (
                b"{ \"call\": 2, \"status\":\"pending\" }\r\n\x00",
                Some(&payload),
            ),
            (b"assistant: keep both\n", None),
            (b"different tool; same output; failed", Some(&payload)),
            (b"different tool; same output; failed", Some(&payload)),
            (b"empty", Some(b"")),
            (b"changed same call", Some(b"different")),
        ],
    );
    let (artifact, _) = render(&bytes, "private-session").unwrap();
    assert_eq!(expand(&artifact, "private-session").unwrap(), bytes);
    assert_eq!(
        artifact
            .windows(b"different tool; same output; failed".len())
            .filter(|w| *w == b"different tool; same output; failed")
            .count(),
        2
    );
}
#[test]
fn reference_overhead_can_make_trimming_a_noop() {
    let bytes = recording(b"", &[(b"a", Some(b"x")), (b"b", Some(b"x"))]);
    let (out, report) = render(&bytes, "private-session").unwrap();
    assert!(report.candidate_bytes > report.input_bytes);
    assert_eq!(report.output_bytes, bytes.len());
    assert_eq!(report.saved_bytes(), 0);
    assert_eq!(out, bytes);
    assert_eq!(expand(&out, "private-session").unwrap(), bytes);
}
#[test]
fn bounded_cli_failure_publishes_no_partial_artifact() {
    let dir = Dir::new();
    let large = vec![b'x'; MAX_OUTPUT_BYTES + 1];
    let too_many = vec![(b"".as_slice(), Some(b"".as_slice())); MAX_MESSAGES + 1];
    for bytes in [
        recording(b"", &[(b"m", Some(&large))]),
        recording(b"", &too_many),
        b"context-recording-v1\nscope private-session\nwarm-bytes 999999999999999999999999999\n"
            .to_vec(),
    ] {
        fs::write(dir.0.join("input"), &bytes).unwrap();
        let result = dir.cli("render", "input", "output", "private-session");
        assert!(!result.status.success());
        assert!(!dir.0.join("output").exists());
        assert_eq!(fs::read(dir.0.join("input")).unwrap(), bytes);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}
#[test]
fn scope_and_output_aliases_are_refused_without_mutation() {
    let dir = Dir::new();
    let bytes = recording(b"", &[]);
    fs::write(dir.0.join("input"), &bytes).unwrap();
    assert!(
        !dir.cli("render", "input", "output", "another-scope")
            .status
            .success()
    );
    assert!(!dir.0.join("output").exists());
    assert!(
        !dir.cli("render", "input", "input", "private-session")
            .status
            .success()
    );
    assert_eq!(fs::read(dir.0.join("input")).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}
#[cfg(unix)]
#[test]
fn fifo_input_is_refused_without_waiting_for_a_writer() {
    use std::time::{Duration, Instant};
    let dir = Dir::new();
    assert!(
        Command::new("mkfifo")
            .arg(dir.0.join("fifo"))
            .status()
            .unwrap()
            .success()
    );
    for mode in ["render", "expand"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_context-trim"))
            .args([mode, "--input"])
            .arg(dir.0.join("fifo"))
            .arg("--output")
            .arg(dir.0.join("output"))
            .args(["--scope", "private-session"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("FIFO refusal exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(!status.success());
        assert!(!dir.0.join("output").exists());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}

#[test]
fn damaged_artifacts_and_noncanonical_recordings_are_rejected() {
    let payload = vec![b'Q'; 4096];
    let bytes = recording(b"", &[(b"a", Some(&payload)), (b"b", Some(&payload))]);
    let (artifact, _) = render(&bytes, "private-session").unwrap();
    let text = String::from_utf8(artifact.clone()).unwrap();
    for damaged in [
        text.replace("reference 1 0 4096", "reference 1 1 4096"),
        text.replace("reference 1 0 4096", "reference 1 9 4096"),
        text.replace("reference 1 0 4096", "reference 1 0 9999"),
        text.replace("tool 1 4096\naQ", "tool 1 4096\naR"),
        text.replace("messages 2", "messages 02"),
    ] {
        assert!(expand(damaged.as_bytes(), "private-session").is_err());
    }
    assert!(expand(&artifact[..artifact.len() - 1], "private-session").is_err());
    assert!(expand(&[artifact.as_slice(), b"extra"].concat(), "private-session").is_err());
    assert!(expand(&artifact, "another-scope").is_err());
    assert!(
        render(
            &String::from_utf8(bytes)
                .unwrap()
                .replace("warm-bytes 0", "warm-bytes 00")
                .into_bytes(),
            "private-session"
        )
        .is_err()
    );
}
