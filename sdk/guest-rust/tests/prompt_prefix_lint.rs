use coglet_guest_rust::prompt_prefix_lint::{
    PromptPrefixState, PromptPrefixWarning, observe_prompt_prefix as observe,
};

fn digest(hex_digest: &str) -> [u8; 32] {
    hex::decode(hex_digest).unwrap().try_into().unwrap()
}

#[test]
fn rejection_and_missing_preserve_every_kind_of_baseline() {
    let absent = PromptPrefixState::default();
    let empty = observe(absent, Some(b""), true).0;
    let present = observe(absent, Some(b"abc"), true).0;
    assert_ne!(absent, empty);
    assert_ne!(empty, present);
    for state in [absent, empty, present] {
        for (system, accepted) in [
            (None, false),
            (None, true),
            (Some(b"".as_slice()), false),
            (Some(b"rejected change".as_slice()), false),
        ] {
            assert_eq!(observe(state, system, accepted), (state, None));
        }
    }
}

#[test]
fn accepted_first_and_identical_prefixes_are_silent() {
    for system in [b"".as_slice(), b"abc", b"\0\xff\xfe"] {
        let (state, warning) = observe(PromptPrefixState::default(), Some(system), true);
        assert_ne!(state, PromptPrefixState::default());
        assert_eq!(warning, None);
        assert_eq!(observe(state, Some(system), true), (state, None));
    }
}

#[test]
fn known_sha256_vectors_and_accepted_empty_transition() {
    // Published SHA-256 vectors; not computed by the implementation's dependency.
    let empty = digest("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    let abc = digest("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    let (a, _) = observe(PromptPrefixState::default(), Some(b""), true);
    let (b, warning) = observe(a, Some(b"abc"), true);
    assert_eq!(
        warning,
        Some(PromptPrefixWarning {
            previous_sha256: empty,
            current_sha256: abc
        })
    );
    let (c, warning) = observe(b, Some(b""), true);
    assert_eq!(c, a);
    assert_eq!(
        warning,
        Some(PromptPrefixWarning {
            previous_sha256: abc,
            current_sha256: empty
        })
    );
}

#[test]
fn changes_advance_only_the_returned_baseline() {
    let (a, _) = observe(PromptPrefixState::default(), Some(b"a"), true);
    let (b, ab) = observe(a, Some(b"b"), true);
    let (c, bc) = observe(b, Some(b"c"), true);
    assert_eq!(ab.unwrap().current_sha256, bc.unwrap().previous_sha256);
    assert_eq!(observe(c, Some(b"c"), true), (c, None));
    // Ignoring a returned state has no effect on the original.
    assert_eq!(observe(a, Some(b"b"), true), (b, ab));
    let (unchanged, _) = observe(b, Some(b"rejected"), false);
    assert_eq!(observe(unchanged, Some(b"c"), true), (c, bc));
}

#[test]
fn unicode_is_exact_bytes_not_normalized_or_trimmed() {
    let systems: [&[u8]; 7] = [
        "café".as_bytes(),
        "cafe\u{301}".as_bytes(),
        "café ".as_bytes(),
        " café".as_bytes(),
        "CAFÉ".as_bytes(),
        "café\n".as_bytes(),
        "🦀".as_bytes(),
    ];
    for (i, left) in systems.iter().enumerate() {
        let (state, _) = observe(PromptPrefixState::default(), Some(left), true);
        for (j, right) in systems.iter().enumerate() {
            let (_, warning) = observe(state, Some(right), true);
            assert_eq!(warning.is_some(), i != j);
        }
    }
}

#[test]
fn binary_bytes_and_boundaries_are_not_parsed() {
    let systems: [&[u8]; 6] = [b"x", b"x\0", b"\0x", b"\xff", b"\xfe", b"{\"x\":1}"];
    for pair in systems.windows(2) {
        let (state, _) = observe(PromptPrefixState::default(), Some(pair[0]), true);
        assert!(observe(state, Some(pair[1]), true).1.is_some());
    }
}

#[test]
fn independent_streams_and_copies_have_no_shared_mutation() {
    let initial = PromptPrefixState::default();
    let (first, _) = observe(initial, Some(b"first"), true);
    let copy = first;
    // Exercise Clone independently of the implicit Copy path above.
    #[allow(clippy::clone_on_copy)]
    let cloned = first.clone();
    let (second, warning) = observe(copy, Some(b"second"), true);
    assert_ne!(second, first);
    assert_eq!(cloned, first);
    assert_eq!(observe(first, Some(b"first"), true), (first, None));
    assert_eq!(observe(cloned, Some(b"second"), true), (second, warning));
    assert_eq!(observe(initial, Some(b"second"), true), (second, None));
}

#[test]
fn input_storage_is_not_retained_and_warning_has_only_digest_arrays() {
    let mut input = b"private original".to_vec();
    let (state, _) = observe(PromptPrefixState::default(), Some(&input), true);
    input.fill(b'x');
    drop(input);
    assert_eq!(
        observe(state, Some(b"private original"), true),
        (state, None)
    );
    let warning = observe(state, Some(b"changed"), true).1.unwrap();
    let PromptPrefixWarning {
        previous_sha256,
        current_sha256,
    } = warning;
    assert_ne!(previous_sha256, current_sha256);
    assert_eq!(std::mem::size_of::<PromptPrefixWarning>(), 64);
    assert!(std::mem::size_of::<PromptPrefixState>() <= 40);
    assert!(!format!("{state:?}").contains("private original"));
}
