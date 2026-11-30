use coglet_memory::index::*;

fn record(id: &str, text: &str, origin: Origin) -> IndexedRecord {
    IndexedRecord {
        id: id.into(),
        text: text.into(),
        revision: 1,
        provenance: Provenance {
            origin,
            source_id: "synthetic-source".into(),
            source_generation: 1,
            owner_principal: "synthetic-owner".into(),
            scope: "test".into(),
        },
    }
}
fn build(records: Vec<IndexedRecord>) -> Index {
    Index::build(INDEX_VERSION, records).unwrap()
}
#[test]
fn ascii_and_unique_terms_and_opaque_order() {
    let index = build(vec![
        record("z", "A red-blue éCAT", Origin::Imported),
        record("10", "blue red a cat", Origin::Local),
        record("2", "red", Origin::Local),
    ]);
    let hits = index.query("RED red, blue", 8).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["10", "z"]
    );
    assert_eq!(index.query("a cat", 8).unwrap().len(), 2);
    assert!(index.query("red missing", 8).unwrap().is_empty());
    assert!(index.query("é --", 8).is_err());
    assert_eq!(index.query("red", 1).unwrap()[0].id, "10");
    assert!(index.query("red", 0).unwrap().is_empty());
}
#[test]
fn canonical_versioned_snapshot_rebuilds_identically() {
    let a = record("a", "one two", Origin::Imported);
    let b = record("b", "two three", Origin::Local);
    let x = build(vec![b.clone(), a.clone()]);
    let y = build(vec![a, b]);
    assert_eq!(x.encode().unwrap(), y.encode().unwrap());
    assert_eq!(Index::decode(&x.encode().unwrap()).unwrap(), x);
    assert_eq!(
        Index::build(INDEX_VERSION + 1, vec![]),
        Err(IndexError::UnsupportedVersion)
    );
    assert!(Index::decode(b"{\"version\":999,\"records\":[]}").is_err());
    assert!(Index::decode(b"{\"version\":1,\"records\":[],\"extra\":0}").is_err());
    assert!(Index::decode(b"not json").is_err());
    assert!(Index::decode(&vec![b' '; MAX_INDEX_BYTES + 1]).is_err());
}
#[test]
fn local_update_is_atomic_and_provenance_is_immutable() {
    let imported = record("import", "red", Origin::Imported);
    let local = record("local", "blue", Origin::Local);
    let mut index = build(vec![imported.clone(), local.clone()]);
    let original = index.clone();
    let mut overwrite = imported;
    overwrite.provenance.origin = Origin::Local;
    assert!(index.write_local(overwrite, Some(1)).is_err());
    assert_eq!(index, original);
    let mut changed = local.clone();
    changed.revision = 2;
    changed.provenance.scope = "other".into();
    assert!(index.write_local(changed, Some(1)).is_err());
    assert_eq!(index, original);
    let mut changed = local;
    changed.revision = 2;
    changed.text = "red green".into();
    assert!(index.write_local(changed.clone(), Some(0)).is_err());
    assert_eq!(index, original);
    index.write_local(changed, Some(1)).unwrap();
    assert!(index.query("blue", 8).unwrap().is_empty());
    assert_eq!(index.query("green", 8).unwrap()[0].revision, 2);
    let before = index.clone();
    let oversized = record("new", &"x".repeat(MAX_TEXT_BYTES + 1), Origin::Local);
    assert!(index.write_local(oversized, None).is_err());
    assert_eq!(index, before);
    index
        .write_local(record("new", "new term", Origin::Local), None)
        .unwrap();
    assert!(
        index
            .write_local(record("other", "term", Origin::Imported), None)
            .is_err()
    );
}
#[test]
fn record_query_and_term_bounds_refuse_without_truncation() {
    let index = build(vec![record("a", "term", Origin::Local)]);
    assert!(index.query(&"x".repeat(MAX_QUERY_BYTES + 1), 1).is_err());
    assert!(index.query("term", MAX_RESULTS + 1).is_err());
    assert!(index.query(&"x".repeat(MAX_TERM_BYTES + 1), 1).is_err());
    let query = (0..MAX_QUERY_TERMS + 1)
        .map(|n| format!("q{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(index.query(&query, 1).is_err());
    assert!(Index::build(INDEX_VERSION, vec![record("", "text", Origin::Local)]).is_err());
    assert!(Index::build(INDEX_VERSION, vec![record("a", "", Origin::Local)]).is_err());
    let duplicate = record("a", "text", Origin::Local);
    assert!(Index::build(INDEX_VERSION, vec![duplicate.clone(), duplicate]).is_err());
    assert!(
        Index::build(
            INDEX_VERSION,
            vec![record("a", &"x".repeat(MAX_TERM_BYTES + 1), Origin::Local)]
        )
        .is_err()
    );
    assert!(
        Index::build(
            INDEX_VERSION,
            (0..MAX_RECORDS + 1)
                .map(|n| record(&n.to_string(), "x", Origin::Local))
                .collect()
        )
        .is_err()
    );
    let text = (0..MAX_RECORD_TERMS + 1)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(Index::build(INDEX_VERSION, vec![record("a", &text, Origin::Local)]).is_err());
}
#[test]
fn exact_ceilings_are_accepted() {
    let text = (0..MAX_RECORD_TERMS)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let records = (0..MAX_POSTINGS / MAX_RECORD_TERMS)
        .map(|n| record(&format!("{n:04}"), &text, Origin::Local))
        .collect();
    let index = build(records);
    let query = (0..MAX_QUERY_TERMS)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(index.query(&query, MAX_RESULTS).unwrap().len(), MAX_RESULTS);
    let text = "x ".repeat(MAX_TEXT_BYTES / 2);
    build(
        (0..MAX_TOTAL_TEXT_BYTES / MAX_TEXT_BYTES)
            .map(|n| record(&n.to_string(), &text, Origin::Local))
            .collect(),
    );
    build(
        (0..MAX_RECORDS)
            .map(|n| record(&n.to_string(), "x", Origin::Local))
            .collect(),
    );
    let text = "x".repeat(MAX_TERM_BYTES);
    let mut max_record = record(&"i".repeat(MAX_ID_BYTES), &text, Origin::Local);
    max_record.provenance.scope = "s".repeat(MAX_PROVENANCE_FIELD_BYTES);
    let index = build(vec![max_record]);
    assert_eq!(index.query(&text, 1).unwrap().len(), 1);
    let query = format!("{}x", " ".repeat(MAX_QUERY_BYTES - 1));
    assert!(index.query(&query, MAX_RESULTS).is_ok());
    build(
        (0..MAX_TERMS / MAX_RECORD_TERMS)
            .map(|n| {
                let text = (0..MAX_RECORD_TERMS)
                    .map(|m| format!("t{n}x{m}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                record(&n.to_string(), &text, Origin::Local)
            })
            .collect(),
    );
}
#[test]
fn snapshot_escaping_and_failed_global_rebuild_leave_state_unchanged() {
    let mut index = build(Vec::new());
    let mut hit_limit = false;
    for n in 0..MAX_RECORDS {
        let mut next = record(&n.to_string(), "x", Origin::Local);
        next.provenance.scope = "\u{0001}".repeat(MAX_PROVENANCE_FIELD_BYTES);
        next.provenance.owner_principal = next.provenance.scope.clone();
        next.provenance.source_id = next.provenance.scope.clone();
        let before = index.clone();
        match index.write_local(next, None) {
            Ok(()) => {}
            Err(error) => {
                assert_eq!(error, IndexError::Limit("index bytes"));
                assert_eq!(index, before);
                assert_eq!(Index::decode(&index.encode().unwrap()).unwrap(), index);
                hit_limit = true;
                break;
            }
        }
    }
    assert!(hit_limit);
}
#[test]
fn malformed_metadata_and_every_provenance_field_are_immutable() {
    let local = record("a", "x", Origin::Local);
    for n in 0..6 {
        let mut index = build(vec![local.clone()]);
        let original = index.clone();
        let mut change = local.clone();
        change.revision = 2;
        match n {
            0 => change.provenance.source_id = "other".into(),
            1 => change.provenance.scope = "other".into(),
            2 => change.provenance.owner_principal = "other".into(),
            3 => change.provenance.source_generation += 1,
            4 => change.provenance.origin = Origin::Imported,
            _ => change.revision = 3,
        }
        assert!(index.write_local(change, Some(1)).is_err());
        assert_eq!(index, original);
    }
    for n in 0..7 {
        let mut invalid = local.clone();
        match n {
            0 => invalid.revision = 0,
            1 => invalid.provenance.source_generation = 0,
            2 => invalid.provenance.source_id.clear(),
            3 => invalid.provenance.owner_principal.clear(),
            4 => invalid.provenance.scope.clear(),
            5 => invalid.id = "i".repeat(MAX_ID_BYTES + 1),
            _ => invalid.provenance.scope = "s".repeat(MAX_PROVENANCE_FIELD_BYTES + 1),
        }
        assert!(Index::build(INDEX_VERSION, vec![invalid]).is_err());
    }
    let mut max_revision = local;
    max_revision.revision = u64::MAX;
    let mut index = build(vec![max_revision.clone()]);
    assert_eq!(
        index.write_local(max_revision, Some(u64::MAX)),
        Err(IndexError::RevisionConflict)
    );
    for bytes in [
        b"{\"version\":1,\"records\":[]} ".as_slice(),
        b"{\"records\":[],\"version\":1}",
        b"{\"version\":1,\"version\":1,\"records\":[]}",
    ] {
        assert!(Index::decode(bytes).is_err());
    }
}
#[test]
fn deterministic_inverted_lookup_matches_independent_synthetic_scan() {
    let records: Vec<_> = (0..80)
        .map(|n| {
            let text = (0..12)
                .filter(|term| (n + term) % 3 != 0)
                .map(|term| format!("w{term}"))
                .collect::<Vec<_>>()
                .join(" ");
            record(&format!("id{n}"), &text, Origin::Local)
        })
        .collect();
    let index = build(records.clone());
    for left in 0..12 {
        for right in 0..12 {
            let wanted = [format!("w{left}"), format!("w{right}")];
            let mut expected: Vec<_> = records
                .iter()
                .filter(|r| {
                    wanted
                        .iter()
                        .all(|t| r.text.split(' ').any(|token| token == t))
                })
                .map(|r| r.id.clone())
                .collect();
            expected.sort();
            expected.truncate(MAX_RESULTS);
            assert_eq!(
                index
                    .query(&wanted.join(" "), MAX_RESULTS)
                    .unwrap()
                    .into_iter()
                    .map(|h| h.id)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
}
#[test]
fn posting_vocabulary_and_total_text_bounds_are_enforced() {
    // 129 * 128 distinct record-term pairs exceed the posting budget.
    let text = (0..MAX_RECORD_TERMS)
        .map(|n| format!("t{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let records = (0..MAX_POSTINGS / MAX_RECORD_TERMS + 1)
        .map(|n| record(&n.to_string(), &text, Origin::Local))
        .collect();
    assert_eq!(
        Index::build(INDEX_VERSION, records),
        Err(IndexError::Limit("postings"))
    );
    let records = (0..MAX_TERMS / MAX_RECORD_TERMS + 1)
        .map(|n| {
            let text = (0..MAX_RECORD_TERMS)
                .map(|m| format!("t{n}x{m}"))
                .collect::<Vec<_>>()
                .join(" ");
            record(&n.to_string(), &text, Origin::Local)
        })
        .collect();
    assert_eq!(
        Index::build(INDEX_VERSION, records),
        Err(IndexError::Limit("terms"))
    );
    let records = (0..MAX_TOTAL_TEXT_BYTES / MAX_TEXT_BYTES + 1)
        .map(|n| {
            record(
                &n.to_string(),
                &"x ".repeat(MAX_TEXT_BYTES / 2),
                Origin::Local,
            )
        })
        .collect();
    assert_eq!(
        Index::build(INDEX_VERSION, records),
        Err(IndexError::Limit("total text"))
    );
}
