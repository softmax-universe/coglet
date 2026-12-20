use coglet_memory::{context::*, sleep::Dependency};
fn deps() -> Vec<Dependency> {
    vec![Dependency::new("source", 1, "owner", "scope").unwrap()]
}

#[test]
fn expired_ephemeral_lines_drop_cleanly_at_ttl_boundary() {
    let mut lines = EphemeralLines::new(deps()).unwrap();
    lines.push(0, "hello").unwrap();
    assert_eq!(
        lines.view(HOUR_MS - 1, Audience::Prompt).unwrap().lines(),
        &["hello"]
    );
    assert!(
        lines
            .view(HOUR_MS, Audience::Prompt)
            .unwrap()
            .lines()
            .is_empty()
    );
    assert_eq!(
        lines
            .view(3 * HOUR_MS - 1, Audience::Factory)
            .unwrap()
            .lines(),
        &["hello"]
    );
    let expired = lines.view(3 * HOUR_MS, Audience::Factory).unwrap();
    assert!(expired.lines().is_empty());
    assert_eq!(
        expired.dependencies(),
        deps(),
        "TTL is not declassification"
    );
    assert_eq!(lines.len(), 0);
    assert!(lines.view(0, Audience::Prompt).is_err());
}

#[test]
fn context_enforces_byte_char_and_line_ceilings_atomically() {
    assert!(BoundedText::new(TextKind::StaticSummary, "x".repeat(MAX_SUMMARY_CHARS)).is_ok());
    assert!(BoundedText::new(TextKind::StaticSummary, "x".repeat(MAX_SUMMARY_CHARS + 1)).is_err());
    assert!(BoundedText::new(TextKind::CompiledPolicy, "界".repeat(MAX_POLICY_CHARS)).is_ok());
    assert!(BoundedText::new(TextKind::CompiledPolicy, "x".repeat(MAX_POLICY_CHARS + 1)).is_err());
    assert!(
        BoundedText::new(
            TextKind::StaticSummary,
            "😀".repeat(MAX_SUMMARY_BYTES / 4 + 1)
        )
        .is_err()
    );
    assert!(
        BoundedText::new(
            TextKind::CompiledPolicy,
            "😀".repeat(MAX_POLICY_BYTES / 4 + 1)
        )
        .is_err()
    );
    let mut lines = EphemeralLines::new(deps()).unwrap();
    assert!(lines.push(0, &"x".repeat(MAX_EPHEMERAL_CHARS + 1)).is_err());
    assert!(lines.is_empty());
    for _ in 0..MAX_EPHEMERAL_LINES {
        lines.push(0, "x").unwrap();
    }
    assert!(lines.push(0, "overflow").is_err());
    assert_eq!(lines.len(), MAX_EPHEMERAL_LINES);
    lines.push(3 * HOUR_MS, "fresh").unwrap();
    assert_eq!(lines.len(), 1);
    let mut bytes = EphemeralLines::new(deps()).unwrap();
    assert!(bytes.push(0, &"😀".repeat(MAX_EPHEMERAL_BYTES / 4)).is_ok());
    assert!(bytes.push(0, "x").is_err());
    assert_eq!(bytes.len(), 1);
    let mut chars = EphemeralLines::new(deps()).unwrap();
    chars.push(0, &"x".repeat(MAX_EPHEMERAL_CHARS)).unwrap();
    let before = chars.clone();
    assert!(chars.push(1, "one more").is_err());
    assert_eq!(chars, before);
}

#[test]
fn widening_context_custody_is_monotonic_and_expiry_never_narrows_it() {
    let mut lines = EphemeralLines::new(deps()).unwrap();
    let other = Dependency::new("foreign", 2, "different-owner", "different-scope").unwrap();
    lines.add_dependencies(vec![other.clone()]).unwrap();
    lines.push(0, "mixed input").unwrap();
    lines.add_dependencies(vec![]).unwrap();
    let expired = lines.view(3 * HOUR_MS, Audience::Factory).unwrap();
    assert!(expired.lines().is_empty());
    assert_eq!(expired.dependencies().len(), 2);
    assert!(expired.dependencies().contains(&other));
}

#[test]
fn logical_clock_near_u64_max_does_not_wrap_or_resurrect() {
    let mut lines = EphemeralLines::new(deps()).unwrap();
    lines.push(u64::MAX - HOUR_MS, "near end").unwrap();
    assert!(
        lines
            .view(u64::MAX, Audience::Prompt)
            .unwrap()
            .lines()
            .is_empty()
    );
    assert_eq!(
        lines.view(u64::MAX, Audience::Factory).unwrap().lines(),
        &["near end"]
    );
    assert!(lines.push(u64::MAX - 1, "regressed").is_err());
}
