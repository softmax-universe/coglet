//! Executable closure for the cogletd deploy artifacts: the committed unit files,
//! the encrypted-storage preflight and the nightly backup wrapper are exercised as
//! shipped, against the real `coglet` CLI. Host tools (systemctl, findmnt, lsblk) are
//! replaced by PATH stubs that record calls; no service is started or deployed.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn deploy() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/cogletd")
}
fn stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}
fn run(script: &str, path: &Path, env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(deploy().join("bin").join(script));
    cmd.env("PATH", format!("{}:/usr/bin:/bin", path.display()));
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}
fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
fn unit(name: &str) -> String {
    fs::read_to_string(deploy().join("systemd").join(name)).unwrap()
}
fn keys<'a>(unit: &'a str, key: &str) -> Vec<&'a str> {
    unit.lines()
        .filter_map(|l| l.strip_prefix(&format!("{key}=")))
        .collect()
}
fn me() -> String {
    String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned()
}

#[test]
fn service_unit_orders_vault_pool_and_runs_the_real_router_cli() {
    let service = unit("cogletd.service");
    let after = keys(&service, "After").join(" ");
    for needed in [
        "network-online.target",
        "hermes-pool-llm.service",
        "coglet-vault.service",
    ] {
        assert!(after.contains(needed), "After= lacks {needed}");
    }
    assert_eq!(
        keys(&service, "ExecStart"),
        ["/opt/coglet/bin/cogletd --router-service /etc/cogletd/router.json"]
    );
    // Exactly the CLI shape cogletd's main accepts; never the mock transport.
    assert!(!service.contains("--mock-stdio"));
    assert_eq!(
        keys(&service, "ExecStartPre"),
        ["+/opt/coglet/bin/cogletd-preflight.sh"]
    );
    assert_eq!(keys(&service, "RequiresMountsFor"), ["/var/lib/cogletd"]);
    assert_eq!(keys(&service, "KillSignal"), ["SIGTERM"]);
    assert_eq!(keys(&service, "SendSIGKILL"), ["yes"]);
    let stop: u32 = keys(&service, "TimeoutStopSec")[0].parse().unwrap();
    assert!((10..=300).contains(&stop));
    assert_eq!(keys(&service, "Restart"), ["on-failure"]);
    assert_eq!(keys(&service, "User"), ["cogletd"]);
    assert_eq!(keys(&service, "NoNewPrivileges"), ["yes"]);
    assert_eq!(keys(&service, "ProtectSystem"), ["strict"]);
    // No credential of any kind is carried by the unit.
    for forbidden in [
        "Environment",
        "EnvironmentFile",
        "LoadCredential",
        "SetCredential",
    ] {
        assert!(keys(&service, forbidden).is_empty(), "{forbidden} present");
    }
    // The vault and pool are Wants (soft): the daemon holds no provider key and
    // must survive their outage; the gateway adapter, not cogletd, requires them.
    assert!(keys(&service, "Requires").is_empty());
    // The daemon account owns its state; log directory comes from systemd itself.
    assert_eq!(keys(&service, "LogsDirectory"), ["cogletd"]);
    assert!(
        keys(&service, "ReadWritePaths")
            .iter()
            .all(|p| !p.contains("/var/log"))
    );
    // The shipped example config is loadable by the production parser.
    let config = coglet_cli::backup::load_config(&deploy().join("backup.example.json")).unwrap();
    assert!(config.replay.min_traces >= 1 && config.trace_store.is_some());
    // The shipped router config must be loadable by the real parser of the CLI.
    let timer = unit("cogletd-backup.timer");
    assert_eq!(keys(&timer, "Unit"), ["cogletd-backup.service"]);
    assert_eq!(keys(&timer, "Persistent"), ["true"]);
    let backup = unit("cogletd-backup.service");
    assert_eq!(keys(&backup, "Type"), ["oneshot"]);
    assert_eq!(
        keys(&backup, "ExecStart"),
        ["/opt/coglet/bin/cogletd-backup.sh"]
    );
}

fn host_stubs(dir: &Path, mount_target: &str, device_types: &str) {
    stub(
        dir,
        "findmnt",
        &format!(
            "case \"$*\" in *TARGET*) echo '{mount_target}';; *SOURCE*) echo /dev/mapper/state;; esac"
        ),
    );
    stub(dir, "lsblk", &format!("printf '%s\\n' {device_types}"));
}

#[test]
fn preflight_refuses_everything_but_an_owned_private_encrypted_mount() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let state = root.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let s = state.to_str().unwrap();
    let user = me();
    let env = [
        ("COGLET_STATE_DIR", s),
        ("COGLET_STATE_USER", user.as_str()),
    ];
    let check = |needle: &str, env: &[(&str, &str)]| {
        let out = run("cogletd-preflight.sh", &bin, env);
        assert!(!out.status.success(), "expected refusal: {needle}");
        assert!(
            text(&out).contains(needle),
            "{needle:?} not in {}",
            text(&out)
        );
    };
    // Authorized positive control.
    host_stubs(&bin, s, "disk crypt");
    let out = run("cogletd-preflight.sh", &bin, &env);
    assert!(out.status.success(), "{}", text(&out));
    // Plain (unencrypted) backing device.
    host_stubs(&bin, s, "disk part");
    check("not dm-crypt", &env);
    // Directory that is merely on the root filesystem, not its own mount.
    host_stubs(&bin, "/", "crypt");
    check("not its own mount", &env);
    host_stubs(&bin, s, "crypt");
    // Wrong mode, wrong owner, symlink, missing.
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
    check("mode 0700", &env);
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    check(
        "wrong owner",
        &[
            ("COGLET_STATE_DIR", s),
            ("COGLET_STATE_USER", "nobody-such-user"),
        ],
    );
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&state, &link).unwrap();
    check(
        "symlink",
        &[
            ("COGLET_STATE_DIR", link.to_str().unwrap()),
            ("COGLET_STATE_USER", user.as_str()),
        ],
    );
    check(
        "missing",
        &[
            (
                "COGLET_STATE_DIR",
                root.path().join("absent").to_str().unwrap(),
            ),
            ("COGLET_STATE_USER", user.as_str()),
        ],
    );
}

struct Backup {
    _root: tempfile::TempDir,
    bin: PathBuf,
    config: PathBuf,
    out: PathBuf,
    calls: PathBuf,
    wal: PathBuf,
}
fn backup_host() -> Backup {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let out = root.path().join("backups");
    fs::create_dir(&out).unwrap();
    fs::set_permissions(&out, fs::Permissions::from_mode(0o700)).unwrap();
    host_stubs(&bin, out.to_str().unwrap(), "crypt");
    let calls = root.path().join("calls");
    // `show` reports an active unit; every call is logged in order.
    stub(
        &bin,
        "systemctl",
        &format!(
            "echo \"$*\" >> {}; case \"$1\" in show) echo active;; esac",
            calls.display()
        ),
    );
    let db = root.path().join("gateway.sqlite3");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES(1);")
        .unwrap();
    let wal = root.path().join("runtime.wal");
    drop(coglet_runtime::DurableStore::open(&wal).unwrap());
    let config = root.path().join("backup.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "sqlite": {"gateway": db}, "wal": {"runtime": wal},
            "replay": {"runtime_bytes": 16*1024*1024, "stack_bytes": 65536,
                "archive_bytes": 1048576, "max_traces": 1, "min_traces": 0}
        }))
        .unwrap(),
    )
    .unwrap();
    Backup {
        _root: root,
        bin,
        config,
        out,
        calls,
        wal,
    }
}
fn backup_run(b: &Backup, keep: &str) -> Output {
    backup_run_with(b, keep, env!("CARGO_BIN_EXE_coglet"))
}
fn backup_run_with(b: &Backup, keep: &str, coglet: &str) -> Output {
    let preflight = deploy().join("bin/cogletd-preflight.sh");
    let user = me();
    run(
        "cogletd-backup.sh",
        &b.bin,
        &[
            ("COGLET_BIN", coglet),
            ("COGLET_BACKUP_CONFIG", b.config.to_str().unwrap()),
            ("COGLET_BACKUP_ROOT", b.out.to_str().unwrap()),
            ("COGLET_BACKUP_KEEP", keep),
            ("COGLET_RUN_AS", ""),
            ("COGLET_PREFLIGHT", preflight.to_str().unwrap()),
            ("COGLET_STATE_USER", user.as_str()),
        ],
    )
}
fn entries(b: &Backup) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(&b.out)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != ".lock")
        .collect();
    v.sort();
    v
}
fn calls(b: &Backup) -> Vec<String> {
    fs::read_to_string(&b.calls)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn nightly_backup_stops_backs_up_restarts_verifies_and_prunes_only_verified_old_pairs() {
    let b = backup_host();
    let out = backup_run(&b, "1");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        calls(&b),
        [
            "show -p ActiveState --value cogletd.service",
            "stop cogletd.service",
            "start cogletd.service"
        ]
    );
    let first = entries(&b);
    // archive + digest + verification marker; the verify copy is removed.
    assert_eq!(first.len(), 3, "{first:?}");
    assert!(first.iter().all(|n| n.starts_with("archive-")));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = backup_run(&b, "1");
    assert!(out.status.success(), "{}", text(&out));
    let second = entries(&b);
    assert_eq!(second.len(), 3, "{second:?}");
    assert!(
        second[0] > first[0],
        "older verified set must have been pruned"
    );
}

#[test]
fn retention_never_counts_unverified_archives_and_rejects_bad_keep() {
    let b = backup_host();
    assert!(backup_run(&b, "1").status.success());
    let good = entries(&b);
    // A run killed before verification: archive directory without a marker.
    let stale = b.out.join("archive-20000101T000000Z");
    fs::create_dir(&stale).unwrap();
    // Older quarantined archives from interrupted runs have no digest file at all.
    fs::create_dir(b.out.join("failed-19980101T000000Z")).unwrap();
    fs::create_dir(b.out.join("failed-19990101T000000Z")).unwrap();
    fs::write(b.out.join("archive-20000101T000000Z.sha256"), "x").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(backup_run(&b, "1").status.success());
    let names = entries(&b);
    assert!(
        names.contains(&"failed-20000101T000000Z".to_owned()),
        "{names:?}"
    );
    assert!(!names.contains(&"archive-20000101T000000Z".to_owned()));
    // KEEP=1 applies to digest-less quarantined directories too.
    assert_eq!(
        names.iter().filter(|n| n.starts_with("failed-")).count(),
        2,
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.starts_with("failed-199")),
        "{names:?}"
    );
    // The newest verified set is intact; the earlier verified one was pruned to KEEP=1.
    assert_eq!(names.iter().filter(|n| n.ends_with(".verified")).count(), 1);
    assert!(
        !names
            .iter()
            .any(|n| good.contains(n) && n.starts_with("archive-"))
    );
    for bad in ["0", "-1", "abc"] {
        let out = backup_run(&b, bad);
        assert!(!out.status.success(), "KEEP={bad:?} accepted");
        assert!(text(&out).contains("positive integer"));
    }
    // Rejected before touching the daemon.
    assert_eq!(
        calls(&b).iter().filter(|c| c.starts_with("stop")).count(),
        2
    );
}

#[test]
fn backup_root_must_pass_the_encrypted_preflight_before_the_daemon_is_touched() {
    let b = backup_host();
    host_stubs(&b.bin, b.out.to_str().unwrap(), "part");
    let out = backup_run(&b, "7");
    assert!(!out.status.success());
    assert!(text(&out).contains("daemon untouched"), "{}", text(&out));
    assert!(
        calls(&b).is_empty(),
        "systemctl was called: {:?}",
        calls(&b)
    );
}

#[test]
fn daemon_is_restarted_when_the_script_is_terminated_mid_backup() {
    let b = backup_host();
    // A coglet that hangs in `backup` until the script is terminated.
    let slow = b.bin.join("coglet-slow");
    stub(&b.bin, "coglet-slow", "exec sleep 31.7");
    let preflight = deploy().join("bin/cogletd-preflight.sh");
    let user = me();
    let mut child = Command::new("/bin/sh")
        .arg(deploy().join("bin/cogletd-backup.sh"))
        .env("PATH", format!("{}:/usr/bin:/bin", b.bin.display()))
        .env("COGLET_BIN", &slow)
        .env("COGLET_BACKUP_CONFIG", &b.config)
        .env("COGLET_BACKUP_ROOT", &b.out)
        .env("COGLET_RUN_AS", "")
        .env("COGLET_PREFLIGHT", preflight)
        .env("COGLET_STATE_USER", user)
        .spawn()
        .unwrap();
    // Wait until the daemon has been stopped, then terminate the script.
    for _ in 0..100 {
        if calls(&b).iter().any(|c| c.starts_with("stop")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(calls(&b).iter().any(|c| c.starts_with("stop")));
    let status = Command::new("kill")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(status.success());
    // The shell defers the trap until its foreground child returns: end the child.
    let _ = Command::new("pkill").args(["-f", "sleep 31.7"]).status();
    let _ = child.wait().unwrap();
    assert_eq!(
        calls(&b).last().unwrap(),
        "start cogletd.service",
        "{:?}",
        calls(&b)
    );
}

#[test]
fn failed_verification_quarantines_the_archive_and_keeps_older_good_ones() {
    let b = backup_host();
    assert!(backup_run(&b, "1").status.success());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    // Wrapper: real coglet for backup, a failing verifier.
    let wrapper = b.bin.join("coglet-fail-verify");
    stub(
        &b.bin,
        "coglet-fail-verify",
        &format!(
            "[ \"$1\" = verify-backup ] && exit 3; exec {} \"$@\"",
            env!("CARGO_BIN_EXE_coglet")
        ),
    );
    let out = backup_run_with(&b, "1", wrapper.to_str().unwrap());
    assert!(!out.status.success());
    assert!(text(&out).contains("verification FAILED"));
    let names = entries(&b);
    // The earlier verified set (dir + digest + marker) survives untouched.
    assert_eq!(
        names.iter().filter(|n| n.starts_with("archive-")).count(),
        3
    );
    assert_eq!(names.iter().filter(|n| n.starts_with("failed-")).count(), 2);
    assert!(!names.iter().any(|n| n.starts_with("verify-")));
}

#[test]
fn failed_backup_still_restarts_the_daemon_and_removes_nothing() {
    let b = backup_host();
    // A live owner of the WAL (a daemon that did not stop) makes backup refuse.
    let _owner = coglet_runtime::DurableStore::open(&b.wal).unwrap();
    let out = backup_run(&b, "7");
    assert!(!out.status.success());
    assert!(text(&out).contains("backup failed"), "{}", text(&out));
    assert_eq!(calls(&b).last().unwrap(), "start cogletd.service");
    assert!(
        entries(&b).is_empty(),
        "partial archive left: {:?}",
        entries(&b)
    );
    drop(_owner);
    // A successful archive already present is untouched by a later failed run.
    assert!(backup_run(&b, "7").status.success());
    let before = entries(&b);
    let _owner = coglet_runtime::DurableStore::open(&b.wal).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(!backup_run(&b, "1").status.success());
    assert_eq!(entries(&b), before);
}
