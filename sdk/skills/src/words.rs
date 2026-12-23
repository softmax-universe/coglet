//! Words as search compares them. A request arrives as a person says it, so filler
//! words are left out and the forms of a word meet: "cancelled" finds "cancel".
//! The endings are English; words in other languages match as they are written.

use std::collections::{BTreeMap, BTreeSet};

use crate::docs::CatalogEntry;

const FILLER: &str = " a about above all am an and any are as at be been by can could did do does for from get give go had has have he her here him his how i if in into is it its just let like make many me my need of on or our out please put she should show so some than that the their them then there these they this those to up us was we were what when where which who why will with would you your ";

pub(crate) fn tokens(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(stem)
        .collect()
}

/// The words of a query that can tell skills apart, or all of them if none can.
pub(crate) fn query_tokens(text: &str) -> BTreeSet<String> {
    let kept: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
        .filter(|word| !FILLER.contains(&format!(" {} ", word.to_lowercase())))
        .collect();
    let kept = tokens(&kept.join(" "));
    if kept.is_empty() { tokens(text) } else { kept }
}

fn stem(word: &str) -> String {
    // Only ASCII words have the endings below, so slicing by byte is safe.
    if !word.is_ascii() || word.len() < 4 {
        return word.to_owned();
    }
    let word = match word.strip_suffix('s') {
        Some(rest) if !rest.ends_with(['s', 'u', 'i']) => rest,
        _ => word,
    };
    for ending in ["ing", "ed"] {
        if let Some(rest) = word.strip_suffix(ending).filter(|rest| rest.len() >= 3) {
            // "stopping" and "stopped" become "stop".
            let bytes = rest.as_bytes();
            let doubled = bytes[bytes.len() - 1] == bytes[bytes.len() - 2] && !rest.ends_with('s');
            return last_letter(&rest[..rest.len() - usize::from(doubled)]);
        }
    }
    last_letter(word)
}

/// "summarise" and "summarising" must meet, and so must "policy" and "policies".
fn last_letter(word: &str) -> String {
    let word = word
        .strip_suffix('e')
        .filter(|w| w.len() >= 3)
        .unwrap_or(word);
    if let Some(rest) = word.strip_suffix('y').filter(|w| w.len() >= 3) {
        return format!("{rest}i");
    }
    word.strip_suffix("ll")
        .map_or_else(|| word.to_owned(), |rest| format!("{rest}l"))
}

/// The points that each word of an entry is worth, by the fields it stands in.
pub(crate) fn weigh(e: &CatalogEntry) -> BTreeMap<String, u64> {
    let mut points = BTreeMap::new();
    let mut add = |words: BTreeSet<String>, worth: u64| {
        for word in words {
            *points.entry(word).or_default() += worth;
        }
    };
    add(tokens(&e.title), 40);
    add(tokens(&e.canonical_path), 30);
    add(
        e.tags
            .iter()
            .chain(&e.domain_tags)
            .flat_map(|tag| tokens(tag))
            .collect(),
        25,
    );
    add(tokens(&e.description), 10);
    points
}

/// Integer relevance (no floats) of each entry to the query. A word that few entries
/// have counts for more, by a step for each halving.
pub(crate) fn relevance(query: &BTreeSet<String>, entries: &[CatalogEntry]) -> Vec<u64> {
    if query.is_empty() {
        return vec![1; entries.len()];
    }
    let weighed: Vec<_> = entries.iter().map(weigh).collect();
    let mut scores = vec![0u64; entries.len()];
    for word in query {
        let holders = weighed.iter().filter(|has| has.contains_key(word)).count();
        if holders == 0 {
            continue;
        }
        let rarity = 1 + u64::from((entries.len() / holders).ilog2());
        for (score, has) in scores.iter_mut().zip(&weighed) {
            *score += has.get(word).unwrap_or(&0) * rarity * 100;
        }
    }
    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_of_a_word_meet() {
        for (a, b) in [
            ("summarise", "summarising"),
            ("stopped", "stopping"),
            ("cookies", "cookie"),
            ("cancelled", "cancel"),
            ("policies", "policy"),
            ("prices", "price"),
            ("filled", "fill"),
        ] {
            assert_eq!(tokens(a), tokens(b), "{a} and {b}");
        }
        assert_eq!(tokens("Übersetze die Seite 翻訳").len(), 4);
    }

    #[test]
    fn filler_is_dropped_unless_nothing_else_is_left() {
        assert_eq!(query_tokens("What's in my cart?"), tokens("whats cart"));
        assert_eq!(query_tokens("what is this"), tokens("what is this"));
        assert!(query_tokens(" ?! ").is_empty());
    }
}
