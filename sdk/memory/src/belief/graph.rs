//! Shared read-time conflict graph. API-specific scope, identity, time and
//! retirement rules stay with the wire adapters; pair enumeration and conflict
//! semantics have one implementation. Neither timestamps nor append order pick
//! winners among disagreeing values.

pub(super) fn conflicts(
    same_scope: bool,
    same_key: bool,
    unequal_values: bool,
    explicit: bool,
) -> bool {
    same_scope && (explicit || (same_key && unequal_values))
}

/// Enumerate each unordered active conflict exactly once, in input order.
/// Callers retain their distinct diagnostics: timed observations count involved
/// vertices, while namespaced claims count edges (pairs).
pub(super) fn pairs<T>(
    active: &[T],
    conflicts: impl Fn(&T, &T) -> bool + Copy,
) -> impl Iterator<Item = (usize, usize)> {
    active.iter().enumerate().flat_map(move |(i, a)| {
        active
            .iter()
            .enumerate()
            .skip(i + 1)
            .filter_map(move |(j, b)| conflicts(a, b).then_some((i, j)))
    })
}
