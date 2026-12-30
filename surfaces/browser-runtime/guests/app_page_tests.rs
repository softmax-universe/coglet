//! An app embeds Babybear's face and describes its own actions, one JSON object each. Both
//! real guests carry its page to the model and the action lines back. The page and the
//! model's replies are invented.
use super::*;
use crate::cogent::{APP_ACTS, NOT_DONE};

const COGENT: &str = "/user/example/cogent";
/// How this made-up app says what can be done, and what it shows now.
const PAGE: &str = concat!(
    "To act here, write > and a JSON object. Kinds: ",
    r#"{"do":"open","place":PLACE} {"do":"run","name":NAME}"#,
    "\nPlaces: /home /garden\nThings to run: theme.dark",
);

/// One question from the app's face to the Cogent. Returns the model's messages, and what the
/// face tells the app after the model says `reply`.
fn turn(cogent: &mut Fake, face: &mut Fake, said: &str, reply: &str) -> (Value, Value) {
    let submit = json!({"text": said, "page": PAGE, "cogent": COGENT, "time": "noon"});
    let payload = json!({"target": "babybear", "text": submit.to_string()});
    let asked = face.face_wakes("page.submit", payload);
    let args = serde_json::to_value(&asked[0].args).unwrap();
    let body = serde_json::from_str(args["payload_json"].as_str().unwrap()).unwrap();
    cogent.hears(FACE, args["kind"].as_str().unwrap(), body);
    let (id, request) = cogent.model();
    cogent.model_says(&id, reply);
    // One question ends in one answer, and asks the model nothing more.
    let mut sent = cogent.sent();
    assert_eq!(sent.len(), 1);
    let answer = sent.remove(0);
    let payload = json!({"sender_path": COGENT, "payload_json": answer.3.to_string()});
    let shown = face.face_wakes("router.message", payload);
    assert_eq!(shown[0].capability, "page.render");
    let args = serde_json::to_value(&shown[0].args).unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    (
        request["messages"].clone(),
        serde_json::from_str(args["text"].as_str().unwrap()).unwrap(),
    )
}

fn cogent(mut cogent: Fake) -> Fake {
    let persona = include_str!("cogent.md");
    cogent
        .files
        .insert("/code/instructions.md".into(), persona.into());
    cogent
}

#[test]
fn an_app_page_opens_a_place_changes_the_theme_and_answers_a_question() {
    let (mut cogent, mut face) = (cogent(Fake::new(None)), Fake::new(None));
    for (said, action) in [
        ("Open the garden", r#"{"do":"open","place":"/garden"}"#),
        ("Switch to dark", r#"{"do":"run","name":"theme.dark"}"#),
    ] {
        let reply = format!("Okay.\n> {action}");
        let (messages, shown) = turn(&mut cogent, &mut face, said, &reply);
        assert_eq!(shown, json!({"say": "Okay.", "do": [action]}));
        // The system prompt lets the page say how to act, after the persona said that it
        // cannot act from here. The page itself stays content in the person's message.
        let system = messages[0]["content"].as_str().unwrap();
        let cannot = system.find("you cannot see the screen or act").unwrap();
        assert!(system.find(APP_ACTS).unwrap() > cannot);
        assert!(!system.contains("Things to run"));
        let last = messages.as_array().unwrap().last().unwrap();
        let user = last["content"].as_str().unwrap();
        assert!(user.contains(PAGE) && user.ends_with(said));
    }
    let (_, shown) = turn(&mut cogent, &mut face, "What is open?", "The garden.");
    assert_eq!(shown, json!({"say": "The garden.", "do": []}));
}

/// People say Forge where a page says lane.
#[test]
fn another_word_for_a_lane_still_opens_it() {
    let (mut cogent, mut face) = (cogent(Fake::new(None)), Fake::new(None));
    let action = r#"{"do":"open","place":"/garden"}"#;
    let reply = format!("I'll open it.\n> {action}");
    let said = "Open the Garden Forge";
    let (messages, shown) = turn(&mut cogent, &mut face, said, &reply);
    let system = messages[0]["content"].as_str().unwrap();
    assert!(system.contains("a Forge and a lane are the same thing"));
    // A promise that comes with its action stays as it is.
    assert_eq!(shown, json!({"say": "I'll open it.", "do": [action]}));
}

#[test]
fn a_promise_without_an_action_is_said_to_have_failed_and_is_not_kept() {
    let (mut cogent, mut face) = (cogent(Fake::new(None)), Fake::new(None));
    for reply in [
        "I'll open the garden lane and its chat now.",
        "I can open the garden Forge from here.",
        "I need to observe first, then I can open garden cleanly.",
        "Okay. I can do that now.",
        "Sure, I’ll switch to dark.",
        "I'll now open the garden.",
        "Let me go ahead and switch to dark.",
        "> \nLet me open it.",
    ] {
        let (messages, shown) = turn(&mut cogent, &mut face, "Open the Garden Forge", reply);
        assert_eq!(shown, json!({"say": NOT_DONE, "do": []}), "{reply}");
        // No earlier promise is there for the model to make again.
        for message in messages.as_array().unwrap() {
            if message["role"] == "assistant" {
                assert_eq!(message["content"], NOT_DONE);
            }
        }
    }
    for reply in [
        "Okay.",
        "I'm here.",
        "I can open lanes and switch the theme.",
        "The garden is open. I can switch the theme too.",
        "No control has that name. If you want, I can open the garden lane.",
        "I can open the garden or the home. Which one",
        "I will not open that.",
        "Let me know what to open.",
        "Let me check: the garden is open.",
        "I'll be here if you want to switch back.",
        "I'll open the garden if you say yes.",
        "I'll open the garden when you are ready.",
        "I'll open the garden unless you prefer home.",
        "I'll open the garden provided you agree.",
        "I'll open the garden after you confirm.",
        "I'll open the garden and explain what is there.",
        "I'll open the garden so you can see the report.",
        "I'll open the garden; it has three beds.",
        "I'll openly explain the choices.",
        "Let me switch topics: the garden is open.",
        "I can open it, or shall I wait?",
    ] {
        let (_, shown) = turn(&mut cogent, &mut face, "Well?", reply);
        assert_eq!(shown, json!({"say": reply, "do": []}));
        let (messages, _) = turn(&mut cogent, &mut face, "Thanks", "You're welcome.");
        let remembered = messages
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "assistant")
            .unwrap();
        assert_eq!(remembered["content"], reply);
    }
}

#[test]
fn without_a_page_a_promise_stays_as_it_is() {
    let mut cogent = cogent(Fake::new(None));
    cogent.owner_asks(1, "Open the garden");
    let (id, _) = cogent.model();
    cogent.model_says(&id, "I'll open it.");
    assert_eq!(cogent.sent()[0].3["say"], "I'll open it.");
}

#[test]
fn without_a_page_the_prompt_says_nothing_about_acting_on_one() {
    let mut cogent = cogent(Fake::new(None));
    cogent.owner_asks(1, "Hello");
    assert!(!cogent.model().1.contains(APP_ACTS));
}

/// A face that takes no news gets what a helper answered late with its next answer, also one
/// that acts on a page. Such a turn can ask no helper itself.
#[test]
fn a_late_store_answer_joins_a_page_answer_and_leaves_its_actions() {
    const STORE: &str = "/user/example/store";
    let settings = json!({"stores": [{"name": "notes", "path": STORE,
        "use": "Search notes", "details": false}]});
    let (mut cogent, mut face) = (cogent(Fake::new(Some(settings))), Fake::new(None));
    cogent.owner_asks(1, "Search the attached notes Store for SCHEMA.md.");
    let asked = cogent.sent().remove(0);
    cogent.came_back(json!({"id": asked.0, "status": "ok"}));
    cogent.timer(WAIT);
    cogent.sent();
    // The face that asked stops taking news before the helper answers.
    let ask = json!({"number": 2, "ask": {"text": "Hi"}});
    cogent.hears(FACE, "cogent.ask", ask);
    cogent.model();
    let late = json!({"id": asked.3["id"], "text": "Store unavailable"});
    cogent.hears(STORE, ANSWER, late);
    assert!(cogent.actions.is_empty());
    let action = r#"{"do":"run","name":"theme.dark"}"#;
    let reply = format!("Okay.\n> {action}");
    let (messages, shown) = turn(&mut cogent, &mut face, "Switch to dark", &reply);
    let say = shown["say"].as_str().unwrap();
    assert!(say.ends_with("From my helper store: Store unavailable"));
    assert_eq!(shown["do"], json!([action]));
    assert!(
        !messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("ASK_HELPER")
    );
}
