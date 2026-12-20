use Segment::{QuotedLiteral, Subject, Text};
use coglet_guest_rust::reader_perspective::{
    Error, MAX_BINDINGS, MAX_ID_BYTES, MAX_INPUT_BYTES, MAX_NAME_BYTES, MAX_OUTPUT_BYTES,
    MAX_SEGMENTS, Name, Segment, render,
};

fn run(segments: &[Segment<'_>]) -> Result<String, Error> {
    render("self", &[], segments, MAX_OUTPUT_BYTES)
}

#[test]
fn self_is_you() {
    assert_eq!(run(&[Subject("self")]).unwrap(), "You");
    assert_eq!(run(&[Text("with "), Subject("self")]).unwrap(), "with you");
    for punctuation in [". ", "! ", "? "] {
        assert_eq!(
            run(&[Text(punctuation), Subject("self")]).unwrap(),
            format!("{punctuation}You")
        );
    }
    for prefix in [".  ", ".\n", ".\u{a0}"] {
        assert_eq!(
            run(&[Text(prefix), Subject("self")]).unwrap(),
            format!("{prefix}you")
        );
    }
    assert_eq!(
        run(&[Text("."), Text(" "), Subject("self")]).unwrap(),
        ". You"
    );
    // An explicit alias cannot override self rendering.
    assert_eq!(
        render(
            "self",
            &[Name {
                id: "self",
                display_name: "Bob"
            }],
            &[Subject("self")],
            3
        )
        .unwrap(),
        "You"
    );
}

#[test]
fn known_other_name() {
    let names = [Name {
        id: "other",
        display_name: "Zoë",
    }];
    assert_eq!(
        render("self", &names, &[Subject("other")], 4).unwrap(),
        "Zoë"
    );
    // Empty and punctuation/markup names are opaque and legal, not reparsed.
    let names = [
        Name {
            id: "empty",
            display_name: "",
        },
        Name {
            id: "other",
            display_name: "{self}. ",
        },
    ];
    assert_eq!(
        render(
            "self",
            &names,
            &[
                Subject("empty"),
                Subject("self"),
                Subject("other"),
                Subject("self")
            ],
            100
        )
        .unwrap(),
        "You{self}. You"
    );
    // Names need not be globally unique: they are reader-local aliases.
    let names = [
        Name {
            id: "a",
            display_name: "Jo",
        },
        Name {
            id: "b",
            display_name: "Jo",
        },
    ];
    assert_eq!(
        render("self", &names, &[Subject("a"), Subject("b")], 4).unwrap(),
        "JoJo"
    );
}

#[test]
fn quoted_literal_unchanged() {
    let text = "\"{self} and {unknown}\" \\";
    assert_eq!(
        run(&[QuotedLiteral(text)]).unwrap().as_bytes(),
        text.as_bytes()
    );
    assert_eq!(
        run(&[Text("{self} is not parsed")]).unwrap(),
        "{self} is not parsed"
    );
    // No syntax/quote parsing: only explicitly typed Subject segments substitute.
    assert_eq!(
        run(&[QuotedLiteral("\""), Subject("self"), QuotedLiteral("\"")]).unwrap(),
        "\"you\""
    );
}

#[test]
fn missing_name_refuses() {
    let input = [Text("prefix"), Subject("unknown")];
    assert_eq!(run(&input), Err(Error::MissingName));
    assert_eq!(input, [Text("prefix"), Subject("unknown")]);
    assert_eq!(run(&[QuotedLiteral("unknown")]).unwrap(), "unknown");
}

#[test]
fn exact_output_bound() {
    let name = "é".repeat(MAX_NAME_BYTES / 2);
    let names = [Name {
        id: "x",
        display_name: &name,
    }];
    let segments = vec![Subject("x"); MAX_OUTPUT_BYTES / MAX_NAME_BYTES];
    let output = render("self", &names, &segments, MAX_OUTPUT_BYTES).unwrap();
    assert_eq!(output.len(), MAX_OUTPUT_BYTES);
    assert_eq!(
        render("self", &names, &segments, MAX_OUTPUT_BYTES - 1),
        Err(Error::OutputTooLarge)
    );
    let mut too_many = segments.clone();
    too_many.push(Subject("x"));
    assert_eq!(
        render("self", &names, &too_many, MAX_OUTPUT_BYTES),
        Err(Error::OutputTooLarge)
    );
    assert_eq!(render("self", &[], &[Text("é")], 2).unwrap(), "é");
    assert_eq!(
        render("self", &[], &[Text("é")], 1),
        Err(Error::OutputTooLarge)
    );
    assert_eq!(render("self", &[], &[], 0).unwrap(), "");
    assert_eq!(
        render("self", &[], &[Subject("self")], 0),
        Err(Error::OutputTooLarge)
    );
    assert_eq!(
        render("self", &[], &[], MAX_OUTPUT_BYTES + 1),
        Err(Error::InvalidOutputLimit)
    );
}

#[test]
fn replay_identical() {
    let names = [
        Name {
            id: "é",
            display_name: "friend",
        },
        Name {
            id: "e\u{301}",
            display_name: "other",
        },
    ];
    let input = [
        Subject("self"),
        Text(" met "),
        Subject("é"),
        Text(" and "),
        Subject("e\u{301}"),
        QuotedLiteral(". \"{self}\""),
    ];
    let before = input;
    let first = render("self", &names, &input, 100).unwrap();
    for _ in 0..100 {
        assert_eq!(
            render("self", &names, &input, 100).unwrap().as_bytes(),
            first.as_bytes()
        );
    }
    assert_eq!(input, before);
    assert_eq!(first, "You met friend and other. \"{self}\"");
    let reversed = [names[1], names[0]];
    assert_eq!(render("self", &reversed, &input, 100).unwrap(), first);
    assert_eq!(
        render("self", &names, &[Subject("É")], 100),
        Err(Error::MissingName)
    );
    assert_eq!(run(&[Subject("missing")]), run(&[Subject("missing")]));
}

#[test]
fn identity_alias_and_utf8_byte_validation() {
    let id = "é".repeat(MAX_ID_BYTES / 2);
    assert_eq!(render(&id, &[], &[Subject(&id)], 3).unwrap(), "You");
    assert_eq!(render("", &[], &[], 0), Err(Error::InvalidReader));
    let long_id = format!("{id}x");
    assert_eq!(render(&long_id, &[], &[], 0), Err(Error::InvalidReader));
    assert_eq!(run(&[Subject("")]), Err(Error::InvalidId));
    assert_eq!(run(&[Subject(&long_id)]), Err(Error::InvalidId));
    let invalid = Name {
        id: "",
        display_name: "",
    };
    assert_eq!(render("self", &[invalid], &[], 0), Err(Error::InvalidId));
    let long_name = "é".repeat(MAX_NAME_BYTES / 2 + 1);
    assert_eq!(
        render(
            "self",
            &[Name {
                id: "unused",
                display_name: &long_name
            }],
            &[],
            0
        ),
        Err(Error::NameTooLarge)
    );
    let name = Name {
        id: "unused",
        display_name: "same",
    };
    assert_eq!(
        render("self", &[name, name], &[], 0),
        Err(Error::DuplicateId)
    );
    assert_eq!(
        render(
            "self",
            &[
                Name {
                    id: "unused",
                    display_name: "a"
                },
                Name {
                    id: "unused",
                    display_name: "b"
                }
            ],
            &[],
            0
        ),
        Err(Error::DuplicateId)
    );
    // Invalid UTF-8 cannot enter this str API (and must not be decoded lossily).
    let bytes = vec![0xff];
    assert!(std::str::from_utf8(&bytes).is_err());
}

#[test]
fn count_and_input_bounds_and_validation_order() {
    let ids: Vec<String> = (0..=MAX_BINDINGS).map(|i| format!("id{i}")).collect();
    let names: Vec<Name<'_>> = ids
        .iter()
        .map(|id| Name {
            id,
            display_name: "",
        })
        .collect();
    assert_eq!(render("self", &names[..MAX_BINDINGS], &[], 0).unwrap(), "");
    assert_eq!(render("self", &names, &[], 0), Err(Error::TooManyBindings));
    let segments = vec![Text(""); MAX_SEGMENTS];
    assert_eq!(run(&segments).unwrap(), "");
    assert_eq!(
        run(&vec![Text(""); MAX_SEGMENTS + 1]),
        Err(Error::TooManySegments)
    );
    let exact = "é".repeat(MAX_INPUT_BYTES / 2);
    assert_eq!(run(&[Text(&exact)]).unwrap(), exact);
    assert_eq!(run(&[QuotedLiteral(&exact)]).unwrap(), exact);
    assert_eq!(run(&[Text(&exact), Text("x")]), Err(Error::InputTooLarge));
    // Every repeated subject ID counts toward input, not its replacement length.
    let id = "a".repeat(MAX_ID_BYTES);
    let names = [Name {
        id: &id,
        display_name: "",
    }];
    let refs = vec![Subject(&id); MAX_INPUT_BYTES / MAX_ID_BYTES];
    assert_eq!(render("self", &names, &refs, 0).unwrap(), "");
    let mut overflow = refs;
    overflow.push(Subject(&id));
    assert_eq!(
        render("self", &names, &overflow, 0),
        Err(Error::InputTooLarge)
    );
    // Validation is full-input even for zero output budgets, with fixed precedence.
    assert_eq!(
        render(
            "self",
            &[Name {
                id: "",
                display_name: ""
            }],
            &[Subject("missing")],
            0
        ),
        Err(Error::InvalidId)
    );
    assert_eq!(
        render("self", &[], &[Text("prefix"), Subject("")], 0),
        Err(Error::InvalidId)
    );
}
