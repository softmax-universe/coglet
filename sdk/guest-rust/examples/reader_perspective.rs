//! Run: cargo run --locked -p coglet-guest-rust --example reader_perspective
use coglet_guest_rust::reader_perspective::{Error, MAX_OUTPUT_BYTES, Name, Segment, render};

fn main() -> Result<(), Error> {
    // Caller code established that both readers witnessed this record. This is
    // fixture data, not a renderer-produced claim of knowledge or authority.
    let witnessed = ["owner", "friend"];
    let record = [
        Segment::Subject("owner"),
        Segment::Text(" met "),
        Segment::Subject("friend"),
        Segment::QuotedLiteral(". \"{owner} said hello\""),
    ];
    let owner_names = [Name {
        id: "friend",
        display_name: "Jo",
    }];
    let friend_names = [Name {
        id: "owner",
        display_name: "Ari",
    }];
    for (reader, names, expected) in [
        (
            "owner",
            &owner_names[..],
            "You met Jo. \"{owner} said hello\"",
        ),
        (
            "friend",
            &friend_names[..],
            "Ari met you. \"{owner} said hello\"",
        ),
    ] {
        assert!(witnessed.contains(&reader)); // explicit caller policy
        let output = render(reader, names, &record, MAX_OUTPUT_BYTES)?;
        assert_eq!(output, expected);
        println!("{reader}: {output}");
        // Nothing automatically stores or adds output to a provider prompt.
    }
    assert_eq!(
        render("owner", &[], &record, MAX_OUTPUT_BYTES),
        Err(Error::MissingName)
    );
    Ok(())
}
