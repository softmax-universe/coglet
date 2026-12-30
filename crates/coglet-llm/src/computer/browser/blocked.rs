//! App-owned refusal reasons. Never copy extension/page error text into a prompt.
use serde_json::Value;

pub(super) fn code(value: &Value) -> Option<&'static str> {
    [
        "extension_off",
        "press_off",
        "bookmarks_off",
        "history_off",
        "cookies_off",
        "scripts_off",
    ]
    .into_iter()
    .find(|known| value == known)
}

pub(super) fn advice(capability: &str, code: &str) -> Option<&'static str> {
    Some(match (code, capability) {
        ("extension_off", _) => {
            "The whole Softmax extension is switched off in Chrome, and its toolbar icon shows OFF. Tell the person to click that icon once, then ask again. You can't turn it on. No site permission or open-tab access setting does, so name none."
        }
        ("press_off", _) => {
            "Not pressed: the person switched off \"Let Softmax finish tasks in Chrome\" in Softmax Settings, under Connected Apps. Say that the button is theirs to press, or that they can switch that on and ask again."
        }
        ("history_off", _) | ("turned_off", "browser.history") => {
            "History is not allowed yet. Tell the person to press \"Allow history\" on the Softmax extension's setup page in Chrome, then ask again."
        }
        ("bookmarks_off", _) | ("turned_off", "browser.bookmarks" | "browser.add_bookmark") => {
            "Bookmarks are not allowed yet. Tell the person to press \"Allow bookmarks\" on the Softmax extension's setup page in Chrome, then ask again."
        }
        ("cookies_off", _) | ("turned_off", "browser.cookies" | "browser.delete_cookies") => {
            "Cookies are not allowed yet. Tell the person to press \"Allow cookies\" on the Softmax extension's setup page in Chrome, then ask again."
        }
        ("scripts_off", _) => {
            "Adding scripts is turned off in Chrome. The extension's setup page has a Working buttons and widgets section with Open Allow User Scripts in Chrome. The app cannot turn it on. The person must do that and ask again."
        }
        _ => return None,
    })
}
