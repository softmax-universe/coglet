//! Shared mechanisms; API profiles retain their own policy/error ordering.

pub(crate) const SCALE: u32 = 1_000_000;

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 1024
}

pub(crate) fn valid_distribution<'a>(
    labels: impl Iterator<Item = &'a str> + Clone,
    probabilities: &[(&str, u32)],
) -> bool {
    let count = labels.clone().count();
    if probabilities.len() != count {
        return false;
    }
    let mut total = 0u64;
    for (index, (label, mass)) in probabilities.iter().enumerate() {
        if *mass > SCALE
            || !labels.clone().any(|offered| offered == *label)
            || probabilities[..index]
                .iter()
                .any(|(prior, _)| prior == label)
        {
            return false;
        }
        total += u64::from(*mass);
    }
    total == u64::from(SCALE)
}

pub(crate) fn valid_labels<'a>(
    labels: impl Iterator<Item = &'a str> + Clone,
) -> Result<(), crate::guest::decision::MenuError> {
    use crate::guest::decision::MenuError;
    if !(2..=255).contains(&labels.clone().count()) {
        return Err(MenuError::Size);
    }
    for (index, label) in labels.clone().enumerate() {
        if !valid_name(label) {
            return Err(MenuError::Label);
        }
        if labels.clone().take(index).any(|prior| prior == label) {
            return Err(MenuError::DuplicateLabel);
        }
    }
    Ok(())
}

pub(crate) fn classify_noul(raw: u32, threshold: u32) -> Option<bool> {
    (raw != SCALE / 2 && raw.max(SCALE - raw) >= threshold).then_some(raw > SCALE / 2)
}

pub(crate) fn valid_dimensions(width: u64, height: u64) -> bool {
    (1..=u64::from(u32::MAX)).contains(&width) && (1..=u64::from(u32::MAX)).contains(&height)
}

pub(crate) fn valid_edges(edges: [u64; 4], width: u32, height: u32) -> bool {
    let [left, top, right, bottom] = edges;
    left < right && top < bottom && right <= u64::from(width) && bottom <= u64::from(height)
}
/// Widen before multiplying: every product of two u64 factors fits u128.
pub(crate) fn compare_ratios(a: u64, b: u64, c: u64, d: u64) -> std::cmp::Ordering {
    (u128::from(a) * u128::from(d)).cmp(&(u128::from(c) * u128::from(b)))
}
