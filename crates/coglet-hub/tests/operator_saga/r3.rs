//! Hermetic DEV-ONLY CI envelope; the wrapper executes the real native transform.
//! Neither this synthetic envelope nor the other-architecture stub proves CI custody.
use super::*;
use coglet_hub::build::R3Config;
use coglet_transform::qualification::{REPO, REPO_ID, WORKFLOW, WORKFLOW_ID};

pub fn profile(root: &Path, manifest: &[u8]) -> Profile {
    use std::os::unix::fs::PermissionsExt;
    let tool = |name: &str| {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .map(|p| p.join(name))
            .find(|p| p.is_file())
            .expect("build coglet-transform and coglet-transform-gate first")
    };
    let transform = tool("coglet-transform");
    let wrapper = root.join("transform-wrapper");
    let c = root.join("transform-wrapper.c");
    // Only the actual transform invocation blocks. --source still proves the
    // real executable's pinned source bytes through the production verifier.
    std::fs::write(
        &c,
        format!(
            r#"#include <unistd.h>
#include <fcntl.h>
int main(int argc, char **argv) {{
 if (argc == 1) {{
  int fd = open({reached:?}, O_CREAT|O_WRONLY, 0600);
  if (fd < 0) return 91;
  close(fd);
  while (access({release:?}, F_OK)) usleep(1000);
 }}
 execv({transform:?}, argv);
 return 92;
}}
"#,
            reached = root.join("build-reached").to_str().unwrap(),
            release = root.join("build-release").to_str().unwrap(),
            transform = transform.to_str().unwrap()
        ),
    )
    .unwrap();
    let compiled = Command::new("cc")
        .arg(&c)
        .arg("-o")
        .arg(&wrapper)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let engine = std::fs::read(tool("coglet-transform-gate")).unwrap();
    let (raw, mut trust) = coglet_transform::qualification::test_fixtures::evidence_with_tools(
        std::fs::read(&wrapper).unwrap(),
        engine.clone(),
    );
    let repo = json!({"id":REPO_ID,"full_name":REPO,"fork":false});
    let run = json!({"repository":repo,"head_repository":repo,"head_sha":trust.head_sha,"path":WORKFLOW,"workflow_id":WORKFLOW_ID,"id":7,"run_attempt":2,"status":"completed","conclusion":"success","event":"push"});
    let jobs: Vec<_> = trust.required_jobs.iter().map(|name| json!({"name":name,"run_id":7,"run_attempt":2,"head_sha":trust.head_sha,"status":"completed","conclusion":"success"})).collect();
    let mut artifacts = Vec::new();
    let mut responses = BTreeMap::from([
        (
            format!("repos/{REPO}/actions/runs/7/attempts/2"),
            serde_json::to_vec(&run).unwrap(),
        ),
        (
            format!("repos/{REPO}/actions/runs/7/attempts/2/jobs?per_page=100&page=1"),
            serde_json::to_vec(&json!({"total_count":jobs.len(),"jobs":jobs})).unwrap(),
        ),
    ]);
    for (i, (name, pin)) in trust.artifacts.iter().enumerate() {
        let id = i + 1;
        artifacts.push(json!({"id":id,"name":name,"expired":false,"digest":format!("sha256:{}",pin.archive_sha256),"workflow_run":{"id":7,"head_sha":trust.head_sha,"repository_id":REPO_ID,"head_repository_id":REPO_ID}}));
        responses.insert(
            format!("repos/{REPO}/actions/artifacts/{id}/zip"),
            raw.retained_blobs()[&format!("artifact/{name}.zip")].clone(),
        );
    }
    responses.insert(
        format!("repos/{REPO}/actions/runs/7/artifacts?per_page=100&page=1"),
        serde_json::to_vec(&json!({"total_count":artifacts.len(),"artifacts":artifacts})).unwrap(),
    );
    let client = root.join("fixture-gh");
    let mut script = "#!/bin/sh\nfor path do :; done\ncase \"$path\" in\n".to_owned();
    for (i, (path, bytes)) in responses.iter().enumerate() {
        let file = root.join(format!("response-{i}"));
        let mut response = Vec::new();
        if path.ends_with("/zip") || path.contains("/jobs?") {
            response.extend_from_slice(b"HTTP/2.0 200 OK\nContent-Type: application/zip\r\n\r\n");
        }
        response.extend_from_slice(bytes);
        std::fs::write(&file, response).unwrap();
        script.push_str(&format!(
            "'{path}') exec /bin/cat '{}' ;;\n",
            file.display()
        ));
    }
    script.push_str("*) exit 93 ;;\nesac\n");
    std::fs::write(&client, script).unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o700)).unwrap();
    trust.github_client = client;
    let issuer = ed25519_dalek::SigningKey::from_bytes(&[31; 32]);
    let secret = root.join("issuer.key");
    std::fs::write(&secret, issuer.to_bytes()).unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    Profile::r3_wat(
        "fixture",
        hash(WAT.as_bytes()),
        hash(manifest),
        hash(&wat::parse_str(WAT).unwrap()),
        R3Config {
            trust,
            run_id: 7,
            run_attempt: 2,
            issuer_secret_file: secret,
            issuer: hex::encode(issuer.verifying_key().to_bytes()),
            engine_gate_sha256: hash(&engine),
        },
    )
}
