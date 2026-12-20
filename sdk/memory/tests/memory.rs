use coglet_memory::{Error, Record, encode, parse, query};

fn rec(id: &str, text: &str) -> Record {
    Record {
        id: id.into(),
        text: text.into(),
    }
}
fn corpus() -> Vec<Record> {
    vec![
        rec("m-b", "synthetic probe note about the garden gate"),
        rec("m-a", "synthetic probe note about the kitchen timer"),
        rec("m-c", "unrelated entry"),
    ]
}

#[test]
fn corpus_round_trips_and_query_is_deterministic() {
    let bytes = encode(&corpus()).unwrap();
    assert_eq!(parse(&bytes).unwrap(), corpus());
    let hits = query(&parse(&bytes).unwrap(), "Kitchen TIMER, please", 5);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].id.as_str(), hits[0].score), ("m-a", 2));
    // Equal scores order by ID, never by corpus order; zero scores never appear.
    let hits = query(&corpus(), "synthetic probe", 5);
    assert_eq!(
        hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["m-a", "m-b"]
    );
    assert!(query(&corpus(), "zzz", 5).is_empty());
    assert!(
        query(&corpus(), "a", 5).is_empty(),
        "one-byte tokens are ignored"
    );
}

#[test]
fn limit_is_clamped_and_long_query_is_bounded_on_a_character_boundary() {
    let many: Vec<_> = (0..20)
        .map(|n| rec(&format!("r{n:02}"), "common token"))
        .collect();
    assert_eq!(query(&many, "common", 100).len(), coglet_memory::MAX_HITS);
    let long = format!("common {}", "é".repeat(coglet_memory::MAX_QUERY_BYTES));
    assert_eq!(query(&many, &long, 3).len(), 3);
}

#[test]
fn damaged_corpus_is_rejected_whole() {
    let good = encode(&corpus()).unwrap();
    let mut no_lf = good.clone();
    no_lf.pop();
    assert_eq!(parse(&no_lf), Err(Error::NotCanonical));
    assert_eq!(
        parse(b"{\"text\":\"x y\",\"id\":\"a\"}\n"),
        Err(Error::NotCanonical),
        "key order must be canonical"
    );
    assert_eq!(
        parse(b"{\"id\":\"\",\"text\":\"x\"}\n"),
        Err(Error::Invalid("id"))
    );
    assert_eq!(
        parse(b"{\"id\":\"a\",\"text\":\"x\"}\n{\"id\":\"a\",\"text\":\"y\"}\n"),
        Err(Error::Duplicate)
    );
    assert_eq!(
        parse(b"{\"id\":\"a\",\"text\":\"x\",\"extra\":1}\n"),
        Err(Error::NotCanonical)
    );
    assert_eq!(
        parse(&vec![b'x'; coglet_memory::MAX_CORPUS_BYTES + 1]),
        Err(Error::TooLarge)
    );
    assert!(parse(b"").unwrap().is_empty());
}
