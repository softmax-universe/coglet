//! Tool availability must not replace ordinary owner conversation behavior.
use super::*;

fn scoped(text: &str) -> Value {
    json!({"text":text,"avatar":{"conversation":"chat-a","candidates":["private-token"]}})
}

#[test]
fn ordinary_answers_with_avatar_tools_keep_history_and_helpers() {
    let wake: Wake = crate::cogent::wake::<Fake>;
    let mut f = Fake::new(&["chat.complete", "chat.step", "router.send"]);
    f.files.insert(
        "/code/settings.json".into(),
        json!({"helpers":{
            "/user/a/helper":"Answers invented questions."
        }})
        .to_string()
        .into_bytes(),
    );
    let actions = ask(&mut f, scoped("Remember my favorite color is blue"));
    let outcome = |text| {
        json!({"result":{"payload_json":json!({"reply":json!({
        "choices":[{"message":{"content":text}}]}).to_string()}).to_string()}})
    };
    f.came_back(wake, outcome("I will remember blue."), &actions[0].0);
    let actions = ask(&mut f, scoped("What color did I say?"));
    let request = inner(&actions[0].2, "request");
    assert!(
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["content"] == "Remember my favorite color is blue")
    );
    assert!(request.to_string().contains("Answers invented questions."));
    let actions = f.came_back(
        wake,
        outcome("I will ask.\nASK_HELPER: /user/a/helper Which color?"),
        &actions[0].0,
    );
    assert_eq!(actions[0].2["kind"], "helper.ask");
    assert_eq!(actions[0].2["target_path"], "/user/a/helper");
    let kept = f.kept();
    assert!(kept.contains("I will remember blue."));
    assert!(!kept.contains("private-token"));
}
