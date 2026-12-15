use coglet_surface_rust::reader_perspective::{render, Error, Name, MAX_OUTPUT_BYTES};

fn name<'a>(id: &'a str, display_name: &'a str) -> Name<'a> {
    Name { id, display_name }
}

fn bytes(text: &str, reader: &str, names: &[Name<'_>], expected: &str) {
    assert_eq!(
        render(text, reader, names).unwrap().as_bytes(),
        expected.as_bytes()
    );
}

#[test]
fn golden_reader_parity() {
    let names = [name("ann", "Annie")];
    let text = "{ann} met {bob}. {bob} thanked {ann}.";
    bytes(text, "ann", &names, "You met bob. bob thanked you.");
    bytes(text, "bob", &names, "Annie met you. You thanked Annie.");
    bytes("{ann} {unknown} {ANN}", "r", &names, "Annie unknown ANN");
    bytes("{ann}", "r", &[name("ann", "Friend")], "Friend");
    bytes("{ann}", "r", &[], "ann");
    bytes(
        "{r}. {r}! {r}? {r}, {r}\n{r}.  {r}\t{r}",
        "r",
        &[],
        "You. You! You? You, you\nyou.  you\tyou",
    );
    bytes("{a}{r}", "r", &[name("a", "Done. ")], "Done. You");
    bytes("{a}{r}", "r", &[name("a", "")], "You");
    bytes("{r}", "r", &[name("r", "not self")], "You");
    // Canonically equivalent strings remain byte-distinct, including reader ID.
    let (composed, decomposed) = ("\u{e9}", "e\u{301}");
    let names = [name(composed, "C"), name(decomposed, "D")];
    let text = format!("{{{composed}}} {{{decomposed}}}");
    bytes(&text, "r", &names, "C D");
    bytes(&text, composed, &names, "You D");
    bytes(&format!("{{{decomposed}}}"), "r", &[], decomposed);
    // No extra ID grammar: spaces and controls are byte labels, not authority.
    bytes(
        "{a b} {\n}",
        "r",
        &[name("a b", "N"), name("\n", "Z")],
        "N Z",
    );
    let expected = render(&text, composed, &names).unwrap();
    for _ in 0..100 {
        bytes(&text, composed, &names, &expected);
    }
}

#[test]
fn quotes_escapes_and_opaque_names() {
    let names = [name("ann", "Annie")];
    let quoted = "\"{ann} e\u{301} \\ {bob}\"";
    bytes(quoted, "ann", &names, quoted);
    for count in 0..=6 {
        let slash = "\\".repeat(count);
        let text = format!("x {slash}\"{{ann}}");
        let suffix = if count % 2 == 0 { "{ann}" } else { "Annie" };
        bytes(&text, "r", &names, &format!("x {slash}\"{suffix}"));
        let inside = format!("\"x {slash}\"{{ann}}");
        let suffix = if count % 2 == 0 { "Annie" } else { "{ann}" };
        bytes(&inside, "r", &names, &format!("\"x {slash}\"{suffix}"));
    }
    bytes(
        r#"\{ann}\"{ann}\" {ann}"#,
        "r",
        &names,
        r#"\Annie\"Annie\" Annie"#,
    );
    bytes(
        r#"{ann} said "x \"{ann}\" y {ann}" then {ann}."#,
        "ann",
        &names,
        r#"You said "x \"{ann}\" y {ann}" then you."#,
    );
    bytes(
        r#"{ann} "open \"{ann}\" {ann}"#,
        "r",
        &names,
        r#"Annie "open \"{ann}\" {ann}"#,
    );
    for literal in ["{}", "{ann", "{a\"nn}", "}", "{", "{\"ann}"] {
        bytes(literal, "r", &names, literal);
    }
    bytes("{{ann}}", "r", &names, "{Annie}");
    bytes(
        "{ann} {r}",
        "r",
        &[name("ann", r#""{r}"\"#)],
        r#""{r}"\ you"#,
    );
    bytes("{ann}", "r", &[name("ann", "<b>&")], "<b>&");
    // A slash or quote in a replacement cannot escape or open an input quote.
    bytes(
        "{ann}\"{r}\" {r}",
        "r",
        &[name("ann", "\\")],
        "\\\"{r}\" you",
    );
}

#[test]
fn exact_and_over_limits() {
    let id = "é".repeat(64);
    let long_id = format!("{id}x");
    let display = "é".repeat(128);
    let long_name = format!("{display}x");
    bytes(&format!("{{{id}}}"), &id, &[], "You");
    bytes(&format!("{{{id}}}"), "r", &[name(&id, &display)], &display);
    // Unknown ID at exactly the byte limit is also accepted.
    bytes(&format!("{{{id}}}"), "r", &[], &id);
    let ids: Vec<_> = (0..256).map(|i| i.to_string()).collect();
    let mut names: Vec<_> = ids.iter().map(|id| name(id, "")).collect();
    bytes("{0}", "r", &names, "");
    names.push(name("extra", ""));
    assert_eq!(render("", "r", &names), Err(Error::TooManyBindings));
    let text = "é".repeat(8192);
    bytes(&text, "r", &[], &text);
    assert_eq!(render(&(text + "x"), "r", &[]), Err(Error::InputTooLarge));
    let expanded = "{a}".repeat(256);
    let names = [name("a", &display)];
    let expected = display.repeat(256);
    assert_eq!(expected.len(), MAX_OUTPUT_BYTES);
    bytes(&expanded, "r", &names, &expected);
    // Both a literal and a replacement crossing the limit refuse all output.
    assert_eq!(
        render(&(expanded.clone() + "x"), "r", &names),
        Err(Error::OutputTooLarge)
    );
    assert_eq!(
        render(&(expanded.clone() + "{a}"), "r", &names),
        Err(Error::OutputTooLarge)
    );
    bytes(
        &(expanded + "{empty}"),
        "r",
        &[name("a", &display), name("empty", "")],
        &expected,
    );
    for invalid in ["", long_id.as_str()] {
        assert_eq!(render("", invalid, &[]), Err(Error::InvalidReader));
        assert_eq!(render("", "r", &[name(invalid, "")]), Err(Error::InvalidId));
    }
    assert_eq!(
        render("", "r", &[name("a", &long_name)]),
        Err(Error::NameTooLarge)
    );
    assert_eq!(
        render(&format!("{{{long_id}}}"), "r", &[]),
        Err(Error::InvalidId)
    );
    for literal in [
        format!("\"{{{long_id}}}\""),
        format!("{{{long_id}"),
        format!("{{{long_id}{{}}"),
    ] {
        bytes(&literal, "r", &[], &literal);
    }
    // Validation applies to unused names and retains the Swift refusal order.
    assert_eq!(render("", "", &[name("", "")]), Err(Error::InvalidReader));
    assert_eq!(
        render(&"x".repeat(16385), "r", &[name("", "")]),
        Err(Error::InputTooLarge)
    );
    assert_eq!(
        render("", "r", &[name("", &long_name)]),
        Err(Error::InvalidId)
    );
}

#[test]
fn duplicate_ids_refuse() {
    for duplicate in ["A", "B", ""] {
        assert_eq!(
            render("{a}", "r", &[name("a", "A"), name("a", duplicate)]),
            Err(Error::DuplicateId)
        );
    }
    // Self and unused entries are not exempt from pair validation.
    assert_eq!(
        render("", "a", &[name("a", "A"), name("a", "A")]),
        Err(Error::DuplicateId)
    );
    let oversized = "x".repeat(257);
    assert_eq!(
        render("", "r", &[name("a", "A"), name("a", &oversized)]),
        Err(Error::NameTooLarge)
    );
}
