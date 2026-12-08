use super::*;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;

#[test]
fn work_recovery_private_file_budget_is_separate_bounded_and_closed() {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Original {
        install: String,
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original.json");
    let uid = unsafe { libc::geteuid() };
    let limit = coglet_runtime::MAX_WORK_RECOVERY_BYTES;
    // Exact encoded ceiling, including JSON syntax, models embedded install code.
    let raw = format!("{{\"install\":\"{}\"}}", "x".repeat(limit - 14));
    assert_eq!(raw.len(), limit);
    fs::write(&path, &raw).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(read_private_json::<Original>(&path, uid).is_err());
    let original: Original = read_work_recovery_json(&path, uid).unwrap();
    assert_eq!(original.install.len(), limit - 14);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b" ")
        .unwrap();
    assert!(read_work_recovery_json::<Original>(&path, uid).is_err());
    fs::write(&path, b"{\"install\":\"a\",\"install\":\"b\"}").unwrap();
    assert!(read_work_recovery_json::<Original>(&path, uid).is_err());
    fs::write(&path, b"{\"install\":\"a\",\"foreign\":true}").unwrap();
    assert!(read_work_recovery_json::<Original>(&path, uid).is_err());
    fs::write(&path, b"{\"install\":\"a\"}").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_work_recovery_json::<Original>(&path, uid).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = root.path().join("alias.json");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    assert!(read_work_recovery_json::<Original>(&alias, uid).is_err());
    fs::remove_file(&alias).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    assert!(read_work_recovery_json::<Original>(&path, uid).is_err());
}
