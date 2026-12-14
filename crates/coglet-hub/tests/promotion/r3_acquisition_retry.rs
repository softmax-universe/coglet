//! Hermetic refusal controls only, not authenticated hosted/native qualification.
#![cfg(unix)]
use coglet_hub::build::{Builder, Profile, R3Config, Target};
use coglet_transform::qualification::{REPO, REPO_ID, WORKFLOW, WORKFLOW_ID};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn r3_acquisition_persistent_503_and_semantic_failures_stay_denied() {
    const CHILD: &str = "COGLET_TEST_R3_RETRY_REFUSAL_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "r3_acquisition_retry::r3_acquisition_persistent_503_and_semantic_failures_stay_denied",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8(out.stderr).unwrap();
        for attempt in 1..=3 {
            assert!(stderr.contains(&format!(
                "class=http-503 stderr=present request_attempt={attempt}"
            )));
        }
        assert_eq!(stderr.matches("class=http-503").count(), 3);
        for (class, count) in [
            ("http-502", 3),
            ("http-401", 1),
            ("http-403", 2),
            ("http-404", 1),
        ] {
            assert_eq!(stderr.matches(&format!("class={class} ")).count(), count);
        }
        for attempt in 1..=3 {
            assert!(stderr.contains(&format!(
                "class=http-502 stderr=present request_attempt={attempt}"
            )));
        }
        for secret in [
            "PRIVATE_CLIENT_SENTINEL",
            "ghp_PRIVATE_TOKEN",
            "X-Amz-Signature",
        ] {
            assert!(!stderr.contains(secret));
            assert!(
                !out.stdout
                    .windows(secret.len())
                    .any(|bytes| bytes == secret.as_bytes())
            );
        }
        return;
    }
    for case in [
        "503", "403", "404", "digest", "head", "jobs-502", "jobs-401", "jobs-403",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (raw, mut trust) = coglet_transform::qualification::test_fixtures::evidence();
        let repo = json!({"id":REPO_ID,"full_name":REPO,"fork":false});
        let head = if case == "head" {
            "b".repeat(40)
        } else {
            trust.head_sha.clone()
        };
        let run = json!({"repository":repo,"head_repository":repo,"head_sha":head,"path":WORKFLOW,"workflow_id":WORKFLOW_ID,"id":7,"run_attempt":2,"status":"completed","conclusion":"success","event":"push"});
        let jobs: Vec<_> = trust.required_jobs.iter().map(|name| json!({"name":name,"run_id":7,"run_attempt":2,"head_sha":trust.head_sha,"status":"completed","conclusion":"success"})).collect();
        let mut artifacts = Vec::new();
        fs::write(dir.path().join("run"), serde_json::to_vec(&run).unwrap()).unwrap();
        fs::write(
            dir.path().join("jobs"),
            serde_json::to_vec(&json!({"total_count":jobs.len(),"jobs":jobs})).unwrap(),
        )
        .unwrap();
        for (i, (name, pin)) in trust.artifacts.iter().enumerate() {
            artifacts.push(json!({"id":i+1,"name":name,"expired":false,"digest":format!("sha256:{}",pin.archive_sha256),"workflow_run":{"id":7,"head_sha":trust.head_sha,"repository_id":REPO_ID,"head_repository_id":REPO_ID}}));
            let mut bytes = raw.retained_blobs()[&format!("artifact/{name}.zip")].clone();
            if case == "digest" {
                bytes[0] ^= 1;
            }
            fs::write(dir.path().join(format!("archive-{}", i + 1)), bytes).unwrap();
        }
        fs::write(
            dir.path().join("artifacts"),
            serde_json::to_vec(&json!({"total_count":artifacts.len(),"artifacts":artifacts}))
                .unwrap(),
        )
        .unwrap();
        let client = dir.path().join("client");
        fs::write(
            &client,
            format!(
                r#"#!/bin/sh
cd -- "${{0%/*}}" || exit 99
for path do :; done
printf '%s\n' "$path" >> calls
case "$path" in
  */attempts/2) exec cat run ;;
  */jobs\?*)
    case '{case}' in
      jobs-*)
        code='{case}'; code=${{code#jobs-}}
        printf 'HTTP/2.0 %s Error\nRetry-After: 0\r\n\r\nPRIVATE_CLIENT_SENTINEL' "$code"
        printf 'gh: HTTP %s\n' "$code" >&2
        exit 1 ;;
    esac
    printf 'HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n'
    exec cat jobs ;;
  */artifacts\?*) exec cat artifacts ;;
  */artifacts/1/zip) file=archive-1 ;;
  */artifacts/2/zip) file=archive-2 ;;
  *) exit 99 ;;
esac
case '{case}' in
  503|403|404)
    printf 'HTTP/2.0 {case} Error\nRetry-After: 0\r\n\r\nPRIVATE_CLIENT_SENTINEL'
    printf 'gh: HTTP {case}\n' >&2
    exit 1 ;;
esac
printf 'HTTP/2.0 200 OK\nContent-Type: application/zip\r\n\r\n'
exec cat "$file"
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&client, fs::Permissions::from_mode(0o500)).unwrap();
        trust.github_client = client;
        let secret = dir.path().join("issuer");
        let key = ed25519_dalek::SigningKey::from_bytes(&[31; 32]);
        fs::write(&secret, key.to_bytes()).unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
        let config = R3Config {
            trust,
            run_id: 7,
            run_attempt: 2,
            issuer_secret_file: secret,
            issuer: hex::encode(key.verifying_key().to_bytes()),
            engine_gate_sha256: "0".repeat(64),
        };
        let target = Target {
            source_root: dir.path().into(),
            coglet: format!("coglet:{}", iroh::SecretKey::from_bytes(&[7; 32]).public()),
            device: iroh::SecretKey::from_bytes(&[9; 32]).public().to_string(),
        };
        let profile = Profile::r3_wat(
            "hermetic-refusal",
            "0".repeat(64),
            "0".repeat(64),
            "0".repeat(64),
            config,
        );
        assert!(
            matches!(
                Builder::new(target, profile),
                Err(coglet_hub::Error::Denied)
            ),
            "{case}"
        );
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        let archives = calls.lines().filter(|line| line.ends_with("/zip")).count();
        assert_eq!(
            archives,
            match case {
                "503" => 3,
                "head" | "jobs-502" | "jobs-401" | "jobs-403" => 0,
                "digest" => 2,
                _ => 1,
            },
            "{case}"
        );
        if case == "head" {
            assert_eq!(calls.lines().count(), 1);
        }
        let jobs = calls.lines().filter(|line| line.contains("/jobs?")).count();
        assert_eq!(
            jobs,
            match case {
                "head" => 0,
                "jobs-502" => 3,
                _ => 1,
            },
            "{case}"
        );
    }
}
