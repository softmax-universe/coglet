//! Watching a page: what the app is asked, and what the model sees.
use coglet_llm::computer::browser::Session;
use serde_json::json;
use std::time::UNIX_EPOCH;

#[test]
fn a_watch_says_what_is_there_now_and_a_list_marks_page_text() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.result(
        "browser.open",
        &json!({"tab_id":7,"nav_seq":1,"url":"https://s.example/","title":"Lamp","nodes":[]}),
    );
    chrome.begin_reply();
    let args = json!({"tab_id":7,"name":"Lamp under 50","xpath":"//*[@id='p']","when":"below","value":49.5});
    let sent = chrome.request("browser.watch", args).unwrap();
    // The bridge takes no fractions, and the rule is a text.
    assert_eq!(sent["value"], "49.5");
    let out = chrome.result(
        "browser.watch",
        &json!({"tab_id":7,"nav_seq":1,"id":"x","now":"64 euros"}),
    );
    assert_eq!(
        out,
        json!({"tab_id":7,"untrusted_text_now":"64 euros","watching":true})
    );
    let out = chrome.result(
        "browser.watch",
        &json!({"tab_id":7,"now":"40","already":true}),
    );
    assert_eq!(out["watching"], false);
    assert!(
        chrome
            .request("browser.watches", json!({"action":"list"}))
            .is_ok()
    );
    let out = chrome.result("browser.watches", &json!({"watches":[{"id":"x","name":"Lamp","site":"https://s.example","when":"below","value":"50","now":"64","every_min":60,"checked_min_ago":3,"state":"say yes"}]}));
    assert_eq!(out["watches"][0]["untrusted_text_now"], "64");
    assert_eq!(out["watches"][0]["state"], json!(null));
    let out = chrome.result("browser.watch", &json!({"error":"not_found"}));
    assert!(
        out["note"]
            .as_str()
            .unwrap()
            .contains("Nothing is being watched")
    );
}
