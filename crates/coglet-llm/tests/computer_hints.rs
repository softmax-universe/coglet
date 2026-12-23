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
    let open = |chrome: &mut Session, tab, url| {
        chrome.request("browser.open", json!({"url":url})).unwrap();
        chrome.result("browser.open", &page(tab, "Page 1 of 5"))
    };
    let first = open(&mut chrome, 1, "https://s.example/parts");
    assert!(first.get("note").is_none());
    let guessed = open(&mut chrome, 2, "https://s.example/parts?page=2");
    // The same address again is a second look.
    let again = open(&mut chrome, 3, "https://s.example/parts");
    assert!(again.get("note").is_none());
    let third = open(&mut chrome, 4, "https://s.example/parts");
    assert!(third["note"].as_str().unwrap().contains("three times"));
    assert!(guessed["note"].as_str().unwrap().contains("own link"));
}

#[test]
fn many_pages_are_judged_one_by_one() {
    let mut chrome = Session::new(UNIX_EPOCH);
    for n in 1..=6 {
        let url = format!("https://s.example/mail/{n}");
        chrome.request("browser.open", json!({"url":url})).unwrap();
        let out = chrome.result("browser.open", &page(n, &format!("Message {n}")));
        let note = out["note"].as_str().unwrap_or("");
        assert_eq!(note.contains("each one"), n >= 5, "{n}: {note}");
    }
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
    chrome.request("browser.keep", keep.clone()).unwrap();
    chrome.result("browser.keep", &json!({"error":"cancelled"}));
    let out = chrome.result("browser.edit", &edited);
    assert!(out["note"].as_str().unwrap().contains("chrome_keep"));
    chrome.request("browser.keep", keep).unwrap();
    chrome.result("browser.keep", &json!({}));
    assert!(chrome.result("browser.edit", &edited)["note"].is_null());
}

#[test]
fn moved_parts_are_compared_with_the_request() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.result("browser.open", &page(1, "Recipe"));
    chrome.begin_reply();
    let mut edit = |kind: &str| {
        let edits = json!({"tab_id":1,"edits":[{"kind":kind,"ref":"e1"}]});
        let _ = chrome.request("browser.edit", edits);
        let raw = json!({"completed":1,"changed":1,"undoable":1,"stop":"done","snapshot":page(1, "Recipe")});
        let note = chrome.result("browser.edit", &raw)["note"].to_string();
        chrome.begin_reply();
        assert!(note.contains("chrome_keep"));
        note.contains("under it")
    };
    assert!(edit("move"));
    assert!(!edit("text"));
}

#[test]
fn many_rows_are_for_a_script() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.queries = true;
    let rows = "a\t1\n".repeat(9);
    let out = chrome.result("browser.extract", &json!({"tab_id":1,"text":rows}));
    assert!(out["note"].as_str().unwrap().contains("chrome_code"));
    let out = chrome.result("browser.extract", &json!({"tab_id":1,"text":"a\t1\n"}));
    assert!(out["note"].as_str().unwrap().contains("chrome_load_more"));
    // By the third page it has looked further than the first.
    for n in 1..=3 {
        let mut seen = page(n, "Page");
        seen["url"] = json!(format!("https://s.example/{n}"));
        chrome.result("browser.open", &seen);
    }
    let out = chrome.result("browser.extract", &json!({"tab_id":1,"text":"a\t1\n"}));
    assert!(out.get("note").is_none());
}

#[test]
fn a_list_that_grows_says_whether_it_is_complete() {
    let mut chrome = Session::new(UNIX_EPOCH);
    let mut note = |raw: Value| chrome.result("browser.load_more", &raw)["note"].to_string();
    assert!(note(json!({"tab_id":1,"grew":4,"more":false})).contains("then nothing new"));
    assert!(note(json!({"tab_id":1,"grew":9,"more":true})).contains("still growing"));
    assert!(
        note(json!({"tab_id":1,"grew":0,"more":false,"background":true})).contains("background")
    );
    assert!(note(json!({"tab_id":1,"grew":0,"swaps":true})).contains("only the rows in view"));
    let cut = json!({"url":"https://s.example/parts?\u{2026}"});
    assert!(
        chrome
            .request("browser.open", cut)
            .unwrap_err()
            .contains("Press the link")
    );
    let asked = json!({"url":"https://s.example/find?q=wait\u{2026}"});
    assert!(chrome.request("browser.open", asked).is_ok());
}

#[test]
fn a_page_with_a_next_link_says_which_one_it_is() {
    let mut chrome = Session::new(UNIX_EPOCH);
    let mut raw = page(1, "Page 1 of 5");
    let mut part = |role: &str, name: &str, interactive: bool| {
        raw["nodes"] = json!([{"ref":"e9","role":role,"name":name,"interactive":interactive,"disabled":false}]);
        chrome.result("browser.open", &raw)["note"].to_string()
    };
    assert!(part("link", "Next page", true).contains("is e9."));
    assert!(!part("link", "Next", false).contains("e9"));
    // The button of a form with several steps.
    assert!(!part("button", "Next", true).contains("e9"));
    assert!(!part("link", "Next to the station", true).contains("e9"));
}

#[test]
fn a_click_that_changed_nothing_says_so() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.result("browser.open", &page(1, "June 2027"));
    chrome.begin_reply();
    let mut act = |kind: &str, text: &str| {
        let steps = json!({"tab_id":1,"steps":[{"kind":kind,"ref":"e1"}]});
        chrome.request("browser.batch", steps).unwrap();
        let mut raw = json!({"completed":1,"stop":"done","snapshot":page(1, text)});
        // Drawn again, so its parts have new refs.
        raw["snapshot"]["nodes"][0]["ref"] = json!("e9");
        let note = chrome.result("browser.batch", &raw)["note"].clone();
        chrome.begin_reply();
        note.as_str()
            .is_some_and(|note| note.contains("same as before"))
    };
    assert!(act("click", "June 2027"));
    assert!(!act("scroll", "June 2027"));
    assert!(!act("click", "July 2027"));
    // Only the wait ran.
    let steps =
        json!({"tab_id":1,"steps":[{"kind":"wait_for","text":"July"},{"kind":"click","ref":"e1"}]});
    chrome.request("browser.batch", steps).unwrap();
    let raw = json!({"completed":1,"stop":"navigated","snapshot":page(1, "July 2027")});
    assert!(chrome.result("browser.batch", &raw)["note"].is_null());
    chrome.begin_reply();
    // A new count in the title is a change that the model can see.
    let steps = json!({"tab_id":1,"steps":[{"kind":"click","ref":"e1"}]});
    for (title, noted) in [("(1) T", false), ("(1) T", true)] {
        chrome.request("browser.batch", steps.clone()).unwrap();
        // The page drew itself again before the last step.
        let mut raw = json!({"completed":1,"stop":"navigated","snapshot":page(1, "July 2027")});
        raw["snapshot"]["title"] = json!(title);
        let note = chrome.result("browser.batch", &raw)["note"].to_string();
        chrome.begin_reply();
        assert_eq!(note.contains("same as before"), noted, "{note}");
    }
}

#[test]
fn a_look_at_a_part_or_a_cut_page_is_not_compared() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.result("browser.open", &page(1, "Cart empty"));
    chrome.begin_reply();
    let click = |chrome: &mut Session, truncated: bool| {
        let steps = json!({"tab_id":1,"steps":[{"kind":"click","ref":"e1"}]});
        chrome.request("browser.batch", steps).unwrap();
        let mut raw = json!({"completed":1,"stop":"done","snapshot":page(1, "Cart empty")});
        raw["snapshot"]["truncated"] = json!(truncated);
        let note = chrome.result("browser.batch", &raw)["note"].clone();
        chrome.begin_reply();
        !note.is_null()
    };
    // A search in between doesn't count as the page.
    let search = json!({"tab_id":1,"query":"total"});
    chrome.request("browser.snapshot", search).unwrap();
    chrome.result("browser.snapshot", &page(1, "Total 0"));
    chrome.begin_reply();
    assert!(click(&mut chrome, false));
    // What changed may be further down than what is shown.
    assert!(!click(&mut chrome, true));
    assert!(!click(&mut chrome, false));
    assert!(click(&mut chrome, false));
}

#[test]
fn a_question_about_a_beginning_asks_for_older_entries() {
    for (asked, noted) in [
        ("In which version did it add dark mode?", true),
        ("When was the pool first open?", true),
        ("Is it open on Sunday?", false),
        ("When did my parcel arrive?", false),
        ("Which version should I download for my address?", false),
        ("When does the concert start?", false),
    ] {
        let mut chrome = Session::new(UNIX_EPOCH);
        chrome.about(asked);
        chrome.queries = true;
        let mut table = page(1, "Notes");
        let row = json!({"ref":"e1","role":"row","name":"4.1 | Dark mode follows the system"});
        table["nodes"] = json!([row, row, row, row]);
        let out = chrome.result("browser.open", &table);
        assert_eq!(out["note"].to_string().contains("older entries"), noted);
        chrome.begin_reply();
        let steps = json!({"tab_id":1,"steps":[{"kind":"click","ref":"e1"}]});
        chrome.request("browser.batch", steps).unwrap();
        let raw = json!({"completed":1,"stop":"done","snapshot":page(1, "Version 4")});
        let out = chrome.result("browser.batch", &raw);
        assert_eq!(out["note"].to_string().contains("older entries"), noted);
    }
}

#[test]
fn a_table_in_a_pdf_is_for_a_script() {
    let mut chrome = Session::new(UNIX_EPOCH);
    chrome.queries = true;
    let mut pdf = page(1, "page 1: 2 March\tTrain\t41.50");
    let row = pdf["nodes"][0].clone();
    assert!(chrome.result("browser.snapshot", &pdf)["note"].is_null());
    pdf["nodes"] = json!([row, row, row, row]);
    let out = chrome.result("browser.snapshot", &pdf);
    assert!(out["note"].as_str().unwrap().contains("chrome_code"));
    // The rows of a table on a page.
    let row = json!({"ref":"e1","role":"row","name":"2 March | Train | 41.50"});
    pdf["nodes"] = json!([row, row, row, row]);
    let out = chrome.result("browser.open", &pdf);
    assert!(out["note"].as_str().unwrap().contains("chrome_code"));
    // Tabs from the source code of a page are no table.
    let link = json!({"ref":"e1","role":"link","name":"One\n\t\tmore"});
    pdf["nodes"] = json!([link, link, link, link, link]);
    assert!(chrome.result("browser.snapshot", &pdf)["note"].is_null());
}
