#![cfg(target_os = "linux")]
use coglet_proto::{
    git_metadata::{RefKind, VerifiedRef},
    quarantine::BundleSink,
    transfer::DurableSink,
    validator::{Limits, Validator},
};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, process::Command};
#[path = "../support/validator_attacks.rs"]
mod attacks;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "coglet-validator-{}",
            iroh::SecretKey::generate().public()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn git(&self, args: &[&str]) -> Vec<u8> {
        let output = Command::new("/usr/bin/git")
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn signed(tip: &str, archive: &[u8]) -> VerifiedRef {
    signed_as(tip, archive, RefKind::Logs)
}
fn signed_as(tip: &str, archive: &[u8], kind: RefKind) -> VerifiedRef {
    let key = SigningKey::from_bytes(&[3; 32]);
    let hub = "11".repeat(32);
    let coglet = format!("coglet:{}", hex::encode(key.verifying_key().as_bytes()));
    let statement = json!({"purpose":kind.purpose(),"hub":hub,"coglet":coglet,"ref":kind.reference(),"old":null,"new":tip,"archive_sha256":hex::encode(Sha256::digest(archive)),"generation":1});
    let signature = key.sign(&coglet_proto::signing::preimage(kind.purpose(), &statement).unwrap());
    VerifiedRef::verify(&json!({"statement":statement,"signer":hex::encode(key.verifying_key().as_bytes()),"signature":hex::encode(signature.to_bytes())}), kind, &hub, &coglet).unwrap()
}
fn fixture() -> (Vec<u8>, VerifiedRef) {
    let source = Root::new();
    source.git(&["init", "--initial-branch=logs"]);
    fs::create_dir(source.0.join("logs")).unwrap();
    fs::write(source.0.join("logs/events.jsonl"), b"{}\n").unwrap();
    source.git(&["add", "."]);
    source.git(&["commit", "-m", "logs"]);
    let tip = String::from_utf8(source.git(&["rev-parse", "HEAD"])).unwrap();
    let archive = source.git(&["archive", "--format=tar", "HEAD"]);
    source.git(&["bundle", "create", "transfer.bundle", "refs/heads/logs"]);
    (
        fs::read(source.0.join("transfer.bundle")).unwrap(),
        signed(tip.trim(), &archive),
    )
}
// Write exact raw objects: git add/mktree intentionally refuse some fsck fixtures.
fn metadata_alias_fixture(name: &str, payload: &[u8]) -> (Vec<u8>, VerifiedRef, bool) {
    historical_name_fixture(name, payload, false)
}
fn historical_name_fixture(
    name: &str,
    payload: &[u8],
    ancestor_only: bool,
) -> (Vec<u8>, VerifiedRef, bool) {
    use flate2::{Compression, write::ZlibEncoder};
    use sha1::Sha1;
    use std::io::Write;
    let source = Root::new();
    source.git(&["init", "--initial-branch=logs"]);
    let write_object = |kind: &str, bytes: &[u8]| {
        let mut raw = format!("{kind} {}\0", bytes.len()).into_bytes();
        raw.extend_from_slice(bytes);
        let id = hex::encode(Sha1::digest(&raw));
        let dir = source.0.join(".git/objects").join(&id[..2]);
        fs::create_dir_all(&dir).unwrap();
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
        zip.write_all(&raw).unwrap();
        fs::write(dir.join(&id[2..]), zip.finish().unwrap()).unwrap();
        id
    };
    let blob = write_object("blob", payload);
    let mut tree = format!("100644 {name}\0").into_bytes();
    tree.extend(hex::decode(&blob).unwrap());
    let logs = write_object("tree", &tree);
    let mut tree = b"40000 logs\0".to_vec();
    tree.extend(hex::decode(logs).unwrap());
    let root = write_object("tree", &tree);
    let mut tip = write_object("commit", format!("tree {root}\nauthor Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000\n\nfixture\n").as_bytes());
    if ancestor_only {
        let mut clean = b"100644 x\0".to_vec();
        clean.extend(hex::decode(&blob).unwrap());
        let logs = write_object("tree", &clean);
        let mut clean = b"40000 logs\0".to_vec();
        clean.extend(hex::decode(logs).unwrap());
        let root = write_object("tree", &clean);
        tip = write_object("commit", format!("tree {root}\nparent {tip}\nauthor Test <test@example.invalid> 2 +0000\ncommitter Test <test@example.invalid> 2 +0000\n\nclean tip\n").as_bytes());
    }
    source.git(&["update-ref", "refs/heads/logs", &tip]);
    let fsck = Command::new("/usr/bin/git")
        .current_dir(&source.0)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "fsck",
            "--full",
            "--strict",
            "--no-reflogs",
            "--no-dangling",
            &tip,
        ])
        .output()
        .unwrap();
    let archive = source.git(&["archive", "--format=tar", &tip]);
    source.git(&["bundle", "create", "transfer.bundle", "refs/heads/logs"]);
    (
        fs::read(source.0.join("transfer.bundle")).unwrap(),
        signed(&tip, &archive),
        fsck.status.success(),
    )
}

#[tokio::test]
async fn d5c2b_historical_name_limit_checks_ancestor_not_only_tip() {
    for length in [4096, 4097] {
        let (bytes, metadata, git_ok) =
            historical_name_fixture(&"a".repeat(length), b"payload", true);
        assert_eq!(git_ok, length == 4096, "real Git strict limit");
        let actual = validate_bytes(&bytes, &metadata, Limits::default()).await;
        assert_eq!(actual.is_ok(), git_ok, "ancestor name {length}: {actual:?}");
    }
}

#[tokio::test]
async fn d5c2b_metadata_fallback_healthy_aliases_match_git() {
    for name in [
        "gitmod~1",
        "gi7d29~1",
        "~1234567",
        ".g\u{200c}itmodules",
        "ordinary~file",
    ] {
        let (bytes, metadata, git_ok) = metadata_alias_fixture(name, b"# harmless\n");
        assert!(
            git_ok,
            "healthy alias {name:?} must pass the real Git oracle"
        );
        let result = validate_bytes(&bytes, &metadata, Limits::default()).await;
        assert!(result.is_ok(), "healthy alias {name:?}: {result:?}");
    }
}

#[tokio::test]
async fn d5c2b_metadata_fallback_malicious_aliases_match_git() {
    for name in ["~1234567", "gitmod~1", "gi7eba~1", ".g\u{200c}itmodules"] {
        let (bytes, metadata, git_ok) =
            metadata_alias_fixture(name, b"[submodule \"x\"]\npath = -bad\nurl = safe\n");
        assert!(
            !git_ok,
            "malicious alias {name:?} must fail the real Git oracle"
        );
        let error = validate_bytes(&bytes, &metadata, Limits::default())
            .await
            .unwrap_err();
        assert!(
            error.to_string().ends_with("strict fsck"),
            "{name:?}: {error}"
        );
    }
    let (bytes, metadata, git_ok) = metadata_alias_fixture(".g\u{200c}it", b"# harmless\n");
    assert!(!git_ok);
    let error = validate_bytes(&bytes, &metadata, Limits::default())
        .await
        .unwrap_err();
    assert!(
        error.to_string().ends_with("strict fsck"),
        "HFS .git: {error}"
    );
}

#[tokio::test]
async fn d5c2b_metadata_fallback_disk_ledger_and_ordinary_no_repository() {
    let tight = Limits {
        disk_bytes: 32768,
        ..Limits::default()
    };
    let (bytes, metadata, git_ok) = metadata_alias_fixture("gitmod~1", b"# harmless\n");
    assert!(git_ok);
    let error = validate_bytes(
        &bytes,
        &metadata,
        Limits {
            disk_bytes: 8192,
            ..tight
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        coglet_proto::validator::ValidationError::Resource(_)
    ));
    assert!(error.to_string().ends_with("disk"), "{error}");

    let (bytes, metadata) = fixture();
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    sink.append(&bytes).await.unwrap();
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    let verified = envelope.validate(&validator, tight).await.unwrap();
    let directories: Vec<_> = fs::read_dir(&root.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(directories.len(), 1);
    let mut names: Vec<_> = fs::read_dir(&directories[0])
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            std::ffi::OsString::from("bundle"),
            std::ffi::OsString::from("lease")
        ]
    );
    drop(verified);
}

#[tokio::test]
async fn d5c2b_attribute_helper_signed_digest_history_and_no_repository() {
    for ancestor in [false, true] {
        for (name, payload, expected) in [
            ("gitatt~1", vec![b'x'; 2047], true),
            ("gitatt~1", vec![b'x'; 2048], false),
            ("gi7d29~1", b"*.x filter=external\n".to_vec(), true),
            (
                "gitatt~1",
                [b"\0".to_vec(), vec![b'x'; 2048]].concat(),
                true,
            ),
            ("gitatt~1\u{200c}", vec![b'x'; 2048], true),
            ("~1234567", vec![b'x'; 2048], false),
        ] {
            let (bytes, metadata, git_ok) = historical_name_fixture(name, &payload, ancestor);
            assert_eq!(git_ok, expected, "oracle {name:?} ancestor={ancestor}");
            let signed_before = metadata.signed().clone();
            let result = validate_bytes(&bytes, &metadata, Limits::default()).await;
            assert_eq!(
                result.is_ok(),
                expected,
                "helper {name:?} ancestor={ancestor}: {result:?}"
            );
            assert_eq!(metadata.signed(), &signed_before);
        }
    }
    // Tight disk bound admits the original bundle+lease only, and confirms
    // protected attributes/ordinary tildes no longer create any loose repo.
    for name in [
        "gitmod~1",
        "gi7eba~1",
        "~1234567",
        "gitatt~1",
        "gi7d29~1",
        ".g\u{200c}itattributes",
        "ordinary~file",
    ] {
        let (bytes, metadata, git_ok) = metadata_alias_fixture(name, b"# harmless\n");
        assert!(git_ok);
        let root = Root::new();
        let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
            .await
            .unwrap();
        sink.append(&bytes).await.unwrap();
        let envelope = sink
            .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
            .await
            .unwrap();
        let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
        let verified = envelope
            .validate(
                &validator,
                Limits {
                    disk_bytes: 32768,
                    ..Limits::default()
                },
            )
            .await
            .unwrap();
        for dir in fs::read_dir(&root.0).unwrap() {
            let mut names = fs::read_dir(dir.unwrap().path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(
                names,
                [
                    std::ffi::OsString::from("bundle"),
                    std::ffi::OsString::from("lease")
                ],
                "{name:?}"
            );
        }
        drop(verified);
    }
}

#[tokio::test]
async fn d5c2b_modules_actual_helper_warning_error_and_ancestor_custody() {
    for ancestor in [false, true] {
        for (payload, expected) in [
            (
                b"[submodule \"x\"]\npath=../okay\nupdate=checkout".as_slice(),
                true,
            ),
            (b"[bad\n[submodule \"x\"]\nupdate=!evil", true),
            (b"[submodule \"x\"]\nupdate=!evil\n[bad", false),
            (b"[submodule \"x\"]\nurl=https:///evil", false),
            (b"[submodule \"x\"]\nurl=../%0aevil", false),
            (b"[submodule \"..\"]\nx=yes", false),
            (b"[submodule \"x\"]\nupdate=\x0b!evil", true),
            (b"\xef\xbb\xbf[submodule \"x\"]\nupdate=!evil", true),
        ] {
            let (bytes, metadata, git_ok) = historical_name_fixture("~1234567", payload, ancestor);
            assert_eq!(git_ok, expected);
            let signed_before = metadata.signed().clone();
            let result = validate_bytes(&bytes, &metadata, Limits::default()).await;
            assert_eq!(
                result.is_ok(),
                expected,
                "ancestor={ancestor}, config={payload:?}: {result:?}"
            );
            assert_eq!(metadata.signed(), &signed_before);
        }
    }
}

#[tokio::test]
async fn validator_accepts_real_delta_bundle() {
    let source = Root::new();
    source.git(&["init", "--initial-branch=logs"]);
    fs::create_dir(source.0.join("logs")).unwrap();
    let mut data = (0..20000)
        .map(|n| format!("event {n}: a long repeatable log line\n"))
        .collect::<String>();
    for n in 0..3 {
        data.push_str(&format!("tail {n}\n"));
        fs::write(source.0.join(format!("logs/{n}.jsonl")), &data).unwrap();
    }
    source.git(&["add", "."]);
    source.git(&["commit", "-m", "delta logs"]);
    source.git(&["repack", "-adf", "--depth=50", "--window=50"]);
    let index = fs::read_dir(source.0.join(".git/objects/pack"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "idx"))
        .unwrap();
    let listing =
        String::from_utf8(source.git(&["verify-pack", "-v", index.to_str().unwrap()])).unwrap();
    assert!(
        listing
            .lines()
            .any(|line| line.split_whitespace().count() == 7),
        "fixture must contain actual deltas: {listing}"
    );
    let tip = String::from_utf8(source.git(&["rev-parse", "HEAD"])).unwrap();
    let archive = source.git(&["archive", "--format=tar", "HEAD"]);
    source.git(&["bundle", "create", "transfer.bundle", "refs/heads/logs"]);
    let bytes = fs::read(source.0.join("transfer.bundle")).unwrap();
    let metadata = signed(tip.trim(), &archive);
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    for chunk in bytes.chunks(32768) {
        sink.append(chunk).await.unwrap();
    }
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    envelope
        .validate(&validator, Limits::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn validator_accepts_real_logs_bundle_and_retains_private_cleanup_custody() {
    let (bytes, metadata) = fixture();
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    for chunk in bytes.chunks(32768) {
        sink.append(chunk).await.unwrap();
    }
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    let verified = envelope
        .validate(&validator, Limits::default())
        .await
        .unwrap();
    assert_eq!(verified.metadata().new_tip(), metadata.new_tip());
    assert_eq!(BundleSink::sweep_orphans(&root.0).await.unwrap(), 0);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    drop(verified);
    // Another concurrently forked child can briefly retain a CLOEXEC lease
    // until exec, even after our helper has exited. Respect deferred custody.
    for _ in 0..100 {
        BundleSink::sweep_orphans(&root.0).await.unwrap();
        if fs::read_dir(&root.0).unwrap().count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[tokio::test]
async fn validator_cancellation_keeps_cleanup_with_worker_until_helper_stops() {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    let (bytes, metadata) = fixture();
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    for chunk in bytes.chunks(32768) {
        sink.append(chunk).await.unwrap();
    }
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    {
        let mut future = pin!(envelope.validate(&validator, Limits::default()));
        assert!(matches!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
    }
    for _ in 0..100 {
        BundleSink::sweep_orphans(&root.0).await.unwrap();
        if fs::read_dir(&root.0).unwrap().count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

async fn validate_bytes(
    bytes: &[u8],
    metadata: &VerifiedRef,
    limits: Limits,
) -> Result<(), coglet_proto::validator::ValidationError> {
    validate_using(
        bytes,
        metadata,
        limits,
        &Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator")),
    )
    .await
}

async fn validate_using(
    bytes: &[u8],
    metadata: &VerifiedRef,
    limits: Limits,
    validator: &Validator,
) -> Result<(), coglet_proto::validator::ValidationError> {
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    for chunk in bytes.chunks(32768) {
        sink.append(chunk).await.unwrap();
    }
    let envelope = sink
        .check_envelope(metadata, &hex::encode(Sha256::digest(bytes)), 100000)
        .await
        .unwrap();
    let result = envelope.validate(validator, limits).await;
    let result = result.map(drop);
    // Killed descendants can retain the inherited lease until kernel teardown.
    // Exercise real orphan recovery, never bypass the lease or unlink directly.
    for _ in 0..100 {
        BundleSink::sweep_orphans(&root.0).await.unwrap();
        if fs::read_dir(&root.0).unwrap().count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        fs::read_dir(&root.0).unwrap().count(),
        0,
        "rejection must clean custody"
    );
    result
}
fn finish_fixture(source: &Root, kind: RefKind) -> (Vec<u8>, VerifiedRef) {
    source.git(&["add", "."]);
    source.git(&["commit", "-m", "fixture"]);
    source.git(&["update-ref", kind.reference(), "HEAD"]);
    let tip = String::from_utf8(source.git(&["rev-parse", "HEAD"])).unwrap();
    let archive = source.git(&["archive", "--format=tar", "HEAD"]);
    source.git(&["bundle", "create", "transfer.bundle", kind.reference()]);
    (
        fs::read(source.0.join("transfer.bundle")).unwrap(),
        signed_as(tip.trim(), &archive, kind),
    )
}

#[tokio::test]
async fn validator_enforces_expanded_object_and_disk_fences() {
    let (bytes, metadata) = fixture();
    for (limits, reason) in [
        (
            Limits {
                expanded_bytes: 100,
                ..Limits::default()
            },
            "expanded bytes",
        ),
        (
            Limits {
                objects: 3,
                ..Limits::default()
            },
            "object count",
        ),
        (
            Limits {
                disk_bytes: 8192,
                ..Limits::default()
            },
            "disk",
        ),
    ] {
        let error = validate_bytes(&bytes, &metadata, limits).await.unwrap_err();
        assert!(
            matches!(error, coglet_proto::validator::ValidationError::Resource(_)),
            "{error}"
        );
        assert!(error.to_string().ends_with(reason), "{error}");
    }
}

#[tokio::test]
async fn validator_precharges_empty_logs_archive_before_git() {
    let source = Root::new();
    source.git(&["init", "--initial-branch=logs"]);
    source.git(&["commit", "--allow-empty", "-m", "empty logs"]);
    let tip = String::from_utf8(source.git(&["rev-parse", "HEAD"])).unwrap();
    let archive = source.git(&["archive", "--format=tar", "HEAD"]);
    assert!(archive.len() > 1, "empty tar overhead must be measurable");
    source.git(&["bundle", "create", "transfer.bundle", "refs/heads/logs"]);
    let bytes = fs::read(source.0.join("transfer.bundle")).unwrap();
    let metadata = signed(tip.trim(), &archive);
    // One byte under the real archive. "expanded archive" is the pre-Git
    // precharge; "archive bytes" is the streaming reader after Git has already
    // exceeded the cap. The empty tree must hit the former.
    let early = validate_bytes(
        &bytes,
        &metadata,
        Limits {
            expanded_bytes: (archive.len() as u64) - 1,
            ..Limits::default()
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(early, coglet_proto::validator::ValidationError::Resource(_)),
        "{early}"
    );
    assert!(
        early.to_string().ends_with("expanded archive"),
        "empty archive must fail before Git, not in the streaming reader: {early}"
    );
    validate_bytes(
        &bytes,
        &metadata,
        Limits {
            expanded_bytes: archive.len() as u64,
            ..Limits::default()
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn validator_rejects_archive_digest_and_pack_corruption() {
    let (mut bytes, metadata) = fixture();
    let wrong = signed(metadata.new_tip(), b"not the signed archive");
    assert!(
        validate_bytes(&bytes, &wrong, Limits::default())
            .await
            .unwrap_err()
            .to_string()
            .ends_with("archive digest")
    );
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(
        validate_bytes(&bytes, &metadata, Limits::default())
            .await
            .unwrap_err()
            .to_string()
            .ends_with("pack checksum")
    );
}

#[tokio::test]
async fn validator_rejects_forbidden_paths_and_logs_code_smuggling() {
    for name in [
        "data/private",
        "logs/data/secret",
        "logs/.gitattributes",
        "logs/.gitmodules",
        "src/program.rs",
    ] {
        let source = Root::new();
        source.git(&["init", "--initial-branch=logs"]);
        let path = source.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"secret").unwrap();
        let (bytes, metadata) = finish_fixture(&source, RefKind::Logs);
        let error = validate_bytes(&bytes, &metadata, Limits::default())
            .await
            .unwrap_err();
        assert!(
            error.to_string().ends_with(if name.starts_with("src") {
                "logs allowlist"
            } else {
                "forbidden tree path"
            }),
            "{name}: {error}"
        );
    }
}

fn code_fixture(wasm: &[u8], provenance: Option<&[u8]>) -> (Vec<u8>, VerifiedRef) {
    let source = Root::new();
    source.git(&["init", "--initial-branch=code"]);
    fs::create_dir(source.0.join("bin")).unwrap();
    fs::write(source.0.join("bin/step.wasm"), wasm).unwrap();
    if let Some(record) = provenance {
        fs::create_dir(source.0.join("build")).unwrap();
        fs::write(source.0.join("build/provenance.cbor"), record).unwrap();
    }
    finish_fixture(&source, RefKind::Published)
}
fn provenance(wasm: &[u8]) -> Vec<u8> {
    coglet_proto::wire::encode(&serde_json::json!({
        "version": "0.1", "source_commit": "ab".repeat(20),
        "recipe_sha256": "11".repeat(32), "policy_sha256": "22".repeat(32),
        "transform_sha256": "33".repeat(32),
        "original_sha256": hex::encode(Sha256::digest(wasm)),
        "rewritten_sha256": hex::encode(Sha256::digest(wasm))
    }))
    .unwrap()
}
#[tokio::test]
async fn validator_rejects_component_even_with_matching_provenance() {
    let component = b"\0asm\x0d\0\x01\0";
    let record = provenance(component);
    let (bytes, metadata) = code_fixture(component, Some(&record));
    assert!(
        validate_bytes(&bytes, &metadata, Limits::default())
            .await
            .unwrap_err()
            .to_string()
            .ends_with("invalid Wasm")
    );
}

#[tokio::test]
async fn validator_code_requires_valid_wasm_and_canonical_output_bound_provenance() {
    let wasm = b"\0asm\x01\0\0\0";
    let record = provenance(wasm);
    let (bytes, metadata) = code_fixture(wasm, Some(&record));
    validate_bytes(&bytes, &metadata, Limits::default())
        .await
        .unwrap();
    for (module, record, reason) in [
        (
            b"invalid".as_slice(),
            Some(record.as_slice()),
            "invalid Wasm",
        ),
        (wasm.as_slice(), None, "missing provenance"),
        (
            wasm.as_slice(),
            Some(b"not cbor".as_slice()),
            "provenance schema/canonical encoding",
        ),
    ] {
        let (bytes, metadata) = code_fixture(module, record);
        assert!(
            validate_bytes(&bytes, &metadata, Limits::default())
                .await
                .unwrap_err()
                .to_string()
                .ends_with(reason)
        );
    }
    let wrong = provenance(b"different wasm");
    let (bytes, metadata) = code_fixture(wasm, Some(&wrong));
    assert!(
        validate_bytes(&bytes, &metadata, Limits::default())
            .await
            .unwrap_err()
            .to_string()
            .ends_with("provenance output digest")
    );
}

#[tokio::test]
async fn validator_exports_immutable_bounded_verified_contents() {
    let wasm = b"\0asm\x01\0\0\0";
    let record = provenance(wasm);
    let (bytes, metadata) = code_fixture(wasm, Some(&record));
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    sink.append(&bytes).await.unwrap();
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    let bundle = envelope
        .validate(&validator, Limits::default())
        .await
        .unwrap();
    let contents = bundle.contents();
    // Exactly the validated tip-tree files, byte-for-byte.
    assert_eq!(contents.len(), 2);
    assert_eq!(contents.file("bin/step.wasm"), Some(wasm.as_slice()));
    assert_eq!(
        contents.file("build/provenance.cbor"),
        Some(record.as_slice())
    );
    assert_eq!(contents.file("bin"), None);
    assert_eq!(contents.file("missing"), None);
    let paths: Vec<_> = contents.files().map(|(p, _)| p).collect();
    assert_eq!(paths, ["bin/step.wasm", "build/provenance.cbor"]);
    // Content comes from the verified bytes; no mutable path is exposed.
    drop(bundle);
    for _ in 0..100 {
        BundleSink::sweep_orphans(&root.0).await.unwrap();
        if fs::read_dir(&root.0).unwrap().count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[tokio::test]
async fn validator_content_export_larger_than_pipe_buffer_and_within_limit() {
    // >64 KiB forces the parent to drain the helper pipe while it polls.
    let big: Vec<u8> = (0..300_000u32).map(|n| (n * 31 % 251) as u8).collect();
    let source = Root::new();
    source.git(&["init", "--initial-branch=logs"]);
    fs::create_dir(source.0.join("logs")).unwrap();
    fs::write(source.0.join("logs/big.bin"), &big).unwrap();
    let (bytes, metadata) = finish_fixture(&source, RefKind::Logs);
    let root = Root::new();
    let mut sink = BundleSink::create(&root.0, bytes.len() as u64)
        .await
        .unwrap();
    sink.append(&bytes).await.unwrap();
    let envelope = sink
        .check_envelope(&metadata, &hex::encode(Sha256::digest(&bytes)), 100000)
        .await
        .unwrap();
    let validator = Validator::new(env!("CARGO_BIN_EXE_coglet-git-validator"));
    let bundle = envelope
        .validate(&validator, Limits::default())
        .await
        .unwrap();
    assert_eq!(bundle.contents().file("logs/big.bin"), Some(big.as_slice()));
    drop(bundle);
    // The same bundle under a smaller expanded limit is rejected before export.
    let tight = Limits {
        expanded_bytes: 64 * 1024,
        ..Limits::default()
    };
    let error = validate_bytes(&bytes, &metadata, tight).await.unwrap_err();
    assert!(error.to_string().contains("resource_exhausted"), "{error}");
}
