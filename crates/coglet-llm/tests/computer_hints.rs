//! Reminders that come with a result.
use coglet_llm::computer::browser::Session;
use serde_json::{Value, json};
use std::time::UNIX_EPOCH;

fn page(tab: u64, text: &str) -> Value {
    json!({"tab_id":tab,"nav_seq":1,"url":"https://s.example/","title":"T","nodes":[{"ref":"e1","role":"p","name":text}]})
}

#[test]
fn a_page_that_was_read_before_says_so() {
    let mut chrome = Session::new(UNIX_EPOCH);
    let first = chrome.result("browser.open", &page(1, "Page 1 of 5"));
    assert!(first.get("note").is_none());
    let guessed = chrome.result("browser.open", &page(2, "Page 1 of 5"));
    assert!(guessed["note"].as_str().unwrap().contains("own link"));
}

#[test]
fn an_edited_tab_that_will_close_says_so_until_it_is_kept() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.result("browser.open", &page(1, "Memo"));
    chrome.begin_reply();
    let edited =
        json!({"completed":1,"changed":4,"undoable":1,"stop":"done","snapshot":page(1, "Memo")});
    let out = chrome.result("browser.edit", &edited);
    assert!(out["note"].as_str().unwrap().contains("chrome_keep"));
    let keep = json!({"tab_id":1,"why":"result"});
    chrome.request("browser.keep", keep).unwrap();
    assert!(chrome.result("browser.edit", &edited)["note"].is_null());
}

#[test]
fn many_rows_are_for_a_script() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.queries = true;
    let rows = "a\t1\n".repeat(9);
    let out = chrome.result("browser.extract", &json!({"tab_id":1,"text":rows}));
    assert!(out["note"].as_str().unwrap().contains("chrome_code"));
    let out = chrome.result("browser.extract", &json!({"tab_id":1,"text":"a\t1\n"}));
    assert!(out.get("note").is_none());
}
