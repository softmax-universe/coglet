//! What a face can show beside words: the shared mood names, and the steps of a
//! turn that has no words yet.
use serde::{Deserialize, Serialize};

/// v10: the kind of step a turn is in. Never its text, query, address or arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressStep {
    Thinking,
    Searching,
    Reading,
    Working,
}

/// Every `FaceMood.name` with a meaning, each with the expression that a device
/// older than v10 has for it. An emotion holds for `duration_ms`; a gesture is
/// a movement played once. The names after the first six are those of the app's
/// bear behaviours.
pub const MOODS: &[(&str, &str)] = &[
    // The six every device has.
    ("neutral", "neutral"),
    ("listening", "listening"),
    ("thinking", "thinking"),
    ("speaking", "speaking"),
    ("happy", "happy"),
    ("concerned", "concerned"),
    // Emotions.
    ("laughing", "happy"),
    ("love", "happy"),
    ("starstruck", "happy"),
    ("shy", "neutral"),
    ("proud", "happy"),
    ("excited", "happy"),
    ("surprised", "neutral"),
    ("curious", "thinking"),
    ("confused", "concerned"),
    ("sad", "concerned"),
    ("crying", "concerned"),
    ("sympathetic", "concerned"),
    ("worried", "concerned"),
    ("sleepy", "neutral"),
    ("grumpy", "concerned"),
    ("angry", "concerned"),
    ("scared", "concerned"),
    ("dizzy", "concerned"),
    ("oops", "concerned"),
    ("relieved", "happy"),
    ("bored", "neutral"),
    ("hopeful", "happy"),
    // Gestures.
    ("hello", "happy"),
    ("goodbye", "happy"),
    ("yes", "happy"),
    ("no", "concerned"),
    ("clap", "happy"),
    ("hug", "happy"),
    ("peek", "neutral"),
    ("shrug", "neutral"),
    ("bow", "neutral"),
    ("dance", "happy"),
    ("kiss", "happy"),
    ("highfive", "happy"),
    ("facepalm", "concerned"),
    ("tada", "happy"),
    ("wink", "happy"),
    ("thumbsup", "happy"),
    ("quiet", "neutral"),
    ("salute", "neutral"),
    ("perk", "listening"),
    ("bop", "happy"),
    ("cheer", "happy"),
    ("question", "thinking"),
];

/// The name to send a device older than v10. A name outside [`MOODS`] is left as
/// it is, as before there was a list.
pub fn older_mood(name: &str) -> &str {
    MOODS
        .iter()
        .find(|(known, _)| *known == name)
        .map_or(name, |(_, older)| older)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_falls_back_to_one_of_the_six() {
        let six: Vec<_> = MOODS[..6].iter().map(|(name, _)| *name).collect();
        let mut seen = std::collections::BTreeSet::new();
        for (name, older) in MOODS {
            assert!(seen.insert(name), "{name} twice");
            assert!(six.contains(older), "{name}");
        }
        assert_eq!(older_mood("wink"), "happy");
        assert_eq!(older_mood("alert"), "alert");
    }

    #[test]
    fn the_list_has_every_emotion_and_gesture_of_the_app_bears() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/softmax-mac/BearKit/Assets/behaviors.json"
        );
        let library: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut checked = 0;
        for behaviour in library["behaviors"].as_array().unwrap() {
            if ["emotion", "gesture"].contains(&behaviour["group"].as_str().unwrap()) {
                let name = behaviour["name"].as_str().unwrap();
                assert!(MOODS.iter().any(|(known, _)| *known == name), "{name}");
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;
    use crate::conversation::{Message, read, write};

    #[tokio::test]
    async fn progress_is_a_closed_bounded_frame() {
        let m = Message::TurnProgress {
            turn_id: "t".repeat(128),
            step: ProgressStep::Reading,
        };
        let mut bytes = Vec::new();
        write(&mut bytes, &m).await.unwrap();
        assert!(bytes.len() < 200);
        assert_eq!(read(&mut bytes.as_slice()).await.unwrap(), m);
        for bad in [
            r#"{"type":"turn_progress","turn_id":"t","step":"reading","text":"private"}"#,
            r#"{"type":"turn_progress","turn_id":"t","step":"guessed"}"#,
        ] {
            assert!(serde_json::from_str::<Message>(bad).is_err());
        }
        assert!(
            !Message::TurnProgress {
                turn_id: "x".repeat(129),
                step: ProgressStep::Thinking,
            }
            .valid()
        );
    }
}
