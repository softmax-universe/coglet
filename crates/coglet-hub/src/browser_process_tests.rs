use super::*;
use serde_json::json;
use std::os::{
    fd::AsRawFd,
    unix::{
        fs::{PermissionsExt, symlink},
        net::{UnixDatagram, UnixListener},
    },
};

fn config() -> Value {
    let hub = iroh::SecretKey::from_bytes(&[1; 32]).public().to_string();
    let device = iroh::SecretKey::from_bytes(&[2; 32]).public().to_string();
    let origin = format!("coglet:{}", "11".repeat(32));
    let executor = format!("coglet:{}", "22".repeat(32));
    let witness = |target: &str| {
        json!({"target":target,"actor":format!("hub:{hub}"),
        "ticket":null,"generation":3,"expires":u64::MAX,"delegation_generation":4})
    };
    let target = json!({"grant_generation":2,"delegation_generation":4});
    let adapter = |target: &str, n| {
        json!({"socket":format!("/private/adapter-{n}.sock"),
        "binding":format!("/private/binding-{n}.json"),"uid":unsafe {libc::geteuid()},"coglet":target,"grants":null})
    };
    json!({"hub_root":"/private/hub","authority_path":"/private/hub/kernel.db",
        "validator_path":"/private/validator","device":{"hub":hub,"device":device,
        "wal_root":"/private/wal","quarantine":"/private/quarantine","catalog":[],"grants":[],
        "kill_switch":null,"targets":{(origin.clone()):target.clone(),(executor.clone()):target},
        "adapters":[adapter(&origin,0),adapter(&executor,1)]},
        "origin":witness(&origin),"executor":witness(&executor),"household":"ab".repeat(16),
        "lifetime_ms":30000,"binding":{"role":"browser-work/v1","browser_executor":executor,
        "wasm_sha256":"00".repeat(32),"browser_adapter":format!("surface:{}","33".repeat(32)),
        "intent_catalog_sha256":coglet_types_current::browser_work::INTENT_PIN,
        "browser_catalog_sha256":coglet_types_current::browser_work::BROWSER_PIN,"generation":1}})
}
fn parse(v: &Value) -> Result<Config> {
    Config::parse(&serde_json::to_vec(v).unwrap())
}
#[test]
fn closed_config_valid_pair_and_exact_bounds() {
    let valid = config();
    assert!(parse(&valid).is_ok());
    for lifetime in [0, 30001, u64::MAX] {
        let mut v = valid.clone();
        v["lifetime_ms"] = json!(lifetime);
        assert!(parse(&v).is_err());
    }
    for field in ["token", "identity_path", "fixture", "profile"] {
        let mut v = valid.clone();
        v[field] = json!("refused");
        assert!(parse(&v).is_err());
    }
    let mut v = valid.clone();
    v["device"]["profile"] = json!({});
    assert!(parse(&v).is_err());
    let mut v = valid.clone();
    v["origin"]["target"] = v["executor"]["target"].clone();
    assert!(parse(&v).is_err());
    let mut v = valid.clone();
    v["executor"]["delegation_generation"] = json!(5);
    assert!(parse(&v).is_err());
    let mut v = valid.clone();
    v["device"]["adapters"] = json!([]);
    assert!(parse(&v).is_err());
    let mut v = valid.clone();
    v["hub_root"] = json!("relative");
    assert!(parse(&v).is_err());
    let mut v = valid.clone();
    v["origin"] = json!([]);
    assert!(parse(&v).is_err());
    let bytes = serde_json::to_string(&valid).unwrap();
    let duplicate = bytes.replacen('{', "{\"lifetime_ms\":1,", 1);
    assert!(Config::parse(duplicate.as_bytes()).is_err());
}
#[test]
fn bootstrap_is_closed_bounded_and_redacted() {
    let valid =
        br#"{"provider":"openai","token":"ephemeral","model":"realtime","session":"original"}"#;
    assert!(Bootstrap::parse(valid).is_ok());
    for bad in [
        br#"[]"#.as_slice(),
        br#"{"provider":"other","token":"x","model":"m","session":"s"}"#,
        br#"{"provider":"gemini","token":"x","model":"m","session":"s","endpoint":"localhost"}"#,
        br#"{"provider":"openai","token":"secret","token":"other","model":"m","session":"s"}"#,
    ] {
        assert_eq!(Bootstrap::parse(bad).err().unwrap(), denied());
    }
    assert!(Bootstrap::parse(&vec![b' '; BOOTSTRAP_LIMIT + 1]).is_err());
    let (reader, _writer) = UnixStream::pair().unwrap();
    assert!(
        read_bootstrap(
            reader.as_raw_fd(),
            Instant::now() + Duration::from_millis(15)
        )
        .is_err()
    );
}
#[test]
fn inherited_channels_refuse_aliases_files_listeners_named_and_datagrams() {
    let (a, _a_peer) = UnixStream::pair().unwrap();
    let (b, _b_peer) = UnixStream::pair().unwrap();
    assert!(checked_channels(a.as_raw_fd(), b.as_raw_fd()).is_ok());
    assert!(checked_channels(a.as_raw_fd(), a.as_raw_fd()).is_err());
    assert!(checked_channels(a.as_raw_fd(), a.try_clone().unwrap().as_raw_fd()).is_err());
    assert!(checked_socket(-1).is_err());
    let file = tempfile::tempfile().unwrap();
    assert!(checked_socket(file.as_raw_fd()).is_err());
    let (datagram, _peer) = UnixDatagram::pair().unwrap();
    assert!(checked_socket(datagram.as_raw_fd()).is_err());
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("named.sock")).unwrap();
    assert!(checked_socket(listener.as_raw_fd()).is_err());
    let client = UnixStream::connect(dir.path().join("named.sock")).unwrap();
    let (server, _) = listener.accept().unwrap();
    assert!(checked_socket(client.as_raw_fd()).is_err());
    assert!(checked_socket(server.as_raw_fd()).is_err());
}
#[test]
fn administrator_is_a_third_original_channel_never_a_control_or_surface_alias() {
    let (control, _c) = UnixStream::pair().unwrap();
    let (surface, _s) = UnixStream::pair().unwrap();
    let (admin, _a) = UnixStream::pair().unwrap();
    assert!(
        checked_administrator_channels(control.as_raw_fd(), surface.as_raw_fd(), admin.as_raw_fd())
            .is_ok()
    );
    for alias in [control.try_clone().unwrap(), surface.try_clone().unwrap()] {
        assert!(
            checked_administrator_channels(
                control.as_raw_fd(),
                surface.as_raw_fd(),
                alias.as_raw_fd()
            )
            .is_err()
        );
    }
    assert!(checked_administrator_channels(control.as_raw_fd(), surface.as_raw_fd(), -1).is_err());
    let (datagram, _peer) = UnixDatagram::pair().unwrap();
    assert!(
        checked_administrator_channels(
            control.as_raw_fd(),
            surface.as_raw_fd(),
            datagram.as_raw_fd()
        )
        .is_err()
    );
}

#[test]
fn protected_config_refuses_public_and_symlink_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"{}").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(protected_file(&path).is_ok());
    let link = dir.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(protected_file(&link).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(protected_file(&path).is_err());
}
