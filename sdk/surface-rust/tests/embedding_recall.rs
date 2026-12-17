#![allow(non_snake_case)]
use coglet_surface_rust::embedding_recall::{
    Error, MAX_DIMENSIONS, RecordedVector, select_embedding_recall as select,
};
use coglet_surface_rust::recall_selection::{
    self as recall, DAY_MS, PPM, RecallQuery, RecallRecord,
};

fn record(id: &str) -> RecallRecord {
    RecallRecord {
        id: id.into(),
        text: "literal observation".into(),
        tags: vec![],
        weight_permille: 1000,
        pinned: true,
        last_used_ms: 0,
        stability_ms: DAY_MS,
    }
}
fn query() -> RecallQuery {
    RecallQuery {
        text: String::new(),
        tags: vec![],
        seed: 42,
        limit: 8,
        forgetfulness_permille: 1000,
    }
}
fn vector(id: &str, v: &[i16]) -> RecordedVector {
    RecordedVector {
        id: id.into(),
        vector: v.to_vec(),
    }
}
fn scores(
    records: &[RecallRecord],
    vectors: &[RecordedVector],
    qv: &[i16],
    base: u32,
) -> Vec<(String, u64)> {
    select(records, &query(), vectors, qv, base, 0)
        .unwrap()
        .into_iter()
        .map(|h| (h.id, h.score))
        .collect()
}

#[test]
fn RustRankingVectors() {
    // Reference integer cosine: [3,4] vs [1,0] = 600000 ppm;
    // [1,1] vs [1,0] = 707106 ppm (not float-rounded).
    let mut records = vec![
        record("aligned"),
        record("diagonal"),
        record("three-four"),
        record("lexical"),
    ];
    records[3].text = "door door".into();
    records[3].tags = vec!["PROMISE".into()];
    records[3].weight_permille = 2000;
    let vectors = vec![
        vector("aligned", &[1, 0]),
        vector("diagonal", &[1, 1]),
        vector("three-four", &[3, 4]),
        vector("lexical", &[0, 1]),
    ];
    let mut q = query();
    q.text = "DOOR".into();
    q.tags = vec!["promise".into()];
    let hits = select(&records, &q, &vectors, &[1, 0], 300_000, 0).unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| (h.id.as_str(), h.score))
            .collect::<Vec<_>>(),
        [
            ("lexical", 6000),
            ("aligned", 3000),
            ("diagonal", 1744),
            ("three-four", 1285)
        ]
    );
    assert!(hits.iter().all(|h| h.chance_ppm == PPM));
    assert_eq!(hits[0].text, "door door");
}

#[test]
fn ZeroNegativeBaselineBoundaries() {
    let records: Vec<_> = ["same", "equal", "zero", "negative", "orthogonal"]
        .iter()
        .map(|id| record(id))
        .collect();
    let vectors = vec![
        vector("same", &[1, 0]),
        vector("equal", &[3, 4]),
        vector("zero", &[0, 0]),
        vector("negative", &[-1, 0]),
        vector("orthogonal", &[0, 1]),
    ];
    assert_eq!(
        scores(&records, &vectors, &[1, 0], 600_000),
        [("same".into(), 3000)]
    );
    assert_eq!(
        scores(&records, &vectors, &[1, 0], 599_999),
        [("same".into(), 3000)]
    ); // positive sub-milli term floors to zero
    assert_eq!(
        scores(&records, &vectors, &[1, 0], 0),
        [("same".into(), 3000), ("equal".into(), 1800)]
    );
    assert_eq!(
        scores(&records, &vectors, &[1, 0], 999_999),
        [("same".into(), 3000)]
    );
    assert!(scores(&records, &vectors, &[0, 0], 0).is_empty());
    let mut q = query();
    q.text = "observation".into();
    let hits = select(&records, &q, &vectors, &[1, 0], 600_000, 0).unwrap();
    assert_eq!(hits.len(), 5); // zero/negative similarities do not suppress lexical matches
    assert!(
        hits.iter()
            .filter(|h| h.id != "same")
            .all(|h| h.score == 1000)
    );
    for base in [1_000_000, u32::MAX] {
        assert_eq!(
            select(&records, &q, &vectors, &[1, 0], base, 0),
            Err(Error::InvalidBaseline)
        );
    }
}

#[test]
fn SeedOrderStableTies() {
    let mut records: Vec<_> = ["é", "z", "a", "ä", "A", "中"]
        .iter()
        .map(|id| record(id))
        .collect();
    let mut vectors: Vec<_> = records.iter().map(|r| vector(&r.id, &[1])).collect();
    let mut q = query();
    q.limit = 3;
    let expected = select(&records, &q, &vectors, &[1], 0, 10 * DAY_MS).unwrap();
    assert_eq!(
        expected.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["A", "a", "z"]
    );
    records.reverse();
    vectors.rotate_left(2);
    assert_eq!(
        select(&records, &q, &vectors, &[1], 0, 10 * DAY_MS).unwrap(),
        expected
    );
    q.limit = 8;
    for r in &mut records {
        r.pinned = false;
    }
    // Existing lexical selection is an independent seed/chance oracle.
    q.text = "observation".into();
    let mut seen = std::collections::BTreeSet::new();
    for seed in 0..32 {
        q.seed = seed;
        let actual = select(&records, &q, &vectors, &[1], 0, 10 * DAY_MS).unwrap();
        let lexical = recall::select_recall(&records, &q, 10 * DAY_MS).unwrap();
        let ids: Vec<_> = actual.iter().map(|h| h.id.clone()).collect();
        assert_eq!(
            ids,
            lexical.iter().map(|h| h.id.clone()).collect::<Vec<_>>()
        );
        assert!(actual.iter().all(|h| h.score == 4000 && h.chance_ppm == recall::chance_ppm(10*DAY_MS,DAY_MS)));
        seen.insert(ids);
    }
    assert!(seen.len() > 1);
}

#[test]
fn IntegerExtremes() {
    let mut records = vec![record("min"), record("max"), record("alternating")];
    for r in &mut records {
        r.weight_permille = 100_000;
        r.stability_ms = u64::MAX;
        r.pinned = false;
    }
    let min = vec![i16::MIN; MAX_DIMENSIONS];
    let max = vec![i16::MAX; MAX_DIMENSIONS];
    let alternating: Vec<_> = (0..MAX_DIMENSIONS)
        .map(|i| if i % 2 == 0 { i16::MIN } else { i16::MAX })
        .collect();
    let vectors = vec![
        vector("min", &min),
        vector("max", &max),
        vector("alternating", &alternating),
    ];
    let mut q = query();
    q.forgetfulness_permille = 1_000_000;
    q.seed = u64::MAX;
    let hits = select(&records, &q, &vectors, &min, 999_999, u64::MAX).unwrap();
    assert!(hits.iter().all(|h| h.id == "min" && h.score == 300_000));
    // Guarantee the extreme scoring path is observed rather than only a failed draw.
    records[0].pinned = true;
    assert_eq!(
        select(&records, &q, &vectors, &min, 999_999, u64::MAX).unwrap()[0].score,
        300_000
    );
    for r in &mut records {
        r.pinned = true;
    }
    assert_eq!(
        scores(&records, &vectors, &max, 0)[0],
        ("max".into(), 300_000)
    );
    assert_eq!(
        scores(&records, &vectors, &alternating, 0)[0],
        ("alternating".into(), 300_000)
    );
    records[0].stability_ms = 0;
    records[0].pinned = false;
    assert!(
        select(&records, &q, &vectors, &min, 0, u64::MAX)
            .unwrap()
            .iter()
            .all(|h| h.id != "min")
    );
}

#[test]
fn AtomicInvalidVectorRefusal() {
    let records = vec![record("a"), record("b")];
    let good = vec![vector("a", &[1, 0]), vector("b", &[0, 1])];
    let snapshot = (records.clone(), good.clone());
    for limit in [0, 8] {
        let mut q = query();
        q.limit = limit;
        for bad in [
            vec![],
            vec![good[0].clone()],
            vec![good[0].clone(), good[0].clone()],
            vec![good[0].clone(), vector("b", &[])],
            vec![good[0].clone(), vector("b", &[1])],
            vec![good[0].clone(), vector("unknown", &[1, 0])],
        ] {
            assert!(select(&records, &q, &bad, &[1, 0], 0, 0).is_err());
        }
        assert_eq!(
            select(&records, &q, &good, &[], 0, 0),
            Err(Error::InvalidDimension)
        );
        assert_eq!(
            select(&[], &q, &[], &[], 0, 0),
            Err(Error::InvalidDimension)
        );
        assert!(select(&records, &q, &good, &[0; 65], 0, 0).is_err());
        let mut duplicate = records.clone();
        duplicate[1].id = "a".into();
        assert_eq!(
            select(&duplicate, &q, &good, &[1, 0], 0, 0),
            Err(Error::Recall(recall::Error::DuplicateId))
        );
        for mutate in 0..9 {
            let mut bad = records.clone();
            match mutate {
                0 => bad[1].weight_permille = 0,
                1 => bad[1].weight_permille = 100_001,
                2 => bad[1].last_used_ms = 1,
                3 => bad[1].id.clear(),
                4 => bad[1].text = "x".repeat(recall::MAX_TEXT_BYTES + 1),
                5 => bad[1].tags = vec!["x".into(); 9],
                6 => bad[1].tags = vec!["a b c d e f g h i".into()],
                7 => bad[1].id = "x".repeat(129),
                _ => bad[1].id = "bad\n".into(),
            }
            assert!(select(&bad, &q, &good, &[1, 0], 0, 0).is_err());
        }
        q.text = "x".repeat(recall::MAX_QUERY_BYTES + 1);
        assert!(select(&records, &q, &good, &[1, 0], 0, 0).is_err());
    }
    assert_eq!((records.clone(), good.clone()), snapshot);
    let mut q = query();
    q.limit = 9;
    assert!(select(&records, &q, &good, &[1, 0], 0, 0).is_err());
    q = query();
    q.forgetfulness_permille = 1_000_001;
    assert!(select(&records, &q, &good, &[1, 0], 0, 0).is_err());
    for json in [
        r#"{"id":"a","vector":[32768]}"#,
        r#"{"id":"a","vector":[-32769]}"#,
        r#"{"id":"a","vector":[1.5]}"#,
        r#"{"id":"a","vector":[null]}"#,
        r#"{"id":"a","vector":[NaN]}"#,
    ] {
        assert!(serde_json::from_str::<RecordedVector>(json).is_err());
    }
    let many: Vec<_> = (0..recall::MAX_RECORDS)
        .map(|i| record(&i.to_string()))
        .collect();
    let mut vv: Vec<_> = many.iter().map(|r| vector(&r.id, &[1; 64])).collect();
    assert_eq!(
        select(&many, &query(), &vv, &[1; 64], 0, 0).unwrap().len(),
        8
    );
    vv.push(vector("extra", &[1; 64]));
    assert!(select(&many, &query(), &vv, &[1; 64], 0, 0).is_err());
    let mut too_many = many;
    too_many.push(record("extra"));
    assert!(select(&too_many, &query(), &vv, &[1; 64], 0, 0).is_err());
}

#[test]
fn OfflineSerializationReplay() {
    // No provider interface exists: serialization retains observations, not a
    // callback or synthetic replacement. Round-trip all explicit call inputs.
    let records = vec![record("a"), record("b")];
    let vectors = vec![vector("a", &[3, 4]), vector("b", &[-1, 0])];
    let q = query();
    let recording = serde_json::json!({
        "records": records.iter().map(|r| serde_json::json!({"id":r.id,"text":r.text,"tags":r.tags,
            "weight":r.weight_permille,"pinned":r.pinned,"last":r.last_used_ms,"stability":r.stability_ms})).collect::<Vec<_>>(),
        "vectors":vectors,"query_vector":[1,0],"baseline":300_000,"now":10*DAY_MS,
        "query":{"text":q.text,"tags":q.tags,"seed":q.seed,"limit":q.limit,"forgetfulness":q.forgetfulness_permille}
    });
    let bytes = serde_json::to_vec(&recording).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let replay_records: Vec<_> = saved["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| RecallRecord {
            id: r["id"].as_str().unwrap().into(),
            text: r["text"].as_str().unwrap().into(),
            tags: serde_json::from_value(r["tags"].clone()).unwrap(),
            weight_permille: r["weight"].as_u64().unwrap() as u32,
            pinned: r["pinned"].as_bool().unwrap(),
            last_used_ms: r["last"].as_u64().unwrap(),
            stability_ms: r["stability"].as_u64().unwrap(),
        })
        .collect();
    let sq = &saved["query"];
    let replay_query = RecallQuery {
        text: sq["text"].as_str().unwrap().into(),
        tags: serde_json::from_value(sq["tags"].clone()).unwrap(),
        seed: sq["seed"].as_u64().unwrap(),
        limit: sq["limit"].as_u64().unwrap() as usize,
        forgetfulness_permille: sq["forgetfulness"].as_u64().unwrap() as u32,
    };
    let replay_vectors: Vec<RecordedVector> =
        serde_json::from_value(saved["vectors"].clone()).unwrap();
    let qv: Vec<i16> = serde_json::from_value(saved["query_vector"].clone()).unwrap();
    let expected = select(&records, &q, &vectors, &[1, 0], 300_000, 10 * DAY_MS).unwrap();
    assert!(!expected.is_empty());
    for _ in 0..10 {
        assert_eq!(
            select(
                &replay_records,
                &replay_query,
                &replay_vectors,
                &qv,
                saved["baseline"].as_u64().unwrap() as u32,
                saved["now"].as_u64().unwrap()
            )
            .unwrap(),
            expected
        );
    }
    assert_eq!(serde_json::to_vec(&recording).unwrap(), bytes);
}
