//! Synthetic hermetic CI data. This module is not a production trust source.
//! Downstream crates enable `test-fixtures` ONLY in dev-dependencies.
use super::*;
use serde_json::json;
use std::io::Write;

fn fixture() -> (RawCiEvidence, TrustRoot) {
    fixture_with_executable(None, None)
}

/// Synthetic CI envelope with real selected-host executable bytes, for tests
/// that execute that exact tool. The other architecture remains a stub: this
/// never claims real CI custody or cross-architecture execution.
pub fn evidence_with_executable(bytes: Vec<u8>) -> (RawCiEvidence, TrustRoot) {
    let (raw, trust) = fixture_with_executable(Some(bytes), None);
    verify_ci_qualification(&raw, &trust).unwrap();
    (raw, trust)
}

pub fn evidence_with_tools(executable: Vec<u8>, gate: Vec<u8>) -> (RawCiEvidence, TrustRoot) {
    let (raw, trust) = fixture_with_executable(Some(executable), Some(gate));
    verify_ci_qualification(&raw, &trust).unwrap();
    (raw, trust)
}
fn fixture_with_executable(
    executable: Option<Vec<u8>>,
    gate: Option<Vec<u8>>,
) -> (RawCiEvidence, TrustRoot) {
    let head = "a".repeat(40);
    let repo = json!({"id": REPO_ID, "full_name": REPO, "fork":false});
    let run = json!({"repository":repo,"head_repository":repo,"head_sha":head,"path":WORKFLOW,"workflow_id":WORKFLOW_ID,"id":7,"run_attempt":2,"status":"completed","conclusion":"success","event":"push"});
    let mut jobs = vec![
        json!({"name":"rust","run_id":7,"run_attempt":2,"head_sha":head,"status":"completed","conclusion":"success"}),
        json!({"name":"transform-native (ubuntu-24.04, x86_64)","run_id":7,"run_attempt":2,"head_sha":head,"status":"completed","conclusion":"success"}),
        json!({"name":"transform-native (ubuntu-24.04-arm, aarch64)","run_id":7,"run_attempt":2,"head_sha":head,"status":"completed","conclusion":"success"}),
    ];
    let mut artifacts = Vec::new();
    let mut pins = BTreeMap::new();
    let mut blobs = BTreeMap::new();
    let darwin = cfg!(target_os = "macos");
    let mut platforms = vec![("x86_64", "linux"), ("aarch64", "linux")];
    if darwin {
        platforms.push(("aarch64", "macos"));
        jobs.push(json!({"name":"transform-native (macos-27, aarch64)","run_id":7,"run_attempt":2,"head_sha":head,"status":"completed","conclusion":"success"}));
    }
    for (arch, os) in platforms {
        let mut exe = vec![0u8; 64];
        exe[..6].copy_from_slice(b"\x7fELF\x02\x01");
        exe[18..20].copy_from_slice(if arch == "x86_64" {
            &[62, 0]
        } else {
            &[183, 0]
        });
        if os == "macos" {
            exe[..4].copy_from_slice(b"\xcf\xfa\xed\xfe");
            exe[4..8].copy_from_slice(&[12, 0, 0, 1]);
            exe[12..16].copy_from_slice(&[2, 0, 0, 0]);
        }
        if os == std::env::consts::OS
            && arch == std::env::consts::ARCH
            && let Some(bytes) = &executable
        {
            exe = bytes.clone();
        }
        let gate = if os == std::env::consts::OS && arch == std::env::consts::ARCH {
            gate.clone().unwrap_or_else(|| exe.clone())
        } else {
            exe.clone()
        };
        let mut files = BTreeMap::from([
            ("coglet-transform-gate", gate),
            ("transform.source", crate::transform_source_bytes().to_vec()),
            ("coglet-transform", exe),
            ("Cargo.lock", b"fixture lock".to_vec()),
            ("rustc.txt", b"fixture compiler".to_vec()),
            ("fuzz.corpus", b"fixture corpus".to_vec()),
            ("fuzz.results", vec![0; 960 * 80]),
        ]);
        let hashes: BTreeMap<_, _> = files.iter().map(|(n, b)| (*n, sha256_hex(b))).collect();
        let manifest = json!({"actual_checkout":head,"github_run":"7","github_attempt":"2","arch":arch,"mode":"native","production_tool":"coglet-transform","case_count":960,"files":hashes});
        files.insert("manifest.json", serde_json::to_vec(&manifest).unwrap());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&data).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let archive_sha256 = sha256_hex(&bytes);
        let platform = if os == "macos" { "-macos" } else { "" };
        let name = format!("transform-native-{arch}{platform}-normal");
        pins.insert(
            name.clone(),
            ArtifactPin {
                archive_sha256: archive_sha256.clone(),
                arch: arch.into(),
                os: os.into(),
                transform_exe_sha256: hashes["coglet-transform"].clone(),
                corpus_sha256: hashes["fuzz.corpus"].clone(),
                results_sha256: hashes["fuzz.results"].clone(),
                lock_sha256: hashes["Cargo.lock"].clone(),
                compiler_sha256: hashes["rustc.txt"].clone(),
            },
        );
        artifacts.push(json!({"id":artifacts.len()+1,"name":name,"expired":false,"digest":format!("sha256:{archive_sha256}"),"workflow_run":{"id":7,"head_sha":head,"repository_id":REPO_ID,"head_repository_id":REPO_ID}}));
        blobs.insert(format!("artifact/{name}.zip"), bytes);
    }
    let trust = TrustRoot {
        github_client: PathBuf::from("/fixture/not-a-production-client"),
        head_sha: head,
        required_jobs: jobs
            .iter()
            .map(|j| j["name"].as_str().unwrap().to_owned())
            .collect(),
        artifacts: pins,
        target_artifact: format!(
            "transform-native-{}{}-normal",
            std::env::consts::ARCH,
            if darwin { "-macos" } else { "" }
        ),
    };
    (
        RawCiEvidence {
            run,
            jobs,
            artifacts,
            blobs,
        },
        trust,
    )
}
/// Hermetic unit-fixture qualification, not usable as a production trust root.
/// Created only by exercising the same verifier, not a struct literal bypass.
pub fn evidence() -> (RawCiEvidence, TrustRoot) {
    fixture()
}
pub fn qualified() -> CiQualification {
    let (raw, trust) = fixture();
    verify_ci_qualification(&raw, &trust).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    struct PrivateDir(PathBuf);
    #[cfg(unix)]
    impl PrivateDir {
        fn new(label: &str) -> Self {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::env::temp_dir()
                .join(format!("coglet-ci-client-{}-{label}", std::process::id()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            Self(path)
        }
    }
    #[cfg(unix)]
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[cfg(unix)]
    mod retry_controls {
        include!("qualification_retry_tests.rs");
    }

    #[cfg(unix)]
    #[test]
    fn failed_live_client_is_diagnosed_without_secrets_or_retry() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "COGLET_TEST_FAILED_CI_CLIENT_CHILD";
        const NAME: &str = "qualification::test_fixtures::tests::failed_live_client_is_diagnosed_without_secrets_or_retry";
        const OPERATIONS: [&str; 4] = ["run", "jobs", "artifacts", "archive"];
        if std::env::var_os(CHILD).is_none() {
            retry_controls::archive_retry_controls(Acquisition::Archive);
            retry_controls::archive_retry_controls(Acquisition::Jobs);
            for operation in OPERATIONS
                .into_iter()
                .chain(["success", "identity", "digest", "pin"])
            {
                let dir = PrivateDir::new(operation);
                let stdout = dir.0.join("stdout");
                let stderr = dir.0.join("stderr");
                let mut child = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", NAME, "--nocapture"])
                    .env(CHILD, operation)
                    .stdout(std::fs::File::create(&stdout).unwrap())
                    .stderr(std::fs::File::create(&stderr).unwrap())
                    .spawn()
                    .unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                let status = loop {
                    if let Some(status) = child.try_wait().unwrap() {
                        break status;
                    }
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        panic!("client diagnostic control exceeded watchdog");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                };
                assert!(status.success(), "child failed for {operation}");
                let actual = std::fs::read_to_string(&stderr).unwrap();
                let expected = if matches!(operation, "success" | "identity" | "digest" | "pin") {
                    String::new()
                } else {
                    [ ("unknown", "present"), ("http-404", "present"), ("http-403", "present"),
                      ("unknown", "empty"), ("unknown", "present"), ("unknown", "truncated"),
                      ("unknown", "present"), ("unknown", "present"), ("unknown", "present"),
                      ("unknown", "present"), ("unknown", "truncated"),
                      ("http-503", "present"), ("unexpected-eof", "present"),
                      ("tls-handshake-timeout", "present") ]
                    .iter().map(|(class, state)| {
                        let mut labels = format!("r3-ci acquisition operation={operation} exit=1\nr3-ci client-failure class={class} stderr={state} request_attempt=1\n");
                        if operation == "archive" {
                            labels.push_str(if cfg!(target_os = "macos") { "r3-ci archive-failure artifact_id=3 run_id=7 run_attempt=2\n" } else { "r3-ci archive-failure artifact_id=2 run_id=7 run_attempt=2\n" });
                        }
                        labels
                    }).collect()
                };
                assert_eq!(actual, expected, "fixed-label output only");
                let out = std::fs::read(&stdout).unwrap();
                for secret in [
                    b"PRIVATE_CLIENT_SENTINEL".as_slice(),
                    b"ghp_PRIVATE_TOKEN",
                    b"X-Amz-Signature",
                    b"\xff\xfe",
                ] {
                    assert!(!out.windows(secret.len()).any(|w| w == secret));
                }
            }
            return;
        }
        let operation = std::env::var(CHILD).unwrap();
        let cases = [
            "printf 'PRIVATE_CLIENT_SENTINEL_STDERR ghp_PRIVATE_TOKEN https://private/?X-Amz-Signature=PRIVATE' >&2",
            "printf 'gh: PRIVATE_CLIENT_SENTINEL (HTTP 404)\\n' >&2",
            "printf 'gh: private rate message (HTTP 403)\\n' >&2",
            ":",
            "printf '\\377\\376' >&2",
            "head -c 1048576 /dev/zero >&2",
            "printf 'private midline (HTTP 404)' >&2",
            "printf 'gh: one (HTTP 404)\\ngh: two (HTTP 403)\\n' >&2",
            "printf 'gh: malformed (HTTP 99999)\\n' >&2",
            "printf 'gh: unterminated (HTTP 404' >&2",
            "i=0; while [ $i -lt 64 ]; do head -c 4096 /dev/zero >&2; head -c 4096 /dev/zero; i=$((i+1)); done",
            "printf 'gh: HTTP 503\\n' >&2",
            "printf 'unexpected EOF\\n' >&2",
            "printf 'Get \"https://private/?X-Amz-Signature=PRIVATE\": net/http: TLS handshake timeout\\n' >&2",
        ];
        let count = if matches!(
            operation.as_str(),
            "success" | "identity" | "digest" | "pin"
        ) {
            1
        } else {
            cases.len()
        };
        for (index, script) in cases.iter().enumerate().take(count) {
            let dir = PrivateDir::new(&format!("{operation}-{index}"));
            let client = dir.0.join("client");
            let (mut raw, mut trust) = fixture();
            match operation.as_str() {
                "identity" => raw.run["head_sha"] = json!("b".repeat(40)),
                "digest" => {
                    raw.artifacts[0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)))
                }
                "pin" => {
                    trust.artifacts.values_mut().next().unwrap().archive_sha256 = "0".repeat(64)
                }
                _ => {}
            }
            std::fs::write(
                dir.0.join("run.json"),
                serde_json::to_vec(&raw.run).unwrap(),
            )
            .unwrap();
            std::fs::write(
                dir.0.join("jobs.json"),
                serde_json::to_vec(&json!({"total_count":raw.jobs.len(), "jobs":raw.jobs}))
                    .unwrap(),
            )
            .unwrap();
            std::fs::write(
                dir.0.join("artifacts.json"),
                serde_json::to_vec(
                    &json!({"total_count":raw.artifacts.len(), "artifacts":raw.artifacts}),
                )
                .unwrap(),
            )
            .unwrap();
            for row in &raw.artifacts {
                let name = row["name"].as_str().unwrap();
                std::fs::write(
                    dir.0.join(format!("archive-{}.zip", row["id"])),
                    &raw.blobs[&format!("artifact/{name}.zip")],
                )
                .unwrap();
            }
            std::fs::write(
                &client,
                format!(
                    r#"#!/bin/sh
cd -- "${{0%/*}}" || exit 99
for path do :; done
case "$path" in
  */attempts/2) op=run; file=run.json ;;
  */jobs\?*) op=jobs; file=jobs.json ;;
  */artifacts\?*) op=artifacts; file=artifacts.json ;;
  */artifacts/1/zip) op=archive; file=archive-1.zip ;;
  */artifacts/2/zip) op=archive; file=archive-2.zip ;;
  */artifacts/3/zip) op=archive; file=archive-3.zip ;;
  *) exit 99 ;;
esac
printf '%s\n' "$op" >> calls
if [ '{operation}' = success ]; then
  head -c 1048576 /dev/zero >&2
  printf 'gh: PRIVATE_CLIENT_SENTINEL (HTTP 403)\n' >&2
elif [ "$op" = '{operation}' ]; then
  {script}
  printf 'PRIVATE_CLIENT_SENTINEL_STDOUT'
  exit 1
fi
if [ "$op" = archive ] || [ "$op" = jobs ]; then printf 'HTTP/2.0 200 OK\nContent-Type: application/zip\r\n\r\n'; fi
cat "$file"
"#
                ),
            )
            .unwrap();
            std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o500)).unwrap();
            trust.github_client = client;
            let fetched = RawCiEvidence::fetch(&trust, 7, 2);
            let expected = if operation == "identity" {
                assert!(matches!(fetched, Err(QualificationError::Identity)));
                "run\n".to_owned()
            } else if matches!(operation.as_str(), "success" | "digest" | "pin") {
                let fetched = fetched.unwrap();
                if operation != "success" {
                    assert!(
                        verify_ci_qualification(&fetched, &trust).is_err(),
                        "{operation}"
                    );
                }
                let mut expected_blobs = BTreeMap::from([
                    (
                        format!("repos/{REPO}/actions/runs/7/attempts/2"),
                        std::fs::read(dir.0.join("run.json")).unwrap(),
                    ),
                    (
                        format!("repos/{REPO}/actions/runs/7/attempts/2/jobs?per_page=100&page=1"),
                        std::fs::read(dir.0.join("jobs.json")).unwrap(),
                    ),
                    (
                        format!("repos/{REPO}/actions/runs/7/artifacts?per_page=100&page=1"),
                        std::fs::read(dir.0.join("artifacts.json")).unwrap(),
                    ),
                    (
                        "artifact/transform-native-aarch64-normal.zip".into(),
                        raw.blobs["artifact/transform-native-aarch64-normal.zip"].clone(),
                    ),
                    (
                        "artifact/transform-native-x86_64-normal.zip".into(),
                        raw.blobs["artifact/transform-native-x86_64-normal.zip"].clone(),
                    ),
                ]);
                if cfg!(target_os = "macos") {
                    let key = "artifact/transform-native-aarch64-macos-normal.zip";
                    expected_blobs.insert(key.into(), raw.blobs[key].clone());
                }
                assert_eq!(fetched.retained_blobs(), &expected_blobs);
                format!(
                    "run\njobs\nartifacts\n{}",
                    "archive\n".repeat(trust.artifacts.len())
                )
            } else {
                assert!(matches!(fetched, Err(QualificationError::Transport)));
                let end = OPERATIONS.iter().position(|op| *op == operation).unwrap();
                OPERATIONS[..=end].join("\n") + "\n"
            };
            assert_eq!(
                std::fs::read_to_string(dir.0.join("calls")).unwrap(),
                expected
            );
        }
    }

    fn check_bare_http_and_transport_causes_without_client_text() {
        // gh api uses the bare status form for non-JSON error bodies (e.g. an
        // artifact redirect returning HTML). No URL or response text is safe to log.
        for (message, class) in [
            ("gh: HTTP 503\n", "http-503"),
            ("gh: HTTP 429\r\n", "http-429"),
            ("gh: HTTP 403\n", "http-403"),
            ("unexpected EOF\n", "unexpected-eof"),
            (
                "Get \"https://private/?token=ghp_PRIVATE_TOKEN\": EOF\n",
                "eof",
            ),
            (
                "Get \"https://private/?X-Amz-Signature=PRIVATE\": net/http: TLS handshake timeout\n",
                "tls-handshake-timeout",
            ),
            (
                "Get \"https://private/\": context deadline exceeded (Client.Timeout exceeded while awaiting headers)\n",
                "response-header-timeout",
            ),
            (
                "Get \"https://private/\": dial tcp: lookup private: no such host\n",
                "dns-not-found",
            ),
            (
                "Get \"https://private/\": read tcp private: connection reset by peer\n",
                "connection-reset",
            ),
            (
                "the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway\n",
                "escape-sequence-refused",
            ),
        ] {
            let capture = drain_stderr(Cursor::new(message.as_bytes()));
            assert_eq!(stderr_labels(&capture), (class, "present"), "{class}");
        }
        for message in [
            "gh: HTTP 999\n",
            "gh: HTTP 503 PRIVATE\n",
            "private HTTP 503\n",
            "gh: HTTP 503\ngh: HTTP 429\n",
            "gh: HTTP 503\nunexpected EOF\n",
            "gh: HTTP 503\ngh: PRIVATE (HTTP 403)\n",
            "private unexpected EOF\n",
            "Get private: EOF\n",
        ] {
            assert_eq!(
                stderr_labels(&drain_stderr(Cursor::new(message.as_bytes()))),
                ("unknown", "present")
            );
        }
    }

    #[test]
    fn client_stderr_classifier_accepts_only_unambiguous_gh_http_suffix() {
        // Extend the existing protected inventory case; historical native
        // artifacts and their exact-name verifier remain unchanged.
        check_bare_http_and_transport_causes_without_client_text();
        for (number, class) in [
            (401, "http-401"),
            (403, "http-403"),
            (404, "http-404"),
            (410, "http-410"),
            (429, "http-429"),
            (500, "http-500"),
            (502, "http-502"),
            (503, "http-503"),
            (504, "http-504"),
            (418, "http-other"),
        ] {
            let capture = drain_stderr(Cursor::new(format!(
                "gh: PRIVATE_CLIENT_SENTINEL (HTTP {number})\r\n"
            )));
            assert_eq!(stderr_labels(&capture), (class, "present"));
        }
        for bytes in [
            b"private (HTTP 404)".as_slice(),
            b"gh: x (HTTP 99)",
            b"gh: x (HTTP 9999)",
            b"gh: x (HTTP 999)",
            b"gh: x (HTTP 404)\ngh: y (HTTP 404)",
            "gh: x (HTTP ４０４)".as_bytes(),
            b"\xff\xfe",
        ] {
            assert_eq!(
                stderr_labels(&drain_stderr(Cursor::new(bytes))),
                ("unknown", "present")
            );
        }
        assert_eq!(
            stderr_labels(&drain_stderr(Cursor::new([]))),
            ("unknown", "empty")
        );
        for state in ["read-error", "timeout", "panic", "unavailable"] {
            assert_eq!(
                stderr_labels(&ClientStderr {
                    bytes: b"gh: x (HTTP 403)".to_vec(),
                    truncated: false,
                    state
                }),
                ("unknown", state)
            );
        }
        assert_eq!(
            stderr_labels(&ClientStderr {
                bytes: b"gh: x (HTTP 403)".to_vec(),
                truncated: true,
                state: "present"
            }),
            ("unknown", "truncated")
        );
    }

    #[test]
    fn client_stderr_drain_bounds_retention_and_reports_failures_by_fixed_labels() {
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct Counting {
            count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
            remaining: usize,
        }
        impl Read for Counting {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let n = self.remaining.min(buffer.len());
                buffer[..n].fill(b'x');
                self.remaining -= n;
                self.count.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
                Ok(n)
            }
        }
        let capture = drain_stderr(Counting {
            count: read.clone(),
            remaining: 10 * 1024 * 1024,
        });
        assert_eq!(capture.bytes.len(), MAX_STDERR);
        assert_eq!(
            read.load(std::sync::atomic::Ordering::SeqCst),
            10 * 1024 * 1024
        );
        assert_eq!(stderr_labels(&capture), ("unknown", "truncated"));
        struct Fault {
            step: usize,
            fail: bool,
        }
        impl Read for Fault {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.step += 1;
                match self.step {
                    1 => Err(std::io::ErrorKind::Interrupted.into()),
                    2 => {
                        buffer[0] = b'x';
                        Ok(1)
                    }
                    _ if self.fail => Err(std::io::ErrorKind::Other.into()),
                    _ => Ok(0),
                }
            }
        }
        assert_eq!(
            stderr_labels(&drain_stderr(Fault {
                step: 0,
                fail: false
            })),
            ("unknown", "present")
        );
        assert_eq!(
            stderr_labels(&drain_stderr(Fault {
                step: 0,
                fail: true
            })),
            ("unknown", "read-error")
        );
        let (send, recv) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            wait.recv().unwrap();
            send.send(drain_stderr(Cursor::new([]))).unwrap();
        });
        assert_eq!(
            stderr_labels(&collect_stderr(&recv, std::time::Duration::from_millis(50))),
            ("unknown", "timeout")
        );
        release.send(()).unwrap();
        thread.join().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        drop(send);
        assert_eq!(
            stderr_labels(&collect_stderr(&recv, std::time::Duration::ZERO)),
            ("unknown", "panic")
        );
    }

    #[test]
    fn ci_qualification_bridge_accepts_trusted_exact_run() {
        check_attempt_scoped_names();
        let (raw, trust) = fixture();
        let q = verify_ci_qualification(&raw, &trust).unwrap();
        assert_eq!(q.repo(), REPO);
        assert_eq!(q.workflow_path(), WORKFLOW);
        assert_eq!((q.run_id(), q.run_attempt()), (7, 2));
        let native_legs = if cfg!(target_os = "macos") { 3 } else { 2 };
        assert_eq!(q.jobs().len(), 1 + native_legs);
        assert_eq!(q.artifacts().len(), native_legs);
        assert_eq!(
            q.transform_exe_sha256(),
            trust.artifacts[&trust.target_artifact].transform_exe_sha256
        );
        assert!(!raw.retained_blobs().is_empty());
    }
    /// Real macOS runtime check: only a thin little-endian arm64 Mach-O
    /// executable is admitted for the macOS pin; ELF, fat, foreign-CPU and
    /// non-executable Mach-O images are rejected as Artifact.
    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_pin_admits_only_thin_arm64_macho_executable() {
        let real = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            &real[..4],
            b"\xcf\xfa\xed\xfe",
            "test host binary is thin Mach-O"
        );
        let (raw, trust) = fixture_with_executable(Some(real.clone()), None);
        assert!(verify_ci_qualification(&raw, &trust).is_ok());
        let mutate = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = real.clone();
            f(&mut bytes);
            let (raw, trust) = fixture_with_executable(Some(bytes), None);
            verify_ci_qualification(&raw, &trust)
        };
        let mut elf = vec![0u8; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18..20].copy_from_slice(&[183, 0]);
        for (label, result) in [
            ("elf", mutate(&|b| *b = elf.clone())),
            (
                "fat",
                mutate(&|b| b[..4].copy_from_slice(b"\xca\xfe\xba\xbe")),
            ),
            (
                "x86_64",
                mutate(&|b| b[4..8].copy_from_slice(&[7, 0, 0, 1])),
            ),
            (
                "dylib",
                mutate(&|b| b[12..16].copy_from_slice(&[6, 0, 0, 0])),
            ),
            ("short", mutate(&|b| b.truncate(16))),
        ] {
            assert_eq!(result.err(), Some(QualificationError::Artifact), "{label}");
        }
    }
    fn check_attempt_scoped_names() {
        for suffixes in [
            ["-attempt-2", "-attempt-2"],
            ["-attempt-1", "-attempt-1"],
            ["-attempt-2", "-attempt-1"],
            ["-attempt-2", ""],
            ["-attempt-02", "-attempt-02"],
            ["-attempt-0", "-attempt-0"],
            ["-attempt-2-extra", "-attempt-2-extra"],
        ] {
            let (mut raw, mut trust) = fixture();
            let mut legs = vec![("x86_64", "", suffixes[0]), ("aarch64", "", suffixes[1])];
            if cfg!(target_os = "macos") {
                legs.push(("aarch64", "-macos", suffixes[1]));
            }
            for (arch, platform, suffix) in legs {
                let old = format!("transform-native-{arch}{platform}-normal");
                let name = format!("{old}{suffix}");
                let pin = trust.artifacts.remove(&old).unwrap();
                trust.artifacts.insert(name.clone(), pin);
                if trust.target_artifact == old {
                    trust.target_artifact = name.clone();
                }
                for a in &mut raw.artifacts {
                    if a["name"] == old {
                        a["name"] = json!(name);
                    }
                }
                let blob = raw.blobs.remove(&format!("artifact/{old}.zip")).unwrap();
                raw.blobs.insert(format!("artifact/{name}.zip"), blob);
            }
            if suffixes != ["-attempt-2", "-attempt-2"] {
                assert!(verify_ci_qualification(&raw, &trust).is_err());
                assert!(validate_trust(&trust, 2).is_err());
                continue;
            }
            let q = verify_ci_qualification(&raw, &trust).unwrap();
            assert_eq!(q.run_attempt(), 2);
            assert!(raw.verified_files(&trust).is_ok());
            assert!(validate_trust(&trust, 1).is_err());
            raw.artifacts.push(raw.artifacts[0].clone());
            assert!(verify_ci_qualification(&raw, &trust).is_err());
            raw.artifacts.pop();
            // A successful later attempt must not reuse this named pair.
            raw.run["run_attempt"] = json!(3);
            assert!(verify_ci_qualification(&raw, &trust).is_err());
            let names: Vec<_> = trust.artifacts.keys().cloned().collect();
            let a = trust.artifacts[&names[0]].clone();
            let b = trust.artifacts[&names[1]].clone();
            trust.artifacts.insert(names[0].clone(), b);
            trust.artifacts.insert(names[1].clone(), a);
            assert_eq!(validate_trust(&trust, 2), Err(QualificationError::Mode));
        }
    }
    #[test]
    fn ci_qualification_rejects_fork_wrong_head_missing_or_skipped_job() {
        let (raw, trust) = fixture();
        for (field, value) in [
            ("head_sha", json!("b".repeat(40))),
            ("workflow_id", json!(1)),
            ("path", json!(".github/workflows/evil.yml")),
            ("run_attempt", json!(3)),
            ("conclusion", json!("failure")),
            ("event", json!("pull_request_target")),
        ] {
            let mut bad = raw.clone();
            bad.run[field] = value;
            assert!(verify_ci_qualification(&bad, &trust).is_err(), "{field}");
        }
        // A different successful attempt cannot use stale job/artifact evidence.
        for key in ["repository", "head_repository"] {
            for (field, value) in [
                ("fork", json!(true)),
                ("id", json!(3)),
                ("full_name", json!("attacker/coglet")),
            ] {
                let mut bad = raw.clone();
                bad.run[key][field] = value;
                assert!(verify_ci_qualification(&bad, &trust).is_err());
            }
        }
        let mut bad = raw.clone();
        bad.jobs.pop();
        assert_eq!(
            verify_ci_qualification(&bad, &trust),
            Err(QualificationError::Jobs)
        );
        let mut bad = raw.clone();
        bad.jobs.push(bad.jobs[0].clone());
        assert!(verify_ci_qualification(&bad, &trust).is_err());
        for (field, value) in [
            ("conclusion", json!("skipped")),
            ("conclusion", json!("neutral")),
            ("run_attempt", json!(1)),
            ("head_sha", json!("b".repeat(40))),
            ("run_id", json!(8)),
        ] {
            let mut bad = raw.clone();
            bad.jobs[0][field] = value;
            assert!(verify_ci_qualification(&bad, &trust).is_err(), "{field}");
        }
    }
    #[test]
    fn ci_qualification_rejects_wrong_artifact_digest_or_mode() {
        let (raw, trust) = fixture();
        let mut bad = raw.clone();
        bad.artifacts[0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        assert!(verify_ci_qualification(&bad, &trust).is_err());
        let mut bad = raw.clone();
        bad.artifacts[0]["expired"] = json!(true);
        assert!(verify_ci_qualification(&bad, &trust).is_err());
        let mut bad = raw.clone();
        bad.artifacts.push(bad.artifacts[0].clone());
        assert!(verify_ci_qualification(&bad, &trust).is_err());
        let mut bad = raw.clone();
        bad.blobs.values_mut().next().unwrap()[0] ^= 1;
        assert!(verify_ci_qualification(&bad, &trust).is_err());
        for field in [
            "transform_exe_sha256",
            "corpus_sha256",
            "results_sha256",
            "lock_sha256",
            "compiler_sha256",
        ] {
            let mut value = serde_json::to_value(&trust).unwrap();
            value["artifacts"][&trust.target_artifact][field] = json!("0".repeat(64));
            let bad: TrustRoot = serde_json::from_value(value).unwrap();
            assert!(verify_ci_qualification(&raw, &bad).is_err(), "{field}");
        }
        // Repack with a self-consistent digest to reach manifest binding checks.
        for (field, value) in [
            ("mode", json!("emulated")),
            (
                "arch",
                json!(if std::env::consts::ARCH == "x86_64" {
                    "aarch64"
                } else {
                    "x86_64"
                }),
            ),
            ("github_attempt", json!("1")),
            ("case_count", json!(0)),
            ("production_tool", json!("qualification-test")),
        ] {
            let mut bad = raw.clone();
            let mut t = trust.clone();
            let name = t.target_artifact.clone();
            let key = format!("artifact/{name}.zip");
            let mut z = zip::ZipArchive::new(Cursor::new(&bad.blobs[&key])).unwrap();
            let mut files = BTreeMap::new();
            for i in 0..z.len() {
                let mut f = z.by_index(i).unwrap();
                let n = f.name().to_owned();
                let mut b = Vec::new();
                f.read_to_end(&mut b).unwrap();
                files.insert(n, b);
            }
            drop(z);
            let mut m: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
            m[field] = value;
            files.insert("manifest.json".into(), serde_json::to_vec(&m).unwrap());
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (n, b) in files {
                z.start_file(n, zip::write::SimpleFileOptions::default())
                    .unwrap();
                z.write_all(&b).unwrap();
            }
            let bytes = z.finish().unwrap().into_inner();
            let digest = sha256_hex(&bytes);
            bad.blobs.insert(key, bytes);
            t.artifacts.get_mut(&name).unwrap().archive_sha256 = digest.clone();
            for a in &mut bad.artifacts {
                if a["name"] == name {
                    a["digest"] = json!(format!("sha256:{digest}"));
                }
            }
            assert!(verify_ci_qualification(&bad, &t).is_err(), "{field}");
        }
    }
}
