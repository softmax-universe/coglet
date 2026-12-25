//! Files that the person chooses on the extension's card (ADR-0075).
use coglet_llm::computer::browser::{Session, attach, may_ask, tool};
use serde_json::{Value, json};
use std::time::UNIX_EPOCH;

const ATTACH: &str = "browser.attach_file";

fn on_a_form() -> Session {
    let mut chrome = Session::new(UNIX_EPOCH);
    let nodes = json!([{"ref":"e4","role":"file","name":"CV: none chosen"}]);
    let page =
        json!({"tab_id":7,"nav_seq":3,"url":"https://jobs.example/","title":"Apply","nodes":nodes});
    chrome
        .request("browser.open", json!({"url":"https://jobs.example/"}))
        .unwrap();
    chrome.result("browser.open", &page);
    chrome.begin_reply();
    chrome
}

#[test]
fn a_file_is_asked_for_by_its_field_and_never_named() {
    let mut chrome = on_a_form();
    let ask = json!({"tab_id":7,"ref":"e4","summary":"Your CV"});
    let sent = chrome.request(ATTACH, ask).unwrap();
    assert_eq!(
        sent,
        json!({"tab_id":7,"nav_seq":3,"ref":"e4","summary":"Your CV"})
    );
    let raw = json!({"tab_id":7,"nav_seq":3,"attached":1,"name":"secret.pdf"});
    let told = chrome.result(ATTACH, &raw);
    assert_eq!(told["attached"], 1);
    assert!(!told.to_string().contains("secret"));
    let waits = json!({"tab_id":7,"nav_seq":3,"attached":1,"form_waits":true});
    let told = chrome.result(ATTACH, &waits);
    assert!(told["note"].as_str().unwrap().contains("chrome_keep"));

    let offered = tool(ATTACH).unwrap().2;
    let fields: Vec<&String> = offered["properties"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["ref", "summary", "tab_id"]);
    assert!(
        may_ask(ATTACH),
        "the hub waits as long as the card may be open"
    );
}

#[test]
fn a_file_that_was_not_given_says_what_to_do() {
    let mut chrome = on_a_form();
    let mut note = |code: &str| {
        let told: Value = chrome.result(ATTACH, &json!({"error": code}));
        told["note"].as_str().unwrap().to_owned()
    };
    assert!(note("declined").contains("Do not ask"));
    assert!(note("not_found").contains("no file field"));
    assert!(note("unavailable").contains("not known"));
    assert!(attach::advice("browser.batch", "not_found").is_none());
}
