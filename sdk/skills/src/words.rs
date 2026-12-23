//! Words as search compares them. A request arrives as a person says it, so filler
//! words are left out and the forms of a word meet: "cancelled" finds "cancel".
//! The endings are English; words in other languages match as they are written.

use std::collections::{BTreeMap, BTreeSet};

use crate::docs::CatalogEntry;

/// Words that say little about what is wanted. "in", "out" and "up" are not here: they
/// tell "log in" from "log out".
const FILLER: &str = " a about above all am an and any are as at be been by can could did do does for from get give go had has have he her here him his how i if into is it its just let like make many me my need of on or our please put she should show so some than that the their them then there these they this those to us was we were what when where which who why will with would you your ";

/// What is left of a word after an apostrophe in English: "what's" is "what".
const CONTRACTED: [&str; 7] = ["s", "t", "re", "ll", "ve", "m", "d"];

fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace('’', "'");
    let mut words = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '\'') {
        let mut parts = word.split('\'').filter(|part| !part.is_empty());
        words.extend(parts.next().map(str::to_owned));
        words.extend(
            parts
                .filter(|part| !CONTRACTED.contains(part))
                .map(str::to_owned),
        );
    }
    words
}

pub(crate) fn tokens(text: &str) -> BTreeSet<String> {
    words(text).iter().map(|word| stem(word)).collect()
}

/// The words of a query, and whether each is a filler word.
pub(crate) fn query_tokens(text: &str) -> BTreeMap<String, bool> {
    let filler = |word: &str| FILLER.contains(&format!(" {word} "));
    words(text)
        .iter()
        .map(|word| (stem(word), filler(word)))
        .collect()
}

/// Joins the forms of a word. It need not be a real word, only the same for each form.
/// Short words change least, because there an ending often makes another word.
fn stem(word: &str) -> String {
    // Only ASCII words have the endings below, so slicing by byte is safe.
    if !word.is_ascii() || word.len() < 3 || word == "news" {
        return word.to_owned();
    }
    let word = match word.strip_suffix('s') {
        Some(rest) if rest.ends_with(['s', 'u', 'i']) => word,
        Some(rest) if rest.len() == 2 && rest.ends_with(['a', 'e']) => word,
        Some(rest) => rest,
        None => word,
    };
    for ending in ["ing", "ed"] {
        if let Some(rest) = word.strip_suffix(ending)
            && rest.len() >= 3
            && !word.ends_with("eed")
        {
            // "stopping" and "stopped" become "stop", but "adding" stays "add".
            let bytes = rest.as_bytes();
            let doubled = rest.len() > 3
                && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
                && !rest.ends_with(['s', 'f']);
            return last_letter(&rest[..rest.len() - usize::from(doubled)]);
        }
    }
    last_letter(word)
}

/// "summarise" and "summarising" must meet, and so must "policy" and "policies".
/// "file" keeps its "e", so that it is not a form of "fill".
fn last_letter(word: &str) -> String {
    let word = match word.strip_suffix('e') {
        Some(rest) if rest.len() >= 4 || rest.ends_with('i') => rest,
        _ => word,
    };
    if let Some(rest) = word.strip_suffix('y').filter(|w| w.len() >= 2) {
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
/// have counts for more, by a step for each halving. A filler word counts a little, so
/// that a skill whose tags are such words ("this", "here") can still be found.
pub(crate) fn relevance(query: &BTreeMap<String, bool>, entries: &[CatalogEntry]) -> Vec<u64> {
    if query.is_empty() {
        return vec![1; entries.len()];
    }
    let weighed: Vec<_> = entries.iter().map(weigh).collect();
    let mut scores = vec![0u64; entries.len()];
    for (word, filler) in query {
        let holders = weighed.iter().filter(|has| has.contains_key(word)).count();
        if holders == 0 {
            continue;
        }
        let worth = if *filler {
            10
        } else {
            100 * (1 + u64::from((entries.len() / holders).ilog2()))
        };
        for (score, has) in scores.iter_mut().zip(&weighed) {
            *score += has.get(word).unwrap_or(&0) * worth;
        }
    }
    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_of_a_word_meet() {
        for forms in [
            "summarise summarising summarised",
            "stop stopped stopping stops",
            "add adding added adds",
            "diff diffs diffing",
            "try tries",
            "ad ads",
            "cookie cookies",
            "cancel cancelled",
            "policy policies",
            "price prices",
            "fill filled filling",
            "speed speeds",
        ] {
            assert_eq!(tokens(forms).len(), 1, "{:?}", tokens(forms));
        }
    }

    #[test]
    fn other_words_stay_apart() {
        for apart in ["file fill", "note not", "new news", "care car", "site sit"] {
            assert_eq!(tokens(apart).len(), 2, "{apart}");
        }
        assert_eq!(tokens("log in"), tokens("Logging in"));
        assert_ne!(tokens("log in"), tokens("log out"));
        assert_eq!(tokens("Übersetze die Seite 翻訳").len(), 4);
    }

    #[test]
    fn apostrophes_split_words_but_not_contractions() {
        assert_eq!(tokens("what's"), tokens("what"));
        assert_eq!(tokens("l'article"), tokens("l article"));
        assert_eq!(query_tokens("It’s my cart")["cart"], false);
        assert!(query_tokens("It’s my cart")["it"]);
    }
}
