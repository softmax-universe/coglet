use super::super::tests::{USER, composio};
use super::*;
use std::{os::unix::fs::PermissionsExt, path::Path, sync::mpsc::Receiver};

const PRODUCTS_BY_TOOL: [(&str, &str); PRODUCTS] = [
    ("googlecalendar", private::CALENDAR),
    ("googledrive", private::DRIVE),
    ("googledocs", private::DOCS),
    ("googlesheets", private::SHEETS),
    ("googleslides", private::SLIDES),
    ("googlecontacts", private::CONTACTS),
    ("googletasks", private::TASKS),
];

/// Two accounts at every product, and an answer that fits each request.
fn google(dir: &Path) -> (Accounts, Receiver<(String, Value)>) {
    let (accounts, asked) = composio(|asked, body| {
        let url = body["endpoint"].as_str().unwrap_or_default();
        let account = |id: &str, created: &str| {
            json!({"id":id,"status":"ACTIVE","user_id":USER,
                "auth_config":{"id":"ac_1"},"created_at":created})
        };
        let found = if asked.contains("/auth_configs") {
            json!({"items":SERVICES.iter().map(|s| json!({"id":"ac_1","name":s.config})).collect::<Vec<_>>()})
        } else if asked.contains("/connected_accounts") {
            json!({"items":[account("ca_home", "2026-01"), account("ca_work", "2026-02")]})
        } else if url == PROFILE {
            json!({"status":200,"data":{"email":"ana@example.com"}})
        } else if url.contains("/drive/v3/files") {
            json!({"status":200,"data":{"files":[{"id":"f1","name":"Plan","mimeType":"x"},{"id":"f2","name":"Old plan"}]}})
        } else if url.contains("docs.googleapis") {
            json!({"status":200,"data":{"body":{"content":[{"paragraph":{"elements":[
                {"textRun":{"content":"Ship it\n"}}]}}]}}})
        } else if url.contains("sheets.googleapis") {
            // B1, all of row 2 and C3 are empty.
            json!({"status":200,"data":{"sheets":[{"data":[{"rowData":[
                {"values":[{"formattedValue":"Ana"},{},{"formattedValue":"100"}]},
                {},
                {"values":[{"formattedValue":"Bo"},{"formattedValue":"200"},{}]}]}]}]}})
        } else if url.contains("slides.googleapis") {
            json!({"status":200,"data":{"slides":[{"pageElements":[{"shape":{"text":{
                "textElements":[{"textRun":{"content":"Welcome"}}]}}}]}]}})
        } else if url.contains("/calendar/v3/") {
            json!({"status":200,"data":{"items":[{"summary":"Standup","start":{"dateTime":"2026-01-02T09:00:00Z"}}]}})
        } else if url.contains("searchContacts") {
            json!({"status":200,"data":{"results":[{"person":{"names":[{"displayName":"Ana"}]}}]}})
        } else {
            json!({"status":200,"data":{"kind":"tasks#tasks","items":[{"title":"Write"}]}})
        };
        (200, found)
    });
    (accounts.kept_at(dir.join("gmail-accounts.json")), asked)
}

fn ask(accounts: &Accounts, service: &str, action: &str) -> Value {
    accounts.settings(&json!({"kind":"account","service":service,"do":action}))
}

fn args(tool: &str) -> Value {
    match tool {
        private::TASKS => json!({}),
        _ => json!({"query":"plan"}),
    }
}

#[test]
fn every_product_is_off_until_switched_on_and_asks_to_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let (accounts, asked) = google(dir.path());
    for (name, tool) in PRODUCTS_BY_TOOL {
        assert_eq!(accounts.read(tool, &args(tool))["error"], "switched_off");
        // Looking and signing in switch nothing on.
        ask(&accounts, name, "status");
        ask(&accounts, name, "connect");
        assert_eq!(accounts.read(tool, &args(tool))["error"], "switched_off");
        let service = SERVICES.iter().find(|s| s.name == name).unwrap();
        for scope in service.scopes.split(',') {
            assert!(
                scope.ends_with(".readonly") || scope.ends_with("/userinfo.email"),
                "{name}: {scope}"
            );
        }
    }
    let read = |body: &Value| body["endpoint"].as_str().is_some_and(|u| u != PROFILE);
    assert!(!asked.try_iter().any(|(_, body)| read(&body)));
    let on = ask(&accounts, "googletasks", "enable");
    assert_eq!(
        (&on["state"], &on["enabled"]),
        (&json!("connected"), &json!(true))
    );
    let tasks = accounts.read(private::TASKS, &json!({}));
    assert_eq!(tasks["tasks"][0]["untrusted_title"], "Write");
    // One switch is one product, and it lasts over a restart.
    let (accounts, _) = google(dir.path());
    assert_eq!(accounts.read(private::TASKS, &json!({}))["more"], false);
    let drive = accounts.read(private::DRIVE, &args(private::DRIVE));
    assert_eq!(drive["error"], "switched_off");
    assert_eq!(ask(&accounts, "googletasks", "disable")["enabled"], false);
    assert_eq!(
        accounts.read(private::TASKS, &json!({}))["error"],
        "switched_off"
    );
    let file = dir.path().join("googletasks-accounts.json");
    let mode = std::fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Gmail has no switch here: the app holds it.
    assert_eq!(
        ask(&accounts, "gmail", "enable")["error"],
        "unknown_request"
    );
}

#[test]
fn each_product_reads_its_own_default_account_with_get_only() {
    let dir = tempfile::tempdir().unwrap();
    let (accounts, asked) = google(dir.path());
    for (name, _) in PRODUCTS_BY_TOOL {
        ask(&accounts, name, "enable");
    }
    accounts.settings(
        &json!({"kind":"account","service":"googledocs","do":"default","account":"ca_work"}),
    );
    asked.try_iter().for_each(drop);
    for (name, tool) in PRODUCTS_BY_TOOL {
        let read = accounts.read(tool, &args(tool));
        assert!(read["error"].is_null(), "{name}: {read}");
        let expected = if tool == private::DOCS {
            "ca_work"
        } else {
            "ca_home"
        };
        let requests: Vec<Value> = asked
            .try_iter()
            .filter(|(path, _)| path.contains("proxy"))
            .map(|(_, body)| body)
            .collect();
        assert!(!requests.is_empty(), "{name}");
        for body in requests {
            assert_eq!(body["method"], "GET");
            assert_eq!(body["connected_account_id"], expected, "{name}");
        }
    }
    let text = |tool| accounts.read(tool, &args(tool))["untrusted_text"].clone();
    assert_eq!(text(private::DOCS), "Ship it");
    assert_eq!(
        text(private::SHEETS),
        "A1: Ana | C1: 100 | A3: Bo | B3: 200 |"
    );
    assert_eq!(text(private::SLIDES), "Welcome");
}

#[test]
fn damaged_state_and_odd_requests_read_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("googledrive-accounts.json");
    std::fs::write(&file, "{").unwrap();
    let (accounts, _) = google(dir.path());
    // Nothing is switched on or saved over a damaged file, but the accounts are listed.
    let listed = ask(&accounts, "googledrive", "enable");
    assert_eq!(listed["enabled"], false);
    assert_eq!(listed["accounts"].as_array().unwrap().len(), 2);
    let read = accounts.read(private::DRIVE, &args(private::DRIVE));
    assert_eq!(read["error"], "switched_off");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
    // Choosing an account is how the person recovers.
    accounts.settings(
        &json!({"kind":"account","service":"googledrive","do":"default","account":"ca_work"}),
    );
    // Repairing alone switches nothing on. The app asks for that next.
    let read = accounts.read(private::DRIVE, &args(private::DRIVE));
    assert_eq!(read["error"], "switched_off");
    ask(&accounts, "googledrive", "enable");
    assert!(accounts.read(private::DRIVE, &args(private::DRIVE))["files"].is_array());
    for bad in [
        json!({}),
        json!({"query":"a","id":"f1"}),
        json!({"query":" "}),
    ] {
        let read = accounts.read(private::DRIVE, &bad);
        assert_eq!(read["error"], "invalid_argument");
    }
}

#[test]
fn a_time_is_written_in_utc() {
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(rfc3339(1_798_761_599), "2026-12-31T23:59:59Z");
}
