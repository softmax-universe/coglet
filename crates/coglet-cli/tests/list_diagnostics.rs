use std::{fs, path::Path, process::Command};

fn list(directory: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_coglet"))
        .arg("list")
        .arg(directory)
        .output()
        .unwrap()
}

#[test]
fn list_missing_directory_names_the_requested_path() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("missing-runs");
    let output = list(&directory);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("read trace directory"), "{error}");
    assert!(error.contains(&directory.display().to_string()), "{error}");
    assert!(!directory.exists());
}

#[test]
fn list_regular_file_names_the_requested_directory() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("not-a-directory");
    fs::write(&directory, "private contents must not be printed").unwrap();
    let output = list(&directory);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("read trace directory"), "{error}");
    assert!(error.contains(&directory.display().to_string()), "{error}");
    assert!(!error.contains("private contents"), "{error}");
    assert_eq!(
        fs::read_to_string(&directory).unwrap(),
        "private contents must not be printed"
    );
}

#[test]
fn list_empty_directory_still_returns_an_empty_json_array() {
    let root = tempfile::tempdir().unwrap();
    let output = list(root.path());
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        serde_json::json!([])
    );
}
