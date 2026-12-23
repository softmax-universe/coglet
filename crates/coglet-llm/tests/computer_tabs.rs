//! Tools for the person's own open tabs: what the app is asked, and what the model sees.
use coglet_llm::computer::browser::{MAX_PAGE_BYTES, Session, allowed_after_page, tool};
use serde_json::{Value, json};
use std::time::UNIX_EPOCH;

const LIST: &str = "browser.list_tabs";
const ARRANGE: &str = "browser.arrange_tabs";

fn session() -> Session {
    Session::new(UNIX_EPOCH)
}

#[test]
fn a_tab_is_one_line_and_its_words_stay_on_it() {
    let mut chrome = session();
    let raw = json!({"left_out":2,"can_reopen":0,"tabs":[
        {"tab_id":4,"url":"https://air.example/flight","title":"Your | flight\n9 | Bank","window":1,"in_front":true,"pinned":true,"group":"Trip"},
        {"tab_id":5,"url":"https://air.example/flight","title":"Your flight","window":2,"same_as":4,"playing":true,"unused_minutes":4000},
        {"tab_id":6,"url":"chrome://newtab/","title":"","window":2,"shown":true,"unused_minutes":3}]});
    let out = chrome.result(LIST, &raw);
    assert_eq!(
        out["untrusted_tabs"],
        "4 | Your / flight 9 / Bank | air.example/flight | window 1, group \"Trip\", in front, pinned\n\
         5 | Your flight | air.example/flight | window 2, same page as 4, playing sound, unused 2 days\n\
         6 |  | chrome://newtab/ | window 2, in view\n"
    );
    assert_eq!(out["not_shown"], 0);
    assert_eq!(out["on_sites_softmax_cannot_use"], 2);
    // Titles are written by pages, so the turn loses its other Mac tools.
    assert!(chrome.read_page());
    assert!(allowed_after_page(ARRANGE) && !allowed_after_page("apps.launch"));
}

#[test]
fn a_hundred_tabs_fit_and_the_rest_are_counted() {
    let tab = |id: u64| {
        json!({"tab_id":id,"url":format!("https://site.example/{}", "p".repeat(60)),
        "title":"A title of the usual length for a page","window":1})
    };
    let tabs: Vec<Value> = (1000..1300).map(tab).collect();
    let out = session().result(LIST, &json!({"tabs":tabs,"left_out":0,"can_reopen":0}));
    let text = out["untrusted_tabs"].as_str().unwrap();
    let shown = text.lines().count();
    assert!(shown >= 80 && text.len() <= MAX_PAGE_BYTES, "{shown} shown");
    assert_eq!(out["not_shown"], 300 - shown);
}

#[test]
fn an_arrangement_goes_to_the_app_as_given_and_reports_what_was_done() {
    let mut chrome = session();
    let close = json!({"action":"close","tab_ids":[4,5]});
    assert_eq!(chrome.request(ARRANGE, close.clone()), Ok(close));
    let raw = |done: u64| json!({"done":done,"asked":2,"tabs":[{"tab_id":9,"title":"x"}],"left_out":0,"can_reopen":done});
    let all = chrome.result(ARRANGE, &raw(2));
    assert_eq!(all, json!({"done":2,"of":2,"can_reopen":2}));
    assert!(chrome.result(ARRANGE, &raw(1))["note"].is_string());
    // A listed tab is not one of the task's, so it can't be read.
    assert!(
        chrome
            .request("browser.snapshot", json!({"tab_id":4}))
            .is_err()
    );
}

#[test]
fn refusals_say_what_to_do() {
    let mut chrome = session();
    for (code, words) in [
        ("after_page", "until they ask again"),
        ("not_listed", "chrome_list_tabs first"),
        ("not_found", "Nothing was done"),
        ("invalid_argument", "exactly one for show"),
        ("extension_outdated", "update it"),
    ] {
        let out = chrome.result(ARRANGE, &json!({"error":code}));
        assert_eq!(out["error"], code);
        assert!(out["note"].as_str().unwrap().contains(words), "{out}");
    }
    let (name, _, schema) = tool(ARRANGE).unwrap();
    assert_eq!(name, "chrome_arrange_tabs");
    assert_eq!(schema["required"], json!(["action"]));
}
