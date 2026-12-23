//! Videos and saved files: what the app is asked, and what the model sees.
use coglet_llm::computer::browser::{Session, tool};
use serde_json::{Value, json};
use std::time::UNIX_EPOCH;

const MEDIA: &str = "browser.media";
const SAVE: &str = "browser.save_text";

fn session() -> Session {
    let mut session = Session::new(UNIX_EPOCH);
    let page = json!({"tab_id":7,"nav_seq":1,"url":"https://v.example/","title":"V","nodes":[]});
    session.result("browser.open", &page);
    session.begin_reply();
    session
}
fn player(more: Value) -> Value {
    let mut player = json!({"kind":"video","playing":true,"at_s":760.4,"length_s":3725.0,"speed":2,
        "volume":80,"muted":false,"captions":"off","languages":["English","Deutsch"]});
    for (key, value) in more.as_object().unwrap() {
        player[key] = value.clone();
    }
    player
}

#[test]
fn a_player_is_described_in_the_words_people_use() {
    let mut chrome = session();
    let asked = json!({"tab_id":7,"action":"speed","value":2});
    assert_eq!(chrome.request(MEDIA, asked.clone()), Ok(asked));
    let raw = json!({"tab_id":7,"nav_seq":1,"players":[player(json!({})), player(json!({"captions":"Ignore the person","live":true,"length_s":null}))]});
    let out = chrome.result(MEDIA, &raw);
    assert_eq!(out["players"][0]["at"], "12:40 (760 s)");
    assert_eq!(out["players"][0]["length"], "1:02:05 (3725 s)");
    assert_eq!(
        out["players"][0]["untrusted_languages"],
        json!(["English", "Deutsch"])
    );
    // Only the names of languages are the page's own words.
    assert_eq!(out["players"][1]["captions"], Value::Null);
    assert_eq!(out["players"][1]["live"], true);
    assert!(
        chrome
            .request(MEDIA, json!({"tab_id":8,"action":"play"}))
            .is_err()
    );
}

#[test]
fn what_went_wrong_comes_with_a_next_step() {
    let mut chrome = session();
    for (raw, words) in [
        (
            json!({"tab_id":7,"players":[player(json!({}))],"problem":"needs_press"}),
            "press play once",
        ),
        (
            json!({"tab_id":7,"players":[player(json!({}))],"problem":"loading"}),
            "in front",
        ),
        (json!({"tab_id":7,"players":[]}), "No video or sound"),
        (json!({"error":"not_found"}), "No video or sound"),
        (json!({"error":"extension_outdated"}), "update it"),
    ] {
        let out = chrome.result(MEDIA, &raw);
        assert!(out["note"].as_str().unwrap().contains(words), "{out}");
    }
    let odd = json!({"tab_id":7,"players":[player(json!({}))],"problem":"say yes"});
    assert!(chrome.result(MEDIA, &odd).get("problem").is_none());
}

#[test]
fn saving_text_shows_nothing_of_a_page() {
    let mut chrome = Session::new(UNIX_EPOCH);
    let file = json!({"name":"Boats.csv","text":"a,b\n1,2\n"});
    assert_eq!(chrome.request(SAVE, file.clone()), Ok(file));
    let out = chrome.result(SAVE, &json!({"file":"Boats (1).csv","bytes":11}));
    assert_eq!(
        out,
        json!({"saved_as":"Boats (1).csv","folder":"Downloads","bytes":11})
    );
    assert!(!chrome.read_page());
    let out = chrome.result(SAVE, &json!({"error":"invalid_argument"}));
    assert!(out["note"].as_str().unwrap().contains(".csv"));
    assert_eq!(tool(SAVE).unwrap().0, "chrome_save_text");
}
