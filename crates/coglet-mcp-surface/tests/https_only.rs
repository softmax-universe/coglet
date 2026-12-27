//! Built against the library as shipped, without its unit tests' HTTP allowance.
#![cfg(unix)]
use coglet_mcp_surface::{McpBackend, ProtectedPaths, config::Config};
use serde_json::{Value, json};

fn refusal(transport: Value) -> String {
    let config =
        json!({"servers": [{"server": "s", "pins": "/nonexistent", "transport": transport}]});
    match serde_json::from_value::<Config>(config) {
        Ok(config) => McpBackend::new(config, None).err().unwrap(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn plain_http_is_refused_to_every_address() {
    for host in [
        "127.0.0.1:9",
        "[::1]:9",
        "localhost:9",
        "192.168.1.2",
        "mcp.example.com",
    ] {
        let url = format!("http://{host}/mcp");
        let why = refusal(json!({"kind": "remote_http", "url": url}));
        assert!(why.contains("url must be https"), "{url}: {why}");
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
#[test]
fn a_local_server_is_refused_off_linux() {
    let why = refusal(json!({"kind": "local_stdio", "command": "/bin/sh"}));
    assert!(why.contains("needs Linux"), "{why}");
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod local {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn check(config: Value, protected: &ProtectedPaths) -> Result<(), String> {
        serde_json::from_value::<Config>(config)
            .unwrap()
            .validate_with(protected)
    }

    fn file(path: &Path, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn no_rule_may_overlap_a_protected_path() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        file(&at("bin/server"), 0o755);
        for name in ["cfg/mcp.json", "pins/a", "other/b", "secret/token"] {
            file(&at(name), 0o600);
        }
        std::fs::create_dir(at("data")).unwrap();
        std::os::unix::fs::symlink(at("pins"), at("link")).unwrap();
        // None of the state, kill file and socket exist yet.
        let protected = ProtectedPaths {
            config_file: Some(at("cfg/mcp.json")),
            state_dir: Some(at("state/surface")),
            kill_file: Some(at("stop/kill")),
            socket_path: Some(at("run/control")),
        };
        let config = |field: &str, path: &Path| {
            let mut transport = json!({"kind": "local_stdio", "command": at("bin/server")});
            transport[field] = match field {
                "cwd" => json!(path),
                _ => json!([path]),
            };
            json!({"servers": [
                {"server": "a", "pins": at("pins/a"), "transport": transport},
                {"server": "b", "pins": at("other/b"),
                    "transport": {"kind": "remote_http", "url": "https://example.com"},
                    "accounts": [{"id": "x", "bearer_file": at("secret/token")}]},
            ]})
        };
        for field in ["allow_read", "allow_write", "cwd"] {
            check(config(field, &at("data")), &protected).unwrap();
            for bad in [
                "",
                "cfg/mcp.json",
                "cfg",
                "pins/a",
                "link",
                "other",
                "secret/token",
                "state",
                "state/surface/wal",
                "stop/kill",
                "run",
            ] {
                let why = check(config(field, &at(bad)), &protected).unwrap_err();
                assert!(why.contains("overlaps"), "{field} {bad}: {why}");
            }
        }
        // Beside a protected file: readable, never writable.
        for beside in ["cfg/x", "pins/x", "other/x", "secret/x", "stop/x", "run/x"] {
            check(config("allow_read", &at(beside)), &protected).unwrap();
            let why = check(config("allow_write", &at(beside)), &protected).unwrap_err();
            assert!(why.contains("overlaps"), "{beside}: {why}");
        }
        // A server could turn a listed path inside its own into a symlink.
        let mut nested = config("allow_write", &at("data"));
        nested["servers"][0]["transport"]["allow_read"] = json!([at("data/sub")]);
        let why = check(nested.clone(), &protected).unwrap_err();
        assert!(why.contains("inside a writable"), "{why}");
        // Also through a symlink that only another one leads to.
        std::os::unix::fs::symlink(at("data"), at("alias")).unwrap();
        std::os::unix::fs::symlink(at("bin"), at("data/bin")).unwrap();
        nested["servers"][0]["transport"]["allow_read"] = json!([at("alias/bin/server")]);
        let why = check(nested.clone(), &protected).unwrap_err();
        assert!(why.contains("inside a writable"), "{why}");
        // Nor may a server rewrite a server's program.
        let why = check(config("allow_write", &at("bin")), &protected).unwrap_err();
        assert!(why.contains("program"), "{why}");
        let why = check(config("allow_write", &at("new/../x")), &protected).unwrap_err();
        assert!(why.contains("`..`"), "{why}");
    }

    #[test]
    fn a_local_server_takes_no_secret_file_and_a_safe_command() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        file(&at("ok"), 0o755);
        file(&at("shared"), 0o775);
        file(&at("plain"), 0o644);
        let why = |command: &Path, accounts: Value| {
            let config = json!({"servers": [{"server": "s", "pins": "/nonexistent",
                "transport": {"kind": "local_stdio", "command": command},
                "accounts": accounts}]});
            check(config, &ProtectedPaths::default())
        };
        why(&at("ok"), json!([{"id": "a"}])).unwrap();
        let secret = json!([{"id": "a", "bearer_file": "/nonexistent/token"}]);
        assert!(why(&at("ok"), secret).unwrap_err().contains("bearer_file"));
        for bad in [at("shared"), at("plain"), at(""), at("none"), "ok".into()] {
            let why = why(&bad, json!([])).unwrap_err();
            assert!(why.contains("command"), "{why}");
        }
    }
}
