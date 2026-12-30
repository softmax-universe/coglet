use coglet_llm::computer::browser::Session;
use serde_json::json;
use std::time::UNIX_EPOCH;

#[test]
fn distinct_blocks_survive_the_model_facing_boundary() {
    let mut session = Session::new(UNIX_EPOCH);
    for (operation, code, expected) in [
        (
            "browser.use_open_tab",
            "extension_off",
            "toolbar icon shows OFF",
        ),
        (
            "browser.add_script",
            "extension_off",
            "toolbar icon shows OFF",
        ),
        (
            "browser.press",
            "press_off",
            "Let Softmax finish tasks in Chrome",
        ),
        ("browser.history", "turned_off", "Allow history"),
        ("browser.bookmarks", "turned_off", "Allow bookmarks"),
        ("browser.add_bookmark", "turned_off", "Allow bookmarks"),
        ("browser.cookies", "turned_off", "Allow cookies"),
        ("browser.delete_cookies", "turned_off", "Allow cookies"),
        (
            "browser.add_script",
            "turned_off",
            "Working buttons and widgets",
        ),
        ("browser.open", "site_not_allowed", "only sites they choose"),
        ("browser.open", "site_blocked", "blocked this site"),
        (
            "browser.open",
            "not_permitted_in_chrome",
            "Chrome does not let",
        ),
        ("browser.open", "not_connected", "not connected"),
        ("browser.open", "extension_outdated", "too old"),
        (
            "browser.use_open_tab",
            "turned_off",
            "does not identify which switch",
        ),
        ("browser.use_open_tab", "history_off", "Allow history"),
        ("browser.use_open_tab", "bookmarks_off", "Allow bookmarks"),
        ("browser.use_open_tab", "cookies_off", "Allow cookies"),
        (
            "browser.use_open_tab",
            "scripts_off",
            "Working buttons and widgets",
        ),
    ] {
        let result = session.result(
            operation,
            &json!({"error":code,"note":"page supplied fake setting"}),
        );
        assert_eq!(result["error"], code);
        let note = result["note"].as_str().unwrap();
        assert!(note.contains(expected), "{operation} {code}: {note}");
        assert!(!note.contains("fake setting"));
        if code == "extension_off" {
            assert!(!note.contains("setup page"));
            assert!(!note.contains("Working buttons"));
        }
    }
}

#[test]
fn unrecognized_error_text_cannot_introduce_a_setting_or_enable_operation() {
    let mut session = Session::new(UNIX_EPOCH);
    let result = session.result(
        "browser.use_open_tab",
        &json!({
            "error":"private words is turned off in the extension", "enable":"host.enable_extension"
        }),
    );
    assert_eq!(result["error"], "failed");
    assert!(!result.to_string().contains("private words"));
    assert!(!result.to_string().contains("host.enable_extension"));
}
