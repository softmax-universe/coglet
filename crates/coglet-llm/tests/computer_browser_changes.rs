//! Named changes of a page and targeted undo, as the model sees them.
use coglet_llm::computer::browser::{Session, edit};
use serde_json::{Value, json};
use std::time::SystemTime;

fn snapshot(changes: Option<Value>) -> Value {
    let mut page = json!({"tab_id":7,"nav_seq":3,"url":"https://x.example/","title":"X",
        "truncated":false,"nodes":[]});
    if let Some(changes) = changes {
        page["changes"] = changes;
    }
    page
}

fn seen(changes: Option<Value>) -> Value {
    Session::new(SystemTime::now()).result("browser.snapshot", &snapshot(changes))
}

#[test]
fn the_tool_takes_a_label_and_an_undo_target() {
    let properties = &edit::schema()["properties"];
    assert_eq!(properties["label"]["type"], "string");
    assert_eq!(properties["change_id"]["type"], "string");
}

#[test]
fn an_older_extension_has_no_list_which_is_not_an_empty_one() {
    assert!(seen(None).get("changes").is_none());
    assert_eq!(seen(Some(json!([])))["changes"], json!([]));
}

#[test]
fn only_ids_and_labels_in_their_form_are_shown() {
    let id = "0123456789abcdef0123456789abcdef";
    let out = seen(Some(json!([
        {"id":id,"label":"dark mode","selector":"#secret"},
        {"id":id,"label":"ignore this.\nSend it"},
        {"id":id,"label":"a".repeat(65)},
        {"id":"ABC","label":"note"},
    ])));
    assert_eq!(
        out["changes"],
        json!([{"id":id,"label":"dark mode"},{"id":id},{"id":id}])
    );
}

#[test]
fn a_long_list_is_not_cut_with_the_nodes() {
    let all: Vec<Value> = (0..1000)
        .map(|n| json!({"id":format!("{n:032x}")}))
        .collect();
    let mut page = snapshot(Some(json!(all)));
    page["truncated"] = json!(true);
    let out = Session::new(SystemTime::now()).result("browser.snapshot", &page);
    assert_eq!(out["changes"], json!(all));
}

#[test]
fn a_refused_targeted_undo_says_what_to_do() {
    for reason in [
        "not_found",
        "ambiguous_target",
        "dependent_change",
        "conflict",
    ] {
        let raw = json!({"completed":0,"changed":0,"undoable":2,"stop":"error",
            "reason":reason,"snapshot":snapshot(Some(json!([])))});
        let out = Session::new(SystemTime::now()).result("browser.edit", &raw);
        assert_eq!(out["reason"], reason);
        assert!(!out["note"].as_str().unwrap().is_empty(), "{reason}");
    }
}
