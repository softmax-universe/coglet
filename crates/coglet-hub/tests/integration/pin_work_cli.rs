use coglet_hub::{Store, peering_service::Settings, work_router::WorkRole};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn hub_bin() -> &'static str {
    env!("CARGO_BIN_EXE_coglet-hub")
}

fn write_private(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn pin_work_cli_enrolls_links_and_allows_restart_without_pending_work() {
    let dir = TempDir::new().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let state_a = dir.path().join("hub_a");
    let state_b = dir.path().join("hub_b");
    let face_key = dir.path().join("face.key");
    let exec_key = dir.path().join("exec.key");

    let run_json = |args: &[&str]| -> Value {
        let out = Command::new(hub_bin()).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "coglet-hub {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };

    let hub_a = run_json(&["identity", state_a.to_str().unwrap()])["hub"]
        .as_str()
        .unwrap()
        .to_owned();
    let hub_b = run_json(&["identity", state_b.to_str().unwrap()])["hub"]
        .as_str()
        .unwrap()
        .to_owned();
    let face = run_json(&["coglet-identity", face_key.to_str().unwrap()])["coglet"]
        .as_str()
        .unwrap()
        .to_owned();
    let exec = run_json(&["coglet-identity", exec_key.to_str().unwrap()])["coglet"]
        .as_str()
        .unwrap()
        .to_owned();

    let household = "7".repeat(32);
    let pin_a = dir.path().join("pin_a.json");
    write_private(
        &pin_a,
        &json!({
            "role": "Origin",
            "household": household,
            "local_router": format!("hub:{hub_a}"),
            "remote_router": format!("hub:{hub_b}"),
            "attending": format!("hub:{hub_b}"),
            "origin": face,
            "owner": face,
            "executor": exec,
            "send_actor": hub_a,
            "recv_actor": hub_b,
            "coglet_key_path": face_key,
        }),
    );
    let pinned = run_json(&[
        "pin-work",
        state_a.to_str().unwrap(),
        pin_a.to_str().unwrap(),
    ]);
    assert_eq!(pinned["coglet"], json!(face));
    // Re-running pin-work with identical config succeeds idempotently.
    let pinned_again = run_json(&[
        "pin-work",
        state_a.to_str().unwrap(),
        pin_a.to_str().unwrap(),
    ]);
    assert_eq!(pinned_again["device"], pinned["device"]);

    let store_a = Store::open(state_a.join("kernel.db")).unwrap();
    let witness = store_a
        .work_router_pinned_witness(WorkRole::Origin, &face)
        .unwrap();
    assert_eq!(witness.target, face);

    // Serving once burns epoch1; restarting cleanly with epoch2 succeeds.
    let serve_cfg_1 = dir.path().join("serve_1.json");
    write_private(
        &serve_cfg_1,
        &json!({
            "peering": {
                "links": [{
                    "household": household,
                    "local_router": format!("hub:{hub_a}"),
                    "remote_router": format!("hub:{hub_b}"),
                    "attending": format!("hub:{hub_b}"),
                }],
                "drive": {
                    "epoch": "a1".repeat(16),
                    "initial_logical_us": 1000,
                    "peers": {
                        format!("hub:{hub_b}"): {"receiver_clock_offset": 0, "addresses": []}
                    }
                }
            }
        }),
    );
    let peering_1: Settings = serde_json::from_value(
        serde_json::from_slice::<Value>(&fs::read(&serve_cfg_1).unwrap()).unwrap()["peering"]
            .clone(),
    )
    .unwrap();
    drop(
        coglet_hub::peering_service::Service::open(&state_a, hub_a.parse().unwrap(), peering_1)
            .unwrap(),
    );

    // Launch real `coglet-hub serve` binary with a fresh epoch and verify clean SIGINT shutdown.
    let serve_cfg_2 = dir.path().join("serve_2.json");
    write_private(
        &serve_cfg_2,
        &json!({
            "peering": {
                "links": [{
                    "household": household,
                    "local_router": format!("hub:{hub_a}"),
                    "remote_router": format!("hub:{hub_b}"),
                    "attending": format!("hub:{hub_b}"),
                }],
                "drive": {
                    "epoch": "b2".repeat(16),
                    "initial_logical_us": 2000,
                    "peers": {
                        format!("hub:{hub_b}"): {"receiver_clock_offset": 0, "addresses": []}
                    }
                }
            }
        }),
    );
    let mut child = Command::new(hub_bin())
        .args([
            "serve",
            state_a.to_str().unwrap(),
            serve_cfg_2.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ready: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["hub"], json!(hub_a));
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    assert!(child.wait().unwrap().success());
}

#[test]
fn driver_open_allows_executor_restart_after_report_returned() {
    let dir = TempDir::new().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let state_exec = dir.path().join("hub_exec");
    let state_origin = dir.path().join("hub_origin");
    let exec_key = dir.path().join("exec.key");
    let origin_key = dir.path().join("origin.key");

    let run_json = |args: &[&str]| -> Value {
        let out = Command::new(hub_bin()).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };

    let hub_exec = run_json(&["identity", state_exec.to_str().unwrap()])["hub"]
        .as_str()
        .unwrap()
        .to_owned();
    let hub_origin = run_json(&["identity", state_origin.to_str().unwrap()])["hub"]
        .as_str()
        .unwrap()
        .to_owned();
    let exec = run_json(&["coglet-identity", exec_key.to_str().unwrap()])["coglet"]
        .as_str()
        .unwrap()
        .to_owned();
    let origin = run_json(&["coglet-identity", origin_key.to_str().unwrap()])["coglet"]
        .as_str()
        .unwrap()
        .to_owned();
    let household = "8".repeat(32);
    let pin_exec = dir.path().join("pin_exec.json");
    write_private(
        &pin_exec,
        &json!({
            "role": "Executor",
            "household": household,
            "local_router": format!("hub:{hub_exec}"),
            "remote_router": format!("hub:{hub_origin}"),
            "attending": format!("hub:{hub_exec}"),
            "origin": origin,
            "owner": origin,
            "executor": exec,
            "send_actor": hub_exec,
            "recv_actor": hub_origin,
            "coglet_key_path": exec_key,
        }),
    );
    run_json(&[
        "pin-work",
        state_exec.to_str().unwrap(),
        pin_exec.to_str().unwrap(),
    ]);

    let db = rusqlite::Connection::open(state_exec.join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO work_router_items(role,request,link,digest,body,state,cancel,attempted,witness_digest,deadline,local_deadline,terminal,terminal_digest,remote_terminal)
         VALUES('executor','req-1','link-1','d1','{}','returned',0,1,'wd1','999','999','{}','td1',0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO work_router_msgs(corr,role,request,kind,state,attempts)
         VALUES('corr-1','executor','req-1','report','accepted',1)",
        [],
    )
    .unwrap();
    drop(db);

    let cfg: Settings = serde_json::from_value(json!({
        "links": [{
            "household": household,
            "local_router": format!("hub:{hub_exec}"),
            "remote_router": format!("hub:{hub_origin}"),
            "attending": format!("hub:{hub_exec}"),
        }],
        "drive": {
            "epoch": "c3".repeat(16),
            "initial_logical_us": 1000,
            "peers": {
                format!("hub:{hub_origin}"): {"receiver_clock_offset": 0, "addresses": []}
            }
        }
    }))
    .unwrap();
    drop(
        coglet_hub::peering_service::Service::open(&state_exec, hub_exec.parse().unwrap(), cfg)
            .unwrap(),
    );
}
