use coglet_surface_rust::prompt_prefix_lint::{
    PromptPrefixState, PromptPrefixWarning, observe_prompt_prefix as observe,
};

fn digest(hex: &str) -> [u8; 32] {
    assert_eq!(hex.len(), 64);
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

// Cross-language fixed vectors: published SHA-256 values (also used by the
// guest-Rust, Go, Python and Swift tests) and digests of kit-bearing system
// strings computed independently with Python hashlib.
const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const KIT_WALK_LOOK: &str = r#"{"kit":["walk","look"],"reply_schema":{"type":"object"}}"#;
const KIT_WALK_LOOK_SHA: &str = "19fdffd6e8ebe03ae65119b363d735a93a59b5cb42c53bd9d8924c0834f6c93f";
const KIT_LOOK_WALK: &str = r#"{"kit":["look","walk"],"reply_schema":{"type":"object"}}"#;
const KIT_LOOK_WALK_SHA: &str = "72f7eb3443db69e079d5a1fa32f92c12fbdeb4d32b2d88a44c0b8a39ff72f031";
const KIT_SECRET: &str =
    r#"{"kit":["walk","look","SECRET_TOOL"],"reply_schema":{"type":"object"}}"#;
const KIT_SECRET_SHA: &str = "8b16007fc7a01a30961d732cf37cddd45fcc0040babef112b266650ee2a34d08";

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
    let (a, _) = observe(PromptPrefixState::default(), Some(b""), true);
    assert_eq!(a.baseline_sha256(), Some(digest(EMPTY)));
    let (b, warning) = observe(a, Some(b"abc"), true);
    assert_eq!(
        warning,
        Some(PromptPrefixWarning {
            previous_sha256: digest(EMPTY),
            current_sha256: digest(ABC),
        })
    );
    let (c, warning) = observe(b, Some(b""), true);
    assert_eq!(c, a);
    assert_eq!(
        warning,
        Some(PromptPrefixWarning {
            previous_sha256: digest(ABC),
            current_sha256: digest(EMPTY),
        })
    );
}

#[test]
fn kit_change_between_consecutive_thinks_is_flagged_with_fixed_digests() {
    let (state, warning) = observe(
        PromptPrefixState::default(),
        Some(KIT_WALK_LOOK.as_bytes()),
        true,
    );
    assert_eq!(warning, None);
    assert_eq!(state.baseline_sha256(), Some(digest(KIT_WALK_LOOK_SHA)));
    assert_eq!(
        observe(state, Some(KIT_WALK_LOOK.as_bytes()), true),
        (state, None)
    );

    // Reordered kit and an added tool are byte changes; nothing is parsed or
    // canonicalized, so equal kit sets in a different order still warn.
    let (reordered, warning) = observe(state, Some(KIT_LOOK_WALK.as_bytes()), true);
    assert_eq!(
        warning,
        Some(PromptPrefixWarning {
            previous_sha256: digest(KIT_WALK_LOOK_SHA),
            current_sha256: digest(KIT_LOOK_WALK_SHA),
        })
    );
    let (grown, warning) = observe(state, Some(KIT_SECRET.as_bytes()), true);
    let warning = warning.unwrap();
    assert_eq!(warning.previous_sha256, digest(KIT_WALK_LOOK_SHA));
    assert_eq!(warning.current_sha256, digest(KIT_SECRET_SHA));
    assert_eq!(grown.baseline_sha256(), Some(digest(KIT_SECRET_SHA)));
    assert!(!format!("{warning:?}{grown:?}").contains("SECRET_TOOL"));

    // Returning to a formerly seen prefix is a new consecutive change.
    let (_, back) = observe(reordered, Some(KIT_WALK_LOOK.as_bytes()), true);
    assert_eq!(
        back,
        Some(PromptPrefixWarning {
            previous_sha256: digest(KIT_LOOK_WALK_SHA),
            current_sha256: digest(KIT_WALK_LOOK_SHA),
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
fn independent_streams_copies_and_inputs_are_not_mutated_or_retained() {
    let initial = PromptPrefixState::default();
    let (first, _) = observe(initial, Some(b"first"), true);
    let copy = first;
    let (second, warning) = observe(copy, Some(b"second"), true);
    assert_ne!(second, first);
    assert_eq!(observe(first, Some(b"first"), true), (first, None));
    assert_eq!(observe(initial, Some(b"second"), true), (second, None));
    assert!(warning.is_some());

    let mut input = b"private original".to_vec();
    let before = input.clone();
    let (state, _) = observe(PromptPrefixState::default(), Some(&input), true);
    assert_eq!(
        input, before,
        "observation never mutates the caller's bytes"
    );
    input.fill(b'x');
    drop(input);
    assert_eq!(
        observe(state, Some(b"private original"), true),
        (state, None)
    );
    assert_eq!(std::mem::size_of::<PromptPrefixWarning>(), 64);
    assert!(std::mem::size_of::<PromptPrefixState>() <= 40);
    assert!(!format!("{state:?}").contains("private original"));
}
